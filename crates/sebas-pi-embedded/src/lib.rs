#![forbid(unsafe_code)]
//! （embed-pi-agent-runtime）pi agent 的进程内运行承载。
//!
//! 对外的唯一入口是 [`EmbeddedPiDriver`]：它实现 `sebas_acp::AgentDriver`，
//! 但**不 spawn 任何子进程**——每个会话在自有命名线程 + asupersync runtime
//! 里跑 [`pi::sdk`] 的进程内会话。事件/命令翻译、会话恢复定位与凭据注入都在
//! 本 crate 内收口。
//!
//! 与 `sebas-acp/src/pi/`（`pi --mode rpc` 子进程驱动）在当前段并存：装配切换
//! 与旧驱动退役属于后续任务组。

pub mod driver;
mod resume;
mod translate;

pub use driver::{DEFAULT_PI_SESSIONS_DIR, EmbeddedPiDriver, ProviderCredential};
pub use sebas_acp::agent_driver::{AgentDriver, DriverConfig, DriverError, DriverHandle};

/// （3.4 单测钩子）把该文本当 prompt 提交会触发会话内 panic，用于验证
/// `catch_unwind` 隔离；仅测试构建可见。
#[cfg(test)]
pub(crate) const TEST_PANIC_PROMPT: &str = "__sebas_pi_embedded_test_panic__";
