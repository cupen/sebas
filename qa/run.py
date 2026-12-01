#!/usr/bin/env python3
"""qa 一键验收 —— sebas 全栈（core + webui + agent 驱动 + 任务中心）

纯标准库，跨平台；`python qa/run.py [--keep] [--skip-image]`。
退出码即结论（0 = 可上线 / 须人工裁决，1 = 不通过），CI 可直接复用。

skill 的三层模型与本次七层的对应：
  构建   → 1 产物镜像（生产 Dockerfile 同一构建管线）
  集成   → 2 后端单测/集成（cargo test --workspace）· 3 前端单测（vitest）
  e2e    → 4 进程级旅程 · 5 验收旅程 · 6 GUI（Playwright 真实浏览器）· 7 产物冒烟

产物冒烟是「已发布形态」的短线：起生产镜像 → 探活 → 登录 → 注册项目 → 任务面。
会话回合不在产物内跑（runtime 镜像不带 agent CLI，与生产一致）。
"""
from __future__ import annotations

import atexit
import contextlib
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

QA = Path(__file__).resolve().parent
ROOT = QA.parent
sys.dont_write_bytecode = True          # 不在 qa/lib/ 里留 __pycache__
sys.path.insert(0, str(QA / "lib"))
import qa_tool

RUN_ID = datetime.now().strftime("%Y%m%d-%H%M%S")
REPORTS = QA / "reports" / RUN_ID
LOGS = REPORTS / "logs"
LOGS.mkdir(parents=True, exist_ok=True)
RUN_DIR = QA / ".run"
KEEP = "--keep" in sys.argv
SKIP_IMAGE = "--skip-image" in sys.argv

PROJECT = "qa-sebas"
APP_PORT = 9890
IMAGE = "qa-sebas:qa"
DEPS_IMAGE = "qa-sebas:qa-deps"
# GUI 装配的固定端口（tests/testsuite-webui/playwright.react.config.ts）：
# 沙箱 9893 + Vite 5290，由该 config 的 webServer 自行拉起，这里只做占用预检。
GUI_PORTS = (9893, 5290)

ENV_FILE = QA / "env" / ".env.qa"
COMPOSE_BASE = ["-f", str(QA / "env" / "compose.yaml")]
COMPOSE_BD = ["-f", str(QA / "env" / "compose.bd.yaml")]
# 构建期网络（环境旋钮，非产品变更）：受限网络里 daemon 给 build 注入的
# `socks5h://` 代理 cargo 不认、容器内又优先解析到不可达的 IPv6，cargo/apt 会
# 长时间静默挂起。QA_BUILD_NETWORK=host 让构建步骤走宿主网络命名空间（产物不变）；
# QA_BUILD_PROXY 再给 apt/cargo 一个 http 代理（两者都认 http:// 形式）。
BUILD_NETWORK = os.environ.get("QA_BUILD_NETWORK", "").strip()
BUILD_PROXY = os.environ.get("QA_BUILD_PROXY", "").strip()

LAYERS: list = []
FAILURES: list = []
EVENTS: list = []

# 覆盖清单的已知缺口（账本正文在 qa/README.md；报告同步标注，避免两处漂移）
KNOWN_GAPS = [
    "技能管理写路径（sebas skills add/remove/sync）无专属旅程：Settings → Skills 只有单测覆盖",
    "远端节点（sebas-node 配对/重连）只有进程级旅程，GUI 面未走查",
]

# 已知间歇（实测：整套高负载下偶发，单跑即过；不是产品功能缺陷，但会翻转结论）
KNOWN_FLAKES = [
    "GUI 任务中心用例 1（新项目首次认领）：整套 25 例跑到第 22 例时偶发超过 20s 呈现超时"
    "（实测 3 轮整套 1 次；单跑 3 轮全绿）。诱因是首个任务面访问要懒初始化 "
    "`bd init`+`config set`，高负载下与看板首拉抢时序",
    "进程级 e2e 的 webui 端口绑定偶发冲突（先取空闲端口再 spawn 的 TOCTOU，"
    "实测 4 轮 1 次 `Address already in use`），重跑即过",
]

# 豁免清单（skill 第 5 步的 1% 场景）：命中即结论降为「通过 · 须人工裁决」
EXEMPTION_PATHS = {
    "数据 schema 迁移 / 不兼容变更": ("sebas-models/", "sebas-db/", "src/sebas_state/"),
    "跨进程协议变更": ("sebas-ipc/src/protocol.rs",),
    "权限模型变更": (
        "sebas-webui/src/auth.rs",
        "sebas-webui/src/rbac.rs",
        "sebas-webui/src/admin_auth.rs",
        "sebas-webui/src/user_store.rs",
    ),
}


def ensure_ignored(d: Path) -> None:
    """报告与运行数据仅作本地历史，绝不进版本库（目录内嵌 .gitignore）。"""
    gi = d / ".gitignore"
    if not gi.is_file():
        gi.write_text("*\n!.gitignore\n", encoding="utf-8")


def read_env(path: Path) -> dict:
    env = {}
    if not path.is_file():
        return env
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        env[k.strip()] = v.strip()
    return env


# 上次结论要在清空 .run 之前读出来（首次运行判定 + 报告对照）
PREV_RUN = None
if (RUN_DIR / "last-run.json").is_file():
    try:
        PREV_RUN = json.loads((RUN_DIR / "last-run.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        PREV_RUN = None

RUN_DIR.mkdir(parents=True, exist_ok=True)
ensure_ignored(RUN_DIR)
ensure_ignored(QA / "reports")
for entry in RUN_DIR.iterdir():
    if entry.name == ".gitignore":
        continue
    if entry.is_dir():
        shutil.rmtree(entry, ignore_errors=True)
    else:
        entry.unlink(missing_ok=True)

QA_ENV = read_env(ENV_FILE)
WEBUI_USER = QA_ENV.get("SEBAS_WEBUI_USER", "qa")
WEBUI_PASSWORD = QA_ENV.get("SEBAS_WEBUI_PASSWORD", "qa-local-admin")
BD_BIN = QA_ENV.get("QA_BD_BIN", "/usr/sbin/bd")


# ── 进程 / 层 ──────────────────────────────────────────────────


def sh(cmd: list, log_name: str, *, cwd=None, env=None) -> bool:
    """跑一条外部命令，输出整体追加落日志；返回是否成功。"""
    with open(LOGS / (log_name + ".log"), "ab") as f:
        f.write(f"\n$ {' '.join(str(c) for c in cmd)}\n".encode())
        f.flush()
        return subprocess.run(
            [str(c) for c in cmd], stdout=f, stderr=subprocess.STDOUT,
            cwd=str(cwd or ROOT), env=env,
        ).returncode == 0


def run_layer(name: str, cmds: list, *, cwd=None, env=None) -> bool:
    """跑一层（可含多条命令）：全部成功才算过；结果与耗时累积进 LAYERS。"""
    t0 = time.monotonic()
    ok = all(sh(cmd, name, cwd=cwd, env=env) for cmd in cmds)
    LAYERS.append({
        "name": name,
        "cmd": " && ".join(" ".join(str(c) for c in cmd) for cmd in cmds),
        "pass": ok,
        "duration": int(time.monotonic() - t0),
        "log": f"logs/{name}.log",
    })
    return ok


_PY = sys.executable if sys.executable.lower().endswith(("python", "python3", "python.exe")) else "python3"


def capture(cmd: list, *, cwd=None, env=None, timeout=600) -> tuple:
    r = subprocess.run(
        [str(c) for c in cmd], capture_output=True, text=True,
        cwd=str(cwd or ROOT), env=env, timeout=timeout,
    )
    return r.returncode, r.stdout, r.stderr


# ── 环境 ────────────────────────────────────────────────────────


def detect_engine() -> str | None:
    for engine in ("docker", "podman"):
        if not shutil.which(engine):
            continue
        try:
            if subprocess.run([engine, "info"], capture_output=True, timeout=30).returncode == 0:
                return engine
        except (OSError, subprocess.TimeoutExpired):
            continue
    return None


ENGINE = detect_engine()
BD_AVAILABLE = Path(BD_BIN).is_file()
STATE: dict = {"kind": None, "base_url": None, "proc": None, "workspace_root": "/work"}


def compose(args: list, log_name: str) -> bool:
    cmd = [ENGINE, "compose", "--env-file", str(ENV_FILE), *COMPOSE_BASE]
    if BD_AVAILABLE:
        cmd += COMPOSE_BD
    cmd += ["-p", PROJECT, *args]
    return sh(cmd, log_name)


def start_env() -> None:
    """起验收环境：容器（生产镜像）优先，无引擎降级本地产物。"""
    if not qa_tool.port_is_free(APP_PORT):
        raise RuntimeError(f"端口 {APP_PORT} 被占用（qa 专属区间被别的进程占了）")
    if ENGINE:
        if not compose(["up", "-d", "--remove-orphans"], "env"):
            raise RuntimeError(f"{ENGINE} compose up 失败")
        if not BD_AVAILABLE:
            EVENTS.append(f"宿主未找到 bd（{BD_BIN}）：产物冒烟不挂 bd，任务面按不可用标注")
        STATE.update(kind="compose", base_url=f"http://127.0.0.1:{APP_PORT}",
                     workspace_root="/work")
        return
    EVENTS.append("无可用容器引擎（docker/podman）：降级为宿主 release 产物 + 本地进程")
    home = RUN_DIR / "home"
    work = RUN_DIR / "work"
    (home / "run").mkdir(parents=True, exist_ok=True)
    work.mkdir(parents=True, exist_ok=True)
    # 桩 agent：与容器形态同一份文件（qa/env/stub-agent.sh，compose 里 bind-mount
    # 到 /usr/local/bin/qa-stub-agent）。core 启动期只校验存在且可执行，spawn 才真跑。
    stub_agent = home / "qa-stub-agent"
    shutil.copy2(QA / "env" / "stub-agent.sh", stub_agent)
    stub_agent.chmod(0o755)
    cfg = (QA / "env" / "config.toml.qa").read_text(encoding="utf-8")
    # 顺序敏感：先换 /work，再插 home/stub 的绝对路径——宿主路径（如
    # /data/workbench/...）含 "/work" 子串，倒序会把刚替换进去的路径改坏。
    cfg = (cfg.replace("/work", str(work))
              .replace("/root/.sebas-qa", str(home))
              .replace("/usr/local/bin/qa-stub-agent", str(stub_agent)))
    local_cfg = RUN_DIR / "config.local.toml"
    local_cfg.write_text(cfg, encoding="utf-8")
    env = dict(os.environ)
    env.update(
        # HOME 也钉进一次性目录：bd 的全局状态（~/.beads、~/.config/bd、~/.dolt）
        # 按 HOME 解析，漏钉就会写进操作员真实主目录（隔离红线）。
        HOME=str(home),
        SEBAS_HOME=str(home),
        SEBAS_WORKSPACE_ROOT=str(work),
        SEBAS_WEBUI_USER=WEBUI_USER,
        SEBAS_WEBUI_PASSWORD=WEBUI_PASSWORD,
    )
    with open(LOGS / "env.log", "ab") as log:
        proc = subprocess.Popen(
            [str(ROOT / "target" / "release" / "sebas"), "core",
             "--config", str(local_cfg), "--webui",
             "--webui-host", "127.0.0.1", "--webui-port", str(APP_PORT)],
            cwd=str(ROOT), env=env, stdout=log, stderr=subprocess.STDOUT,
        )
    STATE.update(kind="local", base_url=f"http://127.0.0.1:{APP_PORT}", proc=proc,
                 workspace_root=str(work))


def probe_env() -> bool:
    """健康门禁：不健康属环境问题，就地修一轮（skill 第 3 步），仍不行硬停。"""
    target = f"{STATE['base_url']}/health"
    for attempt in (1, 2):
        if qa_tool.wait_healthy(http=[target], timeout=120):
            return True
        EVENTS.append(f"探活第 {attempt} 轮失败：{target}")
        if STATE["kind"] == "compose":
            compose(["restart"], "env")
        else:
            proc = STATE["proc"]
            if proc and proc.poll() is None:
                proc.send_signal(signal.SIGTERM)
                try:
                    proc.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    proc.kill()
            start_env()
    return False


def stop_env() -> None:
    if STATE["kind"] is None:
        return
    if KEEP:
        print(f"[qa] 保留现场：{STATE['base_url']}（起停命令见 qa/README.md「排查现场」）")
        return
    if STATE["kind"] == "compose":
        compose(["down", "-v"], "teardown")
        with open(LOGS / "teardown.log", "a", encoding="utf-8"), \
                contextlib.redirect_stdout(sys.stderr), \
                contextlib.redirect_stderr(sys.stderr):
            qa_tool.leftovers(PROJECT, ENGINE)
    else:
        proc = STATE["proc"]
        if proc and proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
        shutil.rmtree(RUN_DIR / "home", ignore_errors=True)
        shutil.rmtree(RUN_DIR / "work", ignore_errors=True)


atexit.register(stop_env)


# ── 层实现 ──────────────────────────────────────────────────────


def layer_build_image() -> bool:
    if not ENGINE:
        ok = run_layer("构建·产物（降级：宿主 release）",
                       [["cargo", "build", "--release", "--locked", "--bin", "sebas"]])
        if ok:
            EVENTS.append("产物降级为宿主 release 构建：命令同 Dockerfile，缺镜像基座同构")
        return ok
    if SKIP_IMAGE and subprocess.run(
        [ENGINE, "image", "inspect", DEPS_IMAGE], capture_output=True
    ).returncode == 0:
        LAYERS.append({
            "name": "构建·产物镜像",
            "cmd": f"{DEPS_IMAGE}（--skip-image：复用既有镜像，本次基线未复验）",
            "pass": True, "duration": 0, "log": "",
        })
        EVENTS.append("--skip-image：产物镜像复用上次构建（基线未复验，仅作快跑）")
        return True
    net = [f"--network={BUILD_NETWORK}"] if BUILD_NETWORK else []
    if BUILD_PROXY:
        net += [f"--build-arg={k}={BUILD_PROXY}"
                for k in ("HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy")]
        net += ["--build-arg=NO_PROXY=", "--build-arg=no_proxy="]
    if net:
        EVENTS.append(
            f"构建期网络已调整（QA_BUILD_NETWORK={BUILD_NETWORK or '-'}，"
            f"QA_BUILD_PROXY={'已设置' if BUILD_PROXY else '-'}）：受限网络取依赖通路，产物不变"
        )
    return run_layer("构建·产物镜像", [
        [ENGINE, "build", *net, "-f", "Dockerfile", "-t", IMAGE, "."],
        [ENGINE, "build", *net, "-f", "qa/env/Dockerfile", "-t", DEPS_IMAGE, "."],
    ])


def layer_backend_tests() -> bool:
    """CI 同款后端门禁：先构建被测二进制，再跑全 workspace 测试。"""
    return run_layer("集成·后端", [
        ["cargo", "build", "--bin", "sebas", "--bin", "fake-claude"],
        ["cargo", "build", "-p", "sebas-node", "--bin", "sebas-node"],
        ["cargo", "test", "--workspace", "--no-fail-fast"],
    ])


def layer_frontend_tests() -> bool:
    frontend = ROOT / "sebas-webui" / "frontend"
    cmds = []
    if not (frontend / "node_modules").is_dir():
        cmds.append(["pnpm", "install", "--frozen-lockfile", "--dir", str(frontend)])
    cmds.append(["pnpm", "run", "--dir", str(frontend), "test"])
    return run_layer("集成·前端单测", cmds)


def layer_process_e2e() -> bool:
    return run_layer("e2e·进程级旅程", [
        ["cargo", "build"],
        ["cargo", "test", "--test", "testsuite_e2e_test", "--", "--ignored"],
    ])


def layer_acceptance() -> bool:
    return run_layer("e2e·验收旅程", [
        ["cargo", "test", "--test", "testsuite_acceptance_test", "--", "--ignored"],
    ])


def layer_gui() -> bool:
    """Playwright 真实浏览器：react 装配（UI → API → fake agent → 任务中心）。"""
    busy = [p for p in GUI_PORTS if not qa_tool.port_is_free(p)]
    if busy:
        FAILURES.append({
            "layer": "e2e·GUI",
            "case": "环境端口",
            "detail": f"端口 {busy} 被占用（GUI 装配固定端口），未执行",
        })
        LAYERS.append({"name": "e2e·GUI", "cmd": "playwright react", "pass": False,
                       "duration": 0, "log": ""})
        return False
    suite = ROOT / "tests" / "testsuite-webui"
    if not (suite / "node_modules").is_dir():
        sh(["pnpm", "install", "--dir", str(suite)], "e2e·GUI")
    sh(["pnpm", "--dir", str(suite), "exec", "playwright", "install", "chromium"], "e2e·GUI")
    # BEADS_ACTOR 钉定（AGENTS.md 沙箱纪律）：webServer 继承本进程 env 拉起
    # core，bd 的默认 actor 否则取宿主 git user，认领后的 assignee 断言必失配。
    env = dict(os.environ, BEADS_ACTOR="gui-test")
    ok = run_layer("e2e·GUI", [[
        "pnpm", "--dir", str(suite), "exec", "playwright", "test",
        "--config", "playwright.react.config.ts",
        "--output", str(RUN_DIR / "playwright"),
    ]], env=env)
    if not ok:
        _collect_playwright_failures(LOGS / "e2e·GUI.log")
    return ok


def _collect_playwright_failures(log: Path) -> None:
    """把 Playwright 的 ✘ 行整理成报告明细（否则只显示「失败层未附明细」）。"""
    if not log.is_file():
        return
    for line in log.read_text(encoding="utf-8", errors="replace").splitlines():
        if "✘" not in line:
            continue
        title = line.split("›")[-1].strip() if "›" in line else line.strip()
        FAILURES.append({
            "layer": "e2e·GUI",
            "case": title[:160] or "playwright 用例",
            "detail": "Playwright 用例失败，原始输出见日志",
            "evidence": "logs/e2e·GUI.log",
        })


def layer_artifact_smoke() -> bool:
    """产物冒烟：对已启动的产物跑上线级短线（smoke.py 出来回 JSON，逐条进报告）。"""
    t0 = time.monotonic()
    rc, out, err = capture([
        _PY, "-I", str(QA / "env" / "smoke.py"),
        "--base-url", STATE["base_url"],
        "--user", WEBUI_USER, "--password", WEBUI_PASSWORD,
        "--workspace-root", STATE["workspace_root"],
    ])
    with open(LOGS / "产物冒烟.log", "w", encoding="utf-8") as f:
        f.write(out + ("\n--- stderr ---\n" + err if err else ""))
    detail = ""
    try:
        payload = json.loads(out.strip().splitlines()[-1])
        FAILURES.extend(payload.get("failures", []))
        EVENTS.extend(payload.get("events", []))
        detail = " / ".join(
            f"{'✅' if c.get('ok') else '❌'} {c.get('name')}（{c.get('detail')}）"
            for c in payload.get("checks", [])
        )
    except (ValueError, IndexError):
        FAILURES.append({"layer": "产物冒烟", "case": "smoke.py 输出",
                         "detail": f"无法解析 JSON（exit {rc}）：{err.strip()[:200]}",
                         "evidence": "logs/产物冒烟.log"})
    ok = rc == 0
    LAYERS.append({
        "name": "产物冒烟",
        "cmd": f"{STATE['kind']} 产物 {STATE['base_url']} · {detail}",
        "pass": ok,
        "duration": int(time.monotonic() - t0),
        "log": "logs/产物冒烟.log",
    })
    return ok


# ── 结论 ────────────────────────────────────────────────────────


def changed_paths() -> list:
    rc, base, _ = capture(["git", "merge-base", "main", "HEAD"], timeout=30)
    ref = base.strip() if rc == 0 and base.strip() else "HEAD~1"
    rc, out, _ = capture(["git", "diff", "--name-only", f"{ref}..HEAD"], timeout=30)
    return out.split() if rc == 0 else []


def detect_exemptions() -> list:
    hits = []
    files = changed_paths()
    for label, prefixes in EXEMPTION_PATHS.items():
        if any(f.startswith(p) for p in prefixes for f in files):
            hits.append(label)
    if PREV_RUN is None:
        hits.append("qa 环境首次运行（尚无历史基线）")
    if SKIP_IMAGE:
        hits.append("产物镜像本次未重建（--skip-image，复用既有镜像）")
    return hits


def render_and_exit() -> None:
    failed = any(not layer.get("pass") for layer in LAYERS) or bool(FAILURES)
    exemptions = [] if failed else detect_exemptions()
    notes = [f"覆盖清单：{QA / 'README.md'}（已知缺口 {len(KNOWN_GAPS)} 项）", *KNOWN_GAPS]
    if KNOWN_FLAKES:
        notes.append("已知间歇（失败时先按下述判断，勿直接记产品缺陷）：")
        notes.extend(f"  · {item}" for item in KNOWN_FLAKES)
    if exemptions:
        notes.append("豁免命中：" + "、".join(exemptions))

    text, _ = qa_tool.render_report(
        LAYERS, FAILURES, EVENTS, notes,
        engine=ENGINE or "无", mode=STATE["kind"] or "未启动",
        project=f"{PROJECT} · 派生自 Dockerfile",
    )
    if not failed and exemptions:
        text = text.replace(
            "## 结论：通过",
            f"## 结论：通过 · 须人工裁决（豁免：{'、'.join(exemptions)}）",
            1,
        )
    out = REPORTS / "report.md"
    out.write_text(text, encoding="utf-8")
    sha, branch, _ = qa_tool.git_baseline()
    verdict = "不通过" if failed else ("通过 · 须人工裁决" if exemptions else "通过")
    (RUN_DIR / "last-run.json").write_text(json.dumps({
        "run_id": RUN_ID,
        "verdict": verdict,
        "sha": sha,
        "branch": branch,
        "finished": datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
        "report": str(out.relative_to(ROOT)),
    }, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"报告: {out}｜结论: {verdict}")
    sys.exit(1 if failed else 0)


def main() -> None:
    # 1. 产物（断路：产物都没有，后面不用跑）
    if not layer_build_image():
        EVENTS.append("产物构建失败：后续层跳过")
        render_and_exit()

    # 2. 环境 + 探活门禁（不健康硬停）
    try:
        start_env()
        if not probe_env():
            EVENTS.append("环境探活两轮仍不健康：未进套件执行")
            LAYERS.append({"name": "环境", "cmd": "探活门禁", "pass": False,
                           "duration": 0, "log": "logs/env.log"})
            render_and_exit()
    except RuntimeError as e:
        EVENTS.append(f"环境启动失败：{e}")
        LAYERS.append({"name": "环境", "cmd": "启动", "pass": False,
                       "duration": 0, "log": "logs/env.log"})
        render_and_exit()

    # 3. 分层执行（用例级失败不中断后续层——一次验收看到全部问题）
    layer_backend_tests()
    layer_frontend_tests()
    layer_process_e2e()
    layer_acceptance()
    layer_gui()
    layer_artifact_smoke()

    render_and_exit()


if __name__ == "__main__":
    main()
