//! LLM 客户端抽象：**唯一定义**在 `sebas-llm`（own-sebas-agent D3），本模块
//! 只做再导出与叶子类型换算，不另持一份 wire。
//!
//! 生产实现 [`anthropic::AnthropicMessagesClient`] 面向任意 Anthropic Messages
//! 流式端点；测试实现 [`fake::FakeLlmClient`]。

pub use sebas_llm::{
    AnthropicMessagesClient, Auth, LlmClient, LlmError, LlmErrorKind, LlmEvent, LlmRequest,
    LlmTurn, StopReason, ToolSchema, Usage,
};
pub use sebas_llm::{anthropic, fake};

use sebas_domain::usage::TurnTokenUsage;

/// `sebas_llm::Usage` → 领域层 [`TurnTokenUsage`]（字段同名同义；纯计算）。
///
/// 叶子纪律使 `sebas-llm` 不能依赖域层，换算落在消费方的边界（本函数）。
pub fn turn_usage(usage: &Usage) -> TurnTokenUsage {
    TurnTokenUsage {
        model: None,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_input_tokens: usage.cache_read_input_tokens,
        cache_creation_input_tokens: usage.cache_creation_input_tokens,
    }
}

/// 协议咨询常量：注册面与预算收尾的硬边界。常量必须被请求组装与预算逻辑
/// 真正消费，不做摆设。
pub mod consult {
    use crate::message::BudgetConfig;

    /// Anthropic Messages `tools` 数组的声明上限（API 硬约束）。请求组装边界
    /// （`loop_::TurnEngine`）据此对 schema 列表做确定性截断。
    pub const MAX_TOOL_DECLARATIONS: usize = 128;

    /// 上下文窗口逼近此比例即干净收尾（budget-exhausted 语义，不是错误）。
    /// 现有 Assembly 预算（`BudgetConfig::est_token_budget` 到限即 finish）是
    /// 该语义的绝对值形态；[`budget_for_context_window`] 按本比率从窗口推导。
    pub const CONTEXT_FINISH_RATIO: f64 = 0.9;

    /// 按模型上下文窗口推导 Assembly 预算（design N6）：`est_token_budget =
    /// 窗口 × [`CONTEXT_FINISH_RATIO`]`（向下取整，略保守），其余维度取默认。
    /// 默认 [`BudgetConfig`] 不受影响（绝对值 100k，语义出处见此）。
    pub fn budget_for_context_window(window_tokens: usize) -> BudgetConfig {
        BudgetConfig {
            est_token_budget: (window_tokens as f64 * CONTEXT_FINISH_RATIO) as usize,
            ..BudgetConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::BudgetConfig;

    /// task 4.3 验证：CONTEXT_FINISH_RATIO 真正参与预算推导——
    /// 窗口 × 0.9 即 finish 预算，其余预算维度保持默认。
    #[test]
    fn budget_for_context_window_derives_ratio_budget() {
        let b = consult::budget_for_context_window(200_000);
        assert_eq!(b.est_token_budget, 180_000);
        let d = BudgetConfig::default();
        assert_eq!(b.max_messages, d.max_messages);
        assert_eq!(b.max_model_calls, d.max_model_calls);
        assert_eq!(b.max_tool_calls, d.max_tool_calls);
        assert_eq!(b.turn_timeout, d.turn_timeout);
        // 常量本身即语义来源：90% 比率，工具声明上限 128
        assert_eq!(consult::CONTEXT_FINISH_RATIO, 0.9);
        assert_eq!(consult::MAX_TOOL_DECLARATIONS, 128);
    }

    /// 叶子类型换算：字段逐一透传，未观测字段保持 `None`。
    #[test]
    fn turn_usage_converts_field_for_field() {
        let usage = Usage {
            input_tokens: Some(5),
            output_tokens: Some(8),
            cache_read_input_tokens: Some(2),
            cache_creation_input_tokens: None,
        };
        let turn = turn_usage(&usage);
        assert_eq!(turn.input_tokens, Some(5));
        assert_eq!(turn.output_tokens, Some(8));
        assert_eq!(turn.cache_read_input_tokens, Some(2));
        assert_eq!(turn.cache_creation_input_tokens, None);
        assert_eq!(turn.model, None);
        assert_eq!(turn_usage(&Usage::default()), TurnTokenUsage::default());
    }
}
