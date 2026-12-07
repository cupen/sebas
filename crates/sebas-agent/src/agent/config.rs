use crate::message::BudgetConfig;
use crate::policy::SandboxMode;
use std::path::PathBuf;
use std::time::Duration;

/// 会话级配置（构造注入；除装配点外不读全局 env）。
#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub model: String,
    pub budget: BudgetConfig,
    pub bash_timeout: Duration,
    pub sandbox: SandboxMode,
    pub working_dir: PathBuf,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            model: "claude-sonnet-4-5".into(),
            budget: BudgetConfig::default(),
            bash_timeout: Duration::from_secs(120),
            sandbox: SandboxMode::Auto,
            working_dir: PathBuf::from("."),
        }
    }
}
