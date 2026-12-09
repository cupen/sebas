//! Provider-registry resolution for the built-in `sebas` agent kernel.
//!
//! The kernel's only precondition is a provider in the workbench's provider
//! registry (`settings.db` → `providers`) that resolves to an endpoint and a
//! credential. Both the kernel assembly ([`crate::agent_backend::KernelAssembly`])
//! and the availability report (`/api/summary` → `execution_bodies`) read this
//! same pure resolution, so "reported reachable" and "can actually create a
//! session" cannot diverge.
//!
//! No binary probing, no child process, no environment-variable contract: the
//! cause an operator sees names only the remediation surface (Settings → Models),
//! never an env var or other implementation identifier.

use sebas_dispatch::state_store::PersistedState;
use sebas_llm::{AnthropicMessagesClient, LlmClient};
use serde_json::{Map, Value};
use std::sync::Arc;

/// 内置 `sebas` 槽位不可达时的操作者指引：只指向配置面（设置 → 模型），不提
/// 安装、二进制、环境变量名或其它实现标识（agent-workbench spec）。
pub const SEBAS_NO_PROVIDER_CAUSE: &str =
    "未配置模型 provider — 到「设置 → 模型」添加含端点与凭据的 provider";

/// provider 未声明任何模型时的兜底模型 id：仅给出一轮请求可用的名字，不构成
/// 模型目录（目录一律来自 provider 的 `models` 面）。
const FALLBACK_MODEL: &str = "claude-sonnet-4-5";

/// fake provider 未声明模型面时的兜底模型 id。**故意不是场景 id**：未知模型
/// 走 fake 的内置工具环规则（与 `sebas fake-provider` 对未知 id 的行为一致），
/// 声明了模型面则按模型面走场景表。
const FAKE_FALLBACK_MODEL: &str = "fake-provider";

/// provider 解析失败的具名原因（内部用；对外只经 [`SEBAS_NO_PROVIDER_CAUSE`]
/// 呈现操作者语言）。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderResolutionError {
    #[error("provider '{provider}' 未配置（或已删除）")]
    Missing { provider: String },
    #[error("provider '{provider}' 未配置 Anthropic 端点")]
    NoEndpoint { provider: String },
    #[error("provider '{provider}' 缺少可用凭据（api_key / api_key_env 均未设置）")]
    NoCredential { provider: String },
}

/// 一个可服务内核的 provider：端点、凭据与模型面都已解析就位。
#[derive(Debug, Clone)]
pub struct ResolvedProvider {
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub default_model: String,
    pub available_models: Vec<String>,
    /// `protocol = "fake"`：进程内假上游——无端点、无凭据、零网络（`base_url`
    /// 与 `api_key` 恒为空串，**不得**被当作可出网的地址）。
    pub fake: bool,
}

impl ResolvedProvider {
    /// 装配内核的流式客户端。凭据只经内存注入，不落盘、不进 argv、不进子进程
    /// env。
    ///
    /// - fake provider → 进程内客户端（零网络）；
    /// - 其它 provider → Anthropic Messages 客户端，外包一层 model 级激活：
    ///   模型名为 `fake` / `fake/<scenario>` 的回合改走进程内 fake，其余原样
    ///   出网。
    pub fn llm_client(&self) -> Arc<dyn LlmClient> {
        if self.fake {
            return Arc::new(sebas_provider::inprocess::FakeLlmClient::new());
        }
        let http: Arc<dyn LlmClient> = Arc::new(AnthropicMessagesClient::direct_provider(
            self.base_url.clone(),
            self.api_key.clone(),
        ));
        Arc::new(sebas_provider::inprocess::FakeModelFallback::new(http))
    }
}

/// 单个 provider 条目 → 可服务内核的解析。纯计算：只读条目与进程 env（凭据
/// 环境变量），不触碰任何状态库或子进程。
pub fn resolve_provider_item(
    name: &str,
    item: &Map<String, Value>,
) -> Result<ResolvedProvider, ProviderResolutionError> {
    let protocol = non_empty(item, "protocol").unwrap_or_else(|| "auto".to_string());
    // 进程内 fake：既不需要端点也不需要凭据——它是「不联网」的显式声明。
    if sebas_provider::inprocess::is_fake_protocol(&protocol) {
        let available_models = model_ids(item);
        let default_model = default_selection_model(item)
            .or_else(|| available_models.first().cloned())
            .unwrap_or_else(|| FAKE_FALLBACK_MODEL.to_string());
        return Ok(ResolvedProvider {
            name: name.to_string(),
            base_url: String::new(),
            api_key: String::new(),
            default_model,
            available_models,
            fake: true,
        });
    }
    let preset = preset_for(item);
    let base_url_anthropic = non_empty(item, "base_url_anthropic")
        .or_else(|| preset.and_then(|p| p.base_url_anthropic.map(str::to_string)));
    // 内核的流式通道只讲 Anthropic Messages；协议被显式钉成 openai 或只配了
    // chat 槽位的 provider 无法服务内核。
    let base_url = match protocol.as_str() {
        "openai" => {
            return Err(ProviderResolutionError::NoEndpoint {
                provider: name.to_string(),
            });
        }
        _ => base_url_anthropic.ok_or_else(|| ProviderResolutionError::NoEndpoint {
            provider: name.to_string(),
        })?,
    };
    let api_key = resolve_api_key(name, item, preset)?;
    let available_models = model_ids(item);
    let default_model = default_selection_model(item)
        .or_else(|| available_models.first().cloned())
        .unwrap_or_else(|| FALLBACK_MODEL.to_string());
    Ok(ResolvedProvider {
        name: name.to_string(),
        base_url,
        api_key,
        default_model,
        available_models,
        fake: false,
    })
}

/// 从整张注册表选出一个可服务内核的 provider：显式 default selection 优先，
/// 否则按名字字典序取第一个可解析者（确定性）。全部不可解析 → `None`。
pub fn resolve_from_registry(persisted: &PersistedState) -> Option<ResolvedProvider> {
    if let Some(sel) = &persisted.default_selection
        && let Some(item) = live_item(persisted, &sel.provider)
        && let Ok(mut resolved) = resolve_provider_item(&sel.provider, item)
    {
        if let Some(model) = &sel.model
            && !model.is_empty()
        {
            resolved.default_model = model.clone();
        }
        return Some(resolved);
    }
    persisted
        .providers
        .iter()
        .filter(|(name, _)| !persisted.deleted.iter().any(|d| d == *name))
        .find_map(|(name, item)| resolve_provider_item(name, item).ok())
}

/// 内置 `sebas` 槽位可用性：给定注册表判定「至少一个 provider 能解析出端点与
/// 凭据」。返回 `(ok, cause)`；`ok=false` 时 cause 恒为
/// [`SEBAS_NO_PROVIDER_CAUSE`]（操作者语言）。
pub fn registry_ready(persisted: &PersistedState) -> (bool, Option<String>) {
    if resolve_from_registry(persisted).is_some() {
        (true, None)
    } else {
        (false, Some(SEBAS_NO_PROVIDER_CAUSE.to_string()))
    }
}

/// 进程内判定：从状态库读注册表快照后按 [`registry_ready`] 报可用性。
pub async fn registry_ready_live() -> (bool, Option<String>) {
    let persisted = sebas_dispatch::state_store::load_async().await;
    registry_ready(&persisted)
}

fn live_item<'a>(persisted: &'a PersistedState, name: &str) -> Option<&'a Map<String, Value>> {
    if persisted.deleted.iter().any(|d| d == name) {
        return None;
    }
    persisted.providers.get(name)
}

fn preset_for(item: &Map<String, Value>) -> Option<&'static sebas_provider::config::ProviderPreset> {
    item.get("preset")
        .and_then(Value::as_str)
        .and_then(|pn| {
            sebas_provider::config::presets()
                .iter()
                .find(|p| p.name == pn)
        })
}

fn non_empty(item: &Map<String, Value>, key: &str) -> Option<String> {
    item.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 凭据：明文 `api_key` 优先，否则 `api_key_env`（缺省继承 preset 默认 env 名）
/// 读进程 env；都缺失或为空 → [`ProviderResolutionError::NoCredential`]。
fn resolve_api_key(
    name: &str,
    item: &Map<String, Value>,
    preset: Option<&sebas_provider::config::ProviderPreset>,
) -> Result<String, ProviderResolutionError> {
    if let Some(key) = non_empty(item, "api_key") {
        return Ok(key);
    }
    let env_var = non_empty(item, "api_key_env")
        .or_else(|| preset.map(|p| p.api_key_env.to_string()));
    match env_var {
        Some(var) => std::env::var(&var)
            .ok()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ProviderResolutionError::NoCredential {
                provider: name.to_string(),
            }),
        None => Err(ProviderResolutionError::NoCredential {
            provider: name.to_string(),
        }),
    }
}

/// 条目声明的模型面（顺序保持强→弱）：接受 `["id"]` 与 `[{"id": "..."}]` 两种
/// 形状；条目未声明 → 空（调用方回退单模型）。
fn model_ids(item: &Map<String, Value>) -> Vec<String> {
    let Some(models) = item.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|m| match m {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Object(o) => o
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            _ => None,
        })
        .collect()
}

/// provider 条目上的 `default_model`（旧式「默认 model」文本框；`models` 面
/// 之外的单一值）。
fn default_selection_model(item: &Map<String, Value>) -> Option<String> {
    non_empty(item, "default_model")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sebas_domain::provider::DefaultSelection;
    use std::collections::BTreeMap;

    fn item(json: Value) -> Map<String, Value> {
        json.as_object().cloned().expect("object")
    }

    fn registry(pairs: &[(&str, Value)]) -> PersistedState {
        let mut providers = BTreeMap::new();
        for (name, value) in pairs {
            providers.insert((*name).to_string(), item(value.clone()));
        }
        PersistedState {
            providers,
            ..Default::default()
        }
    }

    #[test]
    fn resolves_anthropic_endpoint_credential_and_models() {
        let it = item(serde_json::json!({
            "base_url_anthropic": "https://api.deepseek.com/anthropic",
            "api_key": "sk-ds",
            "models": ["ds-chat", "ds-reasoner"],
        }));
        let r = resolve_provider_item("deepseek", &it).expect("resolves");
        assert_eq!(r.base_url, "https://api.deepseek.com/anthropic");
        assert_eq!(r.api_key, "sk-ds");
        assert_eq!(r.default_model, "ds-chat", "first model is the default");
        assert_eq!(r.available_models, vec!["ds-chat", "ds-reasoner"]);
    }

    #[test]
    fn missing_endpoint_or_credential_is_named() {
        let no_url = item(serde_json::json!({"api_key": "k"}));
        assert!(matches!(
            resolve_provider_item("x", &no_url),
            Err(ProviderResolutionError::NoEndpoint { .. })
        ));
        let no_key = item(serde_json::json!({"base_url_anthropic": "https://x"}));
        assert!(matches!(
            resolve_provider_item("x", &no_key),
            Err(ProviderResolutionError::NoCredential { .. })
        ));
    }

    #[test]
    fn explicit_openai_protocol_is_not_kernel_serviceable() {
        let it = item(serde_json::json!({
            "protocol": "openai",
            "base_url_anthropic": "https://x",
            "base_url_openai_chat": "https://x/chat",
            "api_key": "k",
        }));
        assert!(matches!(
            resolve_provider_item("x", &it),
            Err(ProviderResolutionError::NoEndpoint { .. })
        ));
    }

    #[test]
    fn preset_materializes_endpoint() {
        let it = item(serde_json::json!({"preset": "anthropic", "api_key": "k"}));
        let r = resolve_provider_item("anthropic", &it).expect("preset resolves");
        assert_eq!(r.base_url, "https://api.anthropic.com");
    }

    #[test]
    fn registry_ready_requires_at_least_one_resolvable_provider() {
        let empty = PersistedState::default();
        assert_eq!(registry_ready(&empty), (false, Some(SEBAS_NO_PROVIDER_CAUSE.to_string())));

        let ok = registry(&[(
            "deepseek",
            serde_json::json!({"base_url_anthropic": "https://x", "api_key": "k"}),
        )]);
        assert_eq!(registry_ready(&ok), (true, None));
    }

    #[test]
    fn deleted_provider_does_not_count() {
        let mut state = registry(&[(
            "gone",
            serde_json::json!({"base_url_anthropic": "https://x", "api_key": "k"}),
        )]);
        state.deleted.push("gone".into());
        assert!(!registry_ready(&state).0);
    }

    #[test]
    fn explicit_default_selection_wins_and_honors_model() {
        let mut state = registry(&[
            (
                "alpha",
                serde_json::json!({"base_url_anthropic": "https://a", "api_key": "ka"}),
            ),
            (
                "zeta",
                serde_json::json!({"base_url_anthropic": "https://z", "api_key": "kz"}),
            ),
        ]);
        state.default_selection = Some(DefaultSelection::with_model("zeta", "z-model"));
        let r = resolve_from_registry(&state).expect("resolves");
        assert_eq!(r.name, "zeta");
        assert_eq!(r.default_model, "z-model");
    }

    // ---- 进程内 fake provider（protocol = "fake"）----

    #[test]
    fn fake_protocol_resolves_without_endpoint_or_credential() {
        let it = item(serde_json::json!({"protocol": "fake"}));
        let r = resolve_provider_item("fake", &it).expect("fake resolves");
        assert!(r.fake);
        assert_eq!(r.base_url, "", "fake 行不得带出网地址");
        assert_eq!(r.api_key, "", "fake 行不得带凭据");
        assert_eq!(
            r.default_model, FAKE_FALLBACK_MODEL,
            "无模型面时落非场景 id（内置工具环规则）"
        );
        assert!(r.available_models.is_empty());
    }

    #[test]
    fn fake_protocol_uses_its_model_face_and_ignores_a_configured_endpoint() {
        let it = item(serde_json::json!({
            "protocol": "fake",
            "base_url_anthropic": "https://api.example",
            "api_key": "sk-should-not-be-used",
            "models": ["test/full", "test/text"],
        }));
        let r = resolve_provider_item("fake", &it).expect("fake resolves");
        assert!(r.fake);
        assert_eq!(r.base_url, "");
        assert_eq!(r.api_key, "");
        assert_eq!(r.default_model, "test/full", "模型面首个即默认");
        assert_eq!(r.available_models, vec!["test/full", "test/text"]);
    }

    #[test]
    fn fake_row_makes_the_registry_ready_on_its_own() {
        let state = registry(&[("fake", serde_json::json!({"protocol": "fake"}))]);
        assert_eq!(registry_ready(&state), (true, None));
    }

    #[test]
    fn fake_protocol_is_case_and_space_insensitive_but_not_a_prefix_match() {
        assert!(resolve_provider_item("f", &item(serde_json::json!({"protocol": " FAKE "}))).is_ok());
        assert!(matches!(
            resolve_provider_item("f", &item(serde_json::json!({"protocol": "fakehost"}))),
            Err(ProviderResolutionError::NoEndpoint { .. })
        ));
    }

    #[tokio::test]
    async fn fake_row_client_answers_in_process_without_any_transport() {
        let r = resolve_provider_item("fake", &item(serde_json::json!({"protocol": "fake"})))
            .expect("fake resolves");
        let req = sebas_llm::LlmRequest {
            model: "test/text".into(),
            system: String::new(),
            messages: vec![sebas_llm::Message::user_text("hi")],
            tools: vec![],
            max_tokens: 64,
        };
        let turn = r
            .llm_client()
            .stream_turn(&req, &|_: sebas_llm::LlmEvent| {})
            .await
            .expect("in-process turn");
        let text: String = turn
            .content
            .iter()
            .filter_map(|b| match b {
                sebas_llm::ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.contains("I'm test provider"), "{text}");
    }

    /// model 级激活：HTTP provider 上的 `fake/*` 模型不出网（端点指向**无人
    /// 监听**的端口——真拨号必然失败，回合成功即证明没有拨号）。
    #[tokio::test]
    async fn fake_models_on_an_http_row_never_dial_the_endpoint() {
        let r = resolve_provider_item(
            "dead",
            &item(serde_json::json!({
                "base_url_anthropic": "http://127.0.0.1:1",
                "api_key": "sk-dead",
            })),
        )
        .expect("http row resolves");
        assert!(!r.fake);
        let client = r.llm_client();
        let make = |model: &str| sebas_llm::LlmRequest {
            model: model.to_string(),
            system: String::new(),
            messages: vec![sebas_llm::Message::user_text("hi")],
            tools: vec![],
            max_tokens: 64,
        };

        let turn = client
            .stream_turn(&make("fake/text"), &|_: sebas_llm::LlmEvent| {})
            .await
            .expect("fake/* 必须进程内应答");
        assert!(
            turn.content.iter().any(|b| matches!(
                b,
                sebas_llm::ContentBlock::Text { text } if text.contains("I'm test provider")
            )),
            "{:?}",
            turn.content
        );

        // 同一客户端上的普通模型照常出网（此处必然连接失败）。
        let err = client
            .stream_turn(&make("real-model"), &|_: sebas_llm::LlmEvent| {})
            .await
            .expect_err("普通模型必须真的去拨号");
        assert_eq!(err.kind, sebas_llm::LlmErrorKind::Network, "{err}");
    }
}
