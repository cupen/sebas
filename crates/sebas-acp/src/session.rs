//! Crate-level session handles（词表已上移 `sebas-domain::driver`）。
//!
//! 事件/命令词表（`DriverEvent`/`DriverCommand`）与审批决定（`Decision`）是
//! 跨驱动共享的稳定词汇，定义在 `sebas-domain`；本模块只保留驱动私有的
//! 会话句柄与模型选择面，并把共享词汇原位再导出，既有公开路径不变。

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc, oneshot};

/// A parked permission decision: a driver's permission hook parks on the
/// receiving end; `SessionManager::send(PermissionReply)` resolves it.
/// `oneshot::Sender` gives exact FnOnce semantics — a request can be answered
/// at most once.
pub(crate) type ResponderSlot = oneshot::Sender<Decision>;

/// Per-session handle stored in the manager's table. No process handle is
/// exposed — the driver owns the child; `cancel_tx` signals the driver loop to
/// exit (which disconnects and kills the child), and `run_task` lets an
/// explicit kill hard-abort the run loop when the agent is stuck mid-turn
/// (P3: cancel alone does not fire while the driver awaits a slow
/// `session/prompt`, so the child process would linger).
/// (No `Debug` derive: `ResponderSlot` does not implement `Debug`.)
pub struct AcpSessionHandle {
    pub session_id: String,
    pub cmd_tx: mpsc::Sender<DriverCommand>,
    pub evt_rx: Arc<Mutex<mpsc::Receiver<DriverEvent>>>,
    pub cancel_tx: Option<oneshot::Sender<()>>,
    pub pending_responders: Arc<Mutex<std::collections::HashMap<String, ResponderSlot>>>,
    /// The spawned run loop task (drives the driver's connect/read loop).
    /// `kill()` aborts it so the connection (and the child process group)
    /// drops immediately.
    pub run_task: Option<tokio::task::JoinHandle<()>>,
}

pub struct SessionMeta {
    pub session_id: String,
    /// The agent's real ACP session id when it differs from the routing id
    /// (native-ACP agents: `session/new` / loaded conversation id). `None`
    /// for drivers whose routing id == conversation id and for sessions whose
    /// driver did not report one. Persisted so a restart can resume the
    /// conversation by the id the agent actually knows.
    pub acp_session_id: Option<String>,
    /// The session's model selection surface reported by the agent
    /// (`configOptions` 里的 model 类选项)。`None` = agent 未暴露模型选项
    /// （webui 不显示模型下拉）。
    pub model: Option<AcpModelInfo>,
    pub handle: AcpSessionHandle,
    /// Set by kill()/kill_all() before signalling shutdown, so the wrapper
    /// task does not synthesize a crash event for an explicit kill.
    pub expected_exit: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// 会话的模型选择面：来自 agent 响应里的 `configOptions`（`id=="model"` /
/// category==model 的 select 选项），不是硬编码列表。`None` 表示 agent 未
/// 暴露模型选项（webui 不显示下拉、不报错）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct AcpModelInfo {
    /// 当前生效的模型 id（agent 的 `currentValue`）。
    pub current: String,
    /// 可选的模型 id 列表（agent 的 select options 的 value 去重序）。
    pub options: Vec<String>,
}

/// 会话的模式选择面：agent 在 `session/new` / `session/load` 响应里广告的
/// `modes`（当前 mode id + 可选 mode id 列表），不是硬编码列表。`None` 表示
/// agent 未广告任何会话模式（sebas 的控制面词汇无处落地，如实拒绝切换）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct AcpModeInfo {
    /// 当前生效的 mode id（agent 的 `currentModeId`）。
    pub current: String,
    /// agent 广告的 mode id 列表（保序）。
    pub options: Vec<String>,
}

/// 一条 agent 自广告的斜杠命令（session-slash-commands D1）。`name` 是提交时
/// 的命令词（`/name`），`description` 是面板说明，`hint` 是参数提示
/// （claude 的 `argumentHint` / ACP 的 `UnstructuredCommandInput.hint`）。
///
/// （type-session-vocabularies）定义已移入 `sebas-domain::session`（断开
/// `sebas-domain → sebas-acp` 依赖边，使共享审批决定类型能被本 crate 取用），
/// 此处 `pub use` 原位再导出：字段、serde 属性与公开路径不变。
pub use sebas_domain::session::AvailableCommand;

/// （type-session-vocabularies 3.2）审批决定收敛为**唯一**共享定义
/// [`sebas_domain::vocabulary::PermissionDecision`]（四值 + 未知值路径），此处
/// 原位再导出（`Decision` 别名保住既有路径）。ACP 侧**没有** escalate 等价
/// 物：该值由边界降级为 `allow_once` 并记日志（`agent-driver` spec 明写这是
/// 层间唯一的语义适配），本 change 不改语义。线形状仍是 `{"decision": …}`。
pub use sebas_domain::session::PermissionDecision;
pub use sebas_domain::session::PermissionDecision as Decision;

/// （own-sebas-agent 3.1）驱动词表定义在 `sebas-domain::driver`，名字中立；
/// 此处原位再导出，既有 `sebas_acp::session::*` 路径的消费方只需跟着改名。
pub use sebas_domain::driver::{DriverCommand, DriverEvent, TurnUsage};
