//! provider 条目的契约：一条 Anthropic Messages 端点 + 凭据 + 模型面。
//!
//! provider 行只有三个字段（`name` 是键，不在条目里）：
//!
//! - `base_url`：内置内核唯一会拨的 Anthropic Messages 根——回合请求打
//!   `{base_url}/v1/messages`，模型列表打 `{base_url}/v1/models`。
//!   `fake://` 是进程内假上游的显式声明（零进程、零端口、零凭据）。
//! - `api_key`：明文凭据；缺省 / 空串 = 匿名（本地网关）。
//! - `models`：模型 id 列表，顺序即强→弱，首条是默认模型。
//!
//! 校验只此一处（状态库写路径与 `config.toml` 的 `[provider.*]` 种子共用），
//! 且**写入即保证内核能用**：真端点行必须带至少一个模型 id，fake 行不带凭据。
//! 于是注册表里不存在「存得进去却永远不可达」的行。

use serde_json::{Map, Value};
use std::collections::HashMap;

/// provider 定义解析错误。消息恒含 provider 名（写路径直接作为 400 body）。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(pub String);

pub type Result<T> = std::result::Result<T, ConfigError>;

/// 条目的合法字段集。未知字段一律拒绝（不静默丢弃）。
pub const KNOWN_FIELDS: &[&str] = &["base_url", "api_key", "models"];

/// 校验后的 provider 条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEntry {
    pub base_url: String,
    /// `None` = 匿名（不带凭据头）。
    pub api_key: Option<String>,
    /// 强→弱；首条是默认模型。
    pub models: Vec<String>,
}

impl ProviderEntry {
    pub fn is_fake(&self) -> bool {
        crate::inprocess::is_fake_base_url(&self.base_url)
    }

    /// 默认模型 = 列表首条；空列表（只有 fake 行可能）→ `None`。
    pub fn default_model(&self) -> Option<&str> {
        self.models.first().map(String::as_str)
    }

    /// 条目 → wire 形状（写回状态库 / 种子投影共用）。
    pub fn to_item(&self) -> Map<String, Value> {
        let mut item = Map::new();
        item.insert("base_url".into(), Value::String(self.base_url.clone()));
        if let Some(key) = &self.api_key {
            item.insert("api_key".into(), Value::String(key.clone()));
        }
        item.insert(
            "models".into(),
            Value::Array(self.models.iter().cloned().map(Value::String).collect()),
        );
        item
    }
}

/// 校验单个 provider 条目。未知字段 / 类型错误 / 语义不合法 → `Err`
/// （文案含 provider 名与字段名）。
pub fn validate_provider_item(name: &str, item: &Map<String, Value>) -> Result<ProviderEntry> {
    validate_item(name, item, true)
}

/// 草稿探测（未落库行）的校验：与 [`validate_provider_item`] 同一套规则，但
/// **不要求 `models`**——草稿探测的目的正是拿到模型面。未知字段照旧点名拒绝
/// （`protocol` / `api_key_env` 一类退休键在这里同样被拒）。
pub fn validate_draft_item(item: &Map<String, Value>) -> Result<ProviderEntry> {
    validate_item("草稿行", item, false)
}

fn validate_item(
    name: &str,
    item: &Map<String, Value>,
    require_models: bool,
) -> Result<ProviderEntry> {
    for key in item.keys() {
        if !KNOWN_FIELDS.contains(&key.as_str()) {
            return Err(ConfigError(format!(
                "provider '{name}' 含未知字段 '{key}'（合法字段：base_url / api_key / models）"
            )));
        }
    }

    let base_url = match item.get("base_url") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Null) | None => String::new(),
        Some(_) => {
            return Err(ConfigError(format!(
                "provider '{name}' 字段 'base_url' 必须是字符串"
            )));
        }
    };
    if base_url.is_empty() {
        return Err(ConfigError(format!(
            "provider '{name}' 缺少 base_url（Anthropic Messages 端点根，或 fake://）"
        )));
    }
    let fake = crate::inprocess::is_fake_base_url(&base_url);
    if !fake && !is_http_url(&base_url) {
        return Err(ConfigError(format!(
            "provider '{name}' 的 base_url 必须是 http(s):// 端点或 fake://，收到 '{base_url}'"
        )));
    }

    let api_key = match item.get("api_key") {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Some(Value::Null) | None => None,
        Some(_) => {
            return Err(ConfigError(format!(
                "provider '{name}' 字段 'api_key' 必须是字符串"
            )));
        }
    };
    if fake && api_key.is_some() {
        return Err(ConfigError(format!(
            "provider '{name}' 是 fake:// 行（进程内假上游），不接受 api_key"
        )));
    }

    let models = match item.get("models") {
        Some(Value::Array(arr)) => {
            let mut out: Vec<String> = Vec::with_capacity(arr.len());
            for el in arr {
                let id = el.as_str().ok_or_else(|| {
                    ConfigError(format!(
                        "provider '{name}' 字段 'models' 的元素必须是模型 id 字符串"
                    ))
                })?;
                let id = id.trim();
                if id.is_empty() {
                    return Err(ConfigError(format!(
                        "provider '{name}' 字段 'models' 含空模型 id"
                    )));
                }
                if !out.iter().any(|seen| seen == id) {
                    out.push(id.to_string());
                }
            }
            out
        }
        Some(Value::Null) | None => Vec::new(),
        Some(_) => {
            return Err(ConfigError(format!(
                "provider '{name}' 字段 'models' 必须是模型 id 字符串数组"
            )));
        }
    };
    if require_models && !fake && models.is_empty() {
        return Err(ConfigError(format!(
            "provider '{name}' 至少需要一个模型 id（models）——内核按列表发请求，空列表无法服务"
        )));
    }

    Ok(ProviderEntry {
        base_url,
        api_key,
        models,
    })
}

fn is_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// 只解析顶层 `[provider.*]` 种子（`config.toml`），逐条走同一套校验。
/// 种子只是表单/静态信息的来源，**不喂内核**（内核只读状态库注册表）。
pub fn parse_provider_seeds(raw: &str) -> Result<HashMap<String, ProviderEntry>> {
    let file: toml::Value =
        toml::from_str(raw).map_err(|e| ConfigError(format!("toml parse: {e}")))?;
    let Some(table) = file.get("provider").and_then(toml::Value::as_table) else {
        return Ok(HashMap::new());
    };
    let mut out = HashMap::with_capacity(table.len());
    for (name, value) in table {
        let json = serde_json::to_value(value)
            .map_err(|e| ConfigError(format!("provider.{name}: 无法转换为 JSON: {e}")))?;
        let item = json
            .as_object()
            .ok_or_else(|| ConfigError(format!("provider.{name}: 必须是表")))?;
        out.insert(name.clone(), validate_provider_item(name, item)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(v: Value) -> Map<String, Value> {
        v.as_object().cloned().expect("object")
    }

    #[test]
    fn accepts_a_minimal_real_row() {
        let e = validate_provider_item(
            "deepseek",
            &item(json!({
                "base_url": "https://api.deepseek.com/anthropic",
                "api_key": "sk-ds",
                "models": ["ds-chat", "ds-reasoner"],
            })),
        )
        .expect("valid");
        assert_eq!(e.base_url, "https://api.deepseek.com/anthropic");
        assert_eq!(e.api_key.as_deref(), Some("sk-ds"));
        assert_eq!(e.models, vec!["ds-chat", "ds-reasoner"]);
        assert_eq!(e.default_model(), Some("ds-chat"));
        assert!(!e.is_fake());
    }

    #[test]
    fn trims_and_dedupes_models_preserving_order() {
        let e = validate_provider_item(
            "x",
            &item(json!({
                "base_url": "https://x",
                "models": [" a ", "b", "a", "b"],
            })),
        )
        .expect("valid");
        assert_eq!(e.models, vec!["a", "b"]);
        assert_eq!(e.api_key, None, "缺省 api_key = 匿名");
    }

    #[test]
    fn empty_or_null_api_key_is_anonymous() {
        for key in [json!(""), json!("   "), json!(null)] {
            let e = validate_provider_item(
                "x",
                &item(json!({"base_url": "https://x", "api_key": key, "models": ["m"]})),
            )
            .expect("valid");
            assert_eq!(e.api_key, None);
        }
    }

    #[test]
    fn unknown_fields_are_rejected_by_name() {
        for field in [
            "preset",
            "protocol",
            "api_key_env",
            "model_map",
            "default_model",
            "base_url_anthropic",
            "base_url_openai_chat",
            "base_url_openai_responses",
            "name",
        ] {
            let err = validate_provider_item(
                "x",
                &item(json!({"base_url": "https://x", "models": ["m"], field: "v"})),
            )
            .expect_err("old field must be rejected");
            assert!(err.to_string().contains(field), "{field}: {err}");
        }
    }

    #[test]
    fn base_url_must_be_http_or_fake() {
        for url in ["", "   ", "ftp://x", "anthropic://x", "api.example.com"] {
            let err = validate_provider_item("x", &item(json!({"base_url": url, "models": ["m"]})))
                .expect_err("non-http base_url must be rejected");
            assert!(err.to_string().contains("base_url"), "{url}: {err}");
        }
        assert!(
            validate_provider_item(
                "x",
                &item(json!({"base_url": "http://127.0.0.1:1", "models": ["m"]}))
            )
            .is_ok()
        );
    }

    #[test]
    fn real_rows_need_at_least_one_model() {
        let err = validate_provider_item("x", &item(json!({"base_url": "https://x"})))
            .expect_err("empty models must be rejected");
        assert!(err.to_string().contains("models"), "{err}");
        let err = validate_provider_item("x", &item(json!({"base_url": "https://x", "models": []})))
            .expect_err("empty array must be rejected");
        assert!(err.to_string().contains("models"), "{err}");
    }

    #[test]
    fn models_must_be_an_array_of_non_empty_strings() {
        for bad in [
            json!("a,b"),
            json!({"id": "a"}),
            json!([{"id": "a", "tags": ["vision"]}]),
            json!([""]),
            json!(["  "]),
            json!([1]),
        ] {
            let err =
                validate_provider_item("x", &item(json!({"base_url": "https://x", "models": bad})))
                    .expect_err("bad models must be rejected");
            assert!(err.to_string().contains("models"), "{bad}: {err}");
        }
    }

    #[test]
    fn fake_rows_take_no_key_and_may_omit_models() {
        let e = validate_provider_item("f", &item(json!({"base_url": "fake://"})))
            .expect("fake row without models is valid");
        assert!(e.is_fake());
        assert!(e.models.is_empty());
        assert_eq!(e.default_model(), None);

        let e = validate_provider_item(
            "f",
            &item(json!({"base_url": "FAKE://", "models": ["test/text", "test/full"]})),
        )
        .expect("scheme is case-insensitive");
        assert_eq!(e.models, vec!["test/text", "test/full"]);

        let err =
            validate_provider_item("f", &item(json!({"base_url": "fake://", "api_key": "sk-x"})))
                .expect_err("fake row must not carry a key");
        assert!(err.to_string().contains("api_key"), "{err}");
    }

    #[test]
    fn to_item_round_trips_through_validation() {
        let original = validate_provider_item(
            "x",
            &item(json!({"base_url": "https://x", "api_key": "k", "models": ["m"]})),
        )
        .unwrap();
        let back = validate_provider_item("x", &original.to_item()).unwrap();
        assert_eq!(back, original);
    }

    #[test]
    fn seeds_parse_and_reject_retired_keys() {
        let seeds = parse_provider_seeds(
            r#"
[provider.deepseek]
base_url = "https://api.deepseek.com/anthropic"
api_key = "sk-ds"
models = ["ds-chat"]
"#,
        )
        .expect("seeds parse");
        assert_eq!(seeds["deepseek"].models, vec!["ds-chat"]);

        let err = parse_provider_seeds(
            r#"
[provider.anthropic]
preset = "anthropic"
api_key_env = "ANTHROPIC_API_KEY"
"#,
        )
        .expect_err("retired seed keys must be rejected");
        assert!(err.to_string().contains("未知字段"), "{err}");

        assert!(parse_provider_seeds("").expect("no provider section").is_empty());
    }

    #[test]
    fn draft_items_share_the_rules_but_need_no_models() {
        let e = validate_draft_item(&item(json!({"base_url": " https://x/ "})))
            .expect("a draft has no model surface yet");
        assert_eq!(e.base_url, "https://x/");
        assert!(e.models.is_empty());
        assert_eq!(e.api_key, None);

        let e = validate_draft_item(&item(json!({"base_url": "https://x", "api_key": "sk-x"})))
            .expect("key is optional but allowed");
        assert_eq!(e.api_key.as_deref(), Some("sk-x"));

        for bad in [
            json!({}),
            json!({"base_url": ""}),
            json!({"base_url": "ftp://x"}),
            json!({"base_url": "https://x", "protocol": "anthropic"}),
            json!({"base_url": "https://x", "api_key_env": "K"}),
            json!({"base_url": "fake://", "api_key": "sk-x"}),
            json!({"base_url": 7}),
        ] {
            let err = validate_draft_item(&item(bad.clone())).expect_err("draft must be rejected");
            assert!(
                err.to_string().contains("base_url")
                    || err.to_string().contains("api_key")
                    || err.to_string().contains("未知字段"),
                "{bad}: {err}"
            );
        }
    }
}
