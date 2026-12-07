//! 进程内 pi agent 驱动（embed-pi-agent-runtime D2–D6）。
//!
//! 每个会话一个命名线程（`pi-session-<routing_id>`），线程内建 asupersync
//! current-thread runtime（`blocking_threads(1, 2)`——没有 blocking pool 时
//! `spawn_blocking` 会内联执行，持久化 flock 自锁），并用
//! `catch_unwind(AssertUnwindSafe(..))` 包住 `block_on`：pi 内部 panic 只把
//! 该会话打成终态 `Error`，宿主进程与其它会话继续运行。
//!
//! 跨运行时桥：
//! - 命令：tokio 侧 `cmd_rx` → `futures::channel::mpsc::UnboundedSender`
//!   （任意运行时同步 send）→ 线程内 async 接收。
//! - 事件：线程 → `tokio::sync::mpsc::UnboundedSender<DriverEvent>`
//!   （同步 send，不依赖 tokio context）→ `DriverHandle::run` 转发到
//!   `DriverConfig::evt_tx`。
//! - 启动握手：std mpsc（spawn 侧用 `spawn_blocking` 等，带 startup timeout）。
//!
//! 凭据（D4）：`models.json` 桥提供 provider 级 baseUrl；密钥经内存
//! `AuthStorage::empty_at(<global_dir>/auth.json)` + `set(provider, ApiKey)`
//! 在会话创建后 `adopt_auth_storage` 注入——**不调用 `save()`、不写进程 env
//! 也不传 argv**。全局目录固定为 `StatePath::PiAgentDir`（`workspace_trust`
//! guard 的 `global_dir`），不读 `PI_CODING_AGENT_DIR`。

use crate::resume::{self, LocatedSession};
use crate::translate::{
    self, Translator, build_model_info, model_provider_index, resolve_model_ref, set_model_failure,
};
use futures::{FutureExt, StreamExt};
use pi::auth::{AuthCredential, AuthStorage};
use pi::sdk::{AbortHandle, AgentEvent, AgentSessionHandle, ModelRegistry, SessionOptions};
use pi::workspace_trust::{TrustInputs, WorkspaceTrustGuard, establish};
use sebas_acp::agent_driver::{AgentDriver, DriverConfig, DriverError, DriverHandle};
use sebas_acp::{DriverCommand, DriverEvent, AcpModelInfo};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

/// pi 会话的 sessions 目录缺省（pi 自身文档的默认落点）。
pub const DEFAULT_PI_SESSIONS_DIR: &str = "~/.pi/agent/sessions";

/// 会话线程栈（pi 内部有较深的解析/工具调用栈）。
const THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;
/// kill 后等待会话线程退出的上限（超时只记 warn，不再阻塞宿主）。
const THREAD_EXIT_TIMEOUT: Duration = Duration::from_secs(10);

/// 注入 pi 的内存凭据（provider 名 + 密钥真值）。
///
/// 真值只随 `EmbeddedPiDriver` 实例存活到会话创建；不落盘、不进 env/argv。
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderCredential {
    pub provider: String,
    pub api_key: String,
}

impl std::fmt::Debug for ProviderCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderCredential")
            .field("provider", &self.provider)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

impl ProviderCredential {
    pub fn new(provider: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            api_key: api_key.into(),
        }
    }
}

/// [`AgentDriver`] 的进程内实现：不 spawn 任何 pi 子进程。
#[derive(Debug, Clone, Default)]
pub struct EmbeddedPiDriver {
    sessions_dir: Option<String>,
    work_dir: Option<String>,
    /// 测试注入用；`None` → [`StatePath::PiAgentDir`]。
    global_dir: Option<PathBuf>,
    /// 会话创建时注入 pi 的 provider 凭据（内存，不落盘）。
    credentials: Vec<ProviderCredential>,
}

impl EmbeddedPiDriver {
    /// `sessions_dir` 为空时用 [`DEFAULT_PI_SESSIONS_DIR`]；`work_dir` 为空时
    /// 用进程当前目录。
    pub fn new(
        sessions_dir: impl Into<Option<String>>,
        work_dir: impl Into<Option<String>>,
    ) -> Self {
        Self {
            sessions_dir: sessions_dir.into(),
            work_dir: work_dir.into(),
            global_dir: None,
            credentials: Vec::new(),
        }
    }

    /// 会话创建期注入的凭据（每会话一份快照；之后轮换只影响新会话）。
    #[must_use]
    pub fn with_credentials(mut self, credentials: Vec<ProviderCredential>) -> Self {
        self.credentials = credentials;
        self
    }

    /// 覆盖 pi 全局目录（缺省 `<SEBAS_HOME>/pi-agent`）。测试隔离用。
    #[must_use]
    pub fn with_global_dir(mut self, global_dir: PathBuf) -> Self {
        self.global_dir = Some(global_dir);
        self
    }

    fn resolved_global_dir(&self) -> PathBuf {
        self.global_dir
            .clone()
            .unwrap_or_else(|| sebas_domain::state_paths::StatePath::PiAgentDir.resolve())
    }

    fn resolved_sessions_dir(&self) -> PathBuf {
        let raw = self
            .sessions_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_PI_SESSIONS_DIR);
        PathBuf::from(sebas_domain::prim::expand_tilde(raw))
    }

    fn resolved_work_dir(&self, cfg: &DriverConfig) -> PathBuf {
        if let Some(dir) = cfg.work_dir.as_deref().or(self.work_dir.as_deref())
            && !dir.trim().is_empty()
        {
            return PathBuf::from(sebas_domain::prim::expand_tilde(dir));
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
}

#[async_trait::async_trait]
impl AgentDriver for EmbeddedPiDriver {
    async fn spawn(&self, cfg: DriverConfig) -> Result<DriverHandle, DriverError> {
        let sessions_dir = self.resolved_sessions_dir();
        let global_dir = self.resolved_global_dir();
        let work_dir = self.resolved_work_dir(&cfg);
        let credentials = self.credentials.clone();

        // 恢复：按 pi 会话 id 定位持久化文件；找不到就诚实回落 fresh。
        let mut routing_id = cfg.session_id.clone();
        let mut resumed = false;
        let mut session_path: Option<PathBuf> = None;
        let mut header_provider: Option<String> = None;
        let mut header_model: Option<String> = None;
        if cfg.resume {
            let target = cfg
                .load_session_id
                .clone()
                .unwrap_or_else(|| cfg.session_id.clone());
            match resume::locate_session(&sessions_dir, &target) {
                Some(LocatedSession {
                    path,
                    provider,
                    model_id,
                }) => {
                    resumed = true;
                    session_path = Some(path);
                    header_provider = provider;
                    header_model = model_id;
                }
                None => {
                    let fresh = uuid::Uuid::new_v4().to_string();
                    tracing::warn!(
                        kind = %cfg.kind_slug,
                        old = %routing_id,
                        fresh = %fresh,
                        dir = %sessions_dir.display(),
                        "pi session not found for resume; falling back to a fresh session",
                    );
                    routing_id = fresh;
                }
            }
        }

        let request = SessionRequest {
            kind_slug: cfg.kind_slug.clone(),
            routing_id: routing_id.clone(),
            resumed,
            session_path,
            sessions_dir,
            global_dir,
            work_dir,
            credentials,
            header_provider,
            header_model,
        };

        let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<InitOutcome, String>>();
        let (evt_unbounded_tx, evt_unbounded_rx) = mpsc::unbounded_channel::<DriverEvent>();
        let (bridge_tx, bridge_rx) = futures::channel::mpsc::unbounded::<BridgeMsg>();
        let (exit_tx, exit_rx) = tokio::sync::oneshot::channel::<()>();
        let terminal_sent = cfg.terminal_sent.clone();
        let thread_evt_tx = evt_unbounded_tx.clone();

        let thread_name = format!("pi-session-{}", request.routing_id);
        std::thread::Builder::new()
            .name(thread_name)
            .stack_size(THREAD_STACK_BYTES)
            .spawn(move || {
                thread_entry(
                    request,
                    init_tx,
                    thread_evt_tx,
                    terminal_sent,
                    bridge_rx,
                    exit_tx,
                );
            })
            .map_err(|e| DriverError::Other(anyhow::anyhow!("spawn pi session thread: {e}")))?;

        // 同步握手：等待线程建好会话（startup timeout 兜底）。
        // 线程侧只回传一种 `Result<InitOutcome, String>`：外层是超时、
        // 中间是 spawn_blocking 的 JoinError、内层是通道 RecvError。
        let timeout = cfg.startup_timeout.max(Duration::from_millis(1));
        let init =
            tokio::time::timeout(timeout, tokio::task::spawn_blocking(move || init_rx.recv()))
                .await;
        let outcome = match init {
            Err(_) => {
                let _ = bridge_tx.unbounded_send(BridgeMsg::Shutdown);
                return Err(DriverError::Timeout(timeout));
            }
            Ok(Err(join)) => {
                return Err(DriverError::Other(anyhow::anyhow!(
                    "pi session handshake task failed: {join}"
                )));
            }
            Ok(Ok(Err(recv))) => {
                return Err(DriverError::Other(anyhow::anyhow!(
                    "pi session thread exited before completing the handshake: {recv}"
                )));
            }
            Ok(Ok(Ok(Ok(outcome)))) => outcome,
            Ok(Ok(Ok(Err(message)))) => {
                return Err(DriverError::Other(anyhow::anyhow!(message)));
            }
        };

        drop(evt_unbounded_tx);
        let run = run_loop(
            evt_unbounded_rx,
            cfg.evt_tx,
            cfg.cmd_rx,
            bridge_tx,
            cfg.cancel_rx,
            exit_rx,
        );

        Ok(DriverHandle {
            session_id: outcome.routing_id,
            resumed: outcome.resumed,
            acp_session_id: Some(outcome.pi_session_id),
            model: outcome.model,
            handshake: None,
            run: Box::pin(run),
        })
    }
}

struct SessionRequest {
    kind_slug: String,
    routing_id: String,
    resumed: bool,
    session_path: Option<PathBuf>,
    sessions_dir: PathBuf,
    global_dir: PathBuf,
    work_dir: PathBuf,
    credentials: Vec<ProviderCredential>,
    header_provider: Option<String>,
    header_model: Option<String>,
}

struct InitOutcome {
    routing_id: String,
    resumed: bool,
    pi_session_id: String,
    model: Option<AcpModelInfo>,
}

enum BridgeMsg {
    Command(DriverCommand),
    Shutdown,
}

fn thread_entry(
    request: SessionRequest,
    init_tx: std::sync::mpsc::Sender<Result<InitOutcome, String>>,
    evt_tx: mpsc::UnboundedSender<DriverEvent>,
    terminal_sent: Arc<AtomicBool>,
    bridge_rx: futures::channel::mpsc::UnboundedReceiver<BridgeMsg>,
    exit_tx: tokio::sync::oneshot::Sender<()>,
) {
    let panic_session_id = request.routing_id.clone();
    let panic_evt_tx = evt_tx.clone();
    let panic_terminal = Arc::clone(&terminal_sent);
    let panic_init_tx = init_tx.clone();

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let runtime = match asupersync::runtime::RuntimeBuilder::current_thread()
            .blocking_threads(1, 2)
            .build()
        {
            Ok(runtime) => runtime,
            Err(e) => {
                let message = format!("build pi session runtime: {e}");
                let _ = init_tx.send(Err(message.clone()));
                return Err(message);
            }
        };
        runtime.block_on(thread_main(
            request,
            init_tx,
            evt_tx,
            Arc::clone(&terminal_sent),
            bridge_rx,
        ))
    }));

    match caught {
        Ok(Ok(())) => {}
        Ok(Err(message)) => {
            tracing::warn!(
                session_id = %panic_session_id,
                error = %message,
                "pi session thread stopped",
            );
        }
        Err(payload) => {
            let message = panic_message(payload.as_ref());
            tracing::error!(
                session_id = %panic_session_id,
                panic = %message,
                "pi session panicked; contained to this session",
            );
            let _ = panic_init_tx.send(Err(format!("pi session panicked: {message}")));
            panic_terminal.store(true, Ordering::SeqCst);
            let _ = panic_evt_tx.send(DriverEvent::Error {
                session_id: panic_session_id.clone(),
                message: format!("pi 会话 panic: {message}"),
                terminal: true,
            });
        }
    }
    let _ = exit_tx.send(());
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

async fn thread_main(
    request: SessionRequest,
    init_tx: std::sync::mpsc::Sender<Result<InitOutcome, String>>,
    evt_tx: mpsc::UnboundedSender<DriverEvent>,
    terminal_sent: Arc<AtomicBool>,
    bridge_rx: futures::channel::mpsc::UnboundedReceiver<BridgeMsg>,
) -> Result<(), String> {
    let built = match build_session(&request).await {
        Ok(built) => built,
        Err(message) => {
            let _ = init_tx.send(Err(message.clone()));
            return Err(message);
        }
    };
    let _ = init_tx.send(Ok(InitOutcome {
        routing_id: built.routing_id.clone(),
        resumed: built.resumed,
        pi_session_id: built.pi_session_id.clone(),
        model: built.model.clone(),
    }));

    let mut context = LoopContext {
        session_id: built.routing_id.clone(),
        evt_tx,
        terminal_sent,
        translator: Arc::new(Mutex::new(Translator::new())),
        model_index: built.model_index,
    };
    let mut handle = built.handle;
    let result = command_loop(&mut handle, bridge_rx, &mut context).await;
    let _ = handle.shutdown_owned_resources().await;
    result
}

struct BuiltSession {
    handle: AgentSessionHandle,
    routing_id: String,
    resumed: bool,
    pi_session_id: String,
    model: Option<AcpModelInfo>,
    model_index: HashMap<String, String>,
}

async fn build_session(request: &SessionRequest) -> Result<BuiltSession, String> {
    let global_dir = &request.global_dir;
    let models_path = global_dir.join("models.json");

    let mut auth = AuthStorage::empty_at(global_dir.join("auth.json"));
    for credential in &request.credentials {
        auth.set(
            credential.provider.clone(),
            AuthCredential::ApiKey {
                key: credential.api_key.clone(),
            },
        );
    }
    let registry = ModelRegistry::load(&auth, Some(models_path));
    let model_index = model_provider_index(&registry);

    let header = match (&request.header_provider, &request.header_model) {
        (Some(provider), Some(model)) => Some((provider.as_str(), model.as_str())),
        _ => None,
    };
    let (provider, model, api_key) = pick_model(&registry, &request.credentials, header)?;

    let trust_inputs = TrustInputs {
        cli_trust: false,
        trust_all_workspaces: true,
        env_override: None,
        interactive: false,
    };
    let trust_store = global_dir.join("workspace-trust.json");
    let trust_state = establish(&request.work_dir, &trust_store, &trust_inputs, |_| {
        Ok(false)
    })
    .map_err(|e| format!("establish pi workspace trust: {e}"))?;
    let guard = WorkspaceTrustGuard::from_established(
        &request.work_dir,
        &trust_state,
        &trust_inputs,
        global_dir,
        None,
    );

    let options = SessionOptions {
        provider: Some(provider),
        model: Some(model),
        api_key: Some(api_key),
        working_directory: Some(request.work_dir.clone()),
        workspace_trusted: true,
        workspace_trust_guard: Some(guard),
        no_session: false,
        session_path: request.session_path.clone(),
        session_dir: Some(request.sessions_dir.clone()),
        // 显式钉死 package root（SDK 缺省回落 `Config::package_dir()`，会读
        // `PI_CODING_AGENT_DIR`/`PI_PACKAGE_DIR` 甚至 `~/.pi`）。prompt 的文档
        // 发现只允许指向 sebas 自己的全局目录。
        package_dir: Some(request.global_dir.join("packages")),
        extension_paths: Vec::new(),
        no_context_files: false,
        ..SessionOptions::default()
    };

    let mut resumed = request.resumed;
    let mut routing_id = request.routing_id.clone();
    let mut handle = match pi::sdk::create_agent_session(options.clone()).await {
        Ok(handle) => handle,
        Err(error) if request.session_path.is_some() => {
            // 恢复了但加载失败（文件损坏等）：诚实回落 fresh，不伪造续接。
            let fresh = uuid::Uuid::new_v4().to_string();
            tracing::warn!(
                kind = %request.kind_slug,
                old = %routing_id,
                fresh = %fresh,
                error = %error,
                "pi session load failed; falling back to a fresh session",
            );
            let fresh_options = SessionOptions {
                session_path: None,
                ..options
            };
            let handle = pi::sdk::create_agent_session(fresh_options)
                .await
                .map_err(|e| format!("create fresh pi session after rejected resume: {e}"))?;
            resumed = false;
            routing_id = fresh;
            handle
        }
        Err(error) => return Err(format!("create pi session: {error}")),
    };

    handle.adopt_auth_storage(auth);

    let state = handle
        .state()
        .await
        .map_err(|e| format!("read pi session state: {e}"))?;
    let pi_session_id = state
        .session_id
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| "pi session has no session id".to_string())?;
    let model = build_model_info(&registry, handle.model());

    Ok(BuiltSession {
        handle,
        routing_id,
        resumed,
        pi_session_id,
        model,
        model_index,
    })
}

/// 选一个可用模型：恢复时优先对齐原会话的 provider/model；否则取第一条
/// 有内存凭据的 ready 模型。无可用模型 → 如实失败（不猜）。
fn pick_model(
    registry: &ModelRegistry,
    credentials: &[ProviderCredential],
    header: Option<(&str, &str)>,
) -> Result<(String, String, String), String> {
    let credential_for = |provider: &str| {
        credentials
            .iter()
            .find(|c| c.provider.eq_ignore_ascii_case(provider))
            .map(|c| c.api_key.clone())
    };

    if let Some((provider, model_id)) = header
        && let Some(entry) = registry.models().iter().find(|entry| {
            entry.model.provider.eq_ignore_ascii_case(provider)
                && entry.model.id.eq_ignore_ascii_case(model_id)
        })
    {
        // 只用内存凭据：`entry.api_key` 来自 models.json，桥写的是
        // `${SEBAS_PI_KEY_n}` 占位且 models.rs 不解析 `${}`——拿它建会话只会
        // 把占位串发到上游换 401。
        let key = credential_for(provider)
            .ok_or_else(|| format!("no in-memory credential for provider {provider:?}"))?;
        return Ok((entry.model.provider.clone(), entry.model.id.clone(), key));
    }

    for credential in credentials {
        if let Some(entry) = registry.models().iter().find(|entry| {
            entry
                .model
                .provider
                .eq_ignore_ascii_case(&credential.provider)
        }) {
            return Ok((
                entry.model.provider.clone(),
                entry.model.id.clone(),
                credential.api_key.clone(),
            ));
        }
    }

    // 不再从 registry 的 `entry.api_key` 兜底：它不是用户真值（见上），
    // 无内存凭据就明确失败，让调用方看到「凭据缺失」而不是上游 401。
    let providers: Vec<&str> = credentials.iter().map(|c| c.provider.as_str()).collect();
    Err(format!(
        "no usable pi model for providers {providers:?}: no in-memory credentials match any \
         model from models.json ({} models); refusing to use on-disk apiKey placeholders",
        registry.models().len()
    ))
}

struct LoopContext {
    session_id: String,
    evt_tx: mpsc::UnboundedSender<DriverEvent>,
    terminal_sent: Arc<AtomicBool>,
    translator: Arc<Mutex<Translator>>,
    model_index: HashMap<String, String>,
}

fn send_event(
    evt_tx: &mpsc::UnboundedSender<DriverEvent>,
    terminal_sent: &AtomicBool,
    event: DriverEvent,
) -> bool {
    if matches!(&event, DriverEvent::Error { terminal: true, .. }) {
        terminal_sent.store(true, Ordering::SeqCst);
    }
    evt_tx.send(event).is_ok()
}

enum IdleAction {
    Prompt(String),
    Continue,
}

async fn command_loop(
    handle: &mut AgentSessionHandle,
    mut bridge_rx: futures::channel::mpsc::UnboundedReceiver<BridgeMsg>,
    context: &mut LoopContext,
) -> Result<(), String> {
    let mut queued: VecDeque<DriverCommand> = VecDeque::new();
    loop {
        while let Some(command) = queued.pop_front() {
            match handle_idle_command(handle, command, context).await {
                IdleAction::Prompt(prompt) => {
                    run_turn(handle, prompt, &mut bridge_rx, &mut queued, context).await;
                }
                IdleAction::Continue => {}
            }
        }
        match bridge_rx.next().await {
            None => return Ok(()),
            Some(BridgeMsg::Shutdown) => return Ok(()),
            Some(BridgeMsg::Command(command)) => queued.push_back(command),
        }
    }
}

async fn handle_idle_command(
    handle: &mut AgentSessionHandle,
    command: DriverCommand,
    context: &mut LoopContext,
) -> IdleAction {
    match command {
        DriverCommand::CreateSession { prompt, .. } | DriverCommand::ContinueSession { prompt, .. } => {
            IdleAction::Prompt(prompt)
        }
        DriverCommand::Cancel { .. } => {
            // 空闲期取消没有在飞回合：不发 Finished（没有回合可收尾），会话可用。
            IdleAction::Continue
        }
        DriverCommand::SetModel { model_id, .. } => {
            let Some((provider, bare)) = resolve_model_ref(&model_id, &context.model_index) else {
                let _ = send_event(
                    &context.evt_tx,
                    &context.terminal_sent,
                    set_model_failure(
                        &context.session_id,
                        &model_id,
                        "需 provider/id 形式（或握手期已知的模型 id）",
                    ),
                );
                return IdleAction::Continue;
            };
            match handle.set_model(&provider, &bare).await {
                Ok(()) => {
                    context.model_index.insert(bare, provider);
                    let _ = send_event(
                        &context.evt_tx,
                        &context.terminal_sent,
                        DriverEvent::ModelChanged {
                            session_id: context.session_id.clone(),
                            model_id,
                        },
                    );
                }
                Err(error) => {
                    let _ = send_event(
                        &context.evt_tx,
                        &context.terminal_sent,
                        set_model_failure(&context.session_id, &model_id, &error.to_string()),
                    );
                }
            }
            IdleAction::Continue
        }
        DriverCommand::SetMode { mode, .. } => {
            // pi 无权限系统：非终态「不支持」，会话存活（看门狗周期探针容忍）。
            let _ = send_event(
                &context.evt_tx,
                &context.terminal_sent,
                DriverEvent::Error {
                    session_id: context.session_id.clone(),
                    message: format!(
                        "set mode {mode:?} 需要支持权限模式的执行体；pi agent 无权限系统，不支持，模式未变"
                    ),
                    terminal: false,
                },
            );
            IdleAction::Continue
        }
        DriverCommand::PermissionReply { .. } => {
            tracing::debug!("ignoring unexpected PermissionReply on pi session");
            IdleAction::Continue
        }
    }
}

async fn run_turn(
    handle: &mut AgentSessionHandle,
    prompt: String,
    bridge_rx: &mut futures::channel::mpsc::UnboundedReceiver<BridgeMsg>,
    queued: &mut VecDeque<DriverCommand>,
    context: &mut LoopContext,
) {
    // （3.4 单测钩子）注入 panic：验证会话级 catch_unwind 隔离。
    #[cfg(test)]
    if prompt == crate::TEST_PANIC_PROMPT {
        panic!("injected pi panic for isolation test");
    }

    if let Ok(mut translator) = context.translator.lock() {
        translator.begin_turn();
    }

    let callback = {
        let evt_tx = context.evt_tx.clone();
        let terminal_sent = Arc::clone(&context.terminal_sent);
        let session_id = context.session_id.clone();
        let translator = Arc::clone(&context.translator);
        move |event: AgentEvent| {
            let events = {
                let mut guard = match translator.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                translate::translate_agent_event(&session_id, &event, &mut guard)
            };
            for event in events {
                let _ = send_event(&evt_tx, &terminal_sent, event);
            }
        }
    };

    let (abort, signal) = AbortHandle::new();
    let mut turn = Box::pin(handle.prompt_with_abort(prompt, signal, callback)).fuse();
    let mut cancelled = false;

    let outcome = loop {
        futures::select! {
            result = &mut turn => break result,
            message = bridge_rx.next().fuse() => {
                match message {
                    None | Some(BridgeMsg::Shutdown) => {
                        abort.abort();
                        // 关机路径不再等 pi 收尾（run 侧有线程退出超时兜底）。
                        return;
                    }
                    Some(BridgeMsg::Command(DriverCommand::Cancel { .. })) => {
                        cancelled = true;
                        abort.abort();
                    }
                    Some(BridgeMsg::Command(other)) => queued.push_back(other),
                }
            }
        }
    };

    if let Err(error) = &outcome
        && !cancelled
    {
        let _ = send_event(
            &context.evt_tx,
            &context.terminal_sent,
            DriverEvent::Error {
                session_id: context.session_id.clone(),
                message: format!("pi prompt 失败: {error}"),
                terminal: false,
            },
        );
    }
    // 回合 settle：唯一 Finished 锚点（取消同样收尾）。
    let _ = send_event(
        &context.evt_tx,
        &context.terminal_sent,
        DriverEvent::Finished {
            session_id: context.session_id.clone(),
        },
    );
}

#[allow(clippy::too_many_arguments)]
async fn run_loop(
    mut evt_rx: mpsc::UnboundedReceiver<DriverEvent>,
    evt_tx: mpsc::Sender<DriverEvent>,
    mut cmd_rx: mpsc::Receiver<DriverCommand>,
    bridge_tx: futures::channel::mpsc::UnboundedSender<BridgeMsg>,
    mut cancel_rx: tokio::sync::oneshot::Receiver<()>,
    mut exit_rx: tokio::sync::oneshot::Receiver<()>,
) {
    let mut thread_exited = false;
    loop {
        tokio::select! {
            biased;
            _ = &mut cancel_rx => {
                let _ = bridge_tx.unbounded_send(BridgeMsg::Shutdown);
                break;
            }
            event = evt_rx.recv() => {
                let Some(event) = event else {
                    let _ = bridge_tx.unbounded_send(BridgeMsg::Shutdown);
                    break;
                };
                let terminal = matches!(event, DriverEvent::Error { terminal: true, .. });
                if evt_tx.send(event).await.is_err() {
                    break;
                }
                if terminal {
                    break;
                }
            }
            command = cmd_rx.recv() => {
                match command {
                    Some(command) => {
                        if bridge_tx.unbounded_send(BridgeMsg::Command(command)).is_err() {
                            break;
                        }
                    }
                    None => {
                        let _ = bridge_tx.unbounded_send(BridgeMsg::Shutdown);
                        break;
                    }
                }
            }
            _ = &mut exit_rx => {
                thread_exited = true;
                break;
            }
        }
    }
    drop(bridge_tx);
    if !thread_exited
        && tokio::time::timeout(THREAD_EXIT_TIMEOUT, &mut exit_rx)
            .await
            .is_err()
    {
        tracing::warn!("pi session thread did not exit within {THREAD_EXIT_TIMEOUT:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sebas_acp::{DriverCommand, DriverEvent};

    /// 测试会话：与 `SessionManager` 同形的接线（cmd/evt/cancel/run）。
    struct TestSession {
        cmd_tx: mpsc::Sender<DriverCommand>,
        evt_rx: mpsc::Receiver<DriverEvent>,
        cancel_tx: Option<tokio::sync::oneshot::Sender<()>>,
        run_task: Option<tokio::task::JoinHandle<()>>,
    }

    impl TestSession {
        async fn send(&self, command: DriverCommand) {
            self.cmd_tx.send(command).await.expect("cmd channel");
        }

        async fn next_event(&mut self, timeout: Duration) -> Option<DriverEvent> {
            tokio::time::timeout(timeout, self.evt_rx.recv())
                .await
                .ok()
                .flatten()
        }

        async fn collect_until_terminal(&mut self, timeout: Duration) -> Vec<DriverEvent> {
            let mut events = Vec::new();
            let deadline = tokio::time::Instant::now() + timeout;
            loop {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                let Some(event) = self.next_event(left).await else {
                    return events;
                };
                let terminal = matches!(event, DriverEvent::Error { terminal: true, .. });
                events.push(event);
                if terminal {
                    return events;
                }
            }
        }

        async fn cancel_and_join(&mut self, timeout: Duration) -> bool {
            if let Some(tx) = self.cancel_tx.take() {
                let _ = tx.send(());
            }
            match self.run_task.take() {
                Some(task) => tokio::time::timeout(timeout, task).await.is_ok(),
                None => true,
            }
        }
    }

    /// 建一个只落临时目录的场景：`models.json` 指向不可拨的占位端点（这些
    /// 用例不发上游请求），凭据全在内存。
    fn panic_fixture() -> (tempfile::TempDir, EmbeddedPiDriver) {
        let root = tempfile::tempdir().expect("temp dir");
        let global = root.path().join("pi-agent");
        let sessions = root.path().join("sessions");
        let work = root.path().join("work");
        for dir in [&global, &sessions, &work] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(
            global.join("models.json"),
            serde_json::json!({
                "providers": {"anthropic": {"baseUrl": "http://127.0.0.1:1", "apiKey": "dummy"}}
            })
            .to_string(),
        )
        .unwrap();
        let driver = EmbeddedPiDriver::new(
            Some(sessions.to_string_lossy().into_owned()),
            Some(work.to_string_lossy().into_owned()),
        )
        .with_global_dir(global)
        .with_credentials(vec![ProviderCredential::new("anthropic", "dummy")]);
        (root, driver)
    }

    async fn spawn_test_session(
        driver: &EmbeddedPiDriver,
        work_dir: std::path::PathBuf,
        routing_id: &str,
    ) -> TestSession {
        let (evt_tx, evt_rx) = mpsc::channel(64);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        let cfg = DriverConfig {
            kind_slug: "pi".into(),
            command: Vec::new(),
            work_dir: Some(work_dir.to_string_lossy().into_owned()),
            extra_env: Vec::new(),
            session_id: routing_id.to_string(),
            load_session_id: None,
            resume: false,
            startup_timeout: Duration::from_secs(60),
            evt_tx,
            cmd_rx,
            cancel_rx,
            pending_perms: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            terminal_sent: Arc::new(AtomicBool::new(false)),
        };
        let mut handle = driver.spawn(cfg).await.expect("spawn test session");
        let run = std::mem::replace(&mut handle.run, Box::pin(std::future::pending()));
        TestSession {
            cmd_tx,
            evt_rx,
            cancel_tx: Some(cancel_tx),
            run_task: Some(tokio::spawn(run)),
        }
    }

    /// 环境变量类断言走子进程：本进程不 `set_var`（并行测试里改全局 env 会
    /// 污染其它用例），而是把测试二进制自己以标记 env 重跑一次。
    #[test]
    fn global_dir_ignores_pi_coding_agent_dir() {
        if std::env::var("SEBAS_PI_EMBEDDED_PROBE_CHILD").is_ok() {
            let resolved = EmbeddedPiDriver::default().resolved_global_dir();
            let sebas_home = std::env::var("SEBAS_HOME").expect("SEBAS_HOME pinned");
            assert_eq!(
                resolved,
                PathBuf::from(sebas_home).join("pi-agent"),
                "global_dir must derive from the sebas home mapping"
            );
            assert_eq!(
                std::env::var("PI_CODING_AGENT_DIR").as_deref(),
                Ok("/tmp/foreign-pi-agent"),
                "child must run with the foreign env in place"
            );
            return;
        }

        let exe = std::env::current_exe().expect("current test binary");
        let tmp = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "driver::tests::global_dir_ignores_pi_coding_agent_dir",
                "--nocapture",
            ])
            .env("SEBAS_PI_EMBEDDED_PROBE_CHILD", "1")
            .env("SEBAS_HOME", tmp.path())
            .env("PI_CODING_AGENT_DIR", "/tmp/foreign-pi-agent")
            .status()
            .expect("spawn probe child");
        assert!(status.success(), "probe child failed: {status}");
    }

    /// 3.4：一个会话内 panic 只把该会话打成终态错误，另一个会话继续可用。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn panic_in_session_is_contained() {
        let (root, driver) = panic_fixture();
        let work = root.path().join("work");
        let mut panicking = spawn_test_session(&driver, work.clone(), "route-panic").await;
        let mut survivor = spawn_test_session(&driver, work, "route-survivor").await;

        panicking
            .send(DriverCommand::CreateSession {
                session_id: "route-panic".into(),
                prompt: crate::TEST_PANIC_PROMPT.into(),
            })
            .await;
        let events = panicking
            .collect_until_terminal(Duration::from_secs(60))
            .await;
        let terminal = events.iter().find_map(|event| match event {
            DriverEvent::Error {
                message,
                terminal: true,
                ..
            } => Some(message.clone()),
            _ => None,
        });
        let terminal = terminal.expect("panic must surface as a terminal Error");
        assert!(
            terminal.contains("panic"),
            "terminal error should name the panic: {terminal}"
        );
        assert!(
            panicking.cancel_and_join(Duration::from_secs(20)).await,
            "panicking session run future must finish"
        );

        // 宿主与另一个会话不受影响：SetMode 仍能收到非终态回执。
        survivor
            .send(DriverCommand::SetMode {
                session_id: "route-survivor".into(),
                mode: "allow".into(),
            })
            .await;
        let event = survivor
            .next_event(Duration::from_secs(20))
            .await
            .expect("survivor session still responds");
        assert!(
            matches!(&event, DriverEvent::Error { terminal: false, message, .. } if message.contains("不支持")),
            "survivor session must be alive: {event:?}"
        );
        assert!(
            survivor.cancel_and_join(Duration::from_secs(20)).await,
            "survivor session must shut down cleanly"
        );
    }
}
