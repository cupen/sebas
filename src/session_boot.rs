//! ACP 会话生命周期：spawn/resume/restore、事件泵、排队 prompt 冲刷。
//!
//! 从 `run.rs` 拆出（原文件 922 行混了编排/分发/会话/WS 四个职责）。
//! 对外的稳定入口经 `crate::run` 的 re-export 暴露，integration tests 路径不变。
//!
//! **与飞书解耦（本模块的边界契约）**：本文件的每个函数只依赖 ACP
//! manager + router——不 import 任何 `sebas_feishu` 类型，不持 HTTP 客户端。
//! 飞书侧的呈现（种子卡发送 / root message_id 记录 / 初始 reaction）是
//! dispatch 层的编排职责（见 `crate::dispatch::seed_and_send_root_card`）：
//! ACP 生命周期 → router 状态，飞书卡片 → Out 指令副作用，两条线在此分离。

use sebas_acp::manager::SessionManager;
use sebas_acp::session::{DriverCommand, DriverEvent};
use sebas_channels::ChannelKey;
use sebas_dispatch::engine::DispatchHandle;
use sebas_domain::vocabulary::SessionMode;
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, warn};

/// Create the ACP session, send the initial prompt, and flip the router's
/// Spawning placeholder to Active (draining queued prompts). No Feishu side
/// effects, no event pump, no pending flush — the caller sequences those so
/// the root card can go out before the pump starts. Returns a clone of the
/// session's event receiver taken BEFORE the initial prompt is sent, so a
/// crash-on-first-prompt terminal event survives the wrapper's eager table
/// removal (D6). `pub` for integration tests (tests/acp_session_mapping_test.rs);
/// not part of the stable API.
///
/// `model`（add-acp-model-selection D3）：创建时请求的模型 id。`Some` 时在
/// 会话建立后、首 prompt 前经 `SetModel` 应用（失败报非致命错误、会话仍
/// 可对话）；`None` = 用 agent 默认模型。
///
/// `mode`（sebas-san / sebas-da14）：创建时请求的权限模式。`Some` 时在会话
/// 建立后、首 prompt 前经 `SetMode` 应用并登记在途切换——driver 的
/// `ModeChanged` / 「模式未变」错误由引擎消费成回执（失败回滚 desired）。
///
/// 返回 `(session_id, pending, rx, model_info)`：`model_info` 是 spawn
/// outcome 携带的模型选择面（agent 的 configOptions），调用方把它写入
/// session 映射供快照暴露。
#[allow(clippy::too_many_arguments)]
pub async fn acp_spawn_and_activate(
    mgr: &Arc<SessionManager>,
    router: &DispatchHandle,
    key: &ChannelKey,
    prompt: &str,
    kind: &str,
    command: Vec<String>,
    work_dir: Option<String>,
    model: Option<String>,
    mode: Option<String>,
) -> anyhow::Result<(
    String,
    Vec<String>,
    std::sync::Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<sebas_acp::session::DriverEvent>>>,
    Option<sebas_acp::AcpModelInfo>,
)> {
    let (extra_env, full_command) = (Vec::new(), command);
    let session_id = mgr
        .create_session(kind, full_command, work_dir, extra_env, prompt.to_string())
        .await?;
    // Clone the event receiver IMMEDIATELY after create_session returns Ok
    // (entry is in the table, session alive — before any slow I/O or prompt
    // send). This guarantees that if the agent crashes on the first prompt
    // (D6 target), the buffered terminal event survives the wrapper's eager
    // table removal — the dropped entry only releases the manager's Arc
    // clone, not this consumer's.
    let rx = mgr
        .event_rx(&session_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("no event_rx for freshly-created session"))?;
    // create-with-model（D3）：会话建立后、首 prompt 前应用请求的模型。失败
    // 不 abort 会话——记录 warn，模型保持 agent 默认（webui 报非致命错误）。
    if let Some(model_id) = model
        && let Err(e) = mgr.set_model(&session_id, &model_id).await
    {
        tracing::warn!(
            %session_id,
            model_id,
            error = %e,
            "create-with-model failed (non-fatal; session uses its default model)"
        );
    }
    // create-with-mode：会话建立后、首 prompt 前应用请求的权限模式（与 model
    // 同序）。先登记在途切换——驱动随后发的 ModeChanged / 「模式未变」错误由
    // 引擎消费成回执；投递失败不 abort 会话（会话沿用 agent 自己的模式）。
    if let Some(mode) = mode.as_deref() {
        router
            .register_pending_mode_switch(&session_id, mode, SessionMode::Ask)
            .await;
        if let Err(e) = mgr.set_mode(&session_id, mode).await {
            tracing::warn!(
                %session_id,
                mode,
                error = %e,
                "create-with-mode delivery failed (non-fatal; session keeps its own mode)"
            );
            router
                .report_mode_switch_delivery_failed(&session_id, mode, &format!("{e}"))
                .await;
        }
    }
    // 空 prompt = 激活语义（workbench-live-conversation-flow 3.1）：只建
    // 会话与握手、不跑首轮。通用 ACP driver 的 session/new（含模型广告）
    // 在握手期已完成；空串不触发任何回合。
    if !prompt.is_empty() {
        mgr.send(
            &session_id,
            DriverCommand::CreateSession {
                session_id: session_id.clone(),
                prompt: prompt.to_string(),
            },
        )
        .await?;
    }
    // Persist the driver-reported real ACP session id (native-ACP agents) on
    // the routing id so a later resume loads the conversation by the id the
    // agent actually knows (acp-session-mapping 场景 1). `None` is a no-op —
    // the routing id is the conversation id there.
    let acp_session_id = mgr.get_acp_session_id(&session_id).await;
    // 模型选择面：spawn outcome 里 driver 上报的 configOptions 解析结果，
    // 一并写入映射供快照暴露（current_model + available_models）。
    let model_info = mgr.get_model_info(&session_id).await;
    let pending = router
        .activate(key, session_id.clone(), acp_session_id, model_info.clone())
        .await;
    Ok((session_id, pending, rx, model_info))
}

/// Resume variant of [`acp_spawn_and_activate`] (openspec/specs/session-lifecycle/spec.md): ask the
/// agent to `resume` the persisted conversation id (the manager transparently
/// falls back to a fresh session when the id is rejected — sebas-dk8.4), then
/// push the triggering prompt as a continuation and flip the router's
/// placeholder to Active. The returned bool is `SpawnOutcome.resumed` — false
/// means the old conversation is gone and the id is a fresh one. The event
/// receiver is cloned IMMEDIATELY after the spawn returns, before any slow
/// I/O (D6).
///
/// `model`（add-acp-model-selection）：`Some` 时在 resume（或 fallback-fresh）
/// 建立后、首 prompt 前经 `SetModel` 应用；`None` = 沿用 agent 会话设置的
/// 模型（resume 加载的会话自带其模型状态）。
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub async fn acp_resume_and_activate(
    mgr: &Arc<SessionManager>,
    router: &DispatchHandle,
    key: &ChannelKey,
    old_session_id: &str,
    prompt: &str,
    kind: &str,
    command: Vec<String>,
    work_dir: Option<String>,
    model: Option<String>,
) -> anyhow::Result<(
    String,
    Vec<String>,
    std::sync::Arc<
        tokio::sync::Mutex<tokio::sync::mpsc::Receiver<sebas_acp::session::DriverEvent>>,
    >,
    bool,
)> {
    let (extra_env, full_command) = (Vec::new(), command);
    // Resume by the agent's real ACP session id when the persisted mapping
    // for `key` has one (native-ACP agents like opencode address a
    // conversation by their OWN id, not sebas's routing uuid); `None` keeps
    // the legacy routing-id-as-load-target behavior for agents/records
    // without a distinct id. On a load rejection the manager's fresh
    // fallback proceeds and the returned outcome's `acp_session_id` carries
    // the NEW session's id under the NEW routing id.
    let acp_session_id = router.map.acp_session_id_for(key).await;
    let outcome = mgr
        .resume_session(
            kind,
            full_command,
            work_dir,
            extra_env,
            old_session_id,
            acp_session_id.clone(),
        )
        .await?;
    let session_id = outcome.session_id.clone();
    // 诚实回退（load 被拒 / 无映射）：把原映射（old routing id ↔ 旧真实 id）
    // 归档为 dormant 记录，保留在存储里供未来 load 寻址（D4：不因一次失败
    // 而抹除）。成功 load 时路由 id 不变、映射原位更新，无需归档。
    let is_fallback = !outcome.resumed;
    if is_fallback {
        router
            .map
            .preserve_closed_mapping(key, old_session_id, acp_session_id)
            .await;
    }
    let rx = mgr
        .event_rx(&session_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("no event_rx for freshly-resumed session"))?;
    // create-with-model 语义同样适用于 resume（会话建立后、首 prompt 前）。
    if let Some(model_id) = model
        && let Err(e) = mgr.set_model(&session_id, &model_id).await
    {
        tracing::warn!(
            %session_id,
            model_id,
            error = %e,
            "resume-with-model failed (non-fatal; session keeps its current model)"
        );
    }
    // The triggering prompt rides as a continuation: for a resumed session
    // it appends to the loaded conversation; for a fallback-fresh session
    // it is simply the first prompt (run_main drives both through
    // `send_prompt`).
    // 空 prompt = 激活语义（聚焦即拉起）：加载历史对话但不跑首轮。
    if !prompt.is_empty() {
        mgr.send(
            &session_id,
            DriverCommand::ContinueSession {
                session_id: session_id.clone(),
                prompt: prompt.to_string(),
            },
        )
        .await?;
    }
    // Persist the (possibly NEW) real ACP session id: a successful load
    // re-records the loaded id under the same routing id; a fallback-fresh
    // session records the new session's id under the new routing id.
    let new_acp_session_id = mgr.get_acp_session_id(&session_id).await;
    let model_info = mgr.get_model_info(&session_id).await;
    let pending = router
        .activate(key, session_id.clone(), new_acp_session_id, model_info)
        .await;
    Ok((session_id, pending, rx, outcome.resumed))
}

/// Flush prompts queued during spawn as ONE ContinueSession (one-by-one
/// would violate ACP's one-prompt-in-flight rule). `pub` for tests.
pub async fn flush_pending_prompts(
    mgr: &Arc<SessionManager>,
    session_id: &str,
    pending: Vec<String>,
) -> anyhow::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    mgr.send(
        session_id,
        DriverCommand::ContinueSession {
            session_id: session_id.to_string(),
            prompt: pending.join("\n"),
        },
    )
    .await
}

/// Drain ACP events for one session, accumulating them into CardState and
/// flushing a single UpdateCard at most once per 150 ms (openspec/drafts/specs/feishu-cards/spec.md 节流契约)。
///
/// - 流式事件（TextDelta/ThinkingDelta/ToolStart/ToolProgress/ToolEnd/非
///   terminal Error）: `apply_event`（状态）+ 标脏；interval tick 到点若脏
///   则 `flush_card`。FSM 转移出的 reaction 随 flush 一起发（`pending_react`），
///   保持「先出卡、后换 reaction」的顺序。
/// - Finished / terminal Error / PermissionRequest: 即时 `apply_event_to_out`
///   （terminal 额外 remove_by_session + drop_card 后泵退出）。该路径自带
///   即时 React，故丢弃未发的 `pending_react`（避免 ✅/❌ 之后又补一个 🚧）。
/// - 通道关闭（recv → None）: `drop_card` + 退出。
///
/// `rx` 在 `acp_spawn_and_activate` 里于任何慢 I/O 之前克隆，故即便 agent
/// 首次 prompt 即崩（D6）、wrapper 急切移除表项，终端事件仍能经此克隆抵达。
///
/// 机制选择（150ms debounce 节流契约见 openspec/drafts/specs/feishu-cards/spec.md，
/// 选型背景见 docs/design-history.md ADR-2）：用
/// `tokio::time::interval(150ms) + dirty bool`，而非 spec 建议的
/// `Option<Sleep> + select + pending()` —— 后者在 select 跨臂借用 `&mut`
/// 会冲突，interval + Copy bool 规避之，契约等价。
///
/// `pub` for integration tests (tests/full_e2e_test.rs)；经 `crate::run` re-export。
pub fn spawn_acp_pump(
    rx: std::sync::Arc<
        tokio::sync::Mutex<tokio::sync::mpsc::Receiver<sebas_acp::session::DriverEvent>>,
    >,
    router: DispatchHandle,
    session_id: String,
) {
    spawn_acp_pump_with_idle(rx, router, session_id, None, None);
}

/// `spawn_acp_pump` + `[acp.agents.<name>] idle_kill_secs`（sebas-9pz ②）：在会话
/// **完全没有事件**超过 `idle_timeout` 时杀死子进程并撤卡。任意事件
/// （TextDelta/ToolStart/…/Finished/PermissionRequest）都会重置计时器。
///
/// - `idle_timeout == None` → 原行为（永不过期，生产默认 48h 死配置的
///   workaround：只在显式配置了非 48h 默认值时启用）。
/// - 超时时：先 `mgr.kill(session_id)`（SIGKILL 子进程 + 撤表项），再
///   `router.drop_card`（清 CardState 防无界增长），并附一条日志。
///
/// `mgr` 用于杀进程；`None` 时只撤卡不杀（供测试与旧调用点）。
pub fn spawn_acp_pump_with_idle(
    rx: std::sync::Arc<
        tokio::sync::Mutex<tokio::sync::mpsc::Receiver<sebas_acp::session::DriverEvent>>,
    >,
    router: DispatchHandle,
    session_id: String,
    idle_timeout: Option<Duration>,
    mgr: Option<std::sync::Arc<SessionManager>>,
) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(150));
        // 第一个 tick 立即触发（tokio interval 语义）；此时 dirty=false，是 no-op。
        let mut dirty = false;
        let mut pending_react: Option<&'static str> = None;
        let mut rx = rx.lock().await;
        // idle-kill 计时（sebas-9pz ②）：距最近一次事件的时间。初始为
        // 本次 pump 启动时刻，避免 spawn 后立刻被误杀。
        let mut last_activity = tokio::time::Instant::now();
        loop {
            let idle_deadline = idle_timeout.map(|t| last_activity + t);
            tokio::select! {
                maybe_evt = rx.recv() => {
                    let Some(evt) = maybe_evt else {
                        // （fix-webui-qa-findings D5）通道关闭 = 驱动确认子进程
                        // 死亡（exit 事件缺失但管道关闭可观测）。提前终态化：
                        // 可见错误条目 + 映射退役——会话不再僵尸 Queued 等
                        // watchdog，后续消息走 Resume/fallback-fresh。幂等：
                        // 正常 terminal error 已拆活映射时是 no-op。
                        router.finalize_dead_child(&session_id).await;
                        break;
                    };
                    // 任意事件重置 idle 计时。
                    last_activity = tokio::time::Instant::now();
                    let is_terminal = matches!(evt, DriverEvent::Error { terminal: true, .. });
                    // （fix-webui-qa-round7 2.2，acp-model-selection D2）模型切换
                    // 拒绝（非终态 Error + sebas_acp::MODEL_UNCHANGED_MARKER）也
                    // 走即时路径：它不是回合内容——pump 若按流式臂处理，只会把
                    // SEED 占位推成 WORKING（next_emoji 的非终态 Error 边）再无
                    // 人收尾，回合滞留到 600s watchdog 强收（QA DEF-02）。即时
                    // 路径经 apply_event_to_out 的非终态 Error 臂：SEED/WORKING
                    // 锚定收尾 DONE + 队列 drain + 可见错误条目——拒绝即终态，
                    // 远早于 watchdog。claude 拒绝帧（refusal）的 Error+Finished
                    // 配对不带标记，仍走原配对语义，不受影响。
                    let is_model_rejection = matches!(
                        &evt,
                        DriverEvent::Error {
                            terminal: false,
                            message,
                            ..
                        } if message.contains(sebas_acp::MODEL_UNCHANGED_MARKER)
                    );
                    let is_immediate = matches!(
                        evt,
                        DriverEvent::Finished { .. }
                            | DriverEvent::Error { terminal: true, .. }
                            | DriverEvent::PermissionRequest { .. }
                    ) || is_model_rejection;
                    if is_immediate {
                        // 即时路径：取消待发 debounce，同步出最终态。
                        dirty = false;
                        pending_react = None;
                        router.apply_event_to_out(session_id.clone(), &evt).await;
                        if is_terminal {
                            break;
                        }
                    } else {
                        // 流式：只累积状态，标脏；FSM 转移（👀→🚧）的 reaction
                        // 记入 pending_react，随下次 flush 一起发。
                        if let Some(emoji) = router.apply_event(&session_id, &evt).await {
                            pending_react = Some(emoji);
                        }
                        dirty = true;
                    }
                }
                _ = ticker.tick() => {
                    if dirty {
                        dirty = false;
                        // 检查是否需要换卡（接近 80% 上限时自动发新消息）
                        if router.card_needs_rotation(&session_id).await {
                            router.rotate_card(&session_id).await;
                            // rotate_card 已发射最终 UpdateCard 和新 SendCard，
                            // 跳过本次 flush 避免与新卡 race。
                            // 下个 tick（150ms 后）会正常 flush 新卡。
                        } else {
                            router.flush_card(&session_id).await;
                        }
                    }
                    if let Some(emoji) = pending_react.take() {
                        router.emit_reaction(&session_id, emoji).await;
                    }
                    // idle-kill 检查（sebas-9pz ②）：距最近事件超过阈值。
                    // 一旦触发就 kill + 撤卡 + 退出，不会重复。
                    if let Some(deadline) = idle_deadline
                        && tokio::time::Instant::now() >= deadline
                    {
                        warn!(
                            %session_id,
                            timeout = ?idle_timeout,
                            "session idle beyond idle_kill_secs; killing child"
                        );
                        // 杀子进程（若有 mgr）+ 撤卡。
                        if let Some(mgr) = &mgr {
                            mgr.kill(&session_id).await;
                        }
                        router.drop_card(&session_id).await;
                        break;
                    }
                }
            }
        }
        debug!(%session_id, "acp event stream closed; pump exiting");
    });
}
