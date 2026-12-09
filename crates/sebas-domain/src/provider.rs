//! Provider 域：仍是词表的部分（默认选择 + 模型别名）。
//!
//! 只搬**词表与 wire 形状**：`PersistedState` / `Item` 这类无类型 JSON 载体
//! **不进**域层（add-domain-layer design D5 已裁决）；SQLite 连接配方、schema
//! 注册表、迁移 diff 归 `sebas-db`。provider 行本身的字段契约（`base_url` /
//! `api_key` / `models`）与校验在 `sebas-provider::config`——那里是唯一事实源。

use serde::{Deserialize, Serialize};

/// 默认选择 `(provider, model)`（openspec/specs/provider-management/spec.md）。
///
/// 内核回合在调用方没有显式指定模型时用它；`model` 缺省 = 该 provider 行
/// `models` 的首条。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DefaultSelection {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl DefaultSelection {
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: None,
        }
    }

    pub fn with_model(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: Some(model.into()),
        }
    }
}

/// `model_aliases` 段的单个别名 wire（与状态库 model_aliases 表同形状）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ModelAliasEntry {
    pub provider: String,
    /// 缺省 = 别名即 upstream model（透传）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_model: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_selection_round_trips() {
        let modern: DefaultSelection =
            serde_json::from_str(r#"{"provider": "p", "model": "m"}"#).unwrap();
        assert_eq!(modern, DefaultSelection::with_model("p", "m"));

        let bare: DefaultSelection = serde_json::from_str(r#"{"provider": "solo"}"#).unwrap();
        assert_eq!(bare, DefaultSelection::new("solo"));
        // 序列化：model 缺省不上 wire。
        assert_eq!(
            serde_json::to_value(DefaultSelection::new("solo")).unwrap(),
            serde_json::json!({"provider": "solo"})
        );
    }

    #[test]
    fn model_alias_entry_round_trips() {
        let entry: ModelAliasEntry =
            serde_json::from_str(r#"{"provider": "deepseek"}"#).unwrap();
        assert_eq!(entry.provider, "deepseek");
        assert!(entry.upstream_model.is_none());
        assert_eq!(
            serde_json::to_value(&entry).unwrap(),
            serde_json::json!({"provider": "deepseek"})
        );
    }
}
