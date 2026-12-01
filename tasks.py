"""Invoke tasks for sebas.

    Usage:
        invoke build-image              # build image
        invoke build-image --push       # build + push to ghcr.io
        invoke testsuite-webui-sandbox         # throwaway webui backend for GUI testing
        invoke testsuite-webui-sandbox --auth  # same, with admin/admin login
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
        # below would sweep it away within the same invocation. Exempt it.
        if os.path.exists(os.path.join(d, ".tests-failed")):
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
    "webui-results-auth-setup.json",
    "webui-results-deployment.json",
    "webui-results-detached.json",
    "webui-results-dead-core.json",
    "webui-results-react.json",
    "webui-results-react-auth.json",
    "webui-results-react-setup.json",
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
        "backend-port": "WebUI API port (default: 9877; does not use the operator's 9797)",
        "sandbox": "isolated development home (default: target/sebas-dev)",
        "session": "tmux session name (default: sebas-dev)",
    }
)
def start(c, port=5274, backend_port=9877, sandbox=None, session="sebas-dev"):
    """Start a debug backend and Vite in tmux; Ctrl-D in pane 3 stops everything."""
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
        os.path.join(sandbox, "claude-sessions"),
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
            f.write(f"""[feishu]
enabled = false

[acp.agents.claude]
driver = "claude"
path = "{_cfg_path(os.path.abspath(_sandbox_bin("fake-claude")))}"
sessions_dir = "{cfg}/claude-sessions"
work_dir = "{cfg}/work"

[media]
download_dir = "{cfg}/downloads"

[workspace]
root = "{cfg}"

[skills]
dir = "{cfg}/agents-skills"

[service.core]
channel_path = "{cfg}/core-channel.sock"

[service.webui]
enabled = true
host = "127.0.0.1"
port = {backend_port}
auth = false

[router]
listen = "127.0.0.1:{_router_port_for(backend_port)}"
usage_db = "{cfg}/usage.db"
""")

    backend_env = f"env SEBAS_HOME={shlex.quote(sandbox)} HOME={shlex.quote(sandbox)}"
    for name in ("CARGO_HOME", "RUSTUP_HOME"):
        if os.environ.get(name):
            backend_env += f" {name}={shlex.quote(os.environ[name])}"
    backend_cmd = f"cd {shlex.quote(root)} && {backend_env} cargo run --bin sebas -- run -c {shlex.quote(config)} --debug"
    frontend_cmd = (
        f"cd {shlex.quote(os.path.join(root, 'sebas-webui', 'frontend'))} && "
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
        print("Building workspace (sebas + fake-claude) ...")
        result = c.run("cargo build", echo=True)
        if result.failed:
            raise SystemExit(1)
        passed = _report_rust_suite(c, "e2e", "testsuite_e2e_test", case)
        if not passed:
            print("e2e suite FAILED; kept sandbox dirs are printed above (or under target/tests/)")
            raise SystemExit(1)
    finally:
        _cleanup_stale_sandboxes()


@task(help={"case": "Run a single real-agent journey by name (cargo test filter: real_opencode / real_claude)"})
def testsuite_real_agents(c, case=None):
    """Build the workspace and run the real-backend agent journeys (real_agent_e2e).

    Unlike testsuite-e2e these drive REAL agent CLIs (opencode acp, claude) and
    cost real LLM tokens (10-120s per turn); backends that are missing or not
    authenticated self-skip with a printed reason. Serialized
    (--test-threads=1) to keep the one-scene-per-journey sandbox predictable.
    """
    print("Building workspace (sebas + fake-claude) ...")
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
        print("Building workspace (sebas + fake-claude) ...")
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


@task(help={"case": "Run a single webui journey (spec file stem: first-paint, auth, ...)"})
def testsuite_webui(c, case=None):
    """Build + run the browser-level webui suite (testsuite-webui, Playwright, sandboxed)."""
    _cleanup_stale_sandboxes()
    try:
        # Spec-structure gate first: refuse tree-bypassing cases before any build.
        _testsuite_webui_spec_structure(c)

        # Frontend dist is baked into the binary at build time — rebuild it when
        # the frontend sources are newer than the last dist build.
        dist_index = "sebas-webui/frontend/dist/index.html"
        need_dist = not os.path.exists(dist_index)
        if not need_dist:
            dist_mtime = os.path.getmtime(dist_index)
            src_root = "sebas-webui/frontend/src"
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
            if c.run("pnpm run --dir sebas-webui/frontend build", echo=True).failed:
                raise SystemExit(1)
        else:
            print("frontend dist up to date")

        print("Building workspace (sebas + fakes) ...")
        if (
            c.run(
                "cargo build -p sebas -p sebas-acp --bin sebas --bin fake-claude --bin fake-acp-agent",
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
        # especially in the 5-config chain, where a mid-chain failure leaves
        # earlier shards on disk.
        _webui_clear_shards()
        os.makedirs(_REPORT_DIR, exist_ok=True)
        started = time.time()
        if case:
            # --case auth runs the auth-on form; --case auth-setup the
            # zero-user first-run setup form (auth on, no provisioned user);
            # --case deployment or --case approval-detached the detached
            # dual-process topology (core + standalone webui, no shared-secret
            # env); anything else filters the main suite.
            if case == "auth":
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.auth.config.ts"
            elif case == "auth-setup":
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.auth-setup.config.ts"
            elif case == "dead-core":
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.dead-core.config.ts"
            elif case == "native":
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.native.config.ts"
            elif case == "react":
                # React 生产入口 `/` 上的工作台与响应式旅程。
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.react.config.ts"
            elif case == "react-auth":
                # auth-on 装配下同一 React 入口的鉴权/RBAC 旅程。
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.react-auth.config.ts"
            elif case == "react-setup":
                # auth 开、零用户装配下同一 React 入口的首启建户旅程。
                cmd = f"pnpm --dir {suite_dir} exec playwright test --config playwright.react-setup.config.ts"
            elif case in ("deployment", "approval-detached", "core-link-badge"):
                cmd = (
                    f"pnpm --dir {suite_dir} exec playwright test --config playwright.detached.config.ts"
                    f" {case}"
                )
            else:
                cmd = f"pnpm --dir {suite_dir} exec playwright test {case}"
        else:
            cmd = (
                f"pnpm --dir {suite_dir} exec playwright test"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.auth.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.auth-setup.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.detached.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.dead-core.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.native.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.react.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.react-auth.config.ts"
                f" && pnpm --dir {suite_dir} exec playwright test --config playwright.react-setup.config.ts"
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
# Replaces scripts/webui_e2e_server.sh + scripts/test_webui_sandbox.sh (both
# removed): the same throwaway-dir + sandboxed-env + core --webui + 独立
# `sebas router --config … --debug` 两进程装配 backs `invoke
# testsuite-webui-sandbox` (human, foreground, friendly output) and `invoke
# testsuite-webui-server` (blocking server process for
# Playwright's webServer.command). Contract with
# tests/testsuite-webui/tests/reporters/keep-on-fail.ts (authoritative keep/clean
# owner): the TESTSUITE_SCENE_FILE pointer + the `.tests-failed` marker.
# ---------------------------------------------------------------------------

_TESTSUITE_PORT = 9899
_TESTSUITE_AUTH_PORT = 9898
_TESTSUITE_HUMAN_PORT = 9879
# auth-setup 姿态（auth 开、零用户、不预建户）：first-run root 引导旅程专用。
_TESTSUITE_AUTH_SETUP_PORT = 9896
# extend-test-model-scenarios 3.10：场景模型（native）姿态的专属端口——
# 与默认沙箱（无 native 凭据）隔离，first-paint 的 native 禁用断言不受影响。
_TESTSUITE_NATIVE_PORT = 9894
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


def _sandbox_env(work, secret=True):
    """Full env isolation: **one home variable** pins every sebas-owned
    location (unify-sebas-home) — the layered databases, registries, config
    default, `run/` sockets, `cache/downloads`, `node/` and `upgrade/` all
    derive from SEBAS_HOME, so per-file vars are no longer mandatory pins
    (they stay honored as explicit overrides). SEBAS_STATE_DIR is now only a
    legacy alias (still honored, startup warns) and is deliberately NOT pinned
    here. `HOME` stays pinned
    for everything still resolved via home (skills sync targets). `secret=False`
    (detached dual-process mode) omits SEBAS_CORE_SECRET entirely — the core
    then auto-arms from a generated key file and clients discover it (D2/D3,
    harden-core-channel-deployment 5.4)."""
    env = dict(os.environ)
    env.update(
        {
            # unify-sebas-home：钉一个 sebas home = 钉住全部自有落点
            # （config 缺省、socket、缓存、node/upgrade 状态、四库三 json）。
            # 漏钉某个逐文件变量的「越界」风险随派生规则一起消失。
            "SEBAS_HOME": work,
            # add-agent-skills：skills sync 的 backend 落点（claude →
            # ~/.claude/skills）经 `skills::resolve_home()` 的 env-first
            # （HOME > USERPROFILE > Known Folder）解析——不钉 HOME，webui 的
            # POST /api/skills/sync 会写操作员的真实 ~/.claude/skills。
            "HOME": work,
        }
    )
    if secret:
        env["SEBAS_CORE_SECRET"] = "fake"
    else:
        env.pop("SEBAS_CORE_SECRET", None)
    return env


def _write_sandbox_config(work, fake_bin, auth_on, webui_enabled=False, port=None, fake_acp_bin=None, router_port=None):
    """config.toml following the AGENTS.md debug recipe.

    `[service.webui] enabled` decides the topology: false (default) = the
    bare core owns the webui via `--webui-port`; true = the standalone
    `sebas webui` serves it from host/port in this section (the detached
    dual-process form, harden-core-channel-deployment 5.4).

    `[acp.agents.fakeacp]` wires the generic-ACP fake (sebas-acp's
    fake-acp-agent) as an extra agent kind so model-selection journeys
    (cover-core-channel-test-gaps B2.2) can drive configOptions reflection:
    it advertises `bad-model`/`ok-model` (initial = first) and rejects `set_config_option` for
    `bad-model` (typed rejection; the claude driver/fake remain model-less —
    that terminal-teardown contract is pinned by the existing models.spec 3.2)."""
    cfg = _cfg_path(work)
    fake = _cfg_path(os.path.abspath(fake_bin))
    fake_acp = _cfg_path(os.path.abspath(fake_acp_bin)) if fake_acp_bin else None
    auth_toml = "true" if auth_on else "false"
    if webui_enabled:
        webui_toml = f'enabled = true\nhost = "127.0.0.1"\nport = {port}'
    else:
        webui_toml = "enabled = false"
    fakeacp_toml = ""
    if fake_acp:
        fakeacp_toml = f"""
[acp.agents.fakeacp]
driver = "acp"
command = ["{fake_acp}", "--journal", "{cfg}/fakeacp-journal.jsonl", "--model-options", "bad-model,ok-model", "--reject-model", "bad-model"]
"""
    text = f"""[feishu]
enabled = false

[acp.agents.claude]
driver = "claude"
path = "{fake}"
# workbench-turn-queue：慢档让 turn 在内容帧之后停留 800ms（driver 的
# watchdog 探测超时 1.5s，800ms 同步 sleep 仍可应答）——浏览器旅程因此有
# 确定性的 WORKING 窗口可提交忙中消息；其余旅程的轮询超时远大于此，无感。
# session-slash-commands 5.3：广告 goal/compact 命令表，composer 命令面板
# 旅程的数据源；空表会话走「诚实退化」分支由既有旅程（非 `/` 输入）覆盖。
args = ["--slow-ms", "800", "--advertise-commands"]
sessions_dir = "{cfg}/claude-sessions"
work_dir = "{cfg}/work"

# close-acceptance-blind-spots 8.1 后续：第二个 claude 驱动 agent，以
# `--scenario empty` 跑零输出回合——空回合 notice（spec「Turn completing
# without visible output appends a notice」）的浏览器级真链路载体。进程级
# e2e 由验收套件的 zero_output_turn_notice_journey 覆盖；这里的空回合桩让
# 浏览器旅程断言 transcript 的 notice 中性条目与明暗两态渲染。
[acp.agents.claude-empty]
driver = "claude"
path = "{fake}"
args = ["--scenario", "empty", "--slow-ms", "800"]
sessions_dir = "{cfg}/claude-empty-sessions"
work_dir = "{cfg}/work"

# add-conversation-streaming-journey：第三个 claude 驱动 agent（id =
# `claude-stream`）。`--delta-gap-ms 500` 让桩按 500ms 间隔逐段发正文 delta
# （相邻帧间静默 < driver 的 1.5s 挂起探测预算）——浏览器旅程「对话流实时
# 上屏」（conversation-streaming.spec.ts）以流式触发词 `drip` 提交，得到 3 段
# 正文（drip0/1/2）的确定性「回合进行中」窗口：placeholder 建会话 →
# composer 提交 → 会话仍 running 时 DOM 已见增量正文。
[acp.agents.claude-stream]
driver = "claude"
path = "{fake}"
args = ["--delta-gap-ms", "500"]
sessions_dir = "{cfg}/claude-stream-sessions"
work_dir = "{cfg}/work"

# add-acp-stream-approval-journeys 3.1/3.3：第四个 claude 驱动 agent（id =
# `claude-thinking`）。`--scenario thinking` 让桩在一个回合里**交替**发 thinking
# 与正文段（hmm / thought out loud / hmm again / and the answer）——浏览器旅程
# 「thinking 过程折叠真链路呈现」（thinking-process-fold.spec.ts）的数据源。
# `--slow-ms 800` 与既有 claude 档同款：回合窗口确定，且帧间/收尾静默仍在驱动
# 1.5s 挂起探测预算内。`parallel` 用例不另设装配——走既有 claude 档 + 触发词
# （D2：与 perm/drip 同机制，零装配改动）。
[acp.agents.claude-thinking]
driver = "claude"
path = "{fake}"
args = ["--scenario", "thinking", "--slow-ms", "800"]
sessions_dir = "{cfg}/claude-thinking-sessions"
work_dir = "{cfg}/work"
{fakeacp_toml}
[media]
download_dir = "{cfg}/downloads"

# add-workspace-root：沙箱钉根——注册/列表/会话面/browse-dirs 的唯一边界收敛
# 在场景目录内。不配会回退进程 cwd（= 仓库根）并打启动告警，浏览器旅程的
# 目录选择器起点与项目注册会跟着碎。
[workspace]
root = "{cfg}"

# add-agent-skills：skill 仓钉进沙箱。缺省值 ~/.agents/skills 经 expand_tilde
# （dirs::home_dir()，Windows 上走 Known Folder API、不吃 HOME 覆写）展开到
# 操作员真实仓——不显式钉沙箱路径，GET /api/skills 就会扫真实仓（只读也是越界）。
[skills]
dir = "{cfg}/agents-skills"

[service.core]
channel_path = "{cfg}/core-channel.sock"

[service.webui]
{webui_toml}
auth = {auth_toml}

# router validate requires >=1 provider with a base_url; the debug `test`
# provider is injected by --debug, this dummy never dials anything.
[provider.anthropic]
api_key = "sk-sandbox-dummy"

# router 只以独立进程运行（unify-router-process-shape）：listen 默认
# 8787 是固定值，会撞操作员实例的托管 router——沙箱钉一个专用端口。
# 端口**随本装配的 webui 端口派生**（`_router_port_for`）：九链串行时若所有
# 装配共用同一个固定端口，前一链尚在收尾的 router 会让后一链 bind 失败
# （`Address already in use`），而后一链的 native 内核仍会连上那个残留 router
# ——表现为首个 createSession 撞 `BackendUnavailable` → 409（sebas-ps9r）。
[router]
listen = "127.0.0.1:{router_port}"
# `provider_overlay` 已退休（retire-legacy-state-json 3.5）——router 不再读任何
# provider overlay 文件，写这个键只会触发一条废弃告警（config.rs 的原始 TOML
# 扫描）。provider 变更经 core state channel 下发，故此处不再写该键。
# persist-router-usage：用量落 router 自有的 SQLite 库（默认状态目录下的
# usage.db，SEBAS_ROUTER_USAGE_DB 可覆盖）。旧的 `usage_file`（NDJSON）键已
# 删除——残留会以未知键报错。查库：sqlite3 "{cfg}/usage.db" "SELECT * FROM usage_records ORDER BY id DESC LIMIT 10"
usage_db = "{cfg}/usage.db"
"""
    with open(os.path.join(work, "config.toml"), "w") as f:
        f.write(text)


def _health_ok(url):
    try:
        with urllib.request.urlopen(url, timeout=3) as r:
            return r.status == 200
    except Exception:
        return False


# 沙箱 debug router 端口基址与偏移：`invoke testsuite-webui` 的九链是**串行**
# 的（main → auth → auth-setup → detached → dead-core → native → react →
# react-auth → react-setup），但它们各自
# 的 webui 端口互不相同（9895-9899 / 9894 / 9893 / 9892 / 9891）。router 端口此前是固定 8791，
# 于是前一链的 router 还没退干净时，后一链的 router 会 bind 失败；更糟的是
# 残留 router 仍在 8791 上答 `/healthz`，就绪探针被骗过，而 native 内核连的是
# 那个「别人家的」router → `BackendUnavailable` → 409。让端口随 webui 端口派生
# 即彻底消除这条跨链耦合。
_ROUTER_PORT_BASE = 10000


def _router_port_for(port):
    """本装配专属的 debug router 端口（与任何 webui 端口都不重叠）。"""
    return _ROUTER_PORT_BASE + (int(port) % 1000)


def _run_webui_sandbox(port, auth_on, keep, reuse, human, detached=False, provision=True, native=False):
    """Assemble a throwaway backend and block until signalled; then clean up.
    Mirrors the retired bash harness semantics (ports, env names, pointer and
    marker contracts) so Playwright configs and the reporter keep working.

    `provision=False`（auth-setup 姿态，auth.spec 之外的第三形态）保持 auth
    开关打开但零用户——首启设置页形态，专供 first-run root 引导旅程。

    `detached=True` is the dual-process topology (harden-core-channel-deployment
    5.4): the core runs WITHOUT `--webui` and a standalone `sebas webui` serves
    the dashboard — no SEBAS_CORE_SECRET anywhere (auto-arm + secret-file
    discovery). The two pids are published at `<scene>/pids.json` so the
    Playwright fixture (tests/helpers/detached.ts) can stop/start the core
    mid-journey; teardown kills whatever pids the file lists last."""
    sebas_bin = os.path.abspath(_sandbox_bin("sebas"))
    fake_bin = _sandbox_bin("fake-claude")
    fake_acp_bin = _sandbox_bin("fake-acp-agent")
    _cleanup_stale_sandboxes()
    for path in (sebas_bin, fake_bin, fake_acp_bin):
        if not (os.path.isfile(path) and os.access(path, os.X_OK)):
            print(
                f"error: {path} missing, run: cargo build -p sebas -p sebas-acp"
                " --bin sebas --bin fake-claude --bin fake-acp-agent"
            )
            raise SystemExit(1)

    scene_file = os.environ.get(
        "TESTSUITE_SCENE_FILE", os.path.join(tempfile.gettempdir(), f"sebas-testsuite-webui-scene-{port}")
    )
    health_url = f"http://127.0.0.1:{port}/health"
    router_port = _router_port_for(port)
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
    _write_sandbox_config(work, fake_bin, auth_on, webui_enabled=detached, port=port, fake_acp_bin=fake_acp_bin, router_port=router_port)

    if auth_on and provision:
        # 统一测试账号 admin/admin：sebas auth add 写沙箱内 auth.db（首个
        # 用户默认 root），建户先于进程拉起、失败即退（fail-fast，不等 health）。
        # auth-setup 姿态（provision=False）跳过——零用户正是被测前提。
        result = subprocess.run(
            [sebas_bin, "auth", "add", "admin", "--password-stdin"],
            input=b"admin",
            env={**os.environ, "SEBAS_WEBUI_AUTH_DB": os.path.join(work, "auth.db")},
        )
        if result.returncode != 0:
            print("error: provisioning admin/admin failed", flush=True)
            raise SystemExit(1)

    log_path = os.path.join(work, "core.log")
    router_log_path = os.path.join(work, "router.log")
    log = open(log_path, "w")
    webui_log = None
    router_log = None
    core_proc = None
    router_proc = None
    if detached:
        # detached 双进程（core + 独立 webui，无 SEBAS_CORE_SECRET）本就无
        # router：core 旗标里已没有 --router，需要网关时另行手工拉起。
        webui_log_path = os.path.join(work, "webui.log")
        webui_log = open(webui_log_path, "w")
        env = _sandbox_env(work, secret=False)
        core_proc = subprocess.Popen(
            [sebas_bin, "core", "-c", os.path.join(work, "config.toml")],
            env=env,
            cwd=work,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        proc = subprocess.Popen(
            [sebas_bin, "webui", "-c", os.path.join(work, "config.toml")],
            env=env,
            cwd=work,
            stdout=webui_log,
            stderr=subprocess.STDOUT,
        )
        with open(os.path.join(work, "pids.json"), "w") as f:
            json.dump({"core": core_proc.pid, "webui": proc.pid}, f)
    else:
        # 两进程形态（unify-router-process-shape D5）：core（--webui，无
        # router 旗标）+ 独立 `sebas router --config … --debug` 子进程；
        # 清理侧对两个进程都 SIGTERM。
        cfg = os.path.join(work, "config.toml")
        env = _sandbox_env(work)
        if native:
            # extend-test-model-scenarios 3.10：把 native 内核指向沙箱内**已在跑**
            # 的 debug router（端口随本装配的 webui 端口派生，见 `_router_port_for`），
            # 默认模型 = test/text。只有 TESTSUITE_NATIVE=1 的姿态注入这组 env——
            # 默认沙箱保持「未配置模型凭据」，first-paint 的 native 禁用断言与既有
            # 旅程零影响。
            env.update(
                {
                    "SEBAS_AGENT_ROUTER_URL": f"http://127.0.0.1:{router_port}",
                    "SEBAS_AGENT_ROUTER_AUTH": "sk-gw-local-dev",
                    "SEBAS_AGENT_MODEL": "test/text",
                    "SEBAS_AGENT_MODELS": ",".join(_NATIVE_SCENARIO_MODELS),
                }
            )
        router_log = open(router_log_path, "w")
        router_proc = subprocess.Popen(
            [sebas_bin, "router", "-c", cfg, "--debug"],
            env=env,
            cwd=work,
            stdout=router_log,
            stderr=subprocess.STDOUT,
        )
        proc = subprocess.Popen(
            [
                sebas_bin, "core", "-c", cfg,
                "--webui", "--webui-port", str(port),
            ],
            env=env,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        # 单进程形态也发布 pids.json（core 冻结/死亡旅程经
        # tests/helpers/coreproc.ts 驱动 harness 拉起的 core 进程；detached
        # 的同名文件早有此约定）。清理侧 child 句柄仍然直达，读它的是
        # _cleanup_stale_sandboxes 的活性判定与浏览器用例。
        with open(os.path.join(work, "pids.json"), "w") as f:
            json.dump({"core": proc.pid, "router": router_proc.pid}, f)

    def _log_tail(n=30):
        tail = ""
        extra_logs = (
            [os.path.join(work, "webui.log")] if detached else [router_log_path]
        )
        for p in [log_path, *extra_logs]:
            if not p:
                continue
            try:
                with open(p) as f:
                    tail += "".join(f.readlines()[-n:])
            except OSError:
                pass
        return tail

    def _any_dead():
        if proc.poll() is not None:
            return True
        aux = core_proc if detached else router_proc
        return aux.poll() is not None

    # Readiness poll; a dead child during startup is an immediate error.
    #
    # native 姿态额外等本装配的 debug router 就绪：native 内核经
    # `SEBAS_AGENT_ROUTER_URL` 指向它，而 webui 的 `/health` 只证明 **webui**
    # 起来了、不证明 router 起来了。router 的 `/healthz` 按路径豁免鉴权，正合
    # 做探针。
    #
    # **liveness 先于 readiness**：端口被占时 router 会 bind 失败并立刻退出，
    # 而占用者（前一链残留的 router）仍会替它答 `/healthz`——若先判 readiness
    # 就会在 router 已死的情况下「就绪」，native 内核于是连上别人家的 router，
    # 首个 createSession 撞 `BackendUnavailable` → 409（sebas-ps9r 的实证路径）。
    router_health_url = f"http://127.0.0.1:{router_port}/healthz"

    def _ready():
        if not _health_ok(health_url):
            return False
        return not native or _health_ok(router_health_url)

    for _ in range(120):
        if _any_dead():
            print("error: sebas process exited during startup; log:", flush=True)
            print(_log_tail(), flush=True)
            raise SystemExit(1)
        if _ready():
            break
        time.sleep(0.5)
    else:
        print("error: sandbox not healthy after 60s; log:", flush=True)
        print(_log_tail(), flush=True)
        proc.terminate()
        raise SystemExit(1)
    print(f"[testsuite] sandbox ready on port {port} (dir: {work})", flush=True)
    if human:
        topology = (
            "detached 双进程（core + 独立 webui，无 SEBAS_CORE_SECRET）"
            if detached
            else "两进程（core --webui + 独立 router --debug）"
        )
        if auth_on:
            print(f"### webui 沙箱就绪：http://127.0.0.1:{port}/  （鉴权开启，admin / admin；{topology}）", flush=True)
        else:
            print(f"### webui 沙箱就绪：http://127.0.0.1:{port}/  （鉴权关闭，免登录；{topology}）", flush=True)
        print(f"### 日志与状态均在 {work}（core.log / router.log）；Ctrl-C 退出并清理", flush=True)

    # TESTSUITE_ALLOW_CORE_DEATH=1（playwright.dead-core.config.ts 的死亡旅程）：
    # core --webui 进程被用例 SIGKILL 是被测前提，harness 不得因子进程死亡
    # 抢跑清场——只认停机信号。
    if os.environ.get("TESTSUITE_ALLOW_CORE_DEATH") == "1":
        while not stop.is_set():
            stop.wait(0.5)
    else:
        while proc.poll() is None and not stop.is_set():
            stop.wait(0.5)

    # Teardown: SIGTERM the backend(s) — the router child too（两进程形态）,
    # including any core the Playwright fixture started (pids.json always
    # lists the CURRENT core pid) — then keep-or-clean (the reporter owns the
    # authoritative decision via `.tests-failed`; this is the fallback path).
    for child in ([proc, core_proc] if detached else [proc, router_proc]):
        if child is not None and child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
    if detached:
        try:
            with open(os.path.join(work, "pids.json")) as f:
                recorded = [
                    pid for pid in json.load(f).values() if isinstance(pid, int)
                ]
        except (OSError, ValueError):
            recorded = []
        for pid in recorded:
            try:
                os.kill(pid, signal.SIGTERM)
            except (ProcessLookupError, PermissionError):
                pass
        # Graceful exit has a deadline; escalate to SIGKILL. Without this a
        # hung or late-started core outlives this process and its sandbox
        # dir — reparented to init, referenced by a deleted config (sebas-oo2).
        deadline = time.time() + 5
        alive = recorded
        while time.time() < deadline:
            alive = []
            for pid in recorded:
                if _pid_alive(pid):
                    alive.append(pid)
            if not alive:
                break
            time.sleep(0.25)
        for pid in alive:
            _hard_kill(pid)
    log.close()
    if webui_log is not None:
        webui_log.close()
    if router_log is not None:
        router_log.close()
    failed_marker = os.path.exists(os.path.join(work, ".tests-failed"))
    if failed_marker or keep:
        print(f"[testsuite] sandbox scene kept at: {work} (core.log inside)", flush=True)
    else:
        shutil.rmtree(work, ignore_errors=True)
        try:
            os.remove(scene_file)
        except OSError:
            pass
        print(f"[testsuite] sandbox cleaned: {work}", flush=True)
        # The dir is gone, so any sebas still referencing it is by definition
        # an orphan (e.g. a fixture-restarted core that never made it into
        # pids.json) — the sweep is the last-resort reaper.
        _sweep_orphan_test_processes()


@task(
    help={
        "port": "webui port (default: 9879, or 9894 with --native)",
        "auth": "enable auth with test account admin/admin",
        "keep": "keep the sandbox dir on exit",
        "native": "inject the native scenario-model posture (SEBAS_AGENT_ROUTER_URL "
        "→ this sandbox's debug router + test/* models); also honored via "
        "TESTSUITE_NATIVE=1. Port derivation follows testsuite_webui_server "
        "(explicit --port wins; default 9894 keeps the native posture isolated)",
    }
)
def testsuite_webui_sandbox(c, port=None, auth=False, keep=False, native=False):
    """Run a throwaway webui backend for GUI testing (foreground, Ctrl-C to stop).

    fix-webui-qa-round8 8.1：`--native`（或 TESTSUITE_NATIVE=1）透传 native
    场景模型姿态——core 进程带上 SEBAS_AGENT_ROUTER_URL（指向本沙箱装配的
    debug router）与 test/* 场景模型清单，GUI 会话可直接发消息跑 native 内核。
    端口沿用 testsuite_webui_server 的派生规则：显式 --port 优先；native 姿态
    缺省 9894（与默认沙箱隔离，first-paint 的 native 禁用断言不受影响）。"""
    # `--native` 旗标与 TESTSUITE_NATIVE 环境变量等价（旗标 OR env）。
    native = bool(native) or os.environ.get("TESTSUITE_NATIVE", "0") == "1"
    if port:
        derived_port = int(port)
    elif native:
        derived_port = _TESTSUITE_NATIVE_PORT
    else:
        derived_port = _TESTSUITE_HUMAN_PORT
    try:
        _run_webui_sandbox(
            port=derived_port,
            auth_on=bool(auth),
            keep=bool(keep),
            reuse=bool(os.environ.get("TESTSUITE_REUSE")),
            human=True,
            native=native,
        )
    finally:
        _cleanup_stale_sandboxes()


@task
def testsuite_webui_server(c):
    """Blocking sandbox server for Playwright's webServer command (ports 9899/9898/9897).

    TESTSUITE_MODE=detached selects the dual-process topology (core without
    --webui + standalone `sebas webui`, NO SEBAS_CORE_SECRET — auto-arm and
    secret-file discovery, harden-core-channel-deployment 5.4); the default
    is the two-process `core --webui` + standalone `sebas router --debug`
    form (unify-router-process-shape)."""
    auth_on = os.environ.get("TESTSUITE_AUTH", "0") == "1"
    # auth-setup：auth 开但零用户（不预建户）——首启设置页旅程的第三形态。
    setup_mode = os.environ.get("TESTSUITE_AUTH_SETUP", "0") == "1"
    detached = os.environ.get("TESTSUITE_MODE", "") == "detached"
    # extend-test-model-scenarios 3.10：native 场景模型姿态（专属端口 9894，
    # 默认沙箱零影响）。
    native = os.environ.get("TESTSUITE_NATIVE", "0") == "1"
    if detached:
        default_port = 9897
    elif native:
        default_port = _TESTSUITE_NATIVE_PORT
    elif setup_mode:
        default_port = _TESTSUITE_AUTH_SETUP_PORT
    else:
        default_port = _TESTSUITE_AUTH_PORT if auth_on else _TESTSUITE_PORT
    try:
        _run_webui_sandbox(
            port=int(os.environ.get("TESTSUITE_PORT", default_port)),
            auth_on=auth_on or setup_mode,
            keep=os.environ.get("TESTSUITE_KEEP", "0") == "1",
            reuse=os.environ.get("TESTSUITE_REUSE", "0") == "1",
            human=os.environ.get("TESTSUITE_HUMAN", "0") == "1",
            detached=detached,
            provision=not setup_mode,
            native=native,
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
# Credential forms (checked in this order, first match wins):
#   A. ANTHROPIC_AUTH_TOKEN (or ANTHROPIC_API_KEY) in the environment —
#      optionally with ANTHROPIC_BASE_URL for a gateway/custom upstream.
#      Passed through untouched: the provider mode stays Off, the claude
#      child inherits them, exactly like a real `sebas run` deployment.
#   B. SEBAS_SMOKE_PROVIDER_JSON — path to a dedicated JSON file (overlay
#      item shape: {"base_url_anthropic": "...", "api_key": "..."} or
#      {"api_key_env": "MY_KEY"}). The smoke translates it to
#      ANTHROPIC_BASE_URL + ANTHROPIC_AUTH_TOKEN in the core's env (same
#      inheritance path as A; the file itself is never copied anywhere).
#      Pointing it at the operator's real ~/.sebas/* is refused (spec red
#      line: never read the running instance's credentials).
#
# Topology: minimal single-process form of the AGENTS.md sandbox recipe —
# one bare core owning the webui API (`--webui --webui-port 9877`), NO
# standalone router: with the Off/inheritance posture the router is off the
# turn path entirely, and omitting it keeps real credentials out of any
# config file on disk.
# ---------------------------------------------------------------------------

_SMOKE_WEBUI_PORT = 9877
# 组 2（env posture 启动告警）的日志关键词，已对齐落地文案（spawn_env.rs
# warn_inherited_provider_env）："env posture：以下变量继承自 shell 且…"。
# 文案再变时只需更新这一处常量。
_SMOKE_POSTURE_KEYWORDS = ("继承自 shell", "env posture")
_SMOKE_PROMPT = "smoke-real: reply with the single word OK"


def _smoke_credentials():
    """Resolve the operator-supplied credential env into (base_url, token).

    Returns (kind, base_url, token) or (None, reason, guidance-ish) — the
    caller refuses with a nonzero exit BEFORE any process is started."""
    token = os.environ.get("ANTHROPIC_AUTH_TOKEN") or os.environ.get("ANTHROPIC_API_KEY") or ""
    base = os.environ.get("ANTHROPIC_BASE_URL", "")
    if token.strip():
        return "env", base.strip(), token.strip()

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
                '{"base_url_anthropic": "https://…", "api_key": "sk-…"}），放在 ~/.sebas 之外。',
            )
        try:
            with open(p, encoding="utf-8") as f:
                item = json.load(f)
        except (OSError, ValueError) as e:
            return None, f"SEBAS_SMOKE_PROVIDER_JSON ({p}) 无法读取或解析: {e}", "请检查文件路径与 JSON 格式。"
        if not isinstance(item, dict):
            return None, f"SEBAS_SMOKE_PROVIDER_JSON ({p}) 顶层必须是 JSON 对象", "provider 条目形态：{\"base_url_anthropic\": …, \"api_key\": …}。"
        key = (item.get("api_key") or "").strip()
        if not key:
            key_env = (item.get("api_key_env") or "").strip()
            key = os.environ.get(key_env, "").strip() if key_env else ""
            if not key:
                return (
                    None,
                    f"provider JSON 既无 api_key，api_key_env={key_env or '(缺省)'} 在环境中也无值",
                    'JSON 形态：{"base_url_anthropic": "https://…", "api_key": "sk-…"} 或 {"api_key_env": "变量名"}。',
                )
        base = (item.get("base_url_anthropic") or "").strip()
        if not base:
            return (
                None,
                "provider JSON 缺 base_url_anthropic",
                "冒烟走 anthropic 协议直连，需要 {\"base_url_anthropic\": …}；openai 槽位不支持。",
            )
        return "json", base, key

    return (
        None,
        "未检出任何真实凭据",
        "二选一预置后再运行：\n"
        "  A. export ANTHROPIC_AUTH_TOKEN=sk-…        # 可选：export ANTHROPIC_BASE_URL=https://网关地址\n"
        '  B. export SEBAS_SMOKE_PROVIDER_JSON=/path/to/provider.json   # 文件内容：{"base_url_anthropic": "https://…", "api_key": "sk-…"}\n'
        "凭据只经环境进入，冒烟不读取、不复制运行实例的 ~/.sebas。",
    )


def _smoke_config_text(work):
    """config.toml — AGENTS.md 沙箱菜谱的最简单进程形态（全部路径钉进 work）。"""
    cfg = _cfg_path(work)
    return f"""[feishu]
enabled = false

[acp]
default = "claude"

# 真实 claude CLI，PATH 查找（default_claude_path）；凭据经环境继承，
# 不落任何配置文件。
[acp.agents.claude]
driver = "claude"
path = "claude"
sessions_dir = "{cfg}/claude-sessions"
work_dir = "{cfg}/work"

[media]
download_dir = "{cfg}/downloads"

[workspace]
root = "{cfg}"

[skills]
dir = "{cfg}/agents-skills"

[service.core]
channel_path = "{cfg}/core-channel.sock"

[service.webui]
enabled = false          # bare core owns the webui via --webui-port
auth = false             # 登录免了；用户库随 SEBAS_HOME 落进沙箱
# 无 [router] / [provider.*]：provider 模式保持 Off，claude 经继承的
# ANTHROPIC_* env 直连真实上游——与真实部署的默认路径一致。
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
    throwaway dir (AGENTS.md sandbox recipe) that is deleted on exit.
    """
    print(
        "smoke-real：真实环境冒烟（operator 手跑；不进 CI、agent 禁触）\n"
        "  拓扑 = 单进程 bare core（webui API 9877）+ 真实 claude CLI + 一次性目录"
    )
    kind, base, token = _smoke_credentials()
    if kind is None:
        reason, guidance = base, token
        print(f"❌ 拒绝启动：{reason}")
        print(guidance)
        raise SystemExit(1)
    if kind == "env":
        where = base or "官方 api.anthropic.com（未设 ANTHROPIC_BASE_URL）"
        print(f"[cred] 形态 A：继承 shell 的 ANTHROPIC_AUTH_TOKEN → 上游 {where}")
    else:
        print(f"[cred] 形态 B：SEBAS_SMOKE_PROVIDER_JSON → ANTHROPIC_BASE_URL={base}")

    sebas_bin = os.path.abspath(_sandbox_bin("sebas"))
    if not (os.path.isfile(sebas_bin) and os.access(sebas_bin, os.X_OK)):
        print(f"error: {sebas_bin} missing, run: cargo build")
        raise SystemExit(1)
    if not shutil.which("claude"):
        print("error: PATH 上找不到 claude CLI（[acp.agents.claude] path 默认 \"claude\"，按 PATH 解析）")
        raise SystemExit(1)

    work = tempfile.mkdtemp(prefix="sebas-smoke-")
    for sub in ("work", "claude-sessions", "downloads", "agents-skills"):
        os.makedirs(os.path.join(work, sub), exist_ok=True)
    with open(os.path.join(work, "config.toml"), "w") as f:
        f.write(_smoke_config_text(work))

    env = dict(os.environ)
    env.update(
        {
            # unify-sebas-home：一个 sebas home 变量钉住全部自有落点
            # （config 缺省、core.secret、run/ socket、settings.db /
            # projects.db / auth.db / archive.json 全在 work 内）。
            # smoke 场景 HOME 继承真实主目录（claude CLI 要自己的凭据），
            # 所以 sebas home 必须显式钉住。
            "SEBAS_HOME": work,
        }
    )
    env.pop("SEBAS_CORE_SECRET", None)  # auto-arm 写 <work>/core.secret
    if kind == "json":
        # 形态 B：把 provider JSON 翻译成继承 env（与形态 A 同一条 spawn 路径）。
        # 只进进程 env，不写任何盘上文件。
        env["ANTHROPIC_BASE_URL"] = base
        env["ANTHROPIC_AUTH_TOKEN"] = token

    log_path = os.path.join(work, "core.log")
    log = open(log_path, "w")
    core = subprocess.Popen(
        [sebas_bin, "core", "-c", os.path.join(work, "config.toml"),
         "--webui", "--webui-port", str(_SMOKE_WEBUI_PORT)],
        env=env, cwd=work, stdout=log, stderr=subprocess.STDOUT,
    )
    api = f"http://127.0.0.1:{_SMOKE_WEBUI_PORT}"
    try:
        # readiness：60s 内 /health 通；子进程中途死掉立即报错。
        for _ in range(120):
            if _health_ok(f"{api}/health"):
                break
            if core.poll() is not None:
                print("error: core 在启动期退出；日志尾部：")
                print(_smoke_log_tail(log_path))
                raise SystemExit(1)
            time.sleep(0.5)
        else:
            print("error: core 60s 未就绪；日志尾部：")
            print(_smoke_log_tail(log_path))
            raise SystemExit(1)
        print(f"[core] 就绪：{api}（一次性目录 {work}）")

        # env posture 结论（组 2 预留关键词；当前若无匹配如实说明）。
        try:
            with open(log_path, encoding="utf-8", errors="replace") as f:
                log_text = f.read()
        except OSError:
            log_text = ""
        posture = [
            ln for ln in log_text.splitlines()
            if any(k.lower() in ln.lower() for k in _SMOKE_POSTURE_KEYWORDS)
        ]
        if posture:
            print(f"[env posture] 检出 {len(posture)} 条启动告警（继承自 shell、将作用于 Claude 子进程）：")
            for ln in posture:
                print(f"    {ln}")
        else:
            print("[env posture] 启动日志未检出继承 env 告警"
                  "（cover 全覆盖、shell 无 ANTHROPIC_*，或组 2 关键词尚未落地——关键词常量待对齐）")

        # 项目注册 → 创建会话（真实 wire 形态：project_id + agent，一次带 prompt）。
        work_dir = os.path.join(work, "work")
        status, proj = _smoke_http(f"{api}/api/projects", "POST", {"path": work_dir})
        if status != 201 or not isinstance(proj, dict) or not proj.get("id"):
            print(f"error: 项目注册失败 status={status} resp={proj}")
            print(_smoke_log_tail(log_path))
            raise SystemExit(1)
        print(f"[project] 已注册 {proj['id']} → {work_dir}")

        status, resp = _smoke_http(
            f"{api}/api/sessions", "POST",
            {"prompt": _SMOKE_PROMPT, "project_id": proj["id"], "agent": "claude"},
        )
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
