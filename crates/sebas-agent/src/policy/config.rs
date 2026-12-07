use super::rule::ToolRule;
use std::time::Duration;

/// 策略配置（静态层 + 审批超时）。
#[derive(Debug, Clone)]
pub struct PolicyConfig {
    pub deny: Vec<ToolRule>,
    pub allow: Vec<ToolRule>,
    /// ask 等待应答的超时；超时视为无应答 → fail closed。
    pub approval_timeout: Duration,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            deny: Vec::new(),
            allow: Vec::new(),
            approval_timeout: Duration::from_secs(300),
        }
    }
}
