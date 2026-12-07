//! sebas-agent — sebas 的进程内最小编码 agent 内核（own-sebas-agent 4.1–4.6）。
//!
//! 形状取自 pi 的 agent core，实现用 Rust 的 object style：一个有状态的
//! [`Agent`] 持有 `Arc<dyn LlmClient>`、`Vec<Arc<dyn Tool>>`、
//! `Arc<dyn AgentHooks>`、`Arc<dyn Policy>`，公开回合循环、取消、事件流。
//!
//! - [`agent`]：单会话回合循环（三重预算 / 取消安全 / 并发工具执行 / 策略门控）；
//! - [`tools`]：统一 [`Tool`] trait 与六件套（bash / read / write / edit / glob / grep）；
//! - [`policy`]：三层策略门 + 审批（fail-closed）+ 四档控制面模式映射 + bash 沙箱；
//! - [`event`]：内核自己的 agent 事件词表（**不**经驱动词表）。
//!
//! 多会话、转录落账、审批卡、排队重排**不在**内核——它们留在根 crate 的
//! `SebasBackend`；内核只负责单会话的回合、工具、策略、预算、取消与事件流。
//!
//! `policy::sandbox` 为整文件移植（design D9：不重写），其中 `pre_exec` 与
//! 进程组 kill 需要 `libc`，是内核里唯一的 unsafe 面。

pub mod agent;
pub mod context;
pub mod event;
pub mod hooks;
pub mod message;
pub mod policy;
pub mod tools;

pub use agent::{Agent, AgentConfig};
pub use event::{AgentEvent, EventStream, FinishReason, TurnOutcome, TurnSummary};
pub use hooks::{AgentHooks, NoHooks, ToolCall};
pub use message::{
    BudgetConfig, RESULT_REWRITE_CAP, ToolErrorKind, ToolOutput, rewrite_for_history,
};
pub use policy::{
    PermissionDecision, PermissionRequest, Policy, PolicyConfig, PolicyDecision, PolicyEngine,
    SandboxMode, SandboxProfile, ToolRule,
};
pub use tools::{Tool, ToolCtx, Toolset};
