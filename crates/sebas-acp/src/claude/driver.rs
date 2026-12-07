//! Engine adapter: drives a real `claude` CLI via `cc-agent-sdk`
//! (stream-json + control protocol) and surfaces the unchanged
//! `DriverEvent`/`DriverCommand` vocabulary the router consumes.
//!
//! Post-ACP design (see openspec/specs/acp-driver/spec.md; rationale in
//! docs/design-history.md ADR-1):
//! - One `ClaudeClient` per sebas session; the sebas routing id IS the claude
//!   conversation id. Fresh spawns mint a uuid and pass `--session-id`;
//!   resume passes ONLY `--resume <id>` — the real CLI rejects
//!   `--session-id` combined with `--resume`/`--continue` unless
//!   `--fork-session` is also given (and forking would change the id).
//! - Permissions ride the PreToolUse hook callback (process-internal,
//!   control-request correlated — no socket/hook-script/positional pairing).
//! - `/cancel` = `interrupt()` + respawn-with-resume: the CLI is unusable
//!   after an interrupt (spike §S6), so we transparently reconnect with
//!   `resume` to keep D4 semantics ("cancel the turn, keep the session").
//! - `setting_sources = Some(vec![])` hermetically isolates the child from
//!   the host user's settings/hooks (spike §8b).

use crate::claude::session::{
    DriverCommand, DriverEvent, AvailableCommand, Decision, ResponderSlot, TurnUsage,
};
use crate::session::AcpModelInfo;
use claude_agent_sdk::{
    ClaudeAgentOptions, ClaudeClient, ContentBlock, HookCallback, HookEvent, HookInput,
    HookJsonOutput, HookMatcher, HookSpecificOutput, Message, PreToolUseHookSpecificOutput,
    SyncHookJsonOutput,
};
use futures::{FutureExt, StreamExt};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, mpsc, oneshot};

/// （permission-mode-auto-gate 1.1）驱动主循环与 PreToolUse hook 回调共享的
/// 「当前生效 permission mode」单元。`PermissionMode: Copy`，`std::sync::Mutex`
/// 足够（临界区只做一次拷贝，绝不跨 await 持锁）；与 stderr_tail 同款惯例。
type SharedPermissionMode = Arc<std::sync::Mutex<claude_agent_sdk::PermissionMode>>;

/// 读取共享 mode 单元的当前值（poisoning 不致命——沿用 stderr_tail 的
/// `unwrap_or_else` 惯例）。
fn load_mode(cell: &SharedPermissionMode) -> claude_agent_sdk::PermissionMode {
    *cell.lock().unwrap_or_else(|p| p.into_inner())
}

/// bypass 档判定：控制面 `allow`/`auto` 都映射为 CLI `bypassPermissions`，
/// hook 门控据此直接放行（ask=Default / edit=AcceptEdits 维持请求流）。
fn is_bypass_tier(mode: claude_agent_sdk::PermissionMode) -> bool {
    matches!(mode, claude_agent_sdk::PermissionMode::BypassPermissions)
}

/// Everything needed to establish one claude-backed session.
pub struct ConnectConfig {
    pub claude_path: String,
    pub claude_args: Vec<String>,
    pub work_dir: Option<String>,
    /// Additional env vars merged into the child process's environment on
    /// top of the OS-given env. Used by sebas to inject provider-driven
    /// keys (`ANTHROPIC_BASE_URL`, `OPENAI_API_KEY`, etc.) at spawn time
    /// (bead sebas-63f.8). Empty when no override applies (Off mode).
    pub extra_env: Vec<(String, String)>,
    /// The sebas routing id (uuid minted by the manager; also becomes the
    /// claude conversation id via `--session-id`).
    pub session_id: String,
    /// True → `options.resume = session_id` (lazy respawn / post-cancel heal).
    pub resume: bool,
    /// （add-agent-mode-selection）spawn 后生效的权限模式（SDK 把它渲染成
    /// 子进程 argv 的 `--permission-mode`）。`None` = 从 `claude_args` 里的
    /// `--permission-mode` 读取（dispatch 放在那里的启动值），两边都没有
    /// 就是 CLI 默认。post-cancel respawn 传当前值，运行时切换过的模式
    /// 在重生后不回退。
    pub permission_mode: Option<claude_agent_sdk::PermissionMode>,
    /// （workbench-composer-input-polish 2.1）模型别名表：`[acp.agents.<name>]
    /// models` 的覆盖值（各 claude agent 实例各自的表）。空 = 内置别名表。
    /// 握手成功时拼装 `AcpModelInfo.options` 上报（D4）。
    pub models: Vec<String>,
    pub startup_timeout: Duration,
    pub evt_tx: mpsc::Sender<DriverEvent>,
    pub pending_perms: Arc<Mutex<HashMap<String, ResponderSlot>>>,
    /// Set when the driver itself emits a terminal Error, so the manager's
    /// wrapper doesn't synthesize a second one ("agent process exited").
    pub terminal_sent: Arc<std::sync::atomic::AtomicBool>,
}

pub struct CcDriver {
    client: ClaudeClient,
    session_id: String,
    cfg: DriverCfg,
    extra_env: Vec<(String, String)>,
    evt_tx: mpsc::Sender<DriverEvent>,
    pending_perms: Arc<Mutex<HashMap<String, ResponderSlot>>>,
    /// （workbench-composer-input-polish D4）模型别名表（配置覆盖或内置）。
    /// `SetModel` 的可选词汇与 `AcpModelInfo.options` 的唯一出处。
    models: Vec<String>,
    /// （workbench-composer-input-polish D5）最近观察到的当前模型：来自
    /// 携带 model 名的 wire 帧（system session_start/init 帧优先、assistant
    /// 帧兜底）与 SetModel 成功后的乐观写入共用同一单元。帧观察值与乐观值
    /// 不一致时发 `ModelChanged` 纠偏——SDK `set_model` 无失败回执，agent
    /// 不认识的 id 表现为「后续帧仍是旧 model」，观察值覆盖即自然纠偏。
    observed_model: Option<String>,
    /// tool_use_id → tool_name, so User(tool_result) frames can emit ToolEnd
    /// with the tool name (the frames themselves only carry the id).
    tool_names: HashMap<String, String>,
    terminal_sent: Arc<std::sync::atomic::AtomicBool>,
    /// Capped tail of the child's stderr, appended to terminal errors so a
    /// crash usually carries its own explanation (the SDK pipes stderr but
    /// drops it unless a callback is installed).
    stderr_tail: Arc<std::sync::Mutex<String>>,
    /// Hang detection (sebas-9pz ①): `Instant` of the last activity
    /// (any `Ok` message on the stream, or a permission request hand-off).
    /// When the child produces nothing for `HANG_TIMEOUT`, the driver
    /// escalates: interrupt() ×3 → disconnect (≈SIGTERM) → 5s → drop
    /// (≈SIGKILL). Tied to openspec/specs/acp-driver/spec.md "5min 无任何 notification".
    last_activity: tokio::time::Instant,
    /// Escalation stage: 0..=3 interrupts already sent for the current hang.
    hang_stage: u8,
    /// True while a PreToolUse permission prompt is parked awaiting the
    /// user's click (openspec/specs/acp-driver/spec.md: permission wait is "永不超时"). Hang
    /// detection is suspended while this is set, otherwise a slow user
    /// click would look exactly like a hung child.
    waiting_permission: Arc<std::sync::atomic::AtomicBool>,
    /// True while a turn is in progress (between CreateSession/ContinueSession
    /// and the matching Message::Result). Hang detection only fires when
    /// a turn is active — otherwise the child is idle (waiting for the next
    /// prompt) and must not be killed.
    turn_active: bool,
    /// （fix-webui-approval-restore-and-session-identity 6.2）MessageParse
    /// 告警降噪标记：同一会话连续 parse 失败只告警一次，收到合法消息即复位。
    parse_warn_shown: bool,
    /// （add-agent-mode-selection）当前生效的权限模式：spawn 时来自
    /// `--permission-mode` argv（或 ConnectConfig 覆盖），运行时切换成功后
    /// 更新。存活探针发这个值（不能发硬编码 Default——那会把操作者设置的
    /// 模式每秒覆盖回默认）。
    /// （permission-mode-auto-gate 1.1）Arc 共享单元：PreToolUse hook 回调
    /// 每次咨询最前置读取同一份值——bypass 档直接放行，SetMode 更新后下一
    /// 次咨询即时生效（无需 respawn）。
    permission_mode: SharedPermissionMode,
}

/// Why a connect attempt failed. `ResumeRejected` is carved out so the
/// manager can transparently fall back to a fresh session (sebas-dk8.4)
/// instead of surfacing a raw spawn error for a very expected case
/// (daemon restart after claude's session files were cleaned).
#[derive(Debug)]
pub enum ConnectError {
    /// claude rejected `resume` — the conversation id is unknown to it
    /// (its stderr said "No conversation found").
    ResumeRejected,
    Other(anyhow::Error),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ResumeRejected => write!(f, "claude rejected resume: conversation not found"),
            Self::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for ConnectError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ResumeRejected => None,
            Self::Other(e) => Some(e.as_ref()),
        }
    }
}

/// The parts of ConnectConfig needed again for a respawn (post-cancel).
struct DriverCfg {
    claude_path: String,
    claude_args: Vec<String>,
    work_dir: Option<String>,
    startup_timeout: Duration,
}

/// Assemble the SDK launch options (fix-webui-streaming-liveness 1.1, D1).
/// Pure so the launch contract is unit-pinnable: `include_partial_messages:
/// true` makes the SDK pass `--include-partial-messages` on the child
/// command line (cc-agent-sdk `subprocess.rs` maps the flag 1:1), which is
/// what makes the CLI emit `stream_event` frames — the raw material
/// `map_message` turns into token-level deltas (1.2).
#[allow(clippy::too_many_arguments)]
fn claude_launch_options(
    claude_path: String,
    work_dir: Option<String>,
    hooks: HashMap<HookEvent, Vec<HookMatcher>>,
    env: HashMap<String, String>,
    extra_args: HashMap<String, Option<String>>,
    resume: bool,
    session_id: String,
    stderr_callback: Arc<dyn Fn(String) + Send + Sync>,
) -> ClaudeAgentOptions {
    // Windows：npm 全局安装的 claude 是「无扩展名 sh 脚本 + .cmd 包装」，
    // SDK 侧 Command::new 对裸名字只找 .exe——先解析成可 spawn 的形态。
    let claude_path = crate::resolve_windows_executable(&claude_path);
    ClaudeAgentOptions {
        cli_path: Some(claude_path.into()),
        cwd: work_dir.map(Into::into),
        hooks: Some(hooks),
        env,
        extra_args,
        resume: if resume { Some(session_id) } else { None },
        // Hermetic: never load the host user's settings/hooks (spike §8b).
        setting_sources: Some(vec![]),
        stderr_callback: Some(stderr_callback),
        // Token-level partials ON: the driver maps `Message::StreamEvent`
        // into TextDelta/ThinkingDelta (see map_message). Text/thinking
        // blocks on the *final* Assistant frame are skipped there, so the
        // pair produces each chunk exactly once.
        include_partial_messages: true,
        ..Default::default()
    }
}

impl CcDriver {
    /// Spawn the claude child and complete the SDK initialize handshake.
    /// On timeout the client is dropped, which SIGKILLs the child
    /// (`SubprocessTransport::drop` → `start_kill`).
    ///
    /// Resume rejection (sebas-dk8.4): the SDK awaits the initialize
    /// control-response forever even when the child already exited (pending
    /// control oneshots are never errored on stdout EOF), so a rejected
    /// `resume` would otherwise hang until `startup_timeout`. We race the
    /// handshake against the child's stderr: the moment claude prints
    /// "No conversation found" we return `ConnectError::ResumeRejected` —
    /// fast and exact (fresh spawns never print that line).
    pub async fn connect(cfg: ConnectConfig) -> Result<Self, ConnectError> {
        let ConnectConfig {
            claude_path,
            claude_args,
            work_dir,
            extra_env,
            session_id,
            resume,
            permission_mode,
            models,
            startup_timeout,
            evt_tx,
            pending_perms,
            terminal_sent,
        } = cfg;

        // （workbench-composer-input-polish D4）别名表：配置覆盖 > 内置。空
        // 配置表回退内置（config 层已做同样归一，这里是驱动侧的最后防线）。
        let models = if models.is_empty() {
            builtin_claude_models()
        } else {
            models
        };

        // （add-agent-mode-selection）权限模式的单一出处：显式覆盖（post-cancel
        // respawn 携带的运行时值）> argv 里的 `--permission-mode`（dispatch 的
        // 启动值）> CLI 默认。显式覆盖时先从 argv 里摘掉旧 flag，避免双重
        // `--permission-mode`；再以 extra_args 形式回写（SDK 按字典渲染成
        // `--permission-mode <v>`，真 CLI 与 fake-claude 都认）。
        let requested_mode = permission_mode.or_else(|| parse_permission_mode_arg(&claude_args));
        let mut claude_args = claude_args;
        if permission_mode.is_some() {
            claude_args = strip_permission_mode_arg(&claude_args);
        }
        let mut extra_args = args_to_extra_args(&claude_args);
        if let Some(mode) = requested_mode {
            extra_args.insert(
                "permission-mode".into(),
                Some(permission_mode_flag(mode).to_string()),
            );
        }
        // Only fresh spawns may pin the conversation id: the real CLI
        // rejects `--session-id` together with `--resume`/`--continue`
        // unless `--fork-session` is also specified (and forking would
        // change the id we route by). On resume the conversation keeps its
        // existing id, which IS our `session_id`.
        if !resume {
            extra_args.insert("session-id".into(), Some(session_id.clone()));
        }

        // Provider-driven env (sebas-63f.8): injected into the child so
        // claude hits the resolved upstream URL/token rather than the OS env.
        let env_map: std::collections::HashMap<String, String> =
            extra_env.iter().cloned().collect();

        let waiting_permission = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // （permission-mode-auto-gate 1.1）mode 共享单元：初值 = spawn 生效值
        // （显式覆盖 > argv `--permission-mode` > CLI 默认）。hook 回调与驱动
        // 主循环（SetMode / 存活探针 / respawn）共同持有同一份 Arc。
        let shared_mode: SharedPermissionMode = Arc::new(std::sync::Mutex::new(
            requested_mode.unwrap_or(claude_agent_sdk::PermissionMode::Default),
        ));
        let cb = permission_hook(
            session_id.clone(),
            evt_tx.clone(),
            pending_perms.clone(),
            waiting_permission.clone(),
            shared_mode.clone(),
        );
        let mut hooks: HashMap<HookEvent, Vec<HookMatcher>> = HashMap::new();
        hooks.insert(
            HookEvent::PreToolUse,
            vec![HookMatcher::builder().hooks(vec![cb]).build()],
        );

        // Capture child stderr (capped) for diagnostics + resume rejection.
        let stderr_tail: Arc<std::sync::Mutex<String>> =
            Arc::new(std::sync::Mutex::new(String::new()));
        let resume_rejected = Arc::new(tokio::sync::Notify::new());
        let stderr_cb = {
            let tail = stderr_tail.clone();
            let rejected = resume_rejected.clone();
            Arc::new(move |line: String| {
                if line.contains("No conversation found") {
                    rejected.notify_one();
                }
                tracing::debug!(stderr = %line.trim_end(), "claude child");
                let mut b = tail.lock().unwrap_or_else(|p| p.into_inner());
                const CAP: usize = 4096;
                if b.len() + line.len() > CAP {
                    // Drop the oldest bytes, landing on a char boundary; a
                    // single oversized line simply empties the buffer first.
                    let mut from = b.len().saturating_sub(CAP.saturating_sub(line.len()));
                    while from < b.len() && !b.is_char_boundary(from) {
                        from += 1;
                    }
                    b.drain(..from);
                }
                b.push_str(&line);
            }) as Arc<dyn Fn(String) + Send + Sync>
        };

        let options = claude_launch_options(
            claude_path.clone(),
            work_dir.clone(),
            hooks,
            env_map,
            extra_args,
            resume,
            session_id.clone(),
            stderr_cb,
        );

        let mut client = ClaudeClient::new(options);
        let res = {
            // Scoped: the pinned connect future borrows &mut client; it
            // must drop at block end so `client` can move into Self below.
            let connect = client.connect();
            tokio::pin!(connect);
            tokio::select! {
                r = tokio::time::timeout(startup_timeout, &mut connect) => r,
                // Armed only for resume attempts (fresh spawns never print
                // the line). `Notify` holds one permit, so a line printed
                // before we get here still resolves immediately.
                _ = resume_rejected.notified(), if resume => {
                    return Err(ConnectError::ResumeRejected);
                }
            }
        };
        match res {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                return Err(ConnectError::Other(anyhow::anyhow!(
                    "{e:#}{}",
                    stderr_suffix(&stderr_tail)
                )));
            }
            Err(_) => {
                return Err(ConnectError::Other(anyhow::anyhow!(
                    "acp session start timed out after {:?}{}",
                    startup_timeout,
                    stderr_suffix(&stderr_tail)
                )));
            }
        }

        // （session-slash-commands 1.2）初始化握手里的 `commands` 数组就是
        // agent 自广告的斜杠命令表：防御性映射（缺字段置空/缺 name 跳条）
        // 后发 `AvailableCommands`——事件通道有 256 缓冲，此刻消费方尚未
        // 泵事件也无妨。解析失败 = 空表 = 面板隐藏（诚实退化，不炸会话）。
        // claude 路径没有 `commands_changed` 回调（cc-agent-sdk 0.1.7 不
        // 暴露），重广告只在重连时发生（含 cancel 后的 resume 重生）——
        // 会话中途的命令表刷新是通用 ACP 路径独有（1.4 如实记录）。
        if let Some(info) = client.get_server_info().await {
            let commands = map_server_info_commands(&info);
            let _ = evt_tx
                .send(DriverEvent::AvailableCommands {
                    session_id: session_id.clone(),
                    commands,
                })
                .await;
        }

        // （workbench-composer-input-polish 2.2/D5）握手成功即拼装模型选择面：
        // options = 别名表（配置覆盖或内置），current = 观察值或 "default"。
        // 此刻 wire 帧尚未被本驱动泵过（观察从 run() 开始），观察值恒缺省，
        // current 落在 "default"；后续帧观察经 `ModelChanged` 覆盖纠偏（D5
        // 的自愈语义）。拼装落在 ClaudeDriver::spawn 组装 DriverHandle 处
        // （字段同模块可读：resolved 表在 `self.models`、观察在
        // `self.observed_model`）。

        Ok(Self {
            client,

            session_id,
            cfg: DriverCfg {
                claude_path,
                claude_args,
                work_dir,
                startup_timeout,
            },
            extra_env,
            evt_tx,
            pending_perms,
            models,
            observed_model: None,
            tool_names: HashMap::new(),
            parse_warn_shown: false,
            terminal_sent,
            stderr_tail,
            last_activity: tokio::time::Instant::now(),
            hang_stage: 0,
            waiting_permission,
            turn_active: false,
            permission_mode: shared_mode,
        })
    }

    /// The session read/command loop. Exits when the cancel oneshot fires
    /// (kill), the command channel closes (manager dropped the handle), a
    /// terminal error is emitted, or the watchdog declares the child dead.
    ///
    /// Watchdog (sebas-9pz substance): the SDK's reader ends silently on
    /// child stdout EOF — `receive_response` then pends forever (the channel
    /// never closes while the client lives), so a crashed/dead CLI is
    /// otherwise invisible. Once a second we send a harmless control request
    /// (`set_permission_mode(default)`, answered instantly by any live CLI);
    /// a transport error or 1.5s timeout means the child is gone or hung →
    /// terminal Error.
    pub async fn run(
        mut self,
        mut cmd_rx: mpsc::Receiver<DriverCommand>,
        mut cancel_rx: oneshot::Receiver<()>,
    ) {
        // Transient per-iteration select tag; not on a hot path, so the
        // large Message payload inside Msg is fine.
        #[allow(clippy::large_enum_variant)]
        enum Sel {
            Cmd(Option<DriverCommand>),
            Kill,
            Msg(Option<Result<Message, claude_agent_sdk::ClaudeError>>),
            Tick,
        }
        let mut watchdog = tokio::time::interval(Duration::from_secs(1));
        watchdog.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            // The stream borrows &self.client; it is dropped at the end of
            // this block so commands needing &mut self.client can run.
            // Buffered messages survive recreation (the SDK shares one
            // channel receiver behind an Arc).
            let sel = {
                let stream = self.client.receive_response();
                tokio::pin!(stream);
                tokio::select! {
                    biased;
                    _ = &mut cancel_rx => Sel::Kill,
                    cmd = cmd_rx.recv() => Sel::Cmd(cmd),
                    msg = stream.next() => Sel::Msg(msg),
                    _ = watchdog.tick() => Sel::Tick,
                }
            };
            match sel {
                Sel::Kill | Sel::Cmd(None) => break,
                Sel::Tick => {
                    // 当前权限模式是个无害 no-op，CLI 总是应答；任何失败/超时
                    // ⇒ 子进程没了。（add-agent-mode-selection：探针必须发
                    // 会话**当前**的模式——此前的硬编码 Default 会把操作者
                    // 通过 mode=allow/edit 设置的权限模式每秒覆盖回默认。）
                    let probe = self
                        .client
                        .set_permission_mode(load_mode(&self.permission_mode));
                    let dead = match tokio::time::timeout(Duration::from_millis(1500), probe).await
                    {
                        Ok(Ok(())) => false,
                        Ok(Err(_)) | Err(_) => true,
                    };
                    if dead {
                        self.terminal("agent process exited or hung (watchdog)")
                            .await;
                        return;
                    }

                    // Hang detection (sebas-9pz ①, openspec/specs/acp-driver/spec.md): the child is
                    // alive but silent for HANG_TIMEOUT. The SDK exposes no
                    // process handle, so SIGTERM/SIGKILL are approximated with
                    // the SDK's own escalation: interrupt() (cancel, ×3), then
                    // disconnect() (closes stdin ≈ SIGTERM), then a 5s grace
                    // before the driver returns — dropping `self.client`
                    // SIGKILLs the child (SubprocessTransport::drop).
                    // HANG_TIMEOUT defaults to openspec/specs/acp-driver/spec.md's 5min; tests override
                    // via SEBAS_HANG_TIMEOUT_SECS so a hang regression test
                    // doesn't have to sleep 5 minutes.
                    let hang_timeout = std::env::var("SEBAS_HANG_TIMEOUT_SECS")
                        .ok()
                        .and_then(|s| s.parse::<u64>().ok())
                        .map(Duration::from_secs)
                        .unwrap_or(Duration::from_secs(5 * 60));
                    const ESCALATE_GRACE: Duration = Duration::from_secs(2);
                    const SIGKILL_GRACE: Duration = Duration::from_secs(5);
                    const MAX_INTERRUPTS: u8 = 3;
                    // Permission wait suspends hang detection (openspec/specs/acp-driver/spec.md:
                    // "永不超时"). A slow user click must not look like a
                    // hung child.
                    let awaiting_user = self
                        .waiting_permission
                        .load(std::sync::atomic::Ordering::SeqCst);
                    if awaiting_user {
                        continue;
                    }
                    if self.last_activity.elapsed() > hang_timeout
                        && self.turn_active
                        && self.hang_stage < 3
                    {
                        self.hang_stage += 1;
                        tracing::warn!(
                            session_id = %self.session_id,
                            stage = self.hang_stage,
                            "agent silent for 5m; escalating (interrupt {}/{MAX_INTERRUPTS})",
                            self.hang_stage
                        );
                        // `interrupt()` kills the current turn; on a live-but-
                        // hung child it either wakes it (activity resumes, the
                        // next Msg resets last_activity) or errors (child gone
                        // → next probe trips `dead`).
                        let _ = self.client.interrupt().await;
                        tokio::time::sleep(ESCALATE_GRACE).await;
                        continue;
                    }
                    if self.hang_stage >= MAX_INTERRUPTS {
                        tracing::error!(
                            session_id = %self.session_id,
                            "agent unresponsive after 3 interrupts; force-restarting (SIGTERM→SIGKILL)"
                        );
                        // ≈SIGTERM: close the child's stdin and await exit.
                        let _ = self.client.disconnect().await;
                        tokio::time::sleep(SIGKILL_GRACE).await;
                        self.terminal("agent hung (no activity for 5m; 3 cancels failed)")
                            .await;
                        // Returning drops `self.client` → SubprocessTransport
                        // Drop → start_kill (≈SIGKILL) for any straggler.
                        return;
                    }
                }
                Sel::Cmd(Some(DriverCommand::Cancel { .. })) => {
                    if !self.handle_cancel().await {
                        return;
                    }
                }
                Sel::Cmd(Some(DriverCommand::CreateSession { prompt, .. }))
                | Sel::Cmd(Some(DriverCommand::ContinueSession { prompt, .. })) => {
                    self.turn_active = true;
                    if let Err(e) = self.client.query(prompt).await {
                        self.terminal(&format!("session/prompt failed: {e}")).await;
                        return;
                    }
                }
                Sel::Cmd(Some(DriverCommand::PermissionReply { .. })) => {
                    // Replies travel via the pending map (manager.send
                    // intercepts before the channel); never expected here.
                    tracing::debug!("ignoring unexpected PermissionReply on session channel");
                }
                Sel::Cmd(Some(DriverCommand::SetMode { mode, .. })) => {
                    // （add-agent-mode-selection）运行时权限模式切换：控制面
                    // 词汇 → SDK PermissionMode，经 control request 下发。
                    // 接受 → 更新当前模式 + ModeChanged；拒绝/失败 → 非终态
                    // Error（mode 不变、会话存活），与 SetModel 同一非致命
                    // 语义。
                    match control_mode_to_permission_mode(&mode) {
                        Some(target) => match self.client.set_permission_mode(target).await {
                            Ok(()) => {
                                // （permission-mode-auto-gate 1.1）写进与 hook
                                // 回调共享的同一单元：下一次 hook 咨询读到新值，
                                // bypass 档即静默放行（无 respawn）。
                                *self
                                    .permission_mode
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner()) = target;
                                let _ = self
                                    .evt_tx
                                    .send(DriverEvent::ModeChanged {
                                        session_id: self.session_id.clone(),
                                        mode: mode.clone(),
                                    })
                                    .await;
                            }
                            Err(e) => {
                                let _ = self
                                    .evt_tx
                                    .send(DriverEvent::Error {
                                        session_id: self.session_id.clone(),
                                        message: format!(
                                            "set mode {mode:?} 被拒绝或未送达（{e}），模式未变"
                                        ),
                                        terminal: false,
                                    })
                                    .await;
                            }
                        },
                        None => {
                            let _ = self
                                .evt_tx
                                .send(DriverEvent::Error {
                                    session_id: self.session_id.clone(),
                                    message: format!("未知 mode {mode:?}，模式未变"),
                                    terminal: false,
                                })
                                .await;
                        }
                    }
                }
                Sel::Cmd(Some(DriverCommand::SetModel { model_id, .. })) => {
                    // （workbench-composer-input-polish 2.3/D6）模型选择接线：
                    // 控制面词汇 → SDK `set_model`（control 协议），替换旧
                    // 「驱动不支持」拒绝分支。`"default"` 特判为 `None`（= 用
                    // CLI 默认模型）。SDK 无失败回执语义（control request 发
                    // 出即成功）：成功 → 乐观写 current 并发 `ModelChanged`，
                    // 后续 wire 帧观察覆盖纠偏（D5）；传输层失败 → 非终态
                    // Error（current 不变、会话存活，与 SetMode 同语义）。
                    let target = sdk_model_arg(&model_id);
                    match self.client.set_model(target).await {
                        Ok(()) => {
                            self.observed_model = Some(model_id.clone());
                            let _ = self
                                .evt_tx
                                .send(DriverEvent::ModelChanged {
                                    session_id: self.session_id.clone(),
                                    model_id,
                                })
                                .await;
                        }
                        Err(e) => {
                            let _ = self
                                .evt_tx
                                .send(DriverEvent::Error {
                                    session_id: self.session_id.clone(),
                                    message: format!(
                                        "set model {model_id:?} 未送达（{e}），{}",
                                        crate::MODEL_UNCHANGED_MARKER
                                    ),
                                    terminal: false,
                                })
                                .await;
                        }
                    }
                }
                Sel::Msg(Some(Ok(m))) => {
                    // Any real message from the child counts as activity:
                    // resets the hang timer and clears the escalation stage
                    // (sebas-9pz ①).
                    // （6.2）合法消息到达 = parse 失败序列结束，告警重新武装。
                    self.parse_warn_shown = false;
                    self.last_activity = tokio::time::Instant::now();
                    self.hang_stage = 0;
                    // Message::Result = turn finished (child will go silent
                    // until next prompt). Clear turn_active so hang detection
                    // doesn't mis-kill an idle-but-healthy child.
                    if matches!(&m, Message::Result(_)) {
                        self.turn_active = false;
                    }
                    for evt in map_message(&self.session_id, &mut self.tool_names, &m) {
                        let is_terminal = matches!(evt, DriverEvent::Error { terminal: true, .. });
                        if self.evt_tx.send(evt).await.is_err() || is_terminal {
                            return;
                        }
                    }
                    // （workbench-composer-input-polish 2.2/D5）current 观察：
                    // 携带 model 名的 wire 帧（system init/session_start 帧
                    // 优先、assistant 帧兜底）与共享 observed_model 单元比对，
                    // 变化即发 `ModelChanged`——引擎既有到达线把快照的
                    // current_model 覆盖成观察值（乐观切换错位在这里自愈，
                    // agent 拒绝切换时回退到旧 model 同理）。
                    if let Some(observed) = observed_model_from_frame(&m)
                        && self.observed_model.as_deref() != Some(observed.as_str())
                    {
                        self.observed_model = Some(observed.clone());
                        let evt = DriverEvent::ModelChanged {
                            session_id: self.session_id.clone(),
                            model_id: observed,
                        };
                        if self.evt_tx.send(evt).await.is_err() {
                            return;
                        }
                    }
                }
                Sel::Msg(Some(Err(e))) => {
                    // MessageParseError = unknown message type from CLI, not
                    // a real error. Log the raw data and continue instead of
                    // killing the session.
                    // （6.2）降噪：带 subtype/type 上下文；同一会话连续 parse
                    // 失败只告警一次（合法消息到达即复位）——生产噪音不再逐
                    // 帧刷屏（真实 CLI 的未知帧可能整流连发）。
                    if let claude_agent_sdk::ClaudeError::MessageParse(inner) = &e {
                        if let Some(warning) =
                            message_parse_warning(&mut self.parse_warn_shown, inner.data.as_ref())
                        {
                            match &inner.data {
                                Some(raw) => tracing::warn!(
                                    raw = %serde_json::to_string(raw).unwrap_or_default(),
                                    "{warning}"
                                ),
                                None => tracing::warn!("{warning}"),
                            }
                        }
                        continue;
                    }
                    self.terminal(&format!("claude stream error: {e}")).await;
                    return;
                }
                Sel::Msg(None) => return, // child stdout EOF — process exited
            }
        }
        let _ = self.client.disconnect().await;
    }

    /// D4 under the new engine: `interrupt()` kills the turn but leaves the
    /// CLI unusable (spike §S6), so after the error result lands we
    /// disconnect and transparently respawn with `resume` — the conversation
    /// survives and the next prompt works. Emits `Finished` (turn aborted
    /// cleanly) on success, terminal `Error` if the heal fails.
    /// Returns false when the loop must exit.
    async fn handle_cancel(&mut self) -> bool {
        if let Err(e) = self.client.interrupt().await {
            self.terminal(&format!("interrupt failed: {e}")).await;
            return false;
        }
        // Drain until the post-interrupt result frame (bounded; the fake
        // exits right after it, real CLI likewise).
        let drain = async {
            let stream = self.client.receive_response();
            tokio::pin!(stream);
            while let Some(item) = stream.next().await {
                match item {
                    Ok(Message::Result(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), drain).await;
        let _ = self.client.disconnect().await;

        let cfg = ConnectConfig {
            claude_path: self.cfg.claude_path.clone(),
            claude_args: self.cfg.claude_args.clone(),
            work_dir: self.cfg.work_dir.clone(),
            extra_env: self.extra_env.clone(),
            session_id: self.session_id.clone(),
            resume: true,
            // 运行时切换过的权限模式在重生后保持（覆盖 argv 里的启动值）。
            permission_mode: Some(load_mode(&self.permission_mode)),
            // 别名表随重生保持（同一会话的模型词汇不变）。
            models: self.models.clone(),
            startup_timeout: self.cfg.startup_timeout,
            evt_tx: self.evt_tx.clone(),
            pending_perms: self.pending_perms.clone(),
            terminal_sent: self.terminal_sent.clone(),
        };
        match Self::connect(cfg).await {
            Ok(fresh) => {
                *self = fresh;
                // Turn aborted; card goes ✅ and the queue may drain.
                let _ = self
                    .evt_tx
                    .send(DriverEvent::Finished {
                        session_id: self.session_id.clone(),
                    })
                    .await;
                true
            }
            Err(e) => {
                self.terminal(&format!("cancel respawn failed: {e}")).await;
                false
            }
        }
    }

    async fn terminal(&self, message: &str) {
        self.terminal_sent
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self
            .evt_tx
            .send(DriverEvent::Error {
                session_id: self.session_id.clone(),
                message: format!("{message}{}", stderr_suffix(&self.stderr_tail)),
                terminal: true,
            })
            .await;
    }
}

/// Render the captured child stderr as an error-message suffix ("" when
/// the child said nothing — e.g. a silent hang).
fn stderr_suffix(tail: &Arc<std::sync::Mutex<String>>) -> String {
    let b = tail.lock().unwrap_or_else(|p| p.into_inner());
    let t = b.trim();
    if t.is_empty() {
        String::new()
    } else {
        format!("; claude stderr: {t}")
    }
}

/// Build the PreToolUse hook callback that bridges a claude permission
/// prompt into `DriverEvent::PermissionRequest` and parks the decision oneshot.
/// The manager's `send(PermissionReply)` resolves the oneshot.
/// （permission-mode-auto-gate 1.1）回调最前置先查会话当前生效 mode
/// （`mode` 共享单元）：bypass 档（allow/auto）直接构造 allow 输出返回——
/// 不产生 PermissionRequest、不泊车、不发卡。本层在 driver 内，飞书与
/// webui 等 surface 共用同一驱动路径，天然跨面一致静默。
fn permission_hook(
    session_id: String,
    evt_tx: mpsc::Sender<DriverEvent>,
    pending: Arc<Mutex<HashMap<String, ResponderSlot>>>,
    waiting_permission: Arc<std::sync::atomic::AtomicBool>,
    mode: SharedPermissionMode,
) -> HookCallback {
    use std::sync::atomic::Ordering;
    // fix-webui-qa-round6 1.2：会话内单调序号——request_id 的唯一性锚。闭包
    // 每次会话连接构造一份（post-cancel respawn 换新驱动 = 新计数器，同一
    // 泊车链路不会跨代复用）。
    let hook_seq = Arc::new(std::sync::atomic::AtomicU64::new(0));
    Arc::new(move |input: HookInput, tool_use_id: Option<String>, _ctx| {
        let session_id = session_id.clone();
        let evt_tx = evt_tx.clone();
        let pending = pending.clone();
        let waiting = waiting_permission.clone();
        let mode = mode.clone();
        let hook_seq = hook_seq.clone();
        async move {
            let HookInput::PreToolUse(pre) = input else {
                return allow_output("non-PreToolUse hook passthrough");
            };
            // 门控最前置（design D1）：每次咨询先读共享 mode 单元。bypass 档
            // （allow/auto → BypassPermissions）直接放行——零请求、零泊车；
            // SetMode 成功即更新同一单元，下一次咨询即时生效（无需 respawn）。
            // 非 bypass 档（ask/edit）维持既有请求流。
            if is_bypass_tier(load_mode(&mode)) {
                return allow_output("allowed by session permission mode (bypass tier)");
            }
            // request_id 以 `claude:` 前缀命名空间化，与 agent-driver spec「request_id
            // as `<kind-slug>:<raw-id>`」一致，避免与通用 ACP 驱动的同名 raw id 在
            // 共享 perm_cards/待决映射里冲突。
            //
            // （fix-webui-qa-round6 1.2）raw_id 追加**会话内单调序号**：tool_use_id
            // 只在回合内唯一（同会话下一回合的 hook 完全可能复用同一 id——桩的
            // perm 场景每轮都是 "tc-1"）。复用的 id 会让第二回合的待批与第一回合
            // 的已决记录同 key：审批卡被已决墓碑压制、读模型虽登记但决策面永不
            // 渲染、回合永久 Waiting。序号让每次 hook 咨询都是独立的 request_id，
            // 决定仍严格按 request_id 配对（并行/乱序安全不变）。
            let raw_id = tool_use_id.unwrap_or_else(|| format!("req-{}", uuid::Uuid::new_v4()));
            let seq = hook_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let request_id = format!("claude:{raw_id}-{seq}");
            let (tx, rx) = oneshot::channel();
            pending.lock().await.insert(request_id.clone(), tx);
            // Suspend hang detection while the user decides (openspec/specs/acp-driver/spec.md:
            // permission wait never times out). Cleared on decision (or when
            // the oneshot drops — the Err arm below).
            waiting.store(true, Ordering::SeqCst);
            // Fire-and-forget: if the router is gone, deny (fail closed).
            let _ = evt_tx
                .send(DriverEvent::PermissionRequest {
                    session_id,
                    request_id,
                    tool_name: pre.tool_name,
                    args: pre.tool_input,
                })
                .await;
            let out = match rx.await {
                Ok(Decision::AllowOnce) | Ok(Decision::AllowSession) => {
                    allow_output("allowed by sebas user")
                }
                // claude CLI 的 hook 输出没有 escalate 等价物 → 降级为 allow_once
                // 并记日志（agent-driver spec：层间唯一的语义适配）。
                Ok(Decision::Escalate { reason }) => {
                    tracing::warn!(
                        %reason,
                        "claude driver has no escalate equivalent, falling back to allow_once"
                    );
                    allow_output("allowed by sebas user")
                }
                // 未知决定 fail closed 成拒绝（不静默当成放行）。
                Ok(Decision::Deny) | Ok(Decision::Unknown(_)) | Err(_) => {
                    deny_output("denied by sebas user")
                }
            };
            waiting.store(false, Ordering::SeqCst);
            out
        }
        .boxed()
    })
}

fn allow_output(reason: &str) -> HookJsonOutput {
    HookJsonOutput::Sync(SyncHookJsonOutput {
        hook_specific_output: Some(HookSpecificOutput::PreToolUse(
            PreToolUseHookSpecificOutput {
                permission_decision: Some("allow".into()),
                permission_decision_reason: Some(reason.into()),
                updated_input: None,
            },
        )),
        ..Default::default()
    })
}

fn deny_output(reason: &str) -> HookJsonOutput {
    HookJsonOutput::Sync(SyncHookJsonOutput {
        hook_specific_output: Some(HookSpecificOutput::PreToolUse(
            PreToolUseHookSpecificOutput {
                permission_decision: Some("deny".into()),
                permission_decision_reason: Some(reason.into()),
                updated_input: None,
            },
        )),
        ..Default::default()
    })
}

/// Convert a loose `["--model", "x", "--verbose"]` argv list into the SDK's
/// `extra_args` map shape: flags without a following non-flag value become
/// bare keys. Non-flag bare tokens are dropped with a warning (the SDK's
/// map shape cannot express positionals).
/// （add-agent-mode-selection）mode 词汇 → SDK 权限模式。**两套词汇都认**：
/// 控制面（`ask`/`edit`/`allow`/`auto`）与 CLI `--permission-mode` 的参数值
/// （`default`/`acceptEdits`/`plan`/`bypassPermissions`）。约定映射：ask=
/// CLI 默认逐次询问，edit=自动接受编辑，allow/auto=完全放行。`None` =
/// 未知词汇（调用方如实报错，不静默降级）。
pub fn control_mode_to_permission_mode(
    mode: &str,
) -> Option<claude_agent_sdk::PermissionMode> {
    // 匹配对象是**已转小写**的输入，CLI 词汇按小写形态书写。
    match mode.trim().to_ascii_lowercase().as_str() {
        "ask" | "default" => Some(claude_agent_sdk::PermissionMode::Default),
        "edit" | "acceptedits" => Some(claude_agent_sdk::PermissionMode::AcceptEdits),
        "allow" | "auto" | "bypasspermissions" => {
            Some(claude_agent_sdk::PermissionMode::BypassPermissions)
        }
        _ => None,
    }
}

/// （add-agent-mode-selection）控制面 mode 词汇 → CLI `--permission-mode`
/// 参数值的约定映射（ask→不传=CLI 默认、edit→acceptEdits、allow/auto→
/// bypassPermissions）。dispatch 组装 argv 与本模块共用这一个出处。
pub fn control_mode_flag(mode: &str) -> Option<&'static str> {
    match control_mode_to_permission_mode(mode) {
        // ask（= CLI default）与未知词汇：spawn argv 不带 flag——前者是 CLI
        // 的自然默认，后者由调用方如实拒绝，都不需要 flag。运行时切回 ask
        // 走 SetMode → `set_permission_mode(Default)` 显式下发，不经过这里。
        None | Some(claude_agent_sdk::PermissionMode::Default) => None,
        Some(m) => Some(permission_mode_flag(m)),
    }
}

/// SDK 权限模式 → CLI `--permission-mode` 参数值。
fn permission_mode_flag(mode: claude_agent_sdk::PermissionMode) -> &'static str {
    match mode {
        claude_agent_sdk::PermissionMode::Default => "default",
        claude_agent_sdk::PermissionMode::AcceptEdits => "acceptEdits",
        claude_agent_sdk::PermissionMode::Plan => "plan",
        claude_agent_sdk::PermissionMode::BypassPermissions => "bypassPermissions",
    }
}

/// 从 argv 里找 `--permission-mode <v>` 并解析成 SDK 权限模式（没有/不认识
/// → `None` = CLI 默认）。
fn parse_permission_mode_arg(args: &[String]) -> Option<claude_agent_sdk::PermissionMode> {
    let value = args
        .iter()
        .enumerate()
        .find(|(_, a)| a.as_str() == "--permission-mode")
        .and_then(|(i, _)| args.get(i + 1))?;
    control_mode_to_permission_mode(value)
}

/// 摘掉 argv 里的 `--permission-mode [v]` 对（显式模式覆盖接管时用，避免
/// 双 flag）。
fn strip_permission_mode_arg(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--permission-mode" {
            i += 1;
            if matches!(args.get(i), Some(v) if !v.starts_with("--")) {
                i += 1;
            }
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}

fn args_to_extra_args(args: &[String]) -> HashMap<String, Option<String>> {    let mut out = HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(key) = a.strip_prefix("--") {
            let value = match args.get(i + 1) {
                Some(v) if !v.starts_with("--") => {
                    i += 1;
                    Some(v.clone())
                }
                _ => None,
            };
            out.insert(key.to_string(), value);
        } else {
            tracing::warn!(arg = %a, "dropping positional claude arg (extra_args cannot express it)");
        }
        i += 1;
    }
    out
}

/// （session-slash-commands 1.2）把 `get_server_info()` 返回的初始化载荷
/// 防御性映射成命令表。**载荷位置随 SDK 解包行为漂移**：真 CLI 的
/// initialize 控制响应是双层信封 `response:{subtype,request_id,response:
/// {commands:[…]}}`（Python SDK 显式解一层 `response["response"]`）；本仓
/// 依赖的 cc-agent-sdk 0.1.7 只消费外层 `subtype`/`request_id`、把剩余键
/// `#[serde(flatten)]` 进返回值——载荷因此留在 `info["response"]` 下而不是
/// 顶层（进程级 e2e 实测，`info["commands"]` 恒缺）。两种形状都认，取先
/// 命中者；条目字段名再逐条容错：
/// - `commands`（任一层）缺失 / 非数组 → 空表（诚实退化，面板隐藏）；
/// - 条目缺 `name` / `name` 非字符串 → 跳过该条（无名命令不可用）；
/// - `description` 缺失 / 非字符串 → 空串；
/// - 参数提示按偏好键序 `argumentHint` → `argument_hint` → `argHint` →
///   `hint` 取第一个字符串值，全未命中为 `None`。
pub(crate) fn map_server_info_commands(info: &serde_json::Value) -> Vec<AvailableCommand> {
    let payload = if info.get("commands").is_some() {
        info
    } else {
        // 信封形态：真 CLI 载荷在 `response` 键下（flatten 后仍保留该键）。
        info.get("response").unwrap_or(&serde_json::Value::Null)
    };
    let Some(entries) = payload.get("commands").and_then(|c| c.as_array()) else {
        return Vec::new();
    };
    const HINT_KEYS: [&str; 4] = ["argumentHint", "argument_hint", "argHint", "hint"];
    entries
        .iter()
        .filter_map(|e| {
            let name = e.get("name")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let description = e
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or_default()
                .to_string();
            let hint = HINT_KEYS
                .iter()
                .find_map(|k| e.get(k).and_then(|h| h.as_str()))
                .map(str::to_string);
            Some(AvailableCommand {
                name: name.to_string(),
                description,
                hint,
            })
        })
        .collect()
}

/// Translate one SDK `Message` into zero or more `DriverEvent`s.
/// Pure except for `tool_names` bookkeeping (tool_use id → name so
/// User(tool_result) frames can name the tool in `ToolEnd`).
///
/// Mapping notes (spike §4.2; partials semantics per
/// fix-webui-streaming-liveness D1):
/// - `StreamEvent` frames carry the token-level partials: text/thinking
///   deltas map to TextDelta/ThinkingDelta (1.2). Block boundaries
///   (`content_block_start`/`stop`) carry no content in this mapping —
///   text/thinking stream as a continuous delta run, and the tool lifecycle
///   stays anchored on the final Assistant frame so ToolStart/ToolEnd keep
///   their existing pairing.
/// - `Assistant` blocks arrive whole AFTER the partial stream: text and
///   thinking blocks are SKIPPED (already delivered as deltas — replaying
///   them would duplicate the transcript); only non-text blocks (tool_use)
///   map here (1.3).
/// - Tool results ride `Message::User` frames — walked as raw JSON so SDK
///   type strictness (e.g. missing optional fields) can't drop them.
/// - `Result{is_error:false}` → Finished; `is_error:true` → terminal Error
///   (post-error CLI state is unknown; the honest mapping is session death).
///   （fix-webui-approval-restore-and-session-identity 6.2）`MessageParse` 的
///   降噪告警判定与文案：带消息 type/subtype 上下文（排查可用），同一会话连续
///   parse 失败只告警一次（`shown` 置位；调用方在合法消息到达时复位）。返回
///   `Some(文案)` = 本轮失败序列的第一次；`None` = 重复失败，跳过（降噪）。
fn message_parse_warning(shown: &mut bool, raw: Option<&serde_json::Value>) -> Option<String> {
    if *shown {
        return None;
    }
    *shown = true;
    let ctx = raw.map(|v| {
        let mut parts: Vec<String> = Vec::new();
        for key in ["type", "subtype"] {
            if let Some(val) = v.get(key).and_then(serde_json::Value::as_str) {
                parts.push(format!("{key}={val}"));
            }
        }
        if parts.is_empty() {
            "无 type/subtype 线索".to_string()
        } else {
            parts.join(", ")
        }
    });
    match ctx {
        Some(ctx) => Some(format!("ignoring unparseable message from claude（{ctx}；连续失败只告警一次）")),
        None => Some("ignoring unparseable message from claude（无 raw 载荷；连续失败只告警一次）".into()),
    }
}

/// fold-tool-calls-into-process-tree 1.1/1.2：非空 call id → `Some`，空串
/// （`tool_use_id` 键缺失时的 `unwrap_or("")` 兜底）→ `None`——空 id 上 wire
/// 会让多个无 id 调用在消费端错误地互相配对，缺省才是诚实形态。
fn non_empty_id(id: &str) -> Option<String> {
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

pub(crate) fn map_message(
    session_id: &str,
    tool_names: &mut HashMap<String, String>,
    msg: &Message,
) -> Vec<DriverEvent> {
    let sid = || session_id.to_string();
    match msg {
        Message::Assistant(a) => {
            let mut events: Vec<DriverEvent> = a
                .message
                .content
                .iter()
                .filter_map(|b| match b {
                    // Text/thinking blocks were already streamed as deltas
                    // (include_partial_messages is on); mapping them again
                    // would duplicate the transcript content (1.3).
                    ContentBlock::Text(_) | ContentBlock::Thinking(_) => None,
                    ContentBlock::ToolUse(t) => {
                        tool_names.insert(t.id.clone(), t.name.clone());
                        Some(DriverEvent::ToolStart {
                            session_id: sid(),
                            tool_name: t.name.clone(),
                            args: t.input.clone(),
                            // fold-tool-calls-into-process-tree 1.2：调用 id
                            // 随事件上 wire（此前只进查表、用完即弃），前端
                            // 据此把调用与结果配对成一块。
                            tool_use_id: non_empty_id(&t.id),
                        })
                    }
                    _ => None,
                })
                .collect();
            // Extract model name and token usage from the assistant message.
            if let Some(usage) = &a.message.usage {
                let input = usage.get("input_tokens").and_then(|v| v.as_u64());
                let output = usage.get("output_tokens").and_then(|v| v.as_u64());
                let cache_read = usage
                    .get("cache_read_input_tokens")
                    .and_then(|v| v.as_u64());
                let cache_creation = usage
                    .get("cache_creation_input_tokens")
                    .and_then(|v| v.as_u64());
                events.push(DriverEvent::UsageUpdate {
                    session_id: sid(),
                    usage: TurnUsage {
                        model: a.message.model.clone(),
                        input_tokens: input,
                        output_tokens: output,
                        cache_read_input_tokens: cache_read,
                        cache_creation_input_tokens: cache_creation,
                    },
                });
            }
            events
        }
        Message::User(u) => {
            let Ok(v) = serde_json::to_value(u) else {
                return vec![];
            };
            let mut out = vec![];
            if let Some(blocks) = v
                .pointer("/message/content")
                .or_else(|| v.pointer("/content"))
                .and_then(|c| c.as_array())
            {
                for b in blocks {
                    if b.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
                        continue;
                    }
                    let id = b.get("tool_use_id").and_then(|t| t.as_str()).unwrap_or("");
                    let tool_name = tool_names
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| "unknown".into());
                    let result = match b.get("content") {
                        Some(serde_json::Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                        None => String::new(),
                    };
                    out.push(DriverEvent::ToolEnd {
                        session_id: sid(),
                        tool_name,
                        result,
                        // fold-tool-calls-into-process-tree 1.1：查表用的
                        // `tool_use_id` 一并带上（同帧同 id），配对不再靠位置。
                        tool_use_id: non_empty_id(id),
                    });
                }
            }
            out
        }
        Message::Result(r) => {
            if r.is_error {
                // sebas-9pz ⑤: a *refusal* (agent declining the request) is
                // NOT a session death — the process is healthy and the next
                // prompt works. Mark it non-terminal so the router keeps the
                // session mapping (card shows ❌ + the refusal text) instead
                // of tearing the session down. Everything else that errors
                // (subtype error_during_execution / error_during_request /
                // ... ) keeps the honest terminal:true — post-error CLI state
                // is unknown.
                let text = r
                    .result
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("claude turn failed ({})", r.subtype));
                let refused = r.subtype.to_lowercase().contains("refusal")
                    || text.to_lowercase().contains("refusal")
                    || text.to_lowercase().contains("refused");
                if refused {
                    // workbench-turn-queue 回归修复：refusal result 帧就是回合
                    // 边界（本函数上方对任意 Result 帧清 turn_active——回合确
                    // 实结束了），所以 Error 之后必须紧跟 Finished 宣告收尾。
                    // 锚定即此配对：收尾由 Finished 驱动（pump 即时路径的
                    // 既有 FSM WORKING→DONE + 队列 drain），游离的非终端
                    // Error（如 SetModel 被拒，不伴随 Result 帧）则永不收尾
                    // ——事件流本身无法按内容区分二者，只有驱动的回合边界
                    // 能锚定「本回合的失败事件」。
                    vec![
                        DriverEvent::Error {
                            session_id: sid(),
                            message: text,
                            terminal: false,
                        },
                        DriverEvent::Finished { session_id: sid() },
                    ]
                } else {
                    vec![DriverEvent::Error {
                        session_id: sid(),
                        message: text,
                        terminal: true,
                    }]
                }
            } else {
                // 结算点在引擎的 Finished 臂、消费回合累计器——usage 必须
                // 先于 Finished 到达，否则累计随收尾清零，本回合 token 落
                // 不进本地账本（add-local-usage-statistics 缺陷修复）。
                let mut events = vec![];
                if let Some(usage) = &r.usage {
                    let input = usage.get("input_tokens").and_then(|v| v.as_u64());
                    let output = usage.get("output_tokens").and_then(|v| v.as_u64());
                    events.push(DriverEvent::UsageUpdate {
                        session_id: sid(),
                        usage: TurnUsage {
                            model: None,
                            input_tokens: input,
                            output_tokens: output,
                            cache_read_input_tokens: None,
                            cache_creation_input_tokens: None,
                        },
                    });
                }
                events.push(DriverEvent::Finished { session_id: sid() });
                events
            }
        }
        // System messages carry model info on session_start; drop others.
        Message::System(s) => {
            if s.subtype == "session_start" {
                if let Some(model) = &s.model {
                    vec![DriverEvent::UsageUpdate {
                        session_id: sid(),
                        usage: TurnUsage {
                            model: Some(model.clone()),
                            input_tokens: None,
                            output_tokens: None,
                            cache_read_input_tokens: None,
                            cache_creation_input_tokens: None,
                        },
                    }]
                } else {
                    vec![]
                }
            } else {
                vec![]
            }
        }
        // Partial stream frames (fix-webui-streaming-liveness 1.2, D1).
        Message::StreamEvent(se) => map_stream_event(session_id, se),
        // ControlCancelRequest — nothing.
        _ => vec![],
    }
}

/// Map one SDK `StreamEvent` (the raw Anthropic streaming payload rides in
/// `event` as JSON) into zero or more `DriverEvent`s (1.2).
///
/// Vocabulary (Anthropic streaming dialect):
/// - `content_block_delta` + `delta.type = text_delta`     → TextDelta
/// - `content_block_delta` + `delta.type = thinking_delta` → ThinkingDelta
/// - `content_block_delta` + input_json_delta / signature_delta → nothing
///   (the tool lifecycle stays on the final Assistant frame);
/// - `content_block_start` / `content_block_stop` → block boundaries: no
///   content event in this mapping (deltas already stream continuously; a
///   boundary event would have no consumer in the engine's log-append model);
/// - `message_start` / `message_delta` / `message_stop` and unknown
///   sub-types → nothing (forward-compatible silence).
pub(crate) fn map_stream_event(session_id: &str, se: &claude_agent_sdk::StreamEvent) -> Vec<DriverEvent> {
    if se.event.get("type").and_then(|t| t.as_str()) != Some("content_block_delta") {
        return vec![];
    }
    let delta = match se.event.get("delta") {
        Some(d) => d,
        None => return vec![],
    };
    match delta.get("type").and_then(|t| t.as_str()) {
        Some("text_delta") => {
            let text = delta.get("text").and_then(|t| t.as_str()).unwrap_or("");
            if text.is_empty() {
                return vec![];
            }
            vec![DriverEvent::TextDelta {
                session_id: session_id.to_string(),
                delta: text.to_string(),
            }]
        }
        Some("thinking_delta") => {
            let thinking = delta.get("thinking").and_then(|t| t.as_str()).unwrap_or("");
            if thinking.is_empty() {
                return vec![];
            }
            vec![DriverEvent::ThinkingDelta {
                session_id: session_id.to_string(),
                delta: thinking.to_string(),
            }]
        }
        _ => vec![],
    }
}

/// （add-claude-model-slots D3）内置 claude 模型别名表：对齐 2026 claude CLI
/// 自身 `/model` 档位阵容。`default` 是显式条目（映射 SDK `set_model(None)` =
/// 用 CLI 默认模型）；四档 fable/opus/sonnet/haiku 按强弱序。配置档位映射
/// （`[acp.agents.<name>] models`）命中时整体替换本表（`default` + 启用档）；
/// 无映射回退本表。
pub fn builtin_claude_models() -> Vec<String> {
    ["default", "fable", "opus", "sonnet", "haiku"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// 别名表中的显式缺省条目：SetModel 语义 = 回到 CLI 默认模型（SDK
/// `set_model(None)`）。
pub const DEFAULT_CLAUDE_MODEL: &str = "default";

/// （workbench-composer-input-polish 2.3/D6）控制面模型词汇 → SDK
/// `set_model` 参数：`"default"` 特判为 `None`（= CLI 默认），其余原样下发
/// （全名模型 id 亦可经配置别名表进入词汇）。
fn sdk_model_arg(model_id: &str) -> Option<&str> {
    if model_id == DEFAULT_CLAUDE_MODEL {
        None
    } else {
        Some(model_id)
    }
}

/// （workbench-composer-input-polish 2.2/D5）从一帧 wire 消息提取当前模型
/// 观察值：system 帧（真 CLI 与 fake-claude 的 `init`、部分版本的
/// `session_start`）携带 model 名者优先，assistant 帧兜底；不携带的帧返回
/// `None`（Result 帧的 usage 无 model 名，不产生观察）。
fn observed_model_from_frame(msg: &Message) -> Option<String> {
    match msg {
        Message::System(s) => s.model.clone(),
        Message::Assistant(a) => a.message.model.clone(),
        _ => None,
    }
}

/// The [`crate::AgentDriver`] implementation for the dedicated Claude Code
/// path. Wraps the low-level [`CcDriver`] engine so `SessionManager` can drive
/// it through the driver-agnostic seam without knowing claude specifics
/// (including the resume-rejection → fresh fallback, which is claude-only).
///
/// （workbench-composer-input-polish D4）`models` 是该驱动实例的模型别名表
/// （`[acp.agents.<name>] models` 的覆盖值；空 = 内置别名表）——装配点在
/// kind → driver 注册表（`build_agent_registry`），逐 agent 实例各自一份。
#[derive(Debug, Clone, Default)]
pub struct ClaudeDriver {
    models: Vec<String>,
}

impl ClaudeDriver {
    /// 配置覆盖的别名表（空表回退内置——归一在 `CcDriver::connect` 兜底）。
    pub fn with_models(models: Vec<String>) -> Self {
        Self { models }
    }
}

#[async_trait::async_trait]
impl crate::agent_driver::AgentDriver for ClaudeDriver {
    async fn spawn(
        &self,
        cfg: crate::agent_driver::DriverConfig,
    ) -> Result<crate::agent_driver::DriverHandle, crate::agent_driver::DriverError> {
        use crate::agent_driver::{DriverConfig, DriverHandle};

        let DriverConfig {
            kind_slug,
            command,
            work_dir,
            extra_env,
            session_id,
            // Reserved for native-ACP agents; Claude's conversation id equals
            // the routing id, so a load is always addressed by the routing id
            // (the `session_id` field). Never used directly here.
            load_session_id: _,
            resume,
            startup_timeout,
            evt_tx,
            cmd_rx,
            cancel_rx,
            pending_perms,
            terminal_sent,
        } = cfg;

        // command[0] is the claude binary; the rest are argv (map-shaped).
        let mut argv = command.into_iter();
        let claude_path = argv.next().unwrap_or_else(|| "claude".to_string());
        let claude_args: Vec<String> = argv.collect();

        let make_connect = |sid: String, resume: bool| ConnectConfig {
            claude_path: claude_path.clone(),
            claude_args: claude_args.clone(),
            work_dir: work_dir.clone(),
            extra_env: extra_env.clone(),
            session_id: sid,
            resume,
            // 初始模式来自 argv 里的 `--permission-mode`（connect 内解析）；
            // DriverConfig 不承载 mode——dispatch 通过 command argv 传递。
            permission_mode: None,
            // （workbench-composer-input-polish D4）驱动实例的别名表进
            // ConnectConfig，握手成功即拼装 AcpModelInfo 上报。
            models: self.models.clone(),
            startup_timeout,
            evt_tx: evt_tx.clone(),
            pending_perms: pending_perms.clone(),
            terminal_sent: terminal_sent.clone(),
        };

        let (driver, session_id, resumed) =
            match CcDriver::connect(make_connect(session_id.clone(), resume)).await {
                Ok(d) => (d, session_id, resume),
                Err(ConnectError::ResumeRejected) => {
                    // Graceful fallback (sebas-dk8.4): the old conversation is
                    // gone (claude's session files were cleaned). Start fresh
                    // with a NEW id instead of failing the spawn.
                    let fresh = uuid::Uuid::new_v4().to_string();
                    tracing::warn!(
                        old = %session_id,
                        fresh = %fresh,
                        kind = %kind_slug,
                        "agent rejected resume; falling back to a fresh session"
                    );
                    let d = CcDriver::connect(make_connect(fresh.clone(), false))
                        .await
                        .map_err(conn_err)?;
                    (d, fresh, false)
                }
                Err(e) => return Err(conn_err(e)),
            };

        // （workbench-composer-input-polish 2.2/D5）握手成功即拼装模型选择面：
        // current = 观察值（connect 阶段恒缺省）或 "default"，options = 别名
        // 表（connect 内已归一：配置覆盖或内置）。
        let model = Some(AcpModelInfo {
            current: driver
                .observed_model
                .clone()
                .unwrap_or_else(|| DEFAULT_CLAUDE_MODEL.to_string()),
            options: driver.models.clone(),
        });

        let run: futures::future::BoxFuture<'static, ()> =
            Box::pin(async move { driver.run(cmd_rx, cancel_rx).await });

        Ok(DriverHandle {
            session_id,
            resumed,
            // Claude's conversation id IS the routing id — no separate ACP
            // session id to map; resume is addressed by the routing id itself.
            acp_session_id: None,
            // （workbench-composer-input-polish 2.2）claude 驱动的模型面 =
            // 内置/配置别名表 + 观察值；handshake=None 时由 manager 直接取
            // 该字段（此前恒 None，「无可用模型」误导占位的根源）。
            model,
            handshake: None,
            run,
        })
    }
}

/// Map a low-level `ConnectError` into the driver-agnostic `DriverError`.
fn conn_err(e: ConnectError) -> crate::agent_driver::DriverError {
    match e {
        ConnectError::ResumeRejected => {
            crate::agent_driver::DriverError::ResumeRejected("resume rejected".into())
        }
        ConnectError::Other(e) => crate::agent_driver::DriverError::Other(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- fix-webui-approval-restore-and-session-identity 6.2：MessageParse
    // ---- 告警降噪 ----

    /// 首次失败：Some（带 type/subtype 上下文）；连续失败：None（降噪）；
    /// `shown` 复位后重新告警。
    #[test]
    fn message_parse_warning_warns_once_per_failure_run() {
        let mut shown = false;
        let raw = serde_json::json!({"type": "assistant", "subtype": "weird"});
        let first = message_parse_warning(&mut shown, Some(&raw)).expect("first failure warns");
        assert!(first.contains("type=assistant"), "{first}");
        assert!(first.contains("subtype=weird"), "{first}");
        // 连续失败：静默。
        assert!(message_parse_warning(&mut shown, Some(&raw)).is_none());
        assert!(message_parse_warning(&mut shown, None).is_none());

        // 合法消息到达（调用方复位）：下一轮失败重新告警。
        shown = false;
        let again = message_parse_warning(&mut shown, None).expect("reset re-arms the warning");
        assert!(again.contains("连续失败只告警一次"), "{again}");
    }

    /// 无 type/subtype 的 raw：仍告警但注明无线索（不空泛丢上下文）。
    #[test]
    fn message_parse_warning_names_missing_context() {
        let mut shown = false;
        let raw = serde_json::json!({"payload": 1});
        let msg = message_parse_warning(&mut shown, Some(&raw)).expect("warns");
        assert!(msg.contains("无 type/subtype 线索"), "{msg}");
    }

    // ---- add-agent-mode-selection：控制面 mode → CLI flag 约定映射 ----

    #[test]
    fn control_mode_flag_maps_the_four_vocabulary_values() {
        // ask = CLI 默认（不传 flag），edit = 自动接受编辑，allow/auto = 放行。
        assert_eq!(control_mode_flag("ask"), None);
        assert_eq!(control_mode_flag("edit"), Some("acceptEdits"));
        assert_eq!(control_mode_flag("allow"), Some("bypassPermissions"));
        assert_eq!(control_mode_flag("auto"), Some("bypassPermissions"));
    }

    #[test]
    fn control_mode_flag_rejects_unknown_vocabulary() {
        // 未知值（如 plan）如实 None——调用方拒绝或报错，不静默降级。
        assert_eq!(control_mode_flag("plan"), None);
        assert_eq!(control_mode_flag("yolo"), None);
        assert_eq!(control_mode_flag(""), None);
    }

    #[test]
    fn control_mode_flag_accepts_cli_flag_values_too() {
        // driver 解析 argv 里的 `--permission-mode`（CLI 词汇）与运行时切换
        // （控制面词汇）共用一套映射；default/ask 对 spawn 都意味着"不传"。
        assert_eq!(control_mode_flag("default"), None);
        assert_eq!(control_mode_flag("acceptEdits"), Some("acceptEdits"));
        assert_eq!(
            control_mode_flag("bypassPermissions"),
            Some("bypassPermissions")
        );
    }

    #[test]
    fn parse_and_strip_permission_mode_arg_round_trip() {
        let argv = vec![
            "--model".to_string(),
            "sonnet".to_string(),
            "--permission-mode".to_string(),
            "bypassPermissions".to_string(),
        ];
        assert_eq!(
            parse_permission_mode_arg(&argv),
            Some(claude_agent_sdk::PermissionMode::BypassPermissions)
        );
        let stripped = strip_permission_mode_arg(&argv);
        assert!(!stripped.contains(&"--permission-mode".to_string()));
        assert_eq!(stripped, vec!["--model".to_string(), "sonnet".to_string()]);
        // 值缺失的孤儿 flag 也能被摘掉（不吞掉后面的参数）。
        let orphan = vec!["--permission-mode".to_string(), "--model".to_string()];
        assert_eq!(parse_permission_mode_arg(&orphan), None);
        assert_eq!(
            strip_permission_mode_arg(&orphan),
            vec!["--model".to_string()]
        );
    }

    #[test]
    fn args_to_extra_args_pairs_flags_and_values() {
        let m = args_to_extra_args(&["--model".into(), "sonnet".into(), "--verbose".into()]);
        assert_eq!(m.get("model"), Some(&Some("sonnet".to_string())));
        assert_eq!(m.get("verbose"), Some(&None));
    }

    #[test]
    fn args_to_extra_args_drops_unpairable_positionals() {
        // "stray" follows a complete key/value pair, so it cannot be
        // interpreted as a flag value and is dropped.
        let m = args_to_extra_args(&["--model".into(), "x".into(), "stray".into()]);
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("model"), Some(&Some("x".to_string())));
        // A bare token right after a flag IS treated as that flag's value —
        // indistinguishable from an intended value at this layer.
        let m = args_to_extra_args(&["--verbose".into(), "stray".into()]);
        assert_eq!(m.get("verbose"), Some(&Some("stray".to_string())));
    }

    // ---- permission-mode-auto-gate 1.1：hook 门控（mode 共享单元） ----

    /// 构造 PreToolUse hook 输入（形状与 fake-claude 的 hook_callback 帧
    /// 一致，也即真 CLI 的 PreToolUse 载荷）。
    fn pre_tool_use_input(tool_name: &str) -> HookInput {
        let v = serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s1",
            "transcript_path": "/tmp/fake.jsonl",
            "cwd": "/tmp",
            "tool_name": tool_name,
            "tool_input": {"command": "rm -rf /"}
        });
        serde_json::from_value(v).expect("PreToolUse hook input parses")
    }

    fn hook_ctx() -> claude_agent_sdk::HookContext {
        claude_agent_sdk::HookContext { signal: None }
    }

    /// 从 hook 输出里取 permissionDecision（none = 输出形状不符）。
    fn permission_decision(out: &HookJsonOutput) -> Option<&str> {
        match out {
            HookJsonOutput::Sync(sync) => match &sync.hook_specific_output {
                Some(HookSpecificOutput::PreToolUse(p)) => p.permission_decision.as_deref(),
                _ => None,
            },
            _ => None,
        }
    }

    /// 一套 hook 咨询环境：回调 + 事件通道 + 待决映射 + hang 挂起位 +
    /// mode 共享单元——正是 `connect()` 里组装的那几件（client 除外）。
    struct HookRig {
        hook: HookCallback,
        evt_rx: mpsc::Receiver<DriverEvent>,
        pending: Arc<Mutex<HashMap<String, ResponderSlot>>>,
        waiting: Arc<std::sync::atomic::AtomicBool>,
        mode: SharedPermissionMode,
    }

    fn hook_rig(mode: claude_agent_sdk::PermissionMode) -> HookRig {
        let (evt_tx, evt_rx) = mpsc::channel(8);
        let pending: Arc<Mutex<HashMap<String, ResponderSlot>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let waiting = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mode_cell: SharedPermissionMode = Arc::new(std::sync::Mutex::new(mode));
        let hook = permission_hook(
            "s1".into(),
            evt_tx,
            pending.clone(),
            waiting.clone(),
            mode_cell.clone(),
        );
        HookRig {
            hook,
            evt_rx,
            pending,
            waiting,
            mode: mode_cell,
        }
    }

    #[test]
    fn bypass_tier_predicate_matches_only_bypass_permissions() {
        // 控制面 allow/auto 都映射为 BypassPermissions（见
        // control_mode_to_permission_mode）；ask/edit 不得误入 bypass 档。
        assert!(is_bypass_tier(claude_agent_sdk::PermissionMode::BypassPermissions));
        assert!(!is_bypass_tier(claude_agent_sdk::PermissionMode::Default));
        assert!(!is_bypass_tier(claude_agent_sdk::PermissionMode::AcceptEdits));
        assert!(!is_bypass_tier(claude_agent_sdk::PermissionMode::Plan));
    }

    /// bypass 档（allow/auto）：hook 直接构造 allow 返回——零请求、零泊车、
    /// 不触碰 hang 挂起位（不发卡路径完全不经过既有泊车机制）。
    #[tokio::test]
    async fn bypass_tier_hook_allows_without_request_or_parking() {
        let mut rig = hook_rig(claude_agent_sdk::PermissionMode::BypassPermissions);
        let out = (rig.hook)(pre_tool_use_input("Bash"), Some("tu-1".into()), hook_ctx()).await;
        assert_eq!(
            permission_decision(&out),
            Some("allow"),
            "bypass tier must resolve allow directly"
        );
        assert!(
            rig.evt_rx.try_recv().is_err(),
            "bypass tier must not produce a PermissionRequest"
        );
        assert!(rig.pending.lock().await.is_empty(), "nothing parked");
        assert!(
            !rig
                .waiting
                .load(std::sync::atomic::Ordering::SeqCst),
            "permission wait flag must stay untouched on the silent path"
        );
    }

    /// 非 bypass 档（ask/edit）：维持既有请求流——产生 PermissionRequest、
    /// 泊车等决定、挂起 hang 检测，决定到达后按决定输出。
    #[tokio::test]
    async fn ask_and_edit_tiers_still_request_and_park() {
        for tier in [
            claude_agent_sdk::PermissionMode::Default,
            claude_agent_sdk::PermissionMode::AcceptEdits,
        ] {
            let mut rig = hook_rig(tier);
            let hook = rig.hook.clone();
            let task = tokio::spawn(
                async move { hook(pre_tool_use_input("Bash"), Some("tu-2".into()), hook_ctx()).await },
            );
            let evt = tokio::time::timeout(Duration::from_secs(2), rig.evt_rx.recv())
                .await
                .expect("event timeout")
                .expect("event channel open");
            let DriverEvent::PermissionRequest { request_id, tool_name, .. } = evt else {
                panic!("non-bypass tier {tier:?} must produce PermissionRequest, got {evt:?}");
            };
            assert_eq!(tool_name, "Bash");
            assert_eq!(rig.pending.lock().await.len(), 1, "decision must be parked");
            assert!(
                rig.waiting.load(std::sync::atomic::Ordering::SeqCst),
                "hang detection suspended while parked (现状流不变)"
            );
            let responder = rig
                .pending
                .lock()
                .await
                .remove(&request_id)
                .expect("parked responder");
            responder.send(Decision::AllowOnce).expect("resolve decision");
            let out = task.await.expect("hook future joins");
            assert_eq!(permission_decision(&out), Some("allow"));
            assert!(rig.pending.lock().await.is_empty(), "parking consumed");
        }
    }

    /// SetMode 更新共享单元后，下一次咨询即时读到新值——同一 hook 实例
    /// （同一驱动、无 respawn）从「照常弹请求」变为「直接放行、零请求」。
    #[tokio::test]
    async fn set_mode_unit_update_takes_effect_on_next_consult_without_respawn() {
        let mut rig = hook_rig(claude_agent_sdk::PermissionMode::Default);
        // 第一次咨询（ask 档）：照常产生请求——证明门控确实在查共享单元。
        let hook = rig.hook.clone();
        let task = tokio::spawn(
            async move { hook(pre_tool_use_input("Bash"), Some("tu-3".into()), hook_ctx()).await },
        );
        let evt = tokio::time::timeout(Duration::from_secs(2), rig.evt_rx.recv())
            .await
            .expect("event timeout")
            .expect("event channel open");
        let DriverEvent::PermissionRequest { request_id, .. } = evt else {
            panic!("ask tier must produce PermissionRequest, got {evt:?}");
        };
        let responder = rig
            .pending
            .lock()
            .await
            .remove(&request_id)
            .expect("parked responder");
        responder.send(Decision::Deny).expect("resolve decision");
        let out = task.await.expect("hook future joins");
        assert_eq!(permission_decision(&out), Some("deny"));
        // 模拟 run() 的 SetMode 分支：SDK set_permission_mode 被接受后写同一
        // 共享单元（测试与驱动持有同一个 Arc）。
        *rig.mode.lock().unwrap_or_else(|p| p.into_inner()) =
            claude_agent_sdk::PermissionMode::BypassPermissions;
        // 第二次咨询：即时生效——直接放行，零请求、零泊车。
        let out2 = (rig.hook)(pre_tool_use_input("Bash"), Some("tu-4".into()), hook_ctx()).await;
        assert_eq!(
            permission_decision(&out2),
            Some("allow"),
            "next consult after SetMode must see the new mode"
        );
        assert!(
            rig.evt_rx.try_recv().is_err(),
            "no PermissionRequest after the mode switch"
        );
        assert!(rig.pending.lock().await.is_empty());
    }

    // ---- fix-parallel-approval-routing 1.3：并行泊车乱序决策各归其位 ----

    /// 两个并行 hook_callback 同时泊车后，决定按**乱序**回填（先答后泊的、
    /// 再答先泊的）：每个 hook future 必须收到**自己 request_id** 的决定，
    /// 结果不互换。这是 manager `send(PermissionReply)` 按键摘除 oneshot 的
    /// 路由语义回归钉——vendor 补丁（round2 D-C5）放开并发 hook 后，两条
    /// hook_callback 同时在飞成为常态，路由若按到达序弹队就会在此暴露。
    #[tokio::test]
    async fn out_of_order_decisions_route_to_their_own_parked_request() {
        let mut rig = hook_rig(claude_agent_sdk::PermissionMode::Default);
        let hook = rig.hook.clone();
        // 两个并行咨询（fake-claude `parallel` 剧本同构：Bash 先泊、Read 后泊）。
        let bash = {
            let hook = hook.clone();
            tokio::spawn(async move {
                hook(pre_tool_use_input("Bash"), Some("tc-par-1".into()), hook_ctx()).await
            })
        };
        let read = tokio::spawn(async move {
            hook(pre_tool_use_input("Read"), Some("tc-par-2".into()), hook_ctx()).await
        });

        // 两条 PermissionRequest 都到齐（并发泊车——vendor 补丁后的常态）。
        let mut ids = Vec::new();
        for tool in ["Bash", "Read"] {
            let evt = tokio::time::timeout(Duration::from_secs(2), rig.evt_rx.recv())
                .await
                .expect("event timeout")
                .expect("event channel open");
            let DriverEvent::PermissionRequest { request_id, tool_name, .. } = evt else {
                panic!("parallel consult must produce PermissionRequest");
            };
            assert_eq!(tool_name, tool, "requests arrive parked in order {tool}");
            ids.push(request_id);
        }
        assert_eq!(rig.pending.lock().await.len(), 2, "both decisions parked");

        // 乱序回填：先答**后**泊的 Read（allow），再答**先**泊的 Bash（deny）。
        // 摘除方式与 manager.send 逐字同构：按 request_id 从映射摘除 oneshot。
        let read_slot = rig
            .pending
            .lock()
            .await
            .remove(&ids[1])
            .expect("read responder parked");
        read_slot.send(Decision::AllowOnce).expect("resolve read");
        let bash_slot = rig
            .pending
            .lock()
            .await
            .remove(&ids[0])
            .expect("bash responder parked");
        bash_slot.send(Decision::Deny).expect("resolve bash");

        // 各归其位：Bash 的 hook 拿到 deny，Read 的 hook 拿到 allow——不互换。
        let bash_out = bash.await.expect("bash hook joins");
        let read_out = read.await.expect("read hook joins");
        assert_eq!(
            permission_decision(&bash_out),
            Some("deny"),
            "the first-parked request must receive ITS OWN deny"
        );
        assert_eq!(
            permission_decision(&read_out),
            Some("allow"),
            "the second-parked request must receive ITS OWN allow despite the reversed order"
        );
        assert!(rig.pending.lock().await.is_empty(), "parking fully consumed");
    }

    // ---- session-slash-commands 1.2：初始化载荷 commands 的防御性映射 ----

    #[test]
    fn server_info_commands_missing_or_malformed_yields_empty_table() {
        // 字段缺失（旧 CLI / fake 的空 `{}` 响应）→ 空表。
        assert!(map_server_info_commands(&serde_json::json!({})).is_empty());
        assert!(map_server_info_commands(&serde_json::Value::Null).is_empty());
        // commands 非数组 → 空表，不 panic。
        assert!(map_server_info_commands(&serde_json::json!({"commands": "nope"})).is_empty());
        // 条目缺 name / name 非字符串 / name 空白 → 跳条；description 缺 → 空串。
        let evts = map_server_info_commands(&serde_json::json!({"commands": [
            {"description": "nameless"},
            {"name": 42},
            {"name": "   "},
            {"name": "ok"}
        ]}));
        assert_eq!(evts.len(), 1, "only the named entry survives");
        assert_eq!(evts[0].name, "ok");
        assert_eq!(evts[0].description, "");
        assert_eq!(evts[0].hint, None);
    }

    #[test]
    fn server_info_commands_empty_array_yields_empty_table() {
        let evts = map_server_info_commands(&serde_json::json!({"commands": []}));
        assert!(evts.is_empty(), "empty advertisement = no command surface");
    }

    #[test]
    fn server_info_commands_real_cli_envelope_unwraps_response_key() {
        // 进程级 e2e 实测（session-slash-commands 5.2）：cc-agent-sdk 0.1.7
        // flatten 后真 CLI 信封载荷留在 `response` 键下——映射必须解一层，
        // 否则 claude 会话的命令表恒空（面板静默消失）。
        let evts = map_server_info_commands(&serde_json::json!({
            "response": {
                "commands": [
                    {"name": "goal", "description": "Track a goal across turns",
                     "argumentHint": "<condition>"},
                    {"name": "compact", "description": "Clear conversation context"}
                ]
            }
        }));
        assert_eq!(evts.len(), 2, "envelope-nested commands must surface");
        assert_eq!(evts[0].name, "goal");
        assert_eq!(evts[0].hint.as_deref(), Some("<condition>"));
        assert_eq!(evts[1].name, "compact");
        assert_eq!(evts[1].hint, None);
        // 信封里没有 commands（ack 类响应）→ 空表，不是 panic。
        assert!(map_server_info_commands(&serde_json::json!({"response": {}})).is_empty());
    }

    #[test]
    fn server_info_commands_normal_shape_maps_name_description_hint() {
        // 真 CLI 的形状：name + description + argumentHint（驼峰）。
        let evts = map_server_info_commands(&serde_json::json!({
            "commands": [
                {"name": "goal", "description": "Set a goal", "argumentHint": "<condition>"},
                {"name": "compact", "description": "Clear context"}
            ],
            "output_style": "default"
        }));
        assert_eq!(evts.len(), 2);
        assert_eq!(evts[0].name, "goal");
        assert_eq!(evts[0].description, "Set a goal");
        assert_eq!(evts[0].hint.as_deref(), Some("<condition>"));
        assert_eq!(evts[1].name, "compact");
        assert_eq!(evts[1].hint, None, "missing hint maps to None");
    }

    #[test]
    fn server_info_commands_hint_key_drift_falls_back() {
        // 字段形状漂移的兜底：snake_case 与 hint 键也能取到。
        let evts = map_server_info_commands(&serde_json::json!({"commands": [
            {"name": "a", "argument_hint": "[args]"},
            {"name": "b", "argHint": "[b]"},
            {"name": "c", "hint": "[c]"}
        ]}));
        assert_eq!(evts[0].hint.as_deref(), Some("[args]"));
        assert_eq!(evts[1].hint.as_deref(), Some("[b]"));
        assert_eq!(evts[2].hint.as_deref(), Some("[c]"));
    }

    fn assistant_msg(blocks: serde_json::Value) -> Message {
        let v = serde_json::json!({
            "type": "assistant",
            "message": {"role": "assistant", "content": blocks}
        });
        serde_json::from_value(v).expect("assistant message parses")
    }

    /// Build a `stream_event` frame from the raw Anthropic event payload
    /// (fix-webui-streaming-liveness 1.2): the SDK keeps it as opaque JSON.
    fn stream_event_msg(event: serde_json::Value) -> Message {
        let v = serde_json::json!({
            "type": "stream_event",
            "uuid": "u-1",
            "session_id": "s1",
            "event": event,
        });
        serde_json::from_value(v).expect("stream_event parses")
    }

    fn assistant_msg_with_usage(
        blocks: serde_json::Value,
        model: &str,
        input_tokens: u64,
        output_tokens: u64,
    ) -> Message {
        let v = serde_json::json!({
            "type": "assistant",
            "message": {
                "role": "assistant",
                "content": blocks,
                "model": model,
                "usage": {
                    "input_tokens": input_tokens,
                    "output_tokens": output_tokens
                }
            }
        });
        serde_json::from_value(v).expect("assistant msg with usage parses")
    }

    #[test]
    fn assistant_text_block_is_skipped_partials_carry_the_text() {
        // fix-webui-streaming-liveness 1.3：partials 开启后，完整 Assistant
        // 帧的文本/思考块不再翻事件（partial 流已按 token 送过），只有非文本
        // 块（tool_use）与 usage 照常。
        let mut names = HashMap::new();
        let m = assistant_msg(serde_json::json!([{"type": "text", "text": "hi"}]));
        assert!(map_message("s1", &mut names, &m).is_empty());
    }

    // ---- fix-webui-streaming-liveness 1.2：StreamEvent 各子型 ----

    #[test]
    fn stream_event_text_delta_maps_to_text_delta() {
        let mut names = HashMap::new();
        let m = stream_event_msg(serde_json::json!({
            "type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": "hel"}
        }));
        let evts = map_message("s1", &mut names, &m);
        assert!(matches!(
            &evts[..],
            [DriverEvent::TextDelta { delta, .. }] if delta == "hel"
        ));
    }

    #[test]
    fn stream_event_thinking_delta_maps_to_thinking_delta() {
        let mut names = HashMap::new();
        let m = stream_event_msg(serde_json::json!({
            "type": "content_block_delta", "index": 0,
            "delta": {"type": "thinking_delta", "thinking": "hmm"}
        }));
        let evts = map_message("s1", &mut names, &m);
        assert!(matches!(
            &evts[..],
            [DriverEvent::ThinkingDelta { delta, .. }] if delta == "hmm"
        ));
    }

    #[test]
    fn stream_event_block_boundaries_and_tool_deltas_carry_no_content_event() {
        // 块边界（start/stop）与工具 JSON 增量：本映射不发内容事件——文本/
        // 思考以连续 delta 流呈现，工具生命周期锚定在完整 Assistant 帧
        // （ToolStart/ToolEnd 配对不变）。mapper 必须容忍全部子型（静默）。
        let mut names = HashMap::new();
        let frames = vec![
            serde_json::json!({
                "type": "content_block_start", "index": 0,
                "content_block": {"type": "text", "text": ""}
            }),
            serde_json::json!({
                "type": "content_block_start", "index": 0,
                "content_block": {"type": "tool_use", "id": "t1", "name": "Bash", "input": {}}
            }),
            serde_json::json!({
                "type": "content_block_delta", "index": 0,
                "delta": {"type": "input_json_delta", "partial_json": "{\"cmd"}
            }),
            serde_json::json!({
                "type": "content_block_delta", "index": 0,
                "delta": {"type": "signature_delta", "signature": "sig"}
            }),
            serde_json::json!({"type": "content_block_stop", "index": 0}),
            serde_json::json!({"type": "message_start", "message": {}}),
            serde_json::json!({"type": "message_delta", "delta": {"stop_reason": null}}),
            serde_json::json!({"type": "message_stop"}),
            serde_json::json!({"type": "someday_new_subtype"}),
        ];
        for f in frames {
            let m = stream_event_msg(f.clone());
            assert!(
                map_message("s1", &mut names, &m).is_empty(),
                "no content event expected for {f}"
            );
        }
        assert!(names.is_empty(), "tool_names untouched by stream events");
    }

    #[test]
    fn stream_event_empty_delta_text_emits_nothing() {
        let mut names = HashMap::new();
        let m = stream_event_msg(serde_json::json!({
            "type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": ""}
        }));
        assert!(map_message("s1", &mut names, &m).is_empty());
    }

    #[test]
    fn partial_stream_plus_final_assistant_frame_yields_the_text_exactly_once() {
        // fix-webui-streaming-liveness 1.3：同一段文本 partial+final 不产生
        // 重复 transcript 内容——StreamEvent 翻增量、完整帧的文本块跳过，
        // 拼接结果只有一份。
        let mut names = HashMap::new();
        let mut evts = vec![];
        evts.extend(map_message(
            "s1",
            &mut names,
            &stream_event_msg(serde_json::json!({
                "type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": "hello "}
            })),
        ));
        evts.extend(map_message(
            "s1",
            &mut names,
            &stream_event_msg(serde_json::json!({
                "type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": "world"}
            })),
        ));
        evts.extend(map_message(
            "s1",
            &mut names,
            &assistant_msg(serde_json::json!([{"type": "text", "text": "hello world"}])),
        ));
        let joined: String = evts
            .iter()
            .filter_map(|e| match e {
                DriverEvent::TextDelta { delta, .. } => Some(delta.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(joined, "hello world", "exactly one copy of the text");
        assert!(
            evts.iter().all(|e| matches!(e, DriverEvent::TextDelta { .. })),
            "no duplicate-carrying events: {evts:?}"
        );
    }

    #[test]
    fn tool_use_records_name_for_later_tool_end() {
        let mut names = HashMap::new();
        let m = assistant_msg(serde_json::json!([
            {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "ls"}}
        ]));
        let evts = map_message("s1", &mut names, &m);
        assert!(matches!(
            &evts[..],
            [DriverEvent::ToolStart { tool_name, args, .. }]
                if tool_name == "Bash" && args == &serde_json::json!({"command": "ls"})
        ));
        assert_eq!(names.get("toolu_1"), Some(&"Bash".to_string()));
    }

    #[test]
    fn user_tool_result_maps_to_tool_end_with_recorded_name() {
        let mut names = HashMap::new();
        names.insert("toolu_1".to_string(), "Bash".to_string());
        let v = serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": "ok\n", "is_error": false}
            ]}
        });
        let m: Message = serde_json::from_value(v).expect("user message parses");
        let evts = map_message("s1", &mut names, &m);
        assert!(matches!(
            &evts[..],
            [DriverEvent::ToolEnd { tool_name, result, .. }]
                if tool_name == "Bash" && result == "ok\n"
        ));
    }

    #[test]
    fn user_tool_result_without_recorded_name_is_unknown() {
        let mut names = HashMap::new();
        let v = serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_x", "content": "ok", "is_error": false}
            ]}
        });
        let m: Message = serde_json::from_value(v).expect("user message parses");
        let evts = map_message("s1", &mut names, &m);
        assert!(matches!(
            &evts[..],
            [DriverEvent::ToolEnd { tool_name, .. }] if tool_name == "unknown"
        ));
    }

    // ── fold-tool-calls-into-process-tree 1.1/1.2：call id 上 wire ─────────

    /// ToolStart 携带 `ContentBlock::ToolUse` 的 id；同一调用的 ToolEnd（经
    /// `User(tool_result)` 查表）携带相等 id——前端按 id 配对调用与结果，
    /// 不再靠位置猜。
    #[test]
    fn tool_start_and_end_carry_the_same_tool_use_id() {
        let mut names = HashMap::new();
        let m = assistant_msg(serde_json::json!([
            {"type": "tool_use", "id": "tc-par-1", "name": "Read", "input": {"path": "src/main.rs"}}
        ]));
        let start = map_message("s1", &mut names, &m);
        assert!(matches!(
            &start[..],
            [DriverEvent::ToolStart { tool_use_id: Some(id), .. }] if id == "tc-par-1"
        ));

        let v = serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "tc-par-1", "content": "ok", "is_error": false}
            ]}
        });
        let m: Message = serde_json::from_value(v).expect("user message parses");
        let end = map_message("s1", &mut names, &m);
        assert!(matches!(
            &end[..],
            [DriverEvent::ToolEnd { tool_use_id: Some(id), .. }] if id == "tc-par-1"
        ));
    }

    /// 并行调用各带各的 id（互异），结果帧按各自 id 回流——并行同名工具的
    /// 精确配对正是本 change 的动机。
    #[test]
    fn parallel_tool_uses_carry_distinct_ids() {
        let mut names = HashMap::new();
        let m = assistant_msg(serde_json::json!([
            {"type": "tool_use", "id": "tc-a", "name": "Read", "input": {"path": "a"}},
            {"type": "tool_use", "id": "tc-b", "name": "Read", "input": {"path": "b"}}
        ]));
        let evts = map_message("s1", &mut names, &m);
        let ids: Vec<&String> = evts
            .iter()
            .filter_map(|e| match e {
                DriverEvent::ToolStart { tool_use_id, .. } => tool_use_id.as_ref(),
                _ => None,
            })
            .collect();
        assert_eq!(ids, [&"tc-a".to_string(), &"tc-b".to_string()]);
    }

    /// 缺失/空 `tool_use_id` 不上 wire（None，键省略）——空 id 会让无 id
    /// 调用在消费端错误互相配对。旧 JSON（无该键）反序列化为 None。
    #[test]
    fn missing_tool_use_id_is_none_and_omitted_from_the_wire() {
        // 反序列化姿态：旧报文（无 tool_use_id 键）→ None，不报错。
        let old = serde_json::json!({
            "type": "tool_end",
            "session_id": "s1",
            "tool_name": "Bash",
            "result": "ok"
        });
        let back: DriverEvent = serde_json::from_value(old).expect("legacy tool_end parses");
        assert!(matches!(
            back,
            DriverEvent::ToolEnd { tool_use_id: None, .. }
        ));

        // 序列化姿态：None 不产生键（旧字节形状零变化）。
        let ev = DriverEvent::ToolStart {
            session_id: "s1".into(),
            tool_name: "Bash".into(),
            args: serde_json::json!({"command": "ls"}),
            tool_use_id: None,
        };
        let j = serde_json::to_value(&ev).unwrap();
        assert!(j.get("tool_use_id").is_none(), "{j}");
        // 带值时键在且值正确。
        let ev = DriverEvent::ToolEnd {
            session_id: "s1".into(),
            tool_name: "Bash".into(),
            result: "ok".into(),
            tool_use_id: Some("tc-par-1".into()),
        };
        let j = serde_json::to_value(&ev).unwrap();
        assert_eq!(j["tool_use_id"], "tc-par-1");
    }

    #[test]
    fn result_success_maps_to_finished() {
        let mut names = HashMap::new();
        let v = serde_json::json!({
            "type": "result", "subtype": "success", "is_error": false,
            "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "session_id": "s1"
        });
        let m: Message = serde_json::from_value(v).expect("result parses");
        let evts = map_message("s1", &mut names, &m);
        assert!(matches!(&evts[..], [DriverEvent::Finished { .. }]));
    }

    #[test]
    fn result_error_maps_to_terminal_error() {
        let mut names = HashMap::new();
        let v = serde_json::json!({
            "type": "result", "subtype": "error_during_execution", "is_error": true,
            "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "session_id": "s1"
        });
        let m: Message = serde_json::from_value(v).expect("result parses");
        let evts = map_message("s1", &mut names, &m);
        assert!(matches!(
            &evts[..],
            [DriverEvent::Error { terminal: true, message, .. }] if message.contains("error_during_execution")
        ));
    }

    #[test]
    fn result_refusal_subtype_is_non_terminal() {
        // sebas-9pz ⑤: refusal (subtype carries "refusal") must NOT kill the
        // session — the agent declined but the process is healthy.
        let mut names = HashMap::new();
        let v = serde_json::json!({
            "type": "result", "subtype": "refusal", "is_error": true,
            "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "session_id": "s1"
        });
        let m: Message = serde_json::from_value(v).expect("result parses");
        let evts = map_message("s1", &mut names, &m);
        assert!(
            matches!(
                &evts[..],
                [DriverEvent::Error {
                    terminal: false,
                    ..
                }, DriverEvent::Finished { .. }]
            ),
            "refusal must be non-terminal AND close the turn with Finished, got {evts:?}"
        );
    }

    #[test]
    fn result_refusal_in_result_text_is_non_terminal() {
        // Some CLI builds report the refusal in the result body rather than
        // the subtype; both must be treated the same.
        let mut names = HashMap::new();
        let v = serde_json::json!({
            "type": "result", "subtype": "error_during_execution", "is_error": true,
            "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "session_id": "s1",
            "result": "The model returned a refusal to complete the request"
        });
        let m: Message = serde_json::from_value(v).expect("result parses");
        let evts = map_message("s1", &mut names, &m);
        assert!(
            matches!(
                &evts[..],
                [DriverEvent::Error { terminal: false, message, .. }, DriverEvent::Finished { .. }] if message.contains("refusal")
            ),
            "refusal in result text must be non-terminal AND close the turn, got {evts:?}"
        );
    }

    #[test]
    fn system_frames_are_dropped() {
        let mut names = HashMap::new();
        let v =
            serde_json::json!({"type": "system", "subtype": "thinking_tokens", "session_id": "s1"});
        let m: Message = serde_json::from_value(v).expect("system parses");
        assert!(map_message("s1", &mut names, &m).is_empty());
    }

    #[test]
    fn assistant_with_usage_emits_usage_update() {
        let mut names = HashMap::new();
        let m = assistant_msg_with_usage(
            serde_json::json!([{"type": "text", "text": "hello"}]),
            "claude-sonnet-4-20250514",
            123,
            456,
        );
        let evts = map_message("s1", &mut names, &m);
        // Text blocks are skipped (partials carry the text); usage still lands.
        assert_eq!(evts.len(), 1);
        match &evts[0] {
            DriverEvent::UsageUpdate { session_id, usage } => {
                assert_eq!(session_id, "s1");
                assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-20250514"));
                assert_eq!(usage.input_tokens, Some(123));
                assert_eq!(usage.output_tokens, Some(456));
            }
            _ => panic!("expected UsageUpdate"),
        }
    }

    #[test]
    fn assistant_without_usage_does_not_emit_usage_update() {
        let mut names = HashMap::new();
        let m = assistant_msg(serde_json::json!([{"type": "text", "text": "hi"}]));
        assert!(map_message("s1", &mut names, &m).is_empty());
    }

    #[test]
    fn result_success_with_usage_emits_usage_update() {
        let mut names = HashMap::new();
        let v = serde_json::json!({
            "type": "result", "subtype": "success", "is_error": false,
            "duration_ms": 100, "duration_api_ms": 80, "num_turns": 1, "session_id": "s1",
            "usage": {"input_tokens": 200, "output_tokens": 300}
        });
        let m: Message = serde_json::from_value(v).expect("result parses");
        let evts = map_message("s1", &mut names, &m);
        assert_eq!(evts.len(), 2);
        // usage 必须先于 Finished：引擎在 Finished 臂结算本地账本行，
        // 后到的 usage 会落进孤儿累计器被丢弃。
        match &evts[0] {
            DriverEvent::UsageUpdate { session_id, usage } => {
                assert_eq!(session_id, "s1");
                assert_eq!(usage.input_tokens, Some(200));
                assert_eq!(usage.output_tokens, Some(300));
                assert!(usage.model.is_none());
            }
            _ => panic!("expected UsageUpdate"),
        }
        assert!(matches!(&evts[1], DriverEvent::Finished { .. }));
    }

    #[test]
    fn system_session_start_emits_model_usage_update() {
        let mut names = HashMap::new();
        let v = serde_json::json!({
            "type": "system", "subtype": "session_start",
            "session_id": "s1", "model": "claude-opus-4-20250514"
        });
        let m: Message = serde_json::from_value(v).expect("system parses");
        let evts = map_message("s1", &mut names, &m);
        assert_eq!(evts.len(), 1);
        match &evts[0] {
            DriverEvent::UsageUpdate { session_id, usage } => {
                assert_eq!(session_id, "s1");
                assert_eq!(usage.model.as_deref(), Some("claude-opus-4-20250514"));
                assert!(usage.input_tokens.is_none());
                assert!(usage.output_tokens.is_none());
            }
            _ => panic!("expected UsageUpdate"),
        }
    }

    #[test]
    fn system_session_start_without_model_emits_nothing() {
        let mut names = HashMap::new();
        let v = serde_json::json!({
            "type": "system", "subtype": "session_start",
            "session_id": "s1"
        });
        let m: Message = serde_json::from_value(v).expect("system parses");
        let evts = map_message("s1", &mut names, &m);
        assert!(evts.is_empty());
    }

    // ---- workbench-composer-input-polish 2.1/2.2/2.3：别名表与模型观察 ----

    #[test]
    fn builtin_alias_table_carries_explicit_default_entry() {
        assert_eq!(
            builtin_claude_models(),
            vec![
                "default".to_string(),
                "fable".to_string(),
                "opus".to_string(),
                "sonnet".to_string(),
                "haiku".to_string()
            ]
        );
        assert_eq!(DEFAULT_CLAUDE_MODEL, "default");
    }

    // ---- fix-webui-streaming-liveness 1.1：launch 参数 ----

    #[test]
    fn launch_options_enable_partial_messages() {
        // fix-webui-streaming-liveness 1.1（D1）：launch 契约钉死——options
        // `include_partial_messages: true`。cc-agent-sdk 的 subprocess
        // transport 把该 flag 1:1 渲染成子进程命令行的
        // `--include-partial-messages`（真 CLI 据此发 stream_event 帧）。
        // cli_path 输入用显式 `.exe` 形态钉「原样透传」契约（跨平台稳定）；
        // 裸名字（"claude"）的按 PATH 解析契约由 win_exe 模块测试与
        // tests/win_exe_real_cli_smoke.rs 钉住。
        let options = claude_launch_options(
            "claude.exe".into(),
            None,
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            false,
            "s1".into(),
            Arc::new(|_: String| {}),
        );
        assert!(
            options.include_partial_messages,
            "partials must be requested at launch: --include-partial-messages"
        );
        // 其余装配原样透传（resume false → None；cli_path/cwd 钉住）。
        assert!(options.resume.is_none());
        assert_eq!(
            options.cli_path.as_deref(),
            Some(std::path::Path::new("claude.exe"))
        );
        assert!(options.cwd.is_none());

        // resume 形态：会话 id 原样携带。
        let resumed = claude_launch_options(
            "claude.exe".into(),
            None,
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            true,
            "conv-1".into(),
            Arc::new(|_: String| {}),
        );
        assert_eq!(resumed.resume.as_deref(), Some("conv-1"));
        assert!(resumed.include_partial_messages, "resume keeps partials on");
    }

    #[test]
    fn sdk_model_arg_maps_default_to_none_and_passes_ids_through() {
        // "default" 特判为 None（= SDK 语义「用 CLI 默认模型」）；其余词汇
        // （含全名 id）原样下发。
        assert_eq!(sdk_model_arg("default"), None);
        assert_eq!(sdk_model_arg("opus"), Some("opus"));
        assert_eq!(sdk_model_arg("claude-sonnet-4-20250514"), Some("claude-sonnet-4-20250514"));
    }

    #[test]
    fn sdk_model_arg_is_an_exact_match_case_sensitive() {
        // 词汇匹配是精确匹配（workbench-composer-input-polish 边界）：大小写
        // 变体与空白变体都不是 "default"，原样下发——模型 id 的合法性由
        // agent 侧裁决，驱动不做归一（配置覆盖表逐字直传的同一语义）。
        assert_eq!(sdk_model_arg("Default"), Some("Default"));
        assert_eq!(sdk_model_arg("DEFAULT"), Some("DEFAULT"));
        assert_eq!(sdk_model_arg(" default"), Some(" default"));
        assert_eq!(sdk_model_arg(""), Some(""), "empty id is passed through, not defaulted");
    }

    #[test]
    fn observed_model_reads_system_init_and_assistant_frames() {
        // fake-claude 帧序形状：system init 帧带 model（优先观察源）。
        let v = serde_json::json!({
            "type": "system", "subtype": "init",
            "session_id": "s1", "model": "fake",
            "cwd": "/tmp", "tools": ["Bash"]
        });
        let m: Message = serde_json::from_value(v).expect("init frame parses");
        assert_eq!(
            observed_model_from_frame(&m).as_deref(),
            Some("fake"),
            "system init frame carries the current model"
        );

        // assistant 帧兜底：message 内层 model 字段。
        let v = serde_json::json!({
            "type": "assistant",
            "message": {"role": "assistant", "content": [
                {"type": "text", "text": "hi"}
            ], "model": "claude-opus-4-20250514"}
        });
        let m: Message = serde_json::from_value(v).expect("assistant frame parses");
        assert_eq!(
            observed_model_from_frame(&m).as_deref(),
            Some("claude-opus-4-20250514")
        );

        // 无 model 字段的 assistant 帧 / Result / tool_result 帧：无观察。
        let m = assistant_msg(serde_json::json!([{"type": "text", "text": "hi"}]));
        assert_eq!(observed_model_from_frame(&m), None);
        let v = serde_json::json!({
            "type": "result", "subtype": "success", "is_error": false,
            "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "session_id": "s1",
            "usage": {"input_tokens": 1, "output_tokens": 2}
        });
        let m: Message = serde_json::from_value(v).expect("result parses");
        assert_eq!(observed_model_from_frame(&m), None, "result usage carries no model name");
    }

    #[test]
    fn observation_skips_frames_that_repeat_the_current_value() {
        // 纠偏判据（D5）：观察值 == 共享单元现值时不发 ModelChanged——
        // run() 循环的去重逻辑钉死为纯函数语义（先提取再比对）。
        let first = "fake";
        let mut observed: Option<String> = None;
        let v = serde_json::json!({
            "type": "system", "subtype": "init",
            "session_id": "s1", "model": first
        });
        let m: Message = serde_json::from_value(v).unwrap();
        let next = observed_model_from_frame(&m);
        assert_ne!(observed.as_deref(), next.as_deref(), "first observation changes");
        observed = next;
        // 同值帧不再触发。
        let again = observed_model_from_frame(&m);
        assert_eq!(observed.as_deref(), again.as_deref(), "repeat frame is a no-op");
    }
}
