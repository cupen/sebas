//! 注入式钩子（design D2）：pi 的可选函数字段在 Rust 里落成 trait + 空实现。
//!
//! 调用方注入 `Arc<dyn AgentHooks>`；不注入时用 [`NoHooks`]。钩子只做旁路观察
//! 或短路，策略与审批**不**在这里——那是 [`crate::policy::Policy`] 的职责。

use crate::event::TurnSummary;
use crate::message::ToolOutput;
use sebas_llm::LlmRequest;
use serde_json::Value;

/// 一次工具调用的描述（钩子与策略门共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    /// 内核 tool-use call id（与 `PermissionRequest.request_id` 同源）。
    pub id: String,
    pub name: String,
    pub input: Value,
}

/// 注入式钩子。默认实现全为空操作。
#[async_trait::async_trait]
pub trait AgentHooks: Send + Sync {
    /// 工具执行前：返回 `Some` 即短路（不再走策略与工具）。
    async fn before_tool_call(&self, _call: &ToolCall) -> Option<ToolOutput> {
        None
    }

    /// 工具执行后：可改写结果（策略拒绝与工具失败都已在内）。
    fn after_tool_call(&self, _call: &ToolCall, output: ToolOutput) -> ToolOutput {
        output
    }

    /// 模型请求组装后、发送前：可调整请求。
    fn prepare_request(&self, _request: &mut LlmRequest) {}

    /// 回合收尾（终态与汇总事件之后）。
    fn finish_turn(&self, _summary: &TurnSummary) {}
}

/// 空钩子（默认注入）。
pub struct NoHooks;

impl AgentHooks for NoHooks {}
