"""Invoke tasks for sebas.

    Usage:
        invoke build-image              # build image
        invoke build-image --push       # build + push to ghcr.io
        invoke testsuite-webui-sandbox         # throwaway single-process workbench for GUI testing
        invoke testsuite-webui-sandbox --native  # same, with the native scenario-model posture
        invoke testsuite-webui                 # Playwright browser suite (sandboxed)
        invoke smoke-real               # operator-run real-credential smoke (NOT for CI/agents)
        invoke --help                   # list all tasks
    """

import json
import os
import re
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from invoke import task

PROJECT = "sebas"
IMAGE = f"ghcr.io/cupen/{PROJECT}"


def _pid_alive(pid):
    """Platform-safe liveness probe: NEVER terminates the probed process.

    POSIX: signal 0 is the null-signal probe (delivery of nothing, existence
    check only). Windows: os.kill(pid, 0) would call TerminateProcess — the
    probe would KILL the target — so ask the process API instead via ctypes
    (design D3: no psutil, the project pins zero Python deps).
    """
    if os.name == "nt":
        import ctypes

        PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
        STILL_ACTIVE = 259
        kernel32 = ctypes.windll.kernel32
        handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not handle:
            # Cannot open = does not exist (or unreachable) → treat as dead.
            return False
        try:
            exit_code = ctypes.c_ulong()
            if not kernel32.GetExitCodeProcess(handle, ctypes.byref(exit_code)):
                return False
            return exit_code.value == STILL_ACTIVE
        finally:
            kernel32.CloseHandle(handle)
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        # Exists but owned by another user — very much alive.
        return True


def _cleanup_stale_sandboxes():
    """Remove leftover sbtestsuite.* dirs from crashed/aborted runs.

    Scans tempfile.gettempdir() for dirs named sbtestsuite.*, checks if the
    recorded PIDs (pids.json) are still alive, and removes the dir if not.
    This is the safety net for SIGKILL / hard-crashed test processes that
    never reached their teardown code. Safe to call before/after any suite.
    """
    tmp = tempfile.gettempdir()
    removed = []
    for name in os.listdir(tmp):
        if not name.startswith("sbtestsuite."):
            continue
        d = os.path.join(tmp, name)
        if not os.path.isdir(d):
            continue
        pids_file = os.path.join(d, "pids.json")
        # A failed suite keeps this dir for postmortem — its recorded pids are
        # dead precisely BECAUSE teardown killed them, so the liveness check
        # below would sweep it away within the same invocation. A manually
        # kept scene (`--keep` / TESTSUITE_KEEP=1) carries the same intent.
        # Exempt both.
        if os.path.exists(os.path.join(d, ".tests-failed")) or os.path.exists(
            os.path.join(d, ".tests-keep")
        ):
            continue
        alive = False
        try:
            with open(pids_file) as f:
                for pid in json.load(f).values():
                    if isinstance(pid, int):
                        try:
                            if _pid_alive(pid):
                                alive = True
                                break
                        except OSError:
                            pass
        except (OSError, ValueError, PermissionError):
            pass
        if not alive:
            shutil.rmtree(d, ignore_errors=True)
            removed.append(d)
    if removed:
        print(f"[cleanup] removed {len(removed)} stale sandbox dirs", flush=True)
    _sweep_orphan_test_processes()


def _hard_kill(pid):
    """Hard-terminate a pid on any platform (design D3).

    POSIX: SIGKILL. Windows: Popen.terminate() = TerminateProcess, the only
    hard kill there — and the spec allows hard termination of STALE-SANDBOX
    targets on Windows. The /proc sweep that feeds this stays Linux-only:
    Windows reaping is solved at the source in testsupport (D2)."""
    if os.name == "nt":
        try:
            subprocess.run(
                ["taskkill", "/PID", str(pid), "/T", "/F"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        except OSError:
            pass
        return
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass


def _sweep_orphan_test_processes():
    """Kill orphaned sebas processes leaked by crashed suite runs (sebas-gc7).

    Two leak classes, two rules:

    - Rust suites (`target/tests/sebas/testsuite_*` in cmdline): the dir only
      exists while a suite runs and cargo's target lock serializes suite
      runs, so any live process carrying one is leaked — kill.
    - webui sandbox (`sbtestsuite.` in cmdline): the dir survives for active
      runs AND intentionally-kept failure scenes, so only kill when the
      referenced dir is already gone — the surest sign the harness died and
      teardown never ran (an active run's dir always exists).

    SIGTERM first so cores exit gracefully, SIGKILL stragglers. The
    operator's real instance (AppImage / cargo bin, ~/.sebas config) never
    references either test path.
    """
    if not os.path.isdir("/proc"):
        return
    rust_marker = "target/tests/sebas/testsuite_"
    targets = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/cmdline", "rb") as f:
                cmd = f.read().replace(b"\0", b" ").decode(errors="replace")
        except OSError:
            continue
        if "sebas" not in cmd:
            continue
        if rust_marker in cmd:
            targets.append(int(entry))
            continue
        m = re.search(r"(\S*sbtestsuite\.\S+)/", cmd)
        if m and not os.path.isdir(m.group(1)):
            targets.append(int(entry))
    if not targets:
        return
    for pid in targets:
        try:
            os.kill(pid, signal.SIGTERM)
        except OSError:
            pass
    deadline = time.time() + 3
    alive = targets
    while time.time() < deadline:
        alive = [p for p in targets if os.path.exists(f"/proc/{p}")]
        if not alive:
            return
        time.sleep(0.2)
    for pid in alive:
        _hard_kill(pid)
    print(f"[cleanup] killed orphaned test processes: {targets}", flush=True)


# ---------------------------------------------------------------------------
# Suite run reports (openspec change: add-testsuite-report).
#
# Contract (spec `testsuite-report`): every suite entry point emits, after the
# suite has run, an HTML report at the fixed path `.artifacts/verify/
# report-<suite>.html` plus a compact terminal tree — with no extra manual
# step. The report is a PURE ADDITION: it is generated after the pass/fail
# verdict is already known, and a report failure warns without touching the
# exit code (design D5).
# ---------------------------------------------------------------------------

_REPORT_SCRIPT = os.path.join("scripts", "testsuite_report.py")
_REPORT_DIR = os.path.join(".artifacts", "verify")

#: nextest is an OPTIONAL dev dependency: present → native per-case durations
#: and structured JUnit; absent → the cargo console fallback (spec: Rust 套件
#: 采集通道自动降级 — the suite MUST NOT fail for lack of nextest).
_NEXTEST_PROBE = {"checked": False, "available": False}


def _has_nextest(c):
    """Probe `cargo nextest --version` once per process; never raises."""
    if not _NEXTEST_PROBE["checked"]:
        result = c.run("cargo nextest --version", hide=True, warn=True)
        _NEXTEST_PROBE["available"] = not result.failed
        _NEXTEST_PROBE["checked"] = True
        if not _NEXTEST_PROBE["available"]:
            print("[report] cargo-nextest not found — falling back to cargo output parsing")
    return _NEXTEST_PROBE["available"]


def _report_cmd(suite, channel, input_path=None, shards=None, duration=None, out=None, note=None):
    """Build the `python3 scripts/testsuite_report.py …` invocation."""
    args = [sys.executable, _REPORT_SCRIPT, "--suite", suite, "--channel", channel]
    if input_path:
        args += ["--input", input_path]
    if shards:
        args += ["--shards"] + list(shards)
    if duration is not None:
        args += ["--duration", f"{duration:.3f}"]
    if note:
        args += ["--note", note]
    args += ["--out", out or os.path.join(_REPORT_DIR, f"report-{suite}.html")]
    return " ".join(f'"{a}"' if " " in a else a for a in args)


def _emit_report(c, suite, channel, **kwargs):
    """Generate the report; report trouble is a warning, never a failure."""
    try:
        os.makedirs(_REPORT_DIR, exist_ok=True)
    except OSError as exc:
        print(f"[report] WARNING: cannot create {_REPORT_DIR}: {exc}", file=sys.stderr)
        return
    result = c.run(_report_cmd(suite, channel, **kwargs), warn=True)
    if result.failed:
        print(
            f"[report] WARNING: report generation failed (suite verdict unaffected): "
            f"{(result.stderr or '').strip()[:400]}",
            file=sys.stderr,
        )


#: Playwright reporter shards. The main config writes the bare name; the other
#: configs suffix their config stem (collect-json.ts owns the naming).
_WEBUI_SHARDS = (
    "webui-results.json",
    "webui-results-auth.json",
    "webui-results-dead-core.json",
    "webui-results-native.json",
    "webui-results-react.json",
    "webui-results-react-auth.json",
    "webui-results-token.json",
)


def _webui_shard_paths():
    """Existing shard files, in the stable order above."""
    return [os.path.join(_REPORT_DIR, name) for name in _WEBUI_SHARDS]


def _webui_clear_shards():
    """Drop the previous run's shards so the report covers this run only."""
    for path in _webui_shard_paths():
        try:
            os.remove(path)
        except OSError:
            pass


def _report_webui(c, elapsed):
    """Merge this run's Playwright shards into the webui report."""
    shards = [path for path in _webui_shard_paths() if os.path.exists(path)]
    _emit_report(c, "webui", "webui-shards", shards=shards, duration=elapsed)


def _report_rust_suite(c, suite, test_target, case):
    """Run one Rust integration suite, then report — on pass AND on fail.

    Returns True when the suite passed. The verdict is captured from the run
    itself so the report is still produced before the caller raises.
    """
    started = time.time()
    if _has_nextest(c):
        # nextest writes JUnit XML natively (structured status + per-case time).
        junit = os.path.join(_REPORT_DIR, f"nextest-{suite}.xml")
        os.makedirs(_REPORT_DIR, exist_ok=True)
        case_filter = f" {case}" if case else ""
        cmd = (
            f"cargo nextest run --test {test_target} --run-ignored all"
            f" --message-format junit --junit-path {junit}{case_filter}"
        )
        result = c.run(cmd, echo=True, warn=True)
        elapsed = time.time() - started
        _emit_report(c, suite, "junit", input_path=junit, duration=elapsed)
    else:
        # cargo fallback: capture the console so libtest lines can be parsed.
        log = os.path.join(_REPORT_DIR, f"{suite}.log")
        os.makedirs(_REPORT_DIR, exist_ok=True)
        base_filter = f"{case} " if case else ""
        cmd = f"cargo test --test {test_target} {base_filter}-- --ignored".replace("  ", " ")
        result = c.run(cmd, echo=True, warn=True)
        elapsed = time.time() - started
        try:
            with open(log, "w", encoding="utf-8") as fh:
                fh.write(result.stdout or "")
        except OSError:
            log = None
        _emit_report(c, suite, "cargo", input_path=log, duration=elapsed)
    return not result.failed


@task(
    help={
        "tag": "Image tag (default: latest)",
        "push": "Push to registry after building",
        "no-cache": "Disable layer cache",
    }
)
def build_image(c, tag="latest", push=False, no_cache=False):
    """Build the Docker image."""
    image_tag = f"{IMAGE}:{tag}"
    cmd = ["docker", "build"]
    if no_cache:
        cmd.append("--no-cache")
    cmd.extend(["-t", image_tag, "-f", "Dockerfile", "."])

    print(f"🐳 Building {image_tag} ...")
    result = c.run(" ".join(cmd), pty=True, echo=True)
    if result.failed:
        print(f"❌ Build failed")
        raise SystemExit(1)

    print(f"✅ Built: {image_tag}")

    if push:
        push_image(c, tag)


@task(help={"tag": "Image tag to push (default: latest)"})
def push_image(c, tag="latest"):
    """Push the image to ghcr.io."""
    image_tag = f"{IMAGE}:{tag}"
    print(f"📤 Pushing {image_tag} ...")
    result = c.run(f"docker push {image_tag}", pty=True, echo=True)
    if result.failed:
        print(f"❌ Push failed")
        raise SystemExit(1)
    print(f"✅ Pushed: {image_tag}")


@task
def clean(c):
    """Remove built Docker images."""
    image_tag = f"{IMAGE}:latest"
    c.run(f"docker rmi {image_tag} 2>/dev/null || true", echo=True)
    print(f"🧹 Cleaned: {image_tag}")


def _tmux_start(*args):
    """Run tmux in a clean server, away from the caller's current tmux."""
    return subprocess.run(
        ["tmux", "-L", "sebas-start", "-f", os.devnull, *args],
        text=True,
        capture_output=True,
    )


@task(
    help={
        "port": "Vite port (default: 5274; does not use the operator's 5273)",
        "backend-port": "Workbench port (default: 9877; does not use the operator's 9797)",
        "sandbox": "isolated development home (default: target/sebas-dev)",
        "session": "tmux session name (default: sebas-dev)",
    }
)
def start(c, port=5274, backend_port=9877, sandbox=None, session="sebas-dev"):
    """Start the single-process workbench and Vite in tmux; Ctrl-D in the last pane stops everything."""
    if os.name == "nt":
        raise SystemExit("invoke start requires tmux on a POSIX system")
    missing = [name for name in ("tmux", "cargo", "pnpm") if not shutil.which(name)]
    if missing:
        raise SystemExit(f"Missing required command(s): {', '.join(missing)}")
    port, backend_port = int(port), int(backend_port)
    if port == 5273 or backend_port == 9797:
        raise SystemExit("Use ports other than the operator's Vite 5273 / WebUI 9797")
    if port == backend_port:
        raise SystemExit("The Vite and backend ports must be different")
    for port_number in (port, backend_port):
        if not 1 <= port_number <= 65535:
            raise SystemExit("Ports must be between 1 and 65535")
        with socket.socket() as probe:
            if probe.connect_ex(("127.0.0.1", port_number)) == 0:
                raise SystemExit(f"Port {port_number} is already in use")
    if _tmux_start("has-session", "-t", session).returncode == 0:
        raise SystemExit(f"tmux session already exists: {session}")

    root = os.path.abspath(os.path.dirname(__file__))
    sandbox = os.path.abspath(sandbox or os.path.join(root, "target", "sebas-dev"))
    directories = (
        sandbox,
        os.path.join(sandbox, "work"),
        os.path.join(sandbox, "downloads"),
        os.path.join(sandbox, "agents-skills"),
    )
    for directory in directories:
        os.makedirs(directory, exist_ok=True)
    config = os.path.join(sandbox, "config.toml")
    cfg = _cfg_path(sandbox)
    if not os.path.exists(config):
        with open(config, "w", encoding="utf-8") as f:
            # own-sebas-agent 6.2：claude 桥退役——`driver = "claude"` 在解析期
            # 被 typed 拒绝。开发沙箱的 claude 档改走通用 ACP 驱动 + 工作区
            # 构建的 fake-acp-agent 桩（claude 键名保留，既有旅程按它建会话）。
            f.write(f"""[acp.agents.claude]
driver = "acp"
command = ["{_cfg_path(os.path.abspath(_sandbox_bin("fake-acp-agent")))}"]

[media]
download_dir = "{cfg}/downloads"

[workspace]
root = "{cfg}"

[skills]
dir = "{cfg}/agents-skills"

[service.webui]
host = "127.0.0.1"
port = {backend_port}
""")

    backend_env = f"env SEBAS_HOME={shlex.quote(sandbox)} HOME={shlex.quote(sandbox)}"
    for name in ("CARGO_HOME", "RUSTUP_HOME"):
        if os.environ.get(name):
            backend_env += f" {name}={shlex.quote(os.environ[name])}"
    backend_cmd = (
        f"cd {shlex.quote(root)} && {backend_env} cargo run --bin sebas -- "
        f"-c {shlex.quote(config)} --host 127.0.0.1 --port {backend_port}"
    )
    frontend_cmd = (
        f"cd {shlex.quote(os.path.join(root, 'crates', 'sebas-webui', 'frontend'))} && "
        f"env SEBAS_WEBUI_BACKEND=http://127.0.0.1:{backend_port} "
        f"pnpm exec vite --mode sandbox --host 127.0.0.1 --port {port} --strictPort"
    )
    shell = shlex.quote(os.environ.get("SHELL") or "/bin/sh")
    pane3 = (
        f"printf '\\033[2J\\033[HPane 3 is ready. Ctrl-D here stops the whole session.\\n"
        f"Frontend: http://127.0.0.1:{port}/\\n'; exec {shell}"
    )
    setup = [
        ("new-session", "-d", "-s", session, "-n", "dev", "-c", root, "-x", "200", "-y", "50", "-P", "-F", "#{pane_id}"),
        ("split-window", "-h", "-t", f"{session}:0.0", "-c", root, "-P", "-F", "#{pane_id}"),
        ("split-window", "-v", "-t", f"{session}:0.0", "-c", root, "-P", "-F", "#{pane_id}"),
        ("split-window", "-v", "-t", f"{session}:0.2", "-c", root, "-P", "-F", "#{pane_id}"),
    ]
    try:
        pane_ids = []
        for args in setup:
            result = _tmux_start(*args)
            if result.returncode:
                raise SystemExit(result.stderr.strip() or "tmux setup failed")
            pane_ids.append(result.stdout.strip())
        pane3_id = pane_ids[3]
        for pane_id, command in zip(pane_ids, (backend_cmd, frontend_cmd, "", pane3)):
            if command:
                result = _tmux_start("send-keys", "-t", pane_id, command, "Enter")
                if result.returncode:
                    raise SystemExit(result.stderr.strip() or "tmux command dispatch failed")
        for args in (
            ("select-pane", "-t", pane3_id),
            ("set-option", "-t", session, "base-index", "0"),
            ("set-option", "-t", session, "pane-base-index", "0"),
            ("set-hook", "-t", session, "pane-died", "kill-session"),
            ("set-hook", "-t", session, "pane-exited", "kill-session"),
        ):
            result = _tmux_start(*args)
            if result.returncode:
                raise SystemExit(result.stderr.strip() or "tmux setup failed")
        attach = "switch-client" if os.environ.get("TMUX") else "attach-session"
        result = _tmux_start(attach, "-t", session)
        if result.returncode:
            raise SystemExit(result.stderr.strip() or "tmux attach failed")
    except BaseException:
        _tmux_start("kill-session", "-t", session)
        raise


@task(help={"case": "Run a single testsuite-e2e case by name (cargo test filter)"})
def testsuite_e2e(c, case=None):
    """Build the workspace and run the process-level core-flow suite (testsuite-e2e)."""
    _cleanup_stale_sandboxes()
    try:
        print("Building workspace (sebas + fakes) ...")
        result = c.run("cargo build", echo=True)
        if result.failed:
            raise SystemExit(1)
        passed = _report_rust_suite(c, "e2e", "testsuite_e2e_test", case)
        if not passed:
            print("e2e suite FAILED; kept sandbox dirs are printed above (or under target/tests/)")
            raise SystemExit(1)
    finally:
        _cleanup_stale_sandboxes()


@task(help={"case": "Run a single real-agent journey by name (cargo test filter)"})
def testsuite_real_agents(c, case=None):
    """Build the workspace and run the real ACP agent journey (real_agent_e2e).

    Unlike testsuite-e2e this drives a REAL ACP agent CLI (default argv
    ["opencode","acp"], override with SEBAS_REAL_AGENT_ARGV as a JSON array)
    and costs real LLM tokens (10-120s per turn); a CLI that cannot be spawned
    prints one 「未验证」 line and the journey returns. Serialized
    (--test-threads=1) to keep the one-sandbox-per-journey setup predictable.
    """
    print("Building workspace (sebas + fakes) ...")
    result = c.run("cargo build", echo=True)
    if result.failed:
        raise SystemExit(1)
    test_filter = f"{case} " if case else ""
    cmd = f"cargo test --test real_agent_e2e_test {test_filter}-- --ignored --test-threads=1".replace("  ", " ")
    result = c.run(cmd, echo=True)
    if result.failed:
        print("real-agent suite FAILED; kept scene dirs are printed above (or under target/tests/)")
        raise SystemExit(1)


@task(help={"case": "Run a single acceptance journey by name (cargo test filter)"})
def testsuite_acceptance(c, case=None):
    """Build the workspace and run the acceptance suite (journey-level)."""
    _cleanup_stale_sandboxes()
    try:
        print("Building workspace (sebas + fakes) ...")
        result = c.run("cargo build", echo=True)
        if result.failed:
            raise SystemExit(1)
        passed = _report_rust_suite(c, "acceptance", "testsuite_acceptance_test", case)
        if not passed:
            print("acceptance suite FAILED; kept sandbox dirs are printed above (or under target/tests/)")
            raise SystemExit(1)
    finally:
        _cleanup_stale_sandboxes()


def _testsuite_webui_spec_structure(c):
    """Spec-structure gate (converge-webui-e2e-tree): every test() must live
    inside a test.describe(). A top-level bare `test(` (column 0) means a new
    case bypassed the functional tree — refuse to run and point at the file."""
    import glob as _glob

    offenders = []
    for path in sorted(_glob.glob("tests/testsuite-webui/tests/*.spec.ts")):
        with open(path, encoding="utf-8") as f:
            for lineno, line in enumerate(f, 1):
                if line.startswith("test("):
                    offenders.append(f"{path}:{lineno}")
    if offenders:
        print("❌ spec structure violation — top-level bare test() outside test.describe():")
        for o in offenders:
            print(f"   {o}")
        print("   Wrap the case in the functional tree: describe('<大功能>', () => describe('<子功能>', ...))")
        raise SystemExit(1)


def _testsuite_webui_preflight(c):
    """pnpm + Playwright chromium preflight; installs what is missing."""
    result = c.run("pnpm --version", hide=True, warn=True)
    if result.failed:
        print("❌ pnpm is required (corepack enable or install pnpm)")
        raise SystemExit(1)
    suite_dir = "tests/testsuite-webui"
    if not os.path.isdir(os.path.join(suite_dir, "node_modules")):
        print("Installing tests/testsuite-webui dependencies ...")
        if c.run(f"pnpm install --dir {suite_dir}", echo=True).failed:
            raise SystemExit(1)
    result = c.run(
        f"pnpm --dir {suite_dir} exec playwright install chromium", echo=True, warn=True
    )
    # Already-installed browsers exit 0; a failed download blocks the run.
    if result.failed and "already installed" not in (result.stdout or ""):
        raise SystemExit(1)


@task(
    help={
        "case": "Run a single webui journey (spec file stem, or dead-core / native / react / "
        "auth / react-auth / token)"
    }
)
def testsuite_webui(c, case=None):
    """Build + run the browser-level webui suite (testsuite-webui, Playwright, sandboxed)."""
    _cleanup_stale_sandboxes()
    try:
        # Spec-structure gate first: refuse tree-bypassing cases before any build.
        _testsuite_webui_spec_structure(c)

        # Frontend dist is baked into the binary at build time — rebuild it when
        # the frontend sources are newer than the last dist build.
        dist_index = "crates/sebas-webui/frontend/dist/index.html"
        need_dist = not os.path.exists(dist_index)
        if not need_dist:
            dist_mtime = os.path.getmtime(dist_index)
            src_root = "crates/sebas-webui/frontend/src"
            for root, _dirs, files in os.walk(src_root):
                for f in files:
                    if f.endswith((".ts", ".css", ".html")):
                        if os.path.getmtime(os.path.join(root, f)) > dist_mtime:
                            need_dist = True
                            break
                if need_dist:
                    break
        if need_dist:
            print("Building frontend dist (sources newer than dist) ...")
            if c.run("pnpm run --dir crates/sebas-webui/frontend build", echo=True).failed:
                raise SystemExit(1)
        else:
            print("frontend dist up to date")

        print("Building workspace (sebas + fakes) ...")
        if (
            c.run(
                "cargo build -p sebas -p sebas-acp --bin sebas --bin fake-acp-agent",
                echo=True,
            ).failed
        ):
            raise SystemExit(1)

        _testsuite_webui_preflight(c)

        suite_dir = "tests/testsuite-webui"
        # Report plumbing (add-testsuite-report): each Playwright config run
        # writes its own shard via tests/reporters/collect-json.ts; the report
        # generator merges them into one tree. Stale shards from a previous run
        # are cleared first so the report only ever shows THIS run's cases —
        # especially in the four-config chain, where a mid-chain failure leaves
        # earlier shards on disk.
        _webui_clear_shards()
        os.makedirs(_REPORT_DIR, exist_ok=True)
        started = time.time()
        if case:
            # --case dead-core / native / react / auth / react-auth / token
            # select the dedicated assembly; anything else filters the main
            # suite by spec stem.
            if case == "dead-core":
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.dead-core.config.ts"
            elif case == "native":
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.native.config.ts"
            elif case == "react":
                # React 生产入口 `/` 上的工作台与响应式旅程。
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.react.config.ts"
            elif case == "auth":
                # rbac 形态（端口 9898 + 沙箱内预置 root）：登录/登出、Users
                # 管理闭环、viewer 只读口径与 /ws 鉴权闸。
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.auth.config.ts"
            elif case == "react-auth":
                # 同一 React 入口上的 rbac 形态（端口 9892）。
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.react-auth.config.ts"
            elif case == "token":
                # token 形态（端口 9891，直连工作台进程——`/?token=` 的 cookie
                # 换发发生在服务端根路径上，Vite 会把 `/` 截走）。
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.token.config.ts"
            else:
                cmd = f"pnpm --dir {suite_dir} exec playwright test {case}"
        else:
            # 默认链：主套件 → 死亡形态 → native 场景模型 → React。鉴权三形态
            # （auth / react-auth / token）各自需要专属沙箱与预置账号，**不**进
            # 默认链——用 `--case auth|react-auth|token` 单独跑。
            cmd = (
                f"pnpm --dir {suite_dir} exec playwright test"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.dead-core.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.native.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.react.config.ts"
            )
        # Pin the shard location explicitly (absolute) so the reporter never has
        # to guess the repo root from its own file path — that guess was one
        # directory short and misfiled every shard as `tests/.artifacts/...`,
        # which made the merged report render 0 cases.
        report_env = dict(os.environ)
        report_env["TESTSUITE_REPORT_JSON"] = os.path.abspath(
            os.path.join(_REPORT_DIR, "webui-results.json")
        )
        result = c.run(cmd, echo=True, warn=True, env=report_env)
        elapsed = time.time() - started
        _report_webui(c, elapsed)
        if result.failed:
            print(
                "testsuite-webui FAILED — sandbox scene kept for debugging (path printed above)."
            )
            print("Reuse it interactively: TESTSUITE_REUSE=1 TESTSUITE_KEEP=1 invoke testsuite-webui --case <name>")
            raise SystemExit(1)
    finally:
        _cleanup_stale_sandboxes()



# ---------------------------------------------------------------------------
# webui sandbox harness: one implementation serves humans and Playwright.
#
# Product shape (lean-workbench-phase1): ONE `sebas -c config --host … --port …`
# process carries the web UI, the session engine and the agent children. There
# is no router, no watchdog and no second process to supervise; `[service.webui]
# auth` is the one optional gate (restore-webui-auth): absent/`""` = off,
# `"rbac"` = users + roles + password, `"token"` = one env token treated as
# root. The same assembly backs `invoke testsuite-webui-sandbox` (human,
# foreground) and `invoke testsuite-webui-server` (blocking server process for
# Playwright's webServer.command). Contract with
# tests/testsuite-webui/tests/reporters/keep-on-fail.ts (authoritative keep/clean
# owner): the TESTSUITE_SCENE_FILE pointer + the `.tests-failed` marker.
# ---------------------------------------------------------------------------

_TESTSUITE_PORT = 9899
_TESTSUITE_HUMAN_PORT = 9879
# native（场景模型）姿态的专属端口：与默认沙箱（无 provider）隔离。
_TESTSUITE_NATIVE_PORT = 9894
# 鉴权形态的专属端口（restore-webui-auth）：与默认沙箱（off）及其他装配隔离。
_TESTSUITE_AUTH_RBAC_PORT = 9898
_TESTSUITE_AUTH_TOKEN_PORT = 9891
# `[service.webui] auth` 的三态词表（缺省/空串 = off，不写这个键）。
_AUTH_MODES = ("rbac", "token")
# rbac 沙箱预置的账号：`sebas auth add` 的首个用户 → root（用户面仅 root 可达）。
# 口令只进沙箱内 auth.db（PBKDF2 盐+哈希），不落操作员任何目录。
_TESTSUITE_AUTH_USER = "admin"
_TESTSUITE_AUTH_PASSWORD = "admin12345"
# token 沙箱的令牌：只进沙箱进程环境，绝不继承操作员 shell 里的同名变量。
_TESTSUITE_TOKEN = "sebas-testsuite-token"
# 九个场景 + bare `test`：composer 模型菜单里可切的目标（顺序即菜单序）。
_NATIVE_SCENARIO_MODELS = (
    "test",
    "test/text",
    "test/long",
    "test/thinking",
    "test/tool-use",
    "test/tools-parallel",
    "test/full",
    "test/empty",
    "test/error",
)
# fake-provider 的 ready 行（sebas-provider 的契约，缺省 127.0.0.1:0）。
_FAKE_PROVIDER_MARKER = "fake-provider listening addr="


def _sandbox_bin(name):
    """Repo-built binary; native Windows processes need the .exe suffix.

    Honors CARGO_TARGET_DIR: when the default target dir is unusable (e.g. a
    running sandbox holds locks on target/debug/*.exe), the whole gate can run
    against an alternate build tree via CARGO_TARGET_DIR=target-gate — build
    and sandbox launch must agree on the same tree, so both go through here."""
    target_dir = os.environ.get("CARGO_TARGET_DIR", "target")
    suffix = ".exe" if os.name == "nt" or sys.platform.startswith(("msys", "cygwin")) else ""
    return os.path.join(target_dir, "debug", name + suffix)


def _cfg_path(path):
    r"""Path as written into config.toml. TOML basic strings treat `\` as an
    escape, so separators must come out as forward slashes; msys/cygwin Python
    additionally produces POSIX paths a native .exe cannot parse, so convert
    via cygpath when present."""
    if sys.platform.startswith(("msys", "cygwin")) and shutil.which("cygpath"):
        out = subprocess.run(["cygpath", "-m", path], capture_output=True, text=True)
        if out.returncode == 0 and out.stdout.strip():
            return out.stdout.strip()
    return path.replace("\\", "/")


def _sandbox_env(work, auth_mode=None, auth_db=None, token=None):
    """Full env isolation: **one home variable** pins every sebas-owned
    location (unify-sebas-home) — the layered databases, registries, config
    default, media cache, usage ledger and pi bridge all derive from
    SEBAS_HOME. `HOME` stays pinned for everything still resolved via home
    (skills sync targets / pi global dir). `SEBAS_WORKSPACE_ROOT` wins over
    `[workspace] root` and keeps a stray host variable from moving the sandbox
    boundary. Inherited native-kernel env is dropped so the default sandbox
    honestly has no provider; the native assembly re-adds its own.

    Auth (restore-webui-auth): the operator's own `SEBAS_WEBUI_*` variables are
    ALWAYS dropped — an off-mode sandbox must not inherit a token or a user
    store path, and an auth-mode sandbox must never read/write the operator's
    `~/.sebas/auth.db`. `rbac` pins `SEBAS_WEBUI_AUTH_DB` into the throwaway
    dir, `token` pins the sandbox token."""
    env = dict(os.environ)
    env.update(
        {
            # unify-sebas-home：钉一个 sebas home = 钉住全部自有落点
            # （config 缺省、三库、缓存、usage_local.db、pi-agent 目录）。
            "SEBAS_HOME": work,
            # add-agent-skills：skills sync 的 backend 落点（claude →
            # ~/.claude/skills）经 `resolve_home()` 的 env-first 解析——不钉
            # HOME，webui 的 POST /api/skills/sync 会写操作员的真实目录。
            "HOME": work,
            # add-workspace-root：env 优先于 config，钉死沙箱边界。
            "SEBAS_WORKSPACE_ROOT": work,
            # agent-task-center 沙箱纪律：actor 钉定，claim 的 assignee 断言才
            # 确定（bd 缺省取 git 用户名）。
            "BEADS_ACTOR": "gui-test",
        }
    )
    # 单进程没有通道密钥；内置 `sebas` 内核的 env 只由装配显式注入。
    for name in (
        "SEBAS_CORE_SECRET",
        "SEBAS_AGENT_ROUTER_URL",
        "SEBAS_AGENT_ROUTER_AUTH",
        "SEBAS_AGENT_MODEL",
        "SEBAS_AGENT_MODELS",
        "SEBAS_AGENT_PROVIDER_BASE_URL",
        "SEBAS_AGENT_PROVIDER_API_KEY",
        # restore-webui-auth：用户库路径 / env 引导 / 令牌一律不继承——沙箱
        # 缺省（off）必须真的无门禁，鉴权沙箱只用自己钉的值。
        "SEBAS_WEBUI_AUTH_DB",
        "SEBAS_WEBUI_USER",
        "SEBAS_WEBUI_PASSWORD",
        "SEBAS_WEBUI_TOKEN",
    ):
        env.pop(name, None)
    if auth_mode == "rbac":
        env["SEBAS_WEBUI_AUTH_DB"] = auth_db or os.path.join(work, "auth.db")
    elif auth_mode == "token":
        env["SEBAS_WEBUI_TOKEN"] = token or _TESTSUITE_TOKEN
    return env


def _write_sandbox_config(work, port, fake_acp_bin=None, auth_mode=None):
    """config.toml：单进程工作台形态（lean-workbench-phase1）。

    只写仍被消费的键：`[acp.agents.*]`（种子源）、`[media]`、`[workspace]`、
    `[skills]`、`[service.webui] host/port`（--host/--port 旗标优先）与
    `[service.webui] auth`（restore-webui-auth 的三态模式串；缺省 = off，
    **不写这个键**）。`[feishu]` / `[service.core]` / `[router]` 已退休——
    写进去只会换来一条启动告警。内置内核装配的 provider 不走 config 种子
    （种子只进 `config_providers`，内置内核的可达性读 settings.db），由
    [`_register_native_provider`]
    在启动后经 BFF 写入状态库。

    `[acp.agents.fakeacp]` wires the generic-ACP fake (sebas-acp's
    fake-acp-agent) as an extra agent kind so model-selection journeys
    can drive configOptions reflection: it advertises `bad-model`/`ok-model`
    (initial = first) and rejects `set_config_option` for `bad-model`.

    own-sebas-agent 5.4：`driver = "claude"` / `path` / `args` / `sessions_dir`
    / `work_dir` 在解析期被 typed 拒绝——四个 agent 一律是通用 ACP 驱动 +
    `command` argv。agent **id** 保持不变（~20 条旅程按它建会话）；桩换成
    工作区构建的 `fake-acp-agent`。"""
    cfg = _cfg_path(work)
    fake_acp = _cfg_path(os.path.abspath(fake_acp_bin)) if fake_acp_bin else None
    fakeacp_toml = ""
    if fake_acp:
        fakeacp_toml = f"""
[acp.agents.fakeacp]
driver = "acp"
command = ["{fake_acp}", "--journal", "{cfg}/fakeacp-journal.jsonl", "--model-options", "bad-model,ok-model", "--reject-model", "bad-model"]
"""
    # restore-webui-auth：`auth` 是模式串（off / rbac / token），不是布尔；off
    # 时**不写这个键**（缺省即 off）。非模式值会在解析期被拒绝。
    if auth_mode not in _AUTH_MODES:
        auth_toml = ""
    else:
        auth_toml = f'\nauth = "{auth_mode}"'
    text = f"""# `--default-reply "hello world"`：桩缺省回复是 `echo:<session_id>`，浏览器
# 旅程按固定正文断言（会话流、未读徽标、行名……），固定回复让文本稳定。
# 触发词脚本（stream / perm / parallel / table / flood …）不受影响。
[acp.agents.claude]
driver = "acp"
# workbench-turn-queue：慢档让 turn 在内容帧之后停留 800ms（driver 的
# watchdog 探测超时 1.5s，异步 sleep 期间连接仍可应答）——浏览器旅程因此有
# 确定性的 WORKING 窗口可提交忙中消息；其余旅程的轮询超时远大于此，无感。
# session-slash-commands 5.3：广告 goal/compact 命令表，composer 命令面板
# 旅程的数据源；空表会话走「诚实退化」分支由既有旅程（非 `/` 输入）覆盖。
# `--commands "goal:<condition>,compact"`（而非 `--advertise-commands` 简写）
# 让 goal 带上参数提示 `<condition>`——补全行「命令名 + 参数提示」断言的载体。
command = ["{fake_acp}", "--default-reply", "hello world", "--slow-ms", "800", "--commands", "goal:<condition>,compact"]

# close-acceptance-blind-spots 8.1 后续：第二个 ACP agent，以
# `--scenario empty` 跑零输出回合——空回合 notice 的浏览器级真链路载体。
[acp.agents.claude-empty]
driver = "acp"
command = ["{fake_acp}", "--scenario", "empty", "--slow-ms", "800"]

# add-conversation-streaming-journey：第三个 ACP agent。`--delta-gap-ms
# 500` 让桩按 500ms 间隔逐段发正文 delta（相邻帧间静默 < driver 的 1.5s
# 挂起探测预算）——浏览器旅程「对话流实时上屏」的确定性窗口。
[acp.agents.claude-stream]
driver = "acp"
command = ["{fake_acp}", "--delta-gap-ms", "500"]

# add-acp-stream-approval-journeys 3.1/3.3：第四个 ACP agent。
# `--scenario thinking` 让桩在一个回合里交替发 thinking 与正文段——
# 「thinking 过程折叠真链路呈现」的数据源。`parallel` 用例走既有 claude 档
# + 触发词，零装配改动。
[acp.agents.claude-thinking]
driver = "acp"
command = ["{fake_acp}", "--scenario", "thinking", "--slow-ms", "800"]
{fakeacp_toml}
[media]
download_dir = "{cfg}/downloads"

# add-workspace-root：沙箱钉根——注册/列表/会话面/browse-dirs 的唯一边界
# 收敛在场景目录内。不配会回退进程 cwd 并打启动告警。
[workspace]
root = "{cfg}"

# add-agent-skills：skill 仓钉进沙箱。缺省值 ~/.agents/skills 会展开到
# 操作员真实仓——不显式钉沙箱路径，GET /api/skills 就会扫真实仓。
[skills]
dir = "{cfg}/agents-skills"

[service.webui]
host = "127.0.0.1"
port = {port}{auth_toml}
"""
    with open(os.path.join(work, "config.toml"), "w") as f:
        f.write(text)


def _health_ok(url):
    try:
        with urllib.request.urlopen(url, timeout=3) as r:
            return r.status == 200
    except Exception:
        return False


def _native_model_face():
    """模型面（首条 = 默认模型）：`test/text` 置首，其余保持场景表顺序。"""
    return ["test/text"] + [m for m in _NATIVE_SCENARIO_MODELS if m != "test/text"]


def _register_native_provider(port, base_url):
    """把 fake 上游登记进状态库（BFF POST /api/providers）。

    config 的 `[provider.*]` 只是表单种子（面上是 `config_providers`），而
    内置 `sebas` 内核的可达性/凭据/模型面只读状态库 provider 行——这正是
    e2e / 验收套件在启动后走 BFF 登记的原因。name 与 `defaults.json` 的
    `default_selection` 对齐（`sebasup`，与验收套件同一中性名）；`models`
    就是会话菜单与切模型的目标集（内核只认这里的模型面），首条钉
    `test/text`（既有旅程以它为「切换前的当前模型」）。返回 True = 201
    落库。"""
    body = json.dumps(
        {
            "name": "sebasup",
            "base_url": base_url,
            "api_key": "sk-fake-provider-dummy",
            "models": _native_model_face(),
        }
    ).encode()
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}/api/providers",
        data=body,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            return r.status == 201
    except Exception as e:
        print(f"error: POST /api/providers failed: {e}", flush=True)
        return False


def _register_fake_provider(port):
    """把**进程内 fake** provider 登记进状态库（BFF POST /api/providers）。

    `base_url = "fake://"`：无端点、无凭据、不起任何上游子进程——内置
    `sebas` 内核直接由进程内场景表应答（`fake-provider-inprocess`）。模型面
    与默认模型同 native 装配（九个场景 + bare `test`，默认 `test/text`），
    因此 composer 的模型菜单与 native 装配一致，只是传输换成了内存帧。"""
    body = json.dumps(
        {
            "name": "sebasup",
            "base_url": "fake://",
            "models": _native_model_face(),
        }
    ).encode()
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}/api/providers",
        data=body,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            return r.status == 201
    except Exception as e:
        print(f"error: POST /api/providers (fake) failed: {e}", flush=True)
        return False


def _wait_fake_provider_base_url(log_path, proc, timeout=15.0):
    """解析 `fake-provider listening addr=…` → `http://<addr>`；先死/超时 → None。"""
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with open(log_path, encoding="utf-8", errors="replace") as f:
                for line in f:
                    idx = line.find(_FAKE_PROVIDER_MARKER)
                    if idx >= 0:
                        addr = line[idx + len(_FAKE_PROVIDER_MARKER):].split()
                        if addr:
                            return f"http://{addr[0]}"
        except OSError:
            pass
        if proc.poll() is not None:
            return None
        time.sleep(0.1)
    return None


def _tail_lines(path, n=30):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return "".join(f.readlines()[-n:])
    except OSError:
        return ""


def _terminate_process(proc):
    """SIGTERM → 宽限 10s → SIGKILL（单进程装配的收尾）。"""
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        proc.kill()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass


def _resolve_auth_mode(auth):
    """`--auth` flag OR `TESTSUITE_AUTH` env → one of ``""`` / ``rbac`` / ``token``.

    `""` = off (no `auth` key in config.toml). Anything outside the vocabulary
    is refused here instead of being written into config.toml, where the parser
    would reject it at startup."""
    mode = (auth or os.environ.get("TESTSUITE_AUTH", "")).strip().lower()
    if mode in ("", "off", "0", "false"):
        return ""
    if mode in _AUTH_MODES:
        return mode
    print(
        f"error: unknown auth mode {mode!r} — use one of {_AUTH_MODES} (or omit for off)",
        flush=True,
    )
    raise SystemExit(1)


def _provision_rbac_user(sebas_bin, work, env):
    """Seed the sandbox-local auth.db with the root test account.

    `sebas auth add <name>` makes the FIRST user root (the only role that may
    touch the users surface); there is no first-run setup page any more — the
    workbench refuses to start with a zero-user store, so this must run BEFORE
    the process comes up. The store path is pinned to `<scene>/auth.db` through
    `SEBAS_WEBUI_AUTH_DB`, so the operator's real `~/.sebas/auth.db` is never
    read or written."""
    user = os.environ.get("TESTSUITE_AUTH_USER", _TESTSUITE_AUTH_USER)
    password = os.environ.get("TESTSUITE_AUTH_PASSWORD", _TESTSUITE_AUTH_PASSWORD)
    result = subprocess.run(
        [sebas_bin, "auth", "add", user, "--password-stdin"],
        input=(password + "\n").encode(),
        env=env,
        cwd=work,
        capture_output=True,
    )
    if result.returncode != 0:
        print("error: provisioning the rbac test account failed", flush=True)
        print((result.stderr or b"").decode(errors="replace"), flush=True)
        raise SystemExit(1)
    return user


def _run_webui_sandbox(port, keep, reuse, human, native=False, auth_mode="", fake=False):
    """Assemble a throwaway single-process workbench and block until signalled.

    Contract kept for the Playwright side: the scene dir is published through
    TESTSUITE_SCENE_FILE; `<scene>/pids.json` carries `core` (the one workbench
    pid the freeze/kill journeys drive) and, in the native assembly,
    `fake_provider`. Teardown SIGTERMs both and then applies keep-or-clean
    (the reporter owns the authoritative `.tests-failed` marker).

    `fake` (fake-provider-inprocess): register a `base_url = "fake://"` provider
    instead of spawning `sebas fake-provider` — zero extra process, zero port,
    zero credential; the builtin kernel answers from the in-process scenario
    table. It wins over `native` when both are requested.

    `auth_mode` (restore-webui-auth): `""` = no gate, `"rbac"` = the sandbox
    gets `[service.webui] auth = "rbac"` plus a seeded root account in
    `<scene>/auth.db`, `"token"` = `auth = "token"` plus a pinned
    `SEBAS_WEBUI_TOKEN`. Every auth-bearing variable is dropped from the
    inherited environment first — the operator's own store/token never leaks in."""
    sebas_bin = os.path.abspath(_sandbox_bin("sebas"))
    fake_acp_bin = _sandbox_bin("fake-acp-agent")
    _cleanup_stale_sandboxes()
    for path in (sebas_bin, fake_acp_bin):
        if not (os.path.isfile(path) and os.access(path, os.X_OK)):
            print(
                f"error: {path} missing, run: cargo build -p sebas -p sebas-acp"
                " --bin sebas --bin fake-acp-agent"
            )
            raise SystemExit(1)

    scene_file = os.environ.get(
        "TESTSUITE_SCENE_FILE",
        os.path.join(tempfile.gettempdir(), f"sebas-testsuite-webui-scene-{port}"),
    )
    health_url = f"http://127.0.0.1:{port}/health"
    stop = threading.Event()

    def _on_signal(signum, frame):
        stop.set()

    signal.signal(signal.SIGTERM, _on_signal)
    signal.signal(signal.SIGINT, _on_signal)

    # Reuse mode: a kept scene still serving on this port is handed over.
    # NOTE: flush=True throughout — stdout is a pipe/file under Playwright's
    # webServer (block-buffered by default); readiness lines must land now.
    if reuse:
        try:
            with open(scene_file) as f:
                kept = f.read().strip()
        except OSError:
            kept = ""
        if kept and _health_ok(health_url):
            print(f"[testsuite] reusing existing sandbox on port {port} (dir: {kept})", flush=True)
            while not stop.is_set():
                stop.wait(1.0)
            return

    work = tempfile.mkdtemp(prefix="sbtestsuite.")
    for sub in ("media", "acp", "work"):
        os.makedirs(os.path.join(work, sub), exist_ok=True)
    with open(scene_file, "w") as f:
        f.write(work)

    env = _sandbox_env(
        work,
        auth_mode=auth_mode,
        auth_db=os.path.join(work, "auth.db"),
        token=os.environ.get("TESTSUITE_TOKEN", _TESTSUITE_TOKEN),
    )
    auth_user = None
    log = None
    fake_log = None
    fake_proc = None
    proc = None
    try:
        base_url = None
        if fake and native:
            print(
                "[testsuite] --fake 与 --native 同时给出：以 fake 为准（不起 fake-provider 子进程）",
                flush=True,
            )
            native = False
        if fake:
            # 进程内 fake：登记行在启动后才落库，defaults.json 只记默认选择。
            with open(os.path.join(work, "defaults.json"), "w") as f:
                json.dump({"provider": "sebasup"}, f)
        if native:
            # 场景模型的上游：本地假 upstream（真听 Anthropic /v1/messages）。
            fake_log_path = os.path.join(work, "fake-provider.log")
            fake_log = open(fake_log_path, "w")
            fake_proc = subprocess.Popen(
                [
                    sebas_bin, "fake-provider", "--listen", "127.0.0.1:0",
                    "--journal", os.path.join(work, "fake-provider-journal.jsonl"),
                ],
                env=env,
                cwd=work,
                stdout=fake_log,
                stderr=subprocess.STDOUT,
            )
            base_url = _wait_fake_provider_base_url(fake_log_path, fake_proc)
            if not base_url:
                print("error: fake-provider 未就绪；日志尾部：", flush=True)
                print(_tail_lines(fake_log_path), flush=True)
                raise SystemExit(1)
            # 场景模型的目录与默认模型随 provider 登记行一次给全（内核的
            # 模型面只来自注册表；SEBAS_AGENT_MODELS 随 embedded pi 退休）。
            # 首启经 legacy defaults.json 把 `sebasup` 定为默认 provider——
            # 登记行在启动后才落库，导入只记选择；默认模型取注册表模型面
            # 首条（test/text）。
            with open(os.path.join(work, "defaults.json"), "w") as f:
                json.dump({"provider": "sebasup"}, f)

        _write_sandbox_config(
            work, port, fake_acp_bin=fake_acp_bin, auth_mode=auth_mode
        )

        # rbac：进程拉起**之前**建户——零用户库下 `auth = "rbac"` 会拒绝启动
        # （没有首启设置页可兜底）。token 模式无用户库，什么都不用预置。
        if auth_mode == "rbac":
            auth_user = _provision_rbac_user(sebas_bin, work, env)

        log_path = os.path.join(work, "core.log")
        log = open(log_path, "w")
        proc = subprocess.Popen(
            [
                sebas_bin, "-c", os.path.join(work, "config.toml"),
                "--host", "127.0.0.1", "--port", str(port),
            ],
            env=env,
            cwd=work,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        pids = {"core": proc.pid}
        if fake_proc is not None:
            pids["fake_provider"] = fake_proc.pid
        with open(os.path.join(work, "pids.json"), "w") as f:
            json.dump(pids, f)

        # Readiness poll; a dead child during startup is an immediate error.
        for _ in range(120):
            if proc.poll() is not None:
                print("error: workbench exited during startup; log:", flush=True)
                print(_tail_lines(log_path), flush=True)
                raise SystemExit(1)
            if fake_proc is not None and fake_proc.poll() is not None:
                print("error: fake-provider exited during startup; log:", flush=True)
                print(_tail_lines(os.path.join(work, "fake-provider.log")), flush=True)
                raise SystemExit(1)
            if _health_ok(health_url):
                break
            time.sleep(0.5)
        else:
            print("error: sandbox not healthy after 60s; log:", flush=True)
            print(_tail_lines(log_path), flush=True)
            raise SystemExit(1)

        if native:
            if not _register_native_provider(port, base_url):
                print("error: native provider registration failed; log:", flush=True)
                print(_tail_lines(log_path), flush=True)
                raise SystemExit(1)
        if fake:
            if not _register_fake_provider(port):
                print("error: in-process fake provider registration failed; log:", flush=True)
                print(_tail_lines(log_path), flush=True)
                raise SystemExit(1)

        posture = (
            "进程内 fake provider（base_url=fake://；零进程/零端口/零凭据）"
            if fake
            else "native 场景模型（fake-provider 上游）"
            if native
            else "默认（native 未配置 provider，如实不可达）"
        )
        if auth_mode == "rbac":
            auth_posture = f"auth=rbac（root {auth_user} / {_TESTSUITE_AUTH_PASSWORD}）"
        elif auth_mode == "token":
            auth_posture = f"auth=token（SEBAS_WEBUI_TOKEN={env['SEBAS_WEBUI_TOKEN']}）"
        else:
            auth_posture = "auth=off（免登录）"
        print(
            f"[testsuite] sandbox ready on port {port} "
            f"(dir: {work}; {posture}; {auth_posture})",
            flush=True,
        )
        if human:
            if auth_mode == "token":
                login_hint = f"登录：http://127.0.0.1:{port}/?token={env['SEBAS_WEBUI_TOKEN']}"
            elif auth_mode == "rbac":
                login_hint = f"登录：{auth_user} / {_TESTSUITE_AUTH_PASSWORD}"
            else:
                login_hint = "免登录"
            print(
                f"### 工作台沙箱就绪：http://127.0.0.1:{port}/  （单进程；{posture}；"
                f"{auth_posture}；{login_hint}）",
                flush=True,
            )
            print(f"### 日志与状态均在 {work}（core.log）；Ctrl-C 退出并清理", flush=True)

        # TESTSUITE_ALLOW_CORE_DEATH=1（dead-core 装配）：用例 SIGKILL 工作台
        # 是被测前提，harness 不得因子进程死亡抢跑清场——只认停机信号。
        allow_core_death = os.environ.get("TESTSUITE_ALLOW_CORE_DEATH") == "1"
        while not stop.is_set():
            if not allow_core_death and proc.poll() is not None:
                break
            stop.wait(0.5)
    finally:
        _terminate_process(proc)
        _terminate_process(fake_proc)
        if log is not None:
            log.close()
        if fake_log is not None:
            fake_log.close()
        failed_marker = os.path.exists(os.path.join(work, ".tests-failed"))
        if failed_marker or keep:
            if not failed_marker and keep:
                # 显式 keep：留标记让 _cleanup_stale_sandboxes 不再把它当残留
                # 清掉（操作员手动删除目录即回收）。
                try:
                    open(os.path.join(work, ".tests-keep"), "w").close()
                except OSError:
                    pass
            print(f"[testsuite] sandbox scene kept at: {work} (core.log inside)", flush=True)
        else:
            shutil.rmtree(work, ignore_errors=True)
            try:
                os.remove(scene_file)
            except OSError:
                pass
            print(f"[testsuite] sandbox cleaned: {work}", flush=True)
            # The dir is gone, so any sebas still referencing it is by definition
            # an orphan (agent children, a killed workbench's leftovers) — the
            # sweep is the last-resort reaper.
            _sweep_orphan_test_processes()


@task(
    help={
        "port": "workbench port (default: 9898 with --auth rbac, 9891 with --auth token, "
        "9894 with --native, else 9879)",
        "keep": "keep the sandbox dir on exit",
        "native": "inject the native scenario-model posture (local fake-provider + "
        "test/* models); also honored via TESTSUITE_NATIVE=1",
        "fake": "register an in-process fake provider (base_url=fake://; no upstream "
        "process/port/credential); also honored via TESTSUITE_FAKE=1",
        "auth": "webui auth posture: rbac / token (omit = off); also honored via TESTSUITE_AUTH",
    }
)
def testsuite_webui_sandbox(c, port=None, keep=False, native=False, fake=False, auth=None):
    """Run a throwaway single-process workbench for GUI testing (foreground, Ctrl-C to stop).

    `--native`（或 TESTSUITE_NATIVE=1）透传场景模型姿态：harness 另起
    `sebas fake-provider`，启动后经 BFF `POST /api/providers` 把假上游写进状态
    库（内置内核的可达性只看状态库注册表），GUI 会话可直接发消息跑内置
    `sebas` 内核。端口沿用
    testsuite_webui_server 的派生规则：显式 --port 优先；auth 姿态缺省 9898
    （rbac）/ 9891（token）；native 姿态缺省 9894（与默认沙箱隔离）。

    `--fake`（或 TESTSUITE_FAKE=1）：同样让内置内核可达，但登记的是
    **进程内** fake provider（`base_url = "fake://"`）——不起假上游子进程、不占
    端口、不需要哑 key，模型面与默认模型同 native 装配。两者同时给出时以
    `--fake` 为准。

    `--auth`（或 TESTSUITE_AUTH=rbac|token）：rbac 钉 `SEBAS_WEBUI_AUTH_DB` 到
    沙箱目录并先经 `sebas auth add` 建 root 账号（零用户库下工作台拒绝启动，
    没有首启设置页可兜底）；token 钉 `SEBAS_WEBUI_TOKEN`（可用 TESTSUITE_TOKEN
    覆盖）。两种姿态都不碰操作员真实的 `~/.sebas/auth.db`。"""
    # `--native` / `--fake` 旗标与对应环境变量等价（旗标 OR env）。
    native = bool(native) or os.environ.get("TESTSUITE_NATIVE", "0") == "1"
    fake = bool(fake) or os.environ.get("TESTSUITE_FAKE", "0") == "1"
    auth_mode = _resolve_auth_mode(auth)
    if port:
        derived_port = int(port)
    elif auth_mode == "rbac":
        derived_port = _TESTSUITE_AUTH_RBAC_PORT
    elif auth_mode == "token":
        derived_port = _TESTSUITE_AUTH_TOKEN_PORT
    elif native and not fake:
        derived_port = _TESTSUITE_NATIVE_PORT
    else:
        derived_port = _TESTSUITE_HUMAN_PORT
    try:
        _run_webui_sandbox(
            port=derived_port,
            keep=bool(keep),
            reuse=bool(os.environ.get("TESTSUITE_REUSE")),
            human=True,
            native=native,
            auth_mode=auth_mode,
            fake=fake,
        )
    finally:
        _cleanup_stale_sandboxes()


@task(
    help={
        "port": "sandbox port (default: TESTSUITE_PORT, else 9898 with --auth rbac, "
        "9891 with --auth token, 9894 with --native/ TESTSUITE_NATIVE, else 9899)",
        "native": "native scenario-model posture (local fake-provider + test/* models)",
        "fake": "in-process fake provider posture (base_url=fake://; no upstream process)",
        "auth": "webui auth posture: rbac / token (omit = off); also honored via TESTSUITE_AUTH",
    }
)
def testsuite_webui_server(c, port=None, native=False, fake=False, auth=None):
    """Blocking sandbox server for Playwright's webServer command.

    One single-process workbench per assembly: main 9899, native 9894, react
    9893, dead-core 9895, auth 9898, react-auth 9892, token 9891 — each
    Playwright config pins its port through TESTSUITE_PORT. The native posture
    additionally spawns `sebas fake-provider` and injects the scenario-model
    list; the `--fake` posture injects the same model face through an
    **in-process** fake provider (`base_url = "fake://"`) with no upstream
    process; the default sandbox stays provider-less so the native body is
    honestly unavailable.

    The auth posture (`--auth` / TESTSUITE_AUTH) selects the `[service.webui]
    auth` mode written into the throwaway config: `rbac` pins
    `SEBAS_WEBUI_AUTH_DB` into the scene dir and seeds a root account with
    `sebas auth add` before the process comes up; `token` pins
    `SEBAS_WEBUI_TOKEN` (TESTSUITE_TOKEN overrides the default value)."""
    native_on = bool(native) or os.environ.get("TESTSUITE_NATIVE", "0") == "1"
    fake_on = bool(fake) or os.environ.get("TESTSUITE_FAKE", "0") == "1"
    auth_mode = _resolve_auth_mode(auth)
    if port is not None:
        resolved_port = int(port)
    elif os.environ.get("TESTSUITE_PORT"):
        resolved_port = int(os.environ["TESTSUITE_PORT"])
    elif auth_mode == "rbac":
        resolved_port = _TESTSUITE_AUTH_RBAC_PORT
    elif auth_mode == "token":
        resolved_port = _TESTSUITE_AUTH_TOKEN_PORT
    elif native_on and not fake_on:
        resolved_port = _TESTSUITE_NATIVE_PORT
    else:
        resolved_port = _TESTSUITE_PORT
    try:
        _run_webui_sandbox(
            port=resolved_port,
            keep=os.environ.get("TESTSUITE_KEEP", "0") == "1",
            reuse=os.environ.get("TESTSUITE_REUSE", "0") == "1",
            human=os.environ.get("TESTSUITE_HUMAN", "0") == "1",
            native=native_on,
            auth_mode=auth_mode,
            fake=fake_on,
        )
    finally:
        _cleanup_stale_sandboxes()


# ---------------------------------------------------------------------------
# smoke-real: operator-run real-environment smoke
# (close-acceptance-blind-spots 组 5 / bead sebas-353r, spec「真实环境冒烟入口」).
#
#   NOT a CI task. NOT agent-runnable. All automated suites run sandboxed with
#   zero real credentials (AGENTS.md sandbox rules); this entry is the one
#   place a HUMAN operator answers "does a basic turn work against the real
#   upstream on this machine?" — it refuses to start anything without real
#   credentials supplied via the environment, pins every state path into one
#   throwaway dir, runs exactly one turn, then destroys the dir.
#
# Topology (own-sebas-agent 5d-2): one `sebas -c … --host 127.0.0.1 --port
#   9877` workbench process, no second process of any kind. The turn runs on
#   the built-in `sebas` kernel, which reads its provider from the throwaway
#   state DB's provider registry — so the smoke registers a provider via
#   `POST /api/providers` before creating the session. There is no claude CLI
#   in the loop; `driver = "claude"` / `path` / `sessions_dir` are gone and
#   rejected at parse time.
#
# Credential forms (checked in this order, first match wins) — both end up as
#   ONE provider row in the throwaway registry:
#   A. ANTHROPIC_AUTH_TOKEN (or ANTHROPIC_API_KEY) in the environment, plus
#      ANTHROPIC_MODEL (required — a real row needs a model face), optionally
#      with ANTHROPIC_BASE_URL (default https://api.anthropic.com).
#   B. SEBAS_SMOKE_PROVIDER_JSON — path to a dedicated JSON file
#      ({"base_url": "...", "api_key": "...", "models": ["..."]}).
#      Pointing it at the operator's real ~/.sebas/* is refused (spec red
#      line: never read the running instance's credentials).
#   The key lands in the throwaway `settings.db` (deleted with the dir) — it
#   is NOT "env-only / never on disk", and the smoke says so out loud.
# ---------------------------------------------------------------------------

_SMOKE_WEBUI_PORT = 9877
_SMOKE_PROMPT = "smoke-real: reply with the single word OK"
# 未设 ANTHROPIC_BASE_URL 时的官方上游（provider_resolution 的缺省同值）。
_SMOKE_DEFAULT_ANTHROPIC_BASE = "https://api.anthropic.com"


def _smoke_provider():
    """Operator credential → `POST /api/providers` body for the throwaway registry.

    Returns (provider, None, None) or (None, reason, guidance-ish) — the
    caller refuses with a nonzero exit BEFORE any process is started."""
    def _row(kind, base, key, models):
        return {
            "kind": kind,
            "base_url": base,
            "row": {"name": "smoke", "base_url": base, "api_key": key, "models": models},
            "model": models[0],
        }

    def _models(raw):
        if not isinstance(raw, list):
            return []
        return [m.strip() for m in raw if isinstance(m, str) and m.strip()]

    token = os.environ.get("ANTHROPIC_AUTH_TOKEN") or os.environ.get("ANTHROPIC_API_KEY") or ""
    if token.strip():
        base = os.environ.get("ANTHROPIC_BASE_URL", "").strip() or _SMOKE_DEFAULT_ANTHROPIC_BASE
        model = os.environ.get("ANTHROPIC_MODEL", "").strip()
        if not model:
            return (
                None,
                "ANTHROPIC_MODEL 未设置",
                "provider 行必须带模型面（首条即默认模型）：export ANTHROPIC_MODEL=<model-id>，"
                "或改用 B 形态在 JSON 里给 models。",
            )
        return _row("env", base, token.strip(), [model]), None, None

    path = os.environ.get("SEBAS_SMOKE_PROVIDER_JSON", "")
    if path.strip():
        p = os.path.realpath(path.strip())
        real_sebas = os.path.realpath(os.path.join(os.path.expanduser("~"), ".sebas"))
        try:
            under_real = os.path.commonpath([p, real_sebas]) == real_sebas
        except ValueError:  # 异盘等无可共路径
            under_real = False
        if under_real:
            return (
                None,
                f"SEBAS_SMOKE_PROVIDER_JSON 指向 {p}（真实 ~/.sebas 之下）",
                "红线：冒烟入口不得读取运行实例的凭据。请另备一份专用 JSON（内容如 "
                '{"base_url": "https://…", "api_key": "sk-…", "models": ["…"]}），放在 ~/.sebas 之外。',
            )
        try:
            with open(p, encoding="utf-8") as f:
                item = json.load(f)
        except (OSError, ValueError) as e:
            return None, f"SEBAS_SMOKE_PROVIDER_JSON ({p}) 无法读取或解析: {e}", "请检查文件路径与 JSON 格式。"
        if not isinstance(item, dict):
            return None, f"SEBAS_SMOKE_PROVIDER_JSON ({p}) 顶层必须是 JSON 对象", 'provider 条目形态：{"base_url": …, "api_key": …, "models": […]}。'
        key = (item.get("api_key") or "").strip()
        if not key:
            return (
                None,
                "provider JSON 缺 api_key",
                'JSON 形态：{"base_url": "https://…", "api_key": "sk-…", "models": ["…"]}；'
                "凭据只走明文字段（provider 条目没有 env 引用字段）。",
            )
        base = (item.get("base_url") or "").strip()
        if not base:
            return (
                None,
                "provider JSON 缺 base_url",
                "provider 条目只有一个 base_url（Anthropic Messages 端点根）。",
            )
        models = _models(item.get("models"))
        if not models:
            return (
                None,
                "provider JSON 缺 models",
                '真实端点行必须带模型面：{"base_url": …, "api_key": …, "models": ["<model-id>"]}。',
            )
        return _row("json", base, key, models), None, None

    return (
        None,
        "未检出任何真实凭据",
        "二选一预置后再运行：\n"
        "  A. export ANTHROPIC_AUTH_TOKEN=sk-… ANTHROPIC_MODEL=<model-id>   # 可选：export ANTHROPIC_BASE_URL=https://网关地址\n"
        '  B. export SEBAS_SMOKE_PROVIDER_JSON=/path/to/provider.json   # 文件内容：{"base_url": "https://…", "api_key": "sk-…", "models": ["…"]}\n'
        "冒烟不读取、不复制运行实例的 ~/.sebas。",
    )


def _smoke_config_text(work):
    """config.toml — 单进程工作台形态，全部自有落点钉进 work。

    不写 `[acp]` 段：`acp.default` 缺省回退内置 `sebas` 内核（进程内、不探测
    任何第三方二进制），正是本冒烟要验证的执行体。"""
    cfg = _cfg_path(work)
    return f"""[media]
download_dir = "{cfg}/downloads"

[workspace]
root = "{cfg}"

[skills]
dir = "{cfg}/agents-skills"

[service.webui]
host = "127.0.0.1"
port = {_SMOKE_WEBUI_PORT}
"""


def _smoke_http(url, method="GET", payload=None, timeout=10):
    """One JSON API call → (status, parsed-or-None). HTTP error statuses and
    connection failures come back as statuses (0 = unreachable) so callers
    handle them with a log tail instead of a raw traceback."""
    data = json.dumps(payload).encode() if payload is not None else None
    req = urllib.request.Request(
        url, data=data, method=method,
        headers={"Content-Type": "application/json"} if data else {},
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            status, body = r.status, r.read().decode(errors="replace")
    except urllib.error.HTTPError as e:
        status, body = e.code, e.read().decode(errors="replace")
    except urllib.error.URLError:
        return 0, None
    try:
        return status, json.loads(body) if body else None
    except ValueError:
        return status, None


def _smoke_log_tail(path, n=40):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return "".join(f.readlines()[-n:])
    except OSError:
        return "(no log)"


@task(
    help={
        "timeout": "Per-turn poll timeout in seconds (default 120)",
        "keep": "Keep the throwaway dir on exit (debugging; default: delete)",
    }
)
def smoke_real(c, timeout=120, keep=False):
    """One real-credential turn against the real upstream, then destroy.

    OPERATOR-RUN ONLY — never in CI, never agent-executed (agents hold no
    real credentials by design; AGENTS.md「真实环境冒烟」). Refuses without
    credentials before starting anything; every state path is pinned into a
    throwaway dir (AGENTS.md sandbox recipe) that is deleted on exit. The
    turn runs on the built-in `sebas` kernel, so the credential is registered
    as a provider row in the throwaway state DB — not just an env var.
    """
    print(
        "smoke-real：真实环境冒烟（operator 手跑；不进 CI、agent 禁触）\n"
        "  拓扑 = 单进程工作台（9877）+ 内置 sebas 内核 → 真实上游 + 一次性目录"
    )
    cred, reason, guidance = _smoke_provider()
    if cred is None:
        print(f"❌ 拒绝启动：{reason}")
        print(guidance)
        raise SystemExit(1)
    if cred["kind"] == "env":
        print(f"[cred] 形态 A：继承 shell 的 ANTHROPIC_AUTH_TOKEN → 上游 {cred['base_url']}")
    else:
        print(f"[cred] 形态 B：SEBAS_SMOKE_PROVIDER_JSON → 上游 {cred['base_url']}")
    print(f"[cred] 模型：{cred['model']}（provider 行 models 首项 = 默认模型）")
    print("[cred] 凭据去向：登记进一次性状态库 settings.db（目录退出即删）——"
          "不会只停留在环境变量里")

    sebas_bin = os.path.abspath(_sandbox_bin("sebas"))
    if not (os.path.isfile(sebas_bin) and os.access(sebas_bin, os.X_OK)):
        print(f"error: {sebas_bin} missing, run: cargo build")
        raise SystemExit(1)

    work = tempfile.mkdtemp(prefix="sebas-smoke-")
    for sub in ("work", "downloads", "agents-skills"):
        os.makedirs(os.path.join(work, sub), exist_ok=True)
    with open(os.path.join(work, "config.toml"), "w") as f:
        f.write(_smoke_config_text(work))

    env = dict(os.environ)
    env.update(
        {
            # unify-sebas-home：一个 sebas home 变量钉住全部自有落点
            # （config 缺省、settings.db / projects.db / archive.json 全在
            # work 内）。HOME 也钉进 work：本冒烟没有第三方 CLI 需要真实家目录，
            # 钉死可确保 skills 同步等任何 HOME 派生路径都不碰操作员真实目录。
            "SEBAS_HOME": work,
            "HOME": work,
        }
    )
    # 凭据只走注册表这一条路：不把 ANTHROPIC_* 继承给子进程，否则「provider
    # 登记是否生效」会被环境继承掩盖，测的就不是产品真实路径了。
    for name in ("ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL", "ANTHROPIC_MODEL"):
        env.pop(name, None)

    log_path = os.path.join(work, "core.log")
    log = open(log_path, "w")
    core = subprocess.Popen(
        [sebas_bin, "-c", os.path.join(work, "config.toml"),
         "--host", "127.0.0.1", "--port", str(_SMOKE_WEBUI_PORT)],
        env=env, cwd=work, stdout=log, stderr=subprocess.STDOUT,
    )
    api = f"http://127.0.0.1:{_SMOKE_WEBUI_PORT}"
    try:
        # readiness：60s 内 /health 通；子进程中途死掉立即报错。
        for _ in range(120):
            if _health_ok(f"{api}/health"):
                break
            if core.poll() is not None:
                print("error: 工作台在启动期退出；日志尾部：")
                print(_smoke_log_tail(log_path))
                raise SystemExit(1)
            time.sleep(0.5)
        else:
            print("error: 工作台 60s 未就绪；日志尾部：")
            print(_smoke_log_tail(log_path))
            raise SystemExit(1)
        print(f"[workbench] 就绪：{api}（一次性目录 {work}）")

        # 内置内核的 provider 只读状态库注册表（config 的 [provider.*] 只是表单
        # 种子）。空注册表 = `sebas` 执行体不可用、建会话 409，所以先登记。
        status, body = _smoke_http(f"{api}/api/providers", "POST", cred["row"])
        if status != 201:
            print(f"error: provider 登记失败 status={status} resp={body}")
            print(_smoke_log_tail(log_path))
            raise SystemExit(1)
        print(f"[provider] 已登记 {cred['row']['name']}（→ {cred['base_url']}）")

        # 项目注册 → 创建会话（真实 wire 形态：project_id + agent，一次带 prompt）。
        work_dir = os.path.join(work, "work")
        status, proj = _smoke_http(f"{api}/api/projects", "POST", {"path": work_dir})
        if status != 201 or not isinstance(proj, dict) or not proj.get("id"):
            print(f"error: 项目注册失败 status={status} resp={proj}")
            print(_smoke_log_tail(log_path))
            raise SystemExit(1)
        print(f"[project] 已注册 {proj['id']} → {work_dir}")

        create_body = {"prompt": _SMOKE_PROMPT, "project_id": proj["id"], "agent": "sebas"}
        if cred["model"]:
            create_body["model"] = cred["model"]
        status, resp = _smoke_http(f"{api}/api/sessions", "POST", create_body)
        if status != 201 or not isinstance(resp, dict) or not resp.get("key"):
            print(f"error: 会话创建失败 status={status} resp={resp}")
            print(_smoke_log_tail(log_path))
            raise SystemExit(1)
        skey = urllib.parse.quote(resp["key"], safe="")
        print(f"[session] 已创建：{resp['key']}")

        # 轮询至终态（done / failed）或超时。
        deadline = time.time() + float(timeout)
        detail = None
        slug = ""
        while time.time() < deadline:
            status, detail = _smoke_http(f"{api}/api/sessions/{skey}")
            if status != 200 or not isinstance(detail, dict):
                print(f"error: 会话详情读取失败 status={status}")
                print(_smoke_log_tail(log_path))
                raise SystemExit(1)
            slug = detail.get("status_slug", "")
            if slug in ("done", "failed"):
                break
            time.sleep(2)
        else:
            print(f"error: {timeout}s 内回合未到终态（最后 status_slug={slug!r}）")
            print(_smoke_log_tail(log_path))
            raise SystemExit(1)

        entries = detail.get("entries") or []
        errors = [e for e in entries if e.get("element_type") == "error"]
        print(f"[turn] 终态 status_slug={slug}，条目 {len(entries)} 条（error {len(errors)} 条）")
        for e in entries[-3:]:
            preview = (e.get("content") or "").strip().replace("\n", " ")[:160]
            print(f"    [{e.get('kind')}/{e.get('element_type')}] {preview}")

        if slug == "failed" or errors:
            print("❌ 冒烟失败：回合以错误收尾（详见上方条目与 core.log）")
            raise SystemExit(1)
        if not any(e.get("kind") != "prompt" for e in entries):
            print("❌ 冒烟失败：终态 Done 但没有任何 agent 应答条目（零输出落点）")
            raise SystemExit(1)
        print("✅ 冒烟通过：真实上游一次基本回合收到非错误应答")
    finally:
        # SIGTERM → 宽限 10s → SIGKILL；等端口释放；删一次性目录。
        if core.poll() is None:
            core.terminate()
            try:
                core.wait(timeout=10)
            except subprocess.TimeoutExpired:
                core.kill()
                core.wait(timeout=5)
        deadline = time.time() + 5
        while time.time() < deadline:
            s = socket.socket()
            s.settimeout(0.3)
            busy = s.connect_ex(("127.0.0.1", _SMOKE_WEBUI_PORT)) == 0
            s.close()
            if not busy:
                break
            time.sleep(0.25)
        else:
            print(f"⚠️ 端口 {_SMOKE_WEBUI_PORT} 在清理后仍被占用")
        log.close()
        if keep:
            print(f"[cleanup] 保留现场（--keep）：{work}（core.log 在内）")
        else:
            shutil.rmtree(work, ignore_errors=True)
            print(f"[cleanup] 已删除一次性目录 {work}；端口 {_SMOKE_WEBUI_PORT} 已释放")


@task(
    help={
        "source": "sebas_artifact_source: release (default) | file | preinstalled",
        "port": "sebas_webui_port override",
        "extra": "Extra args passed through to ansible-playbook",
    }
)
def deploy(c, source=None, port=None, extra=""):
    """Deploy via ansible (default local inventory; needs a Linux/WSL control machine)."""
    overrides = ""
    if source:
        overrides += f" -e sebas_artifact_source={source}"
    if port:
        overrides += f" -e sebas_webui_port={port}"
    passthrough = f" {extra}" if extra else ""
    cmd = f"ansible-playbook site.yml{overrides}{passthrough}"
    result = c.run(cmd, cd="ansible", echo=True)
    if result.failed:
        print("❌ deploy failed")
        raise SystemExit(1)
    print("✅ deployed")
