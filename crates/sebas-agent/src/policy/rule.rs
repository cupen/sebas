use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 静态规则：工具名 + 可选参数子集匹配（input 中这些键存在且值相等）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolRule {
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_subset: Option<Value>,
}

impl ToolRule {
    pub fn tool(tool: &str) -> Self {
        Self {
            tool: tool.to_string(),
            args_subset: None,
        }
    }
}
