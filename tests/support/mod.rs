//! Shared test utilities for the `sebas` integration tests.
//!
//! `TestDir` is the canonical scratch-directory primitive: each instance
//! gets a fresh, unique subdirectory under `target/tests/<crate>/<test>/`
//! and removes it on drop. Tests that need a stable path they can hand to
//! a child process should keep the `TestDir` alive for the duration of
//! the test (or call `keep()` if they need it to outlive the test).
//!
//! Why `target/tests/` instead of `/tmp` or `$HOME`:
//!
//! - **Hermetic.** Runs don't share `/tmp` with the rest of the host, so
//!   parallel CI agents and concurrent local runs can't collide.
//! - **Owned by cargo.** Lives under the workspace `target/`, so a plain
//!   `cargo clean` (which the user just ran) wipes every stale scratch
//!   dir along with the build artefacts. No `~/.local/state` pollution.
//! - **Predictable layout.** `target/tests/<crate>/<test_name>/<unique>/`
//!   means a failing test's leftover state is trivial to find.
//!
//! Layout is computed from `CARGO_MANIFEST_DIR`, which cargo sets for
//! every test binary at compile time.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// RAII scratch directory rooted at `target/tests/<crate>/<test>/<unique>`.
///
/// `Drop` removes the directory and everything under it. Call `keep()`
/// to leak the directory (useful when the test deliberately crashes the
/// daemon and you want the leftover state inspectable afterwards — the
/// next `cargo clean` will still tidy up).
pub struct TestDir {
    path: PathBuf,
    keep: bool,
}

impl TestDir {
    /// Create a fresh scratch dir for `test_name`. `sub` lets one test
    /// claim multiple disjoint dirs (e.g. one for state, one for config).
    pub fn new(test_name: &str, sub: &str) -> Self {
        Self::with_crate(test_name, sub, env!("CARGO_PKG_NAME"))
    }

    /// Same as `new` but with the crate name spelled explicitly. Use
    /// this from `router/tests/support/mod.rs` (a different crate's
    /// `CARGO_PKG_NAME`).
    pub fn with_crate(test_name: &str, sub: &str, crate_name: &str) -> Self {
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| {
            panic!("CARGO_MANIFEST_DIR unset — TestDir must be called from a cargo test binary")
        });
        let manifest = PathBuf::from(manifest_dir);
        // Workspace root is the parent of every member crate's manifest dir
        // (sebas's workspace layout: <root>/{router,feishu,...}/Cargo.toml).
        // The fallback `manifest.clone()` covers single-crate checkouts
        // where the test crate IS the workspace root.
        let workspace_root = manifest
            .parent()
            .filter(|p| p.join("Cargo.toml").exists())
            .map(|p| p.to_path_buf())
            .unwrap_or(manifest);
        let stamp = unique_stamp();
        let path = workspace_root
            .join("target")
            .join("tests")
            .join(crate_name)
            .join(test_name)
            .join(format!("{stamp}-{sub}"));
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|e| panic!("create scratch dir {}: {e}", path.display()));
        Self { path, keep: false }
    }

    /// Path to the scratch directory. Created; safe to write into.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Disable auto-cleanup on drop. Use when you want the test's
    /// leftovers to survive a crash for postmortem inspection.
    pub fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        // Best-effort: a parallel test might be holding a handle, or
        // permission might already be revoked (unlikely on target/, but
        // be defensive). Ignore failures — `cargo clean` is the
        // hammer-of-last-resort.
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Combination of nanos-since-epoch + a process-local counter, so two
/// `TestDir::new` calls inside the same `#[tokio::test]` don't race on
/// the timestamp and end up sharing a path.
fn unique_stamp() -> u128 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed) as u128;
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (t << 16) | (n & 0xFFFF)
}

// ---------------------------------------------------------------------------
// Process-level e2e sandbox (testsuite-process-e2e).
//
// lean-workbench-phase1 D1/D8/D10：产品只剩**一个** `sebas` 进程（无子命令的
// 工作台形态：进程内 webui + 会话引擎 + agent 子进程）。沙箱因此只起一个
// `sebas -c <config> --host … --port …`，等 `/health`，收尾 kill 进程组。
// 每个沙箱仍完全隔离：配置、状态库、日志、媒体缓存与 skills 目录全在一次性
// 目录里，端口用 probed 空闲端口（绝不用 9797），不读写操作员真实
// `~/.sebas`。`sebas fake-provider` 是按需另起的独立上游进程（场景模型），
// 不是工作台的一部分。
//
// Keep-on-failure: on a panicking test thread `Drop` sees
// `std::thread::panicking()` and leaves the dir (with the workbench log) in
// place for postmortem; `cargo clean` is the hammer of last resort.
// ---------------------------------------------------------------------------

use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub struct SandboxDir {
    /// Real directory (`target/tests/...`), where logs and state stay for
    /// postmortem inspection.
    path: PathBuf,
    keep: AtomicBool,
    /// PIDs spawned as their own process-group leaders (unix). Teardown
    /// killpg's each group so test-spawned children (workbench, fake upstream,
    /// agent stubs) die with the test even though `kill_on_drop` only reaps
    /// the direct child.
    group_leaders: Mutex<Vec<u32>>,
}

impl SandboxDir {
    fn new(test_name: &str, sub: &str) -> Arc<Self> {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let stamp = unique_stamp();
        let path = manifest
            .join("target")
            .join("tests")
            .join("sebas")
            .join(test_name)
            .join(format!("{stamp}-{sub}"));
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|e| panic!("create sandbox dir {}: {e}", path.display()));
        Arc::new(Self {
            path,
            keep: AtomicBool::new(false),
            group_leaders: Mutex::new(Vec::new()),
        })
    }

    /// Record a spawned child as its own process-group leader.
    fn register_group_leader(&self, pid: u32) {
        self.group_leaders.lock().unwrap().push(pid);
    }

    /// Kill every spawned process tree. Grandchildren must die with the test:
    /// teardown SIGKILLs each recorded group leader's whole tree. Runs on the
    /// keep-path too: diagnosis needs the logs on disk, not the processes
    /// writing them.
    fn kill_process_groups(&self) {
        for pid in self.group_leaders.lock().unwrap().drain(..) {
            kill_tree(pid);
        }
    }
}

/// Kill a process tree by leader pid — the platform wrapper (same name and
/// signature everywhere; D2). unix: the leader is its own process-group head,
/// so one `killpg` SIGKILL reaches every descendant (ESRCH on a fully-dead
/// group is fine). windows: `kill_on_drop` only reaps the direct child, so
/// `taskkill /T /F` tears down the tree instead — an already-exited target
/// reports failure, which is success for teardown.
#[cfg(unix)]
pub fn kill_tree(pid: u32) {
    // `kill -KILL -<pgid>`：负号 pid 即进程组；组已全死时非零退出可忽略。
    let _ = std::process::Command::new("kill")
        .args(["-KILL", &format!("-{pid}")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(windows)]
pub fn kill_tree(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Give a spawned child its own process group so teardown can address the
/// whole tree — the platform wrapper. windows has no process-group concept
/// in this harness; `kill_tree` walks the tree instead, so it's a no-op.
#[cfg(unix)]
fn set_process_group(cmd: &mut tokio::process::Command) {
    cmd.process_group(0);
}

#[cfg(not(unix))]
fn set_process_group(_cmd: &mut tokio::process::Command) {}

impl Drop for SandboxDir {
    fn drop(&mut self) {
        self.kill_process_groups();
        if self.keep.load(Ordering::Relaxed) || std::thread::panicking() {
            eprintln!(
                "[sandbox] kept for diagnosis (logs inside): {}",
                self.path.display()
            );
            return;
        }
        // Children may still be releasing file handles; retry a few times.
        for _ in 0..3 {
            if std::fs::remove_dir_all(&self.path).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

pub fn forward_slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// 工作区构建的 `fake-acp-agent` 绝对路径（ACP 桩，
/// `crates/sebas-acp/tests/bin/fake-acp-agent.rs`）。
///
/// 根包的集成测试**取不到** `CARGO_BIN_EXE_fake-acp-agent`——该变量只为
/// 「同包」的 bin 设置，而桩住在 `sebas-acp`。改从同目录的 `sebas` 二进制
/// 派生（`target/debug/fake-acp-agent`），与 `cargo build` 的产物布局一致。
pub fn fake_acp_agent_bin() -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_BIN_EXE_sebas"));
    path.set_file_name(format!("fake-acp-agent{}", std::env::consts::EXE_SUFFIX));
    path
}

/// 单进程工作台沙箱（lean-workbench-phase1 D10）。
///
/// 一个 `sebas` 进程承载一切：HTTP/WS 面、会话引擎、agent 子进程。方法面只
/// 保留单进程需要的部分——没有独立 webui / router / 节点 / 通道密钥助手。
pub struct Sandbox {
    pub path: PathBuf,
    pub config_path: PathBuf,
    pub webui_port: u16,
    /// 工作台进程日志（stdout+stderr 合流）。名字沿用 `core_log`：既有旅程
    /// 按它断言启动日志（例如 env posture 告警），改名只会制造无谓差异。
    pub core_log: PathBuf,
    /// 5.3 别名兼容旅程旗标：env 钉法从正名 `SEBAS_HOME` 换成旧名
    /// `SEBAS_STATE_DIR`（默认 false）。见 [`Self::pin_home_via_legacy_alias`]。
    pin_home_via_alias: bool,
    /// Holds the drop guard (kept alive for the sandbox's whole life).
    _dir: Arc<SandboxDir>,
}

impl Sandbox {
    /// Fresh sandbox with a written config: every path inside the sandbox,
    /// webui on a probed free port, the workspace-built `fake-acp-agent` as
    /// the `claude` agent's ACP command.
    pub fn new(test_name: &str, sub: &str) -> Self {
        let dir = SandboxDir::new(test_name, sub);
        let path = dir.path.clone();
        let mkdir = |d: &Path| {
            std::fs::create_dir_all(d).unwrap_or_else(|e| panic!("mkdir {}: {e}", d.display()))
        };
        mkdir(&path.join("work"));
        mkdir(&path.join("claude-sessions"));
        mkdir(&path.join("downloads"));

        let webui_port = free_port();
        let config_path = path.join("config.toml");
        let core_log = path.join("core.log");
        // own-sebas-agent 6.2：claude 桥退役后，`claude` 这个 agent **键名**
        // 保留（几十条旅程按它建会话），但驱动形态只剩通用 ACP——桩换成
        // `fake-acp-agent`，参数进 `command` 数组。
        let fake_acp = forward_slash(&fake_acp_agent_bin());

        // TOML basic strings reject bare backslashes — normalize to `/`
        // (Windows accepts forward slashes everywhere we touch files).
        let toml = format!(
            r#"[acp.agents.claude]
driver = "acp"
command = ["{fake_acp}"]

[media]
download_dir = "{}"

# add-workspace-root 4.1：沙箱钉根——项目注册/列表/会话面/browse-dirs 的唯一
# 边界收敛在沙箱目录内。不配会回退进程 cwd（= 仓库根）并打启动告警。
[workspace]
root = "{}"

# add-agent-skills：skill 仓钉进沙箱。缺省值 ~/.agents/skills 经 expand_tilde
# （dirs::home_dir()，不吃 HOME env 覆写）落到操作员真实仓——必须显式钉。
[skills]
dir = "{}"

[service.webui]
enabled = true
host = "127.0.0.1"
port = {webui_port}
"#,
            forward_slash(&path.join("downloads")),
            forward_slash(&path),
            forward_slash(&path.join("agents-skills")),
        );
        std::fs::write(&config_path, &toml)
            .unwrap_or_else(|e| panic!("write config {}: {e}", config_path.display()));

        Self {
            path,
            config_path,
            webui_port,
            core_log,
            pin_home_via_alias: false,
            _dir: dir,
        }
    }

    /// Env overrides every default that would otherwise fall back to the
    /// operator's real `~/.sebas` (AGENTS.md sandbox rule 1).
    ///
    /// `SEBAS_HOME` 钉进沙箱——config 缺省、settings/projects/usage_local 三库、
    /// skills/媒体缓存与 pi-agent 目录全部落进沙箱，连 `-c` 都可省（菜谱仍显式
    /// 传，防 home 误指）。`HOME` 钉进沙箱（skills sync 的落点等仍经 home
    /// 解析）。单进程没有 core 通道，`SEBAS_CORE_SECRET` 等通道变量一概不注入。
    fn envs(&self) -> Vec<(&'static str, String)> {
        let home_pin = if self.pin_home_via_alias {
            ("SEBAS_STATE_DIR", forward_slash(&self.path))
        } else {
            ("SEBAS_HOME", forward_slash(&self.path))
        };
        vec![
            home_pin,
            // add-agent-skills：skills sync 的 backend 落点（claude →
            // ~/.claude/skills）经 `skills::resolve_home()` 的 env-first
            // （HOME > USERPROFILE > Known Folder）解析——钉进沙箱，工作台
            // 进程里的 sync 绝不写操作员的真实 ~/.claude/skills。
            ("HOME", forward_slash(&self.path)),
            // add-workspace-root：env 优先于 config 的 `[workspace] root`——
            // 钉住它，宿主 shell 里 stray 的同名变量就不会把沙箱边界改道
            // （测试需要更窄根时用 spawn 的 extra env 显式覆盖）。
            ("SEBAS_WORKSPACE_ROOT", forward_slash(&self.path)),
            // Keep log files plain ASCII so assertions can match them.
            ("NO_COLOR", "1".to_string()),
        ]
    }

    /// 5.3 别名兼容旅程专用：把 env 钉法从正名 `SEBAS_HOME` 换成旧名
    /// `SEBAS_STATE_DIR`（single-state-dir 时代的正名，现为兼容别名——仍
    /// 完整生效、启动 warn 点名正名）。必须在任何 spawn 之前调用。
    pub fn pin_home_via_legacy_alias(&mut self) {
        self.pin_home_via_alias = true;
    }

    /// Spawn the single workbench process with the sandbox env + extra env
    /// vars. stdout+stderr are appended to `log` so the caller can assert on
    /// the startup log tail. 不加子命令：`sebas -c … --host … --port …`。
    fn spawn_workbench(&self, extra: &[(&str, &str)], log: &Path) -> tokio::process::Child {
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .unwrap_or_else(|e| panic!("open log {}: {e}", log.display()));
        let log_err = log_file
            .try_clone()
            .unwrap_or_else(|e| panic!("clone log handle: {e}"));
        let port = self.webui_port.to_string();
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_sebas"));
        cmd.args([
            "-c",
            &forward_slash(&self.config_path),
            "--host",
            "127.0.0.1",
            "--port",
            &port,
        ])
        .current_dir(&self.path)
        .envs(self.envs())
        .envs(extra.iter().copied())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err))
        .kill_on_drop(true);
        set_process_group(&mut cmd);
        let child = cmd.spawn().unwrap_or_else(|e| panic!("spawn sebas: {e}"));
        self._dir
            .register_group_leader(child.id().expect("freshly spawned child has a pid"));
        child
    }

    /// 起工作台进程：`sebas -c <config> --host 127.0.0.1 --port <probed>`。
    ///
    /// 名字沿用 `spawn_core`（历史命名；单进程阶段它就是整个工作台）。调用方
    /// 之后用 [`Self::start`] 等 `/health`，或自己轮询。
    pub fn spawn_core(&self) -> tokio::process::Child {
        self.spawn_core_extra(&[])
    }

    /// Same as [`Self::spawn_core`] with extra env vars.
    pub fn spawn_core_extra(&self, extra: &[(&str, &str)]) -> tokio::process::Child {
        self.spawn_workbench(extra, &self.core_log)
    }

    /// unify-sebas-home 5.2 home journey：**不带 `-c` / `--host` / `--port`**——
    /// config 缺省解析 `<SEBAS_HOME>/config.toml`，bind 地址回退配置文件里钉的
    /// 值。工作台起来并加载了沙箱配置（webui 端口在场上）就是「缺省解析」的
    /// 进程级证据。
    pub fn spawn_core_default_config(&self) -> tokio::process::Child {
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.core_log)
            .unwrap_or_else(|e| panic!("open log {}: {e}", self.core_log.display()));
        let log_err = log_file
            .try_clone()
            .unwrap_or_else(|e| panic!("clone log handle: {e}"));
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_sebas"));
        cmd.current_dir(&self.path)
            .envs(self.envs())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(log_err))
            .kill_on_drop(true);
        set_process_group(&mut cmd);
        let child = cmd
            .spawn()
            .unwrap_or_else(|e| panic!("spawn sebas (default config): {e}"));
        self._dir
            .register_group_leader(child.id().expect("freshly spawned child has a pid"));
        child
    }

    /// 兼容名（单进程阶段 webui 恒随进程）——既有旅程经这个入口拿
    /// (进程, dashboard 端口)。它**不**另起进程。
    pub fn spawn_core_inprocess_webui(
        &self,
        extra: &[(&str, &str)],
    ) -> (tokio::process::Child, u16) {
        (self.spawn_core_extra(extra), self.webui_port)
    }

    /// 起工作台并等 `/health`（单进程装配的「启动即就绪」证据面）。超时或
    /// 进程先退出都在超时/退出点失败并指向日志。
    pub async fn start(&self) -> tokio::process::Child {
        self.start_extra(&[]).await
    }

    /// Same as [`Self::start`] with extra env vars.
    pub async fn start_extra(&self, extra: &[(&str, &str)]) -> tokio::process::Child {
        let mut child = self.spawn_core_extra(extra);
        let cli = http_client();
        let url = format!("{}/health", self.webui_url());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                panic!(
                    "workbench exited before serving /health: {status}; log at {}",
                    self.core_log.display()
                );
            }
            if let Ok(resp) = cli.get(&url).send().await
                && let Ok(body) = resp.text().await
                && body.trim() == "ok"
            {
                return child;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "workbench never served /health within 30s; log at {}",
                self.core_log.display()
            );
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    pub fn webui_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.webui_port)
    }

    /// （session-parallel-liveness-and-unread-polish 1.2）给 fake ACP agent
    /// 追加 argv（如 `--delay-init-ms 2500` 拉长握手）。在 spawn 之前调用；
    /// 往 `[acp.agents.claude]` 段的 `command` 数组尾部追加。
    pub fn append_acp_args(&self, extra: &[&str]) {
        let config = std::fs::read_to_string(&self.config_path)
            .unwrap_or_else(|e| panic!("read config {}: {e}", self.config_path.display()));
        let anchor = "\ncommand = [";
        let open = config
            .find(anchor)
            .map(|i| i + anchor.len() - 1)
            .unwrap_or_else(|| panic!("sandbox claude section must carry a command array"));
        let close = open
            + config[open..]
                .find(']')
                .unwrap_or_else(|| panic!("command array must close"));
        let mut items = config[open + 1..close].trim().to_string();
        for arg in extra {
            if !items.is_empty() {
                items.push_str(", ");
            }
            // 桩只吃 ASCII 旗标/路径；`forward_slash` 已消除反斜杠转义面。
            items.push_str(&format!("\"{arg}\""));
        }
        let rewritten = format!("{}[{}]{}", &config[..open], items, &config[close + 1..]);
        std::fs::write(&self.config_path, rewritten)
            .unwrap_or_else(|e| panic!("write config {}: {e}", self.config_path.display()));
    }

    /// workbench-turn-queue：给 fake ACP agent 加 `--slow-ms`，让每个 turn 在
    /// 内容帧之后、result 之前停留 `ms` 毫秒——WORKING 窗口因此确定性的长，
    /// 忙中提交必然入队。必须在 spawn 之前调用。
    pub fn slow_fake_agent(&self, ms: u64) {
        self.append_acp_args(&["--slow-ms", &ms.to_string()]);
    }

    /// fix-pending-queue-liveness：把 `[dispatch] turn_stall_timeout`（秒）
    /// 写进沙箱 config——停滞看门狗的短阈值供 e2e 快速周转。必须在 spawn
    /// 之前调用。
    pub fn set_turn_stall_timeout(&self, secs: u64) {
        let toml = std::fs::read_to_string(&self.config_path).expect("read config");
        let needle = "[dispatch]\n";
        let patched = if toml.contains(needle) {
            toml.replacen(needle, &format!("{needle}turn_stall_timeout = {secs}\n"), 1)
        } else {
            format!("{needle}turn_stall_timeout = {secs}\n\n{toml}")
        };
        assert_ne!(toml, patched, "turn_stall_timeout patch did not apply");
        std::fs::write(&self.config_path, patched).expect("write config");
    }

    /// （add-agent-mode-selection）给 fake ACP agent 加 `--journal`，让每个
    /// spawn 的 argv 与 in/out 帧都落盘——argv 断言（mode 是否进了子进程
    /// 参数）与运行时切换断言（mode_change 记录）的数据源。必须在 spawn
    /// 之前调用。
    pub fn journal_fake_agent(&self) -> std::path::PathBuf {
        let journal = self.path.join("fake-acp-agent-journal.jsonl");
        // TOML basic strings treat `\` as an escape — the path must go in with
        // forward slashes (same convention as the base config), or Windows
        // workbenches die at startup on a parse error.
        self.append_acp_args(&["--journal", &forward_slash(&journal)]);
        journal
    }

    /// （session-slash-commands 5.2）给 fake ACP agent 加 `--advertise-commands`
    /// + `--journal`。必须在 spawn 之前调用；返回 journal 路径。
    pub fn advertising_journal_fake_agent(&self) -> std::path::PathBuf {
        let journal = self.path.join("fake-acp-agent-journal.jsonl");
        self.append_acp_args(&[
            "--advertise-commands",
            "--journal",
            &forward_slash(&journal),
        ]);
        journal
    }

    /// fake-provider-upstream 3.2：给 sandbox config 追加 `[provider.<name>]`
    /// 段（哑 key + `base_url_anthropic` 指向 fake 上游 + models 列表），让
    /// provider 直连路径拨到本地假上游。既有段逐字不变——必须在 spawn 之前
    /// 调用。
    pub fn enable_fake_provider(&self, base_url: &str) {
        let config = std::fs::read_to_string(&self.config_path)
            .unwrap_or_else(|e| panic!("read config {}: {e}", self.config_path.display()));
        assert!(
            !config.contains("[provider.fake]"),
            "enable_fake_provider called twice"
        );
        let patched = format!(
            "{config}\n# fake-provider-upstream：本地 Anthropic 线协议假上游（可拨，\n\
             # 零外呼）。哑上游 key——journal 会明文记 header，绝不可指向生产。\n\
             [provider.fake]\napi_key = \"sk-fake-upstream-dummy\"\n\
             base_url_anthropic = \"{base_url}\"\nmodels = [\"test\", \"test/text\", \"test/tool-use\", \"test/thinking\", \"test/full\", \"test/empty\", \"test/long\", \"test/error\", \"test/tools-parallel\"]\n"
        );
        std::fs::write(&self.config_path, patched).expect("write config");
    }

    /// fake-provider-upstream 3.5：把 `[acp.agents.claude]` 的 `command`
    /// 换成单个可执行文件（并丢掉桩专属旗标），让 agent-loop 旅程跑外部
    /// 执行体。必须在 spawn core 之前调用。
    ///
    /// own-sebas-agent 6.2：claude 桥退役后，本方法只剩「换成另一个 ACP
    /// 可执行体」的机械语义——仍被 `agent_loop_journey_claude_over_fake_upstream`
    /// / `test_model_scenario_journey_with_real_claude_code` 两个真实 CLI
    /// 旅程消费（relay 5d 决定去留）。
    pub fn set_agent_claude_path(&self, path: &str) {
        let toml = std::fs::read_to_string(&self.config_path)
            .unwrap_or_else(|e| panic!("read config {}: {e}", self.config_path.display()));
        let mut lines: Vec<String> = toml.lines().map(str::to_string).collect();
        let start = lines
            .iter()
            .position(|l| l.trim() == "[acp.agents.claude]")
            .unwrap_or_else(|| panic!("[acp.agents.claude] section not found"));
        let end = lines[start + 1..]
            .iter()
            .position(|l| l.trim_start().starts_with('['))
            .map(|i| i + start + 1)
            .unwrap_or(lines.len());
        let mut section: Vec<String> = vec![lines[start].clone()];
        for line in &lines[start + 1..end] {
            let key = line.split('=').next().unwrap_or("").trim();
            if key == "command" {
                continue;
            }
            section.push(line.clone());
        }
        section.push(format!(
            "command = [\"{}\"]",
            forward_slash(Path::new(path))
        ));
        let mut rebuilt: Vec<String> = lines[..start].to_vec();
        rebuilt.extend(section);
        rebuilt.extend(lines[end..].to_vec());
        lines = rebuilt;
        std::fs::write(&self.config_path, lines.join("\n") + "\n").expect("write config");
    }

    /// （embed-pi-agent-runtime 6.3）**已退休的装配**：内置 pi 槽位曾需要
    /// `[acp.agents.pi] driver = "pi" sessions_dir = …` 钉会话落点。
    ///
    /// own-sebas-agent 5.3 起 `driver = "pi"` 在解析期被 typed 拒绝，内置
    /// `sebas` 内核也不从 `[acp.agents.*]` 读会话目录。方法保留为空操作，
    /// 让 relay 5c 的验收套件（仍调用它）继续编译；调用点由 5c 清理。
    pub fn set_agent_pi_sessions_dir(&self, _sessions_dir: &str) {}

    /// （add-claude-model-slots 5.1）**已退休的装配**：`[acp.agents.<name>.models]`
    /// 是 claude 桥的档位表；通用 ACP agent 的模型面由 agent 自身的
    /// `configOptions` 广告，没有 config 侧映射键。
    ///
    /// 方法保留为空操作，让 `claude_slot_mapping_drives_session_menu_and_switch`
    /// 继续编译；该旅程的处置（删除/改写为 configOptions 反射）留给 relay 5b-2。
    pub fn set_agent_claude_models(&self, _entries: &[(&str, &str)], _default_slot: &str) {}

    /// fake-provider-upstream 3.1：spawn 一个**真 `sebas fake-provider` 子进程**
    /// （CARGO_BIN_EXE_sebas + 动词 + 随机端口 + journal 落在 sandbox 内），
    /// 解析 ready 行拿到实际地址；拆卸由 `kill_on_drop` + SandboxDir 的进程组
    /// 收割（[`kill_tree`]）负责。
    pub async fn spawn_fake_provider(&self, scenario: Option<&Path>) -> FakeUpstream {
        let log = self.path.join("fake-provider.log");
        let journal = self.path.join("fake-provider-journal.jsonl");
        let listen = "127.0.0.1:0".to_string();
        let journal_arg = forward_slash(&journal);
        let scenario_arg = scenario.map(forward_slash);
        let mut args: Vec<&str> = vec![
            "fake-provider",
            "--listen",
            &listen,
            "--journal",
            &journal_arg,
        ];
        if let Some(s) = &scenario_arg {
            args.push("--scenario");
            args.push(s);
        }
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap_or_else(|e| panic!("open log {}: {e}", log.display()));
        let log_err = log_file
            .try_clone()
            .unwrap_or_else(|e| panic!("clone log handle: {e}"));
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_sebas"));
        cmd.args(&args)
            .current_dir(&self.path)
            .envs(self.envs())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(log_err))
            .kill_on_drop(true);
        set_process_group(&mut cmd);
        let child = cmd
            .spawn()
            .unwrap_or_else(|e| panic!("spawn sebas fake-provider {args:?}: {e}"));
        self._dir
            .register_group_leader(child.id().expect("freshly spawned child has a pid"));
        let base_url = wait_fake_provider_addr(&log, &self.path).await;
        let port = base_url
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("unparseable fake-provider base url: {base_url}"));
        FakeUpstream {
            child,
            base_url,
            port,
            journal,
            log,
        }
    }
}

/// 一个运行中的 `sebas fake-provider` 子进程（fake-provider-upstream 3.1）。
/// `child` 保活（drop 即 kill_on_drop 拆卸）；`journal` 是离线断言透传行为的
/// 数据源（method/path/headers/body 逐行 NDJSON）。
pub struct FakeUpstream {
    pub child: tokio::process::Child,
    /// `http://127.0.0.1:<port>`（ready 行解析出的实际绑定地址）。
    pub base_url: String,
    pub port: u16,
    pub journal: PathBuf,
    pub log: PathBuf,
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("probe free port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// Poll until `probe` yields, with an explicit bound (spec: no unbounded
/// waits) and a diagnostic hint on timeout. The probe owns everything it
/// needs (capture clones, not borrows) so each poll is a fresh future.
pub async fn wait_for<T>(
    what: &str,
    timeout: Duration,
    log_hint: &Path,
    mut probe: impl FnMut() -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<T>> + Send>>,
) -> T {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(v) = probe().await {
            return v;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("timeout waiting for {what}; logs at {}", log_hint.display());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("http client")
}

async fn get_json(cli: &reqwest::Client, url: &str) -> Option<serde_json::Value> {
    cli.get(url).send().await.ok()?.json().await.ok()
}

/// GET /health on the sandbox webui; None while it is not serving yet.
pub async fn webui_healthy(cli: &reqwest::Client, sb: &Sandbox) -> Option<bool> {
    let body = cli
        .get(format!("{}/health", sb.webui_url()))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    Some(body.trim() == "ok")
}

/// `/api/summary` `reachability` object (None while webui is not serving).
pub async fn reachability(cli: &reqwest::Client, sb: &Sandbox) -> Option<serde_json::Value> {
    get_json(cli, &format!("{}/api/summary", sb.webui_url()))
        .await
        .and_then(|v| v.get("reachability").cloned())
}

/// Wait until the webui reports the core channel reachable.
pub async fn wait_reachable(cli: &reqwest::Client, sb: &Sandbox) {
    let cli = cli.clone();
    let url = format!("{}/api/summary", sb.webui_url());
    let hint = sb.path.clone();
    wait_for(
        "core reachability ok",
        Duration::from_secs(30),
        &hint,
        move || {
            let cli = cli.clone();
            let url = url.clone();
            Box::pin(async move {
                get_json(&cli, &url)
                    .await
                    .and_then(|v| v.get("reachability").cloned())
                    .filter(|r| r["ok"].as_bool() == Some(true))
            })
        },
    )
    .await;
}

pub async fn wait_fake_provider_addr(log: &Path, hint: &Path) -> String {
    let log_path = log.to_path_buf();
    let hint = hint.to_path_buf();
    wait_for(
        "fake-provider addr in log",
        Duration::from_secs(15),
        &hint,
        move || {
            let log_path = log_path.clone();
            Box::pin(async move {
                let log = std::fs::read_to_string(&log_path).ok()?;
                for line in log.lines().rev() {
                    let line = strip_ansi(line);
                    let marker = "fake-provider listening addr=";
                    let idx = line.find(marker)?;
                    let addr = line[idx + marker.len()..].split_whitespace().next()?;
                    if addr.parse::<std::net::SocketAddr>().is_ok() {
                        return Some(format!("http://{addr}"));
                    }
                }
                None
            })
        },
    )
    .await
}

/// Remove ANSI SGR escape sequences (`ESC [ … m`) a tracing subscriber may
/// have written into log files.
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Skip until the terminating 'm' of the SGR sequence.
            for f in chars.by_ref() {
                if f == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 沙箱场景项目：把沙箱目录注册为项目并返回它的稳定 id（幂等——已在册就
/// 复用）。
///
/// 「会话必须从属于项目」：`POST /api/sessions` 的 `project_id` 必填，任何
/// 经 WebUI 建立的会话都要有一个已注册的项目；沙箱把 workspace root 钉在
/// 沙箱目录，所以注册它必定界内。所有 e2e / 验收旅程的创建都经这里取目标。
pub async fn scene_project_id(cli: &reqwest::Client, sb: &Sandbox) -> String {
    let path = forward_slash(&sb.path);
    // 沙箱目录可能以符号链接形态存在（路径超限时的短链接），注册表落的是
    // 服务端规范化后的路径——比对与注册都用规范化形态，避免同目录两个字符串。
    let canonical = |p: &std::path::Path| -> String {
        forward_slash(&std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
    };
    let path = {
        let c = canonical(&sb.path);
        if c.is_empty() { path } else { c }
    };
    let projects_url = format!("{}/api/projects", sb.webui_url());
    let (status, body) = post_json(cli, &projects_url, serde_json::json!({ "path": path }))
        .await
        .unwrap_or_else(|e| panic!("register scene project: {e}"));
    if status == 201 {
        return body["id"].as_str().expect("project id").to_string();
    }
    // 409 = 已在册（或注册竞态，或测试自己注册过同一目录）：从列表取回既有 id。
    let list = get_json(cli, &projects_url)
        .await
        .unwrap_or_else(|| panic!("list projects after HTTP {status}: {body}"));
    list["projects"]
        .as_array()
        .expect("projects array")
        .iter()
        .find(|p| {
            p["path"]
                .as_str()
                .map(|registered| canonical(std::path::Path::new(registered)) == path)
                .unwrap_or(false)
        })
        .and_then(|p| p["id"].as_str())
        .unwrap_or_else(|| panic!("scene project missing from list: {list}"))
        .to_string()
}

/// POST a JSON body, return (status, body). Err on transport failure.
pub async fn post_json(
    cli: &reqwest::Client,
    url: &str,
    body: serde_json::Value,
) -> Result<(u16, serde_json::Value), String> {
    let resp = cli
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("POST {url}: {e}"))?;
    let status = resp.status().as_u16();
    let json = resp
        .json()
        .await
        .map_err(|e| format!("body of {url}: {e}"))?;
    Ok((status, json))
}

// ---- 本地假上游（anthropic 协议应答）------------------------------------------------

/// Spawn a local stub upstream answering any request with a fixed
/// anthropic-style message, recording the model it was asked for. Binds
/// 127.0.0.1 on a probed free port and returns it — no external traffic.
/// Shared by the acceptance journeys and the process-level e2e suite.
pub async fn spawn_stub_upstream(asked_model: Arc<tokio::sync::Mutex<Option<String>>>) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stub upstream");
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                continue;
            };
            let asked = asked_model.clone();
            tokio::spawn(async move {
                // Read until end of headers, then exactly content-length bytes.
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 8192];
                let header_end = loop {
                    if buf.len() >= chunk.len() * 4 {
                        return; // runaway request; drop
                    }
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                        // ensure full body arrived too
                        let headers = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0);
                        if buf.len() >= pos + 4 + len {
                            break pos + 4 + len;
                        }
                    }
                };
                let text = String::from_utf8_lossy(&buf[..header_end]);
                if let Some(model_key) = find_json_string(&text, "\"model\":\"") {
                    *asked.lock().await = Some(model_key);
                }
                let body = r#"{"id":"msg_stub","type":"message","role":"assistant","model":"stub-model","content":[{"type":"text","text":"stub reply"}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    port
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Title-call stub upstream（add-agent-settings-and-session-titles 6.3 e2e）：
/// answer any POST with a fixed Anthropic-shaped message whose text is
/// `title_text`. The answer is HELD until `release` exists on disk (tests
/// create it) — a deterministic in-flight window: the turn completes, operator
/// labels land, all while the title call is still pending. Every request's
/// request line, headers and body are appended as one NDJSON line to
/// `journal` — assertions on the outbound title call (model, prompt,
/// credentials) read it offline (written on request arrival, before the wait).
/// Binds 127.0.0.1 on a probed free port; no external traffic.
pub async fn spawn_title_stub_upstream(
    title_text: &str,
    release: PathBuf,
    journal: PathBuf,
) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind title stub upstream");
    let port = listener.local_addr().unwrap().port();
    let title_text = title_text.to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                continue;
            };
            let title_text = title_text.clone();
            let release = release.clone();
            let journal = journal.clone();
            tokio::spawn(async move {
                // Read until end of headers, then exactly content-length bytes
                // (same discipline as spawn_stub_upstream).
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 8192];
                let header_end = loop {
                    if buf.len() >= chunk.len() * 4 {
                        return;
                    }
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0);
                        if buf.len() >= pos + 4 + len {
                            break pos + 4 + len;
                        }
                    }
                };
                // NDJSON: request line, flattened headers, body (all inbound
                // evidence in one line, written while the call is in flight).
                let raw = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let request_line = raw.lines().next().unwrap_or_default().to_string();
                let (headers, body_start) = match raw.find('{') {
                    Some(pos) => (raw[..pos].replace("\r\n", " "), pos),
                    None => (String::new(), raw.len()),
                };
                let body = raw[body_start..].trim().to_string();
                {
                    use std::io::Write as _;
                    let mut f = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&journal)
                        .expect("open title journal");
                    writeln!(f, "{request_line}\t{headers}\t{body}").expect("append title journal");
                }
                // Hold the answer until the test releases it.
                while !release.exists() {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                // Multi-line title text exercises the one-line sanitize end to
                // end; leading/trailing blanks exercise the trim. serde_json
                // builds the body so the embedded newlines stay ESCAPED (a raw
                // control char would make the response unparseable — the real
                // wire always carries escaped JSON).
                let body = serde_json::json!({
                    "id": "msg_title",
                    "type": "message",
                    "role": "assistant",
                    "model": "stub-model",
                    "content": [{"type": "text", "text": title_text}],
                    "stop_reason": "end_turn",
                    "stop_sequence": null,
                    "usage": {"input_tokens": 1, "output_tokens": 1},
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    port
}

/// Crude extractor for the first `"model":"…"` value in a JSON body —
/// enough for the stub's recording purposes.
fn find_json_string(text: &str, key_prefix: &str) -> Option<String> {
    let start = text.find(key_prefix)? + key_prefix.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

// ---- 流式假上游 + /ws 客户端（fix-webui-streaming-liveness 6.1/6.2/6.3）----

/// Spawn a local stub upstream that answers any request with an Anthropic
/// SSE stream carrying the given text deltas, `spacing_ms` apart, then the
/// closing stop/end_turn/stop events. Binds 127.0.0.1 on a probed free port
/// and returns it — no external traffic.
///
/// This is the upstream for the native-kernel streaming e2e: the kernel's
/// `AnthropicMessagesClient` posts `{stream:true}` to `{base}/v1/messages`
/// and turns each `content_block_delta` into a `StreamEvent::TextDelta`, so
/// spacing the deltas in time is what makes the downstream pump land them
/// (and broadcast them) one by one.
pub async fn spawn_sse_stub_upstream(chunks: &[&str], spacing_ms: u64) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind sse stub upstream");
    let port = listener.local_addr().unwrap().port();
    let chunks: Vec<String> = chunks.iter().map(|s| s.to_string()).collect();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                continue;
            };
            let chunks = chunks.clone();
            tokio::spawn(async move {
                // Read the request to its end (headers + content-length body),
                // same discipline as spawn_stub_upstream.
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0);
                        if buf.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                let frame = |json: String| format!("event: anthropic\ndata: {json}\n\n");
                let _ = sock
                    .write_all(
                        frame(
                            serde_json::json!({"type":"message_start","message":{"id":"msg_sse_stub","type":"message","role":"assistant","model":"stub-model","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":0}}})
                                .to_string(),
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = sock
                    .write_all(
                        frame(
                            serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})
                                .to_string(),
                        )
                        .as_bytes(),
                    )
                    .await;
                for text in &chunks {
                    tokio::time::sleep(Duration::from_millis(spacing_ms)).await;
                    let _ = sock
                        .write_all(
                            frame(
                                serde_json::json!({
                                    "type":"content_block_delta","index":0,
                                    "delta":{"type":"text_delta","text":text}
                                })
                                .to_string(),
                            )
                            .as_bytes(),
                        )
                        .await;
                }
                let _ = sock
                    .write_all(
                        frame(
                            serde_json::json!({"type":"content_block_stop","index":0}).to_string(),
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = sock
                    .write_all(
                        frame(
                            serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":1}})
                                .to_string(),
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = sock
                    .write_all(
                        frame(serde_json::json!({"type":"message_stop"}).to_string()).as_bytes(),
                    )
                    .await;
                let _ = sock.shutdown().await;
            });
        }
    });
    port
}

/// A live WebUI `/ws` connection (process-level e2e). The stream auto-answers
/// protocol pings while being read; drop it to disconnect.
pub type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Connect to the WebUI WebSocket endpoint (`http://…` base is rewritten to
/// `ws://` and `/ws` appended).
pub async fn ws_connect(base: &str) -> WsStream {
    let url = format!("{}/ws", base.replacen("http://", "ws://", 1));
    let (stream, _) = tokio_tungstenite::connect_async(url)
        .await
        .expect("ws connect");
    stream
}

/// Next JSON frame from the socket (text payloads only; control frames are
/// skipped). Hard timeout so a bug surfaces as a failure, not a hang.
pub async fn next_ws_frame(
    ws: &mut (
             impl futures_util::StreamExt<
        Item = Result<
            tokio_tungstenite::tungstenite::Message,
            tokio_tungstenite::tungstenite::Error,
        >,
    > + Unpin
         ),
) -> serde_json::Value {
    let msg = tokio::time::timeout(Duration::from_secs(15), ws.next())
        .await
        .expect("timed out waiting for a ws frame")
        .expect("websocket stream ended")
        .expect("websocket error");
    match msg {
        tokio_tungstenite::tungstenite::Message::Text(text) => {
            serde_json::from_str(&text).expect("ws frame must be envelope JSON")
        }
        _ => Box::pin(next_ws_frame(ws)).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_unique_paths_and_cleans_up() {
        let a = TestDir::new("self", "alpha");
        let b = TestDir::new("self", "beta");
        assert_ne!(
            a.path(),
            b.path(),
            "unique stamps must produce distinct paths"
        );
        assert!(a.path().exists());
        assert!(b.path().exists());
        let pa = a.path().to_path_buf();
        let pb = b.path().to_path_buf();
        drop(a);
        drop(b);
        assert!(!pa.exists(), "alpha dir must be removed on drop");
        assert!(!pb.exists(), "beta dir must be removed on drop");
    }

    #[test]
    fn keep_survives_drop() {
        let mut d = TestDir::new("self", "keep");
        d.keep();
        let p = d.path().to_path_buf();
        drop(d);
        assert!(p.exists(), "keep() must prevent cleanup");
        // Tidy up so the test itself is hermetic.
        std::fs::remove_dir_all(&p).unwrap();
    }

    #[test]
    fn enable_fake_provider_patches_config() {
        // fake-provider-upstream 3.2：模板追加 `[provider.fake]`（哑 key + 指向
        // fake 的 base_url + 场景模型列表）；既有段不动。
        let sb = Sandbox::new("self", "fake-provider-patch");
        let before = std::fs::read_to_string(&sb.config_path).expect("base config");
        sb.enable_fake_provider("http://127.0.0.1:12345");
        let after = std::fs::read_to_string(&sb.config_path).expect("patched config");

        assert!(after.starts_with(&before), "既有配置只能追加，不能改写");
        assert!(after.contains("[provider.fake]"));
        assert!(after.contains("api_key = \"sk-fake-upstream-dummy\""));
        assert!(after.contains("base_url_anthropic = \"http://127.0.0.1:12345\""));
        assert!(after.contains("\"test/tool-use\""));
        assert_eq!(
            after.matches("[provider.fake]").count(),
            1,
            "stanza must appear exactly once"
        );
    }

    #[test]
    fn base_config_is_single_process_and_isolated() {
        // lean-workbench-phase1 D10：模板只钉单进程需要的边界——config 里不再
        // 有 `[service.core]` channel / `[router]` listen、也没有通道密钥。
        let sb = Sandbox::new("self", "single-process-config");
        let cfg = std::fs::read_to_string(&sb.config_path).expect("config");
        for needed in [
            "[acp.agents.claude]",
            "[media]",
            "[workspace]",
            "[skills]",
            "[service.webui]",
        ] {
            assert!(cfg.contains(needed), "config must carry {needed}: {cfg}");
        }
        for retired in ["[service.core]", "[router]", "[node_link]", "[watchdog"] {
            assert!(
                !cfg.contains(retired),
                "single-process config must not carry {retired}: {cfg}"
            );
        }
    }

    #[test]
    fn set_agent_claude_path_rewrites_only_that_section() {
        // fake-provider-upstream 3.5：外部执行体取代桩，同段的 driver 保留，
        // 树里不留 fake-acp-agent 路径。
        let sb = Sandbox::new("self", "claude-path");
        sb.set_agent_claude_path("/opt/bin/claude");
        let cfg = std::fs::read_to_string(&sb.config_path).expect("config");
        assert!(cfg.contains("[acp.agents.claude]"));
        assert!(cfg.contains("command = [\"/opt/bin/claude\"]"));
        assert!(
            !cfg.contains("fake-acp-agent"),
            "the stub path must be gone: {cfg}"
        );
        assert!(cfg.contains("driver = \"acp\""));
    }

    #[test]
    fn append_acp_args_grows_the_command_array() {
        // own-sebas-agent 6.2：桩的旗标进 `command` 数组（不再是 `args`）。
        let sb = Sandbox::new("self", "append-acp-args");
        sb.slow_fake_agent(800);
        sb.append_acp_args(&["--journal", "/tmp/j.jsonl"]);
        let cfg = std::fs::read_to_string(&sb.config_path).expect("config");
        assert!(
            cfg.contains("command = [\"")
                && cfg.contains("\"--slow-ms\", \"800\", \"--journal\", \"/tmp/j.jsonl\"]"),
            "flags must append to the command array in order: {cfg}"
        );
        assert!(!cfg.contains("args ="), "the retired `args` key must not appear: {cfg}");
    }

    #[test]
    fn path_lives_under_target_tests() {
        let d = TestDir::new("self", "layout");
        let path = d.path();
        assert!(
            path.components().any(|c| c.as_os_str() == "tests"),
            "TestDir path must include a `tests/` segment under target/: {}",
            path.display()
        );
        assert!(
            path.to_string_lossy().contains("target"),
            "TestDir path must be under `target/`: {}",
            path.display()
        );
    }
}
