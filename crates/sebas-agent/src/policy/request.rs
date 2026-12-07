use serde_json::Value;

/// 权限请求的描述（发给回答者 / 审查卡）。
#[derive(Debug, Clone)]
pub struct PermissionRequest {
    /// 与工具 `tool_use_id` 一致（permission-flow 的关联契约）。
    pub request_id: String,
    pub tool: String,
    pub input: Value,
    pub reason: String,
}
