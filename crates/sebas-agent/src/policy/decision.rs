/// 单次工具调用的策略判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    Deny {
        reason: String,
    },
    /// 需要交互审批；执行器经 [`Policy::approve`] 请求决定。
    Ask {
        reason: String,
    },
}
