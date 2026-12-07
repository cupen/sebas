use super::decision::PolicyDecision;
use super::request::PermissionRequest;
use sebas_domain::vocabulary::{GateCategory, PermissionDecision, SessionMode};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// 策略门：判定 + 审批 + 当前控制面模式。
///
/// `approve` 默认返回 `None`（无回答者 → fail closed）；注入
/// [`ApproverHub`] 的实现才可能拿到决定。模式每次现读——运行时切换对后续
/// 门控咨询立即生效，无需 respawn。
#[async_trait::async_trait]
pub trait Policy: Send + Sync {
    fn evaluate(&self, tool: &str, input: &Value, workdir: &Path) -> PolicyDecision;

    /// 会话级精确签名 allowlist：`allow-once` 批准后吸收后续重复调用。
    fn allow_session(&self, tool: &str, input: &Value);

    fn mode(&self) -> SessionMode;

    fn set_mode(&self, mode: SessionMode);

    fn approval_timeout(&self) -> Duration;

    /// 在 `PermissionRequest` 事件发出**之前**登记待决请求（消除「应答先于
    /// 登记」的竞态窗口）。默认无操作。
    fn prepare(&self, _request_id: &str) {}

    /// 请求操作者决定；`None` = 无回答者 / 超时 / 取消 → fail closed。
    async fn approve(&self, _request: &PermissionRequest) -> Option<PermissionDecision> {
        None
    }
}

/// 该模式是否发审批请求（ask/edit 问；allow/auto 不问；未知 fail-closed 地问）。
pub fn mode_asks(mode: SessionMode) -> bool {
    !matches!(mode, SessionMode::Allow | SessionMode::Auto)
}

/// 工具 → 门控类别（D11 模式映射的输入）。
pub fn gate_category(tool: &str) -> GateCategory {
    match tool {
        "write" | "edit" => GateCategory::Edit,
        "bash" => GateCategory::Execute,
        _ => GateCategory::Other,
    }
}
