//! Provider-registry resolution for the built-in `sebas` agent kernel.
//!
//! The kernel's only precondition is a provider row in the workbench's provider
//! registry (`settings.db` → `providers`) that passes the shared item contract
//! ([`sebas_provider::config::validate_provider_item`]): one `base_url`, an
//! optional `api_key`, and a `models` list. Both the kernel assembly
//! ([`crate::agent_backend::KernelAssembly`]) and the availability report
//! (`/api/summary` → `execution_bodies`) read this same pure resolution, so
//! "reported reachable" and "can actually create a session" cannot diverge.
//!
//! No binary probing, no child process, no environment-variable contract, no
//! preset table: the cause an operator sees names only the remediation surface
//! (Settings → Models), never an env var or other implementation identifier.

use sebas_dispatch::state_store::PersistedState;
use sebas_llm::{AnthropicMessagesClient, LlmClient};
use serde_json::{Map, Value};
use std::sync::Arc;

/// 内置 `sebas` 槽位不可达时的操作者指引：只指向配置面（设置 → 模型），不提
/// 安装、二进制、环境变量名或其它实现标识（agent-workbench spec）。
pub const SEBAS_NO_PROVIDER_CAUSE: &str =
    "未配置可用的模型 provider — 到「设置 → 模型」添加含 base_url 与模型列表的 provider";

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
    #[error("provider '{provider}' 不可用：{reason}")]
    Invalid { provider: String, reason: String },
}

/// 一个可服务内核的 provider：端点、凭据与模型面都已解析就位。
#[derive(Debug, Clone)]
pub struct ResolvedProvider {
    pub name: String,
    pub base_url: String,
    /// 明文凭据；空串 = 匿名（仍带空的 `x-api-key` 头）。
    pub api_key: String,
    pub default_model: String,
    pub available_models: Vec<String>,
    /// `base_url = "fake://"`：进程内假上游——无端点、无凭据、零网络（`base_url`
    /// 与 `api_key` 恒为空串，**不得**被当作可出网的地址）。
    pub fake: bool,
}

impl ResolvedProvider {
    /// 装配内核的流式客户端。凭据只经内存注入，不落盘、不进 argv、不进子进程
    /// env。
    ///
    /// - fake 行 → 进程内客户端（零网络）；
    /// - 其它行 → Anthropic Messages 客户端（`POST {base_url}/v1/messages`），
    ///   外包一层 model 级激活：模型名为 `fake` / `fake/<scenario>` 的回合改走
    ///   进程内 fake，其余原样出网。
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

/// 单个 provider 条目 → 可服务内核的解析。纯计算：只读条目，不触碰状态库、
/// 进程 env 或子进程。条目契约与状态库写路径**同一处**校验
/// （[`sebas_provider::config::validate_provider_item`]），所以注册表里存得
/// 进去的行就是内核解析得出来的行。
pub fn resolve_provider_item(
    name: &str,
    item: &Map<String, Value>,
) -> Result<ResolvedProvider, ProviderResolutionError> {
    let entry = sebas_provider::config::validate_provider_item(name, item).map_err(|e| {
        ProviderResolutionError::Invalid {
            provider: name.to_string(),
            reason: e.to_string(),
        }
    })?;
    let fake = entry.is_fake();
    let default_model = entry
        .default_model()
        .map(str::to_string)
        .unwrap_or_else(|| FAKE_FALLBACK_MODEL.to_string());
    Ok(ResolvedProvider {
        name: name.to_string(),
        base_url: if fake { String::new() } else { entry.base_url },
        api_key: if fake {
            String::new()
        } else {
            entry.api_key.unwrap_or_default()
        },
        default_model,
        available_models: entry.models,
        fake,
    })
}

/// 从整张注册表选出一个可服务内核的 provider：显式 default selection 优先，
/// 否则按名字字典序取第一个可解析者（确定性）。全部不可解析 → `None`。
pub fn resolve_from_registry(persisted: &PersistedState) -> Option<ResolvedProvider> {
    if let Some(sel) = &persisted.default_selection
        && let Some(item) = live_item(persisted, &sel.provider)
        && let Ok(mut resolved) = resolve_provider_item(&sel.provider, item)
    {
        // 只认该行自己声明的模型：默认选择指向一个不在 `models` 里的 id 时
        // 回落首条，而不是把内核发不出去的模型名发出去。
        if let Some(model) = sel.model.as_deref().filter(|m| !m.is_empty())
            && resolved.available_models.iter().any(|m| m == model)
        {
            resolved.default_model = model.to_string();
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
/// 模型面」。返回 `(ok, cause)`；`ok=false` 时 cause 恒为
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
    fn resolves_endpoint_credential_and_models() {
        let it = item(serde_json::json!({
            "base_url": "https://api.deepseek.com/anthropic",
            "api_key": "sk-ds",
            "models": ["ds-chat", "ds-reasoner"],
        }));
        let r = resolve_provider_item("deepseek", &it).expect("resolves");
        assert_eq!(r.base_url, "https://api.deepseek.com/anthropic");
        assert_eq!(r.api_key, "sk-ds");
        assert_eq!(r.default_model, "ds-chat", "first model is the default");
        assert_eq!(r.available_models, vec!["ds-chat", "ds-reasoner"]);
        assert!(!r.fake);
    }

    /// 缺省 / 空 `api_key` = 匿名：解析照常成功，凭据槽是空串（客户端仍发空
    /// `x-api-key` 头）。
    #[test]
    fn anonymous_row_resolves_with_an_empty_key() {
        for key in [None, Some(serde_json::json!("")), Some(serde_json::json!(null))] {
            let mut it = item(serde_json::json!({"base_url": "https://x", "models": ["m"]}));
            if let Some(k) = key {
                it.insert("api_key".into(), k);
            }
            let r = resolve_provider_item("x", &it).expect("anonymous row resolves");
            assert_eq!(r.api_key, "");
        }
    }

    #[test]
    fn invalid_rows_are_named_with_the_shared_contract_wording() {
        let no_url = item(serde_json::json!({"api_key": "k", "models": ["m"]}));
        let err = resolve_provider_item("x", &no_url).expect_err("no base_url must fail");
        assert!(matches!(err, ProviderResolutionError::Invalid { .. }));
        assert!(err.to_string().contains("base_url"), "{err}");

        let no_models = item(serde_json::json!({"base_url": "https://x"}));
        let err = resolve_provider_item("x", &no_models).expect_err("empty models must fail");
        assert!(err.to_string().contains("models"), "{err}");

        // 已退休的字段一律点名拒绝——注册表里不留「存得进去却永远不可达」的行。
        for field in ["preset", "protocol", "api_key_env", "base_url_anthropic"] {
            let it = item(serde_json::json!({
                "base_url": "https://x",
                "models": ["m"],
                field: "v",
            }));
            let err = resolve_provider_item("x", &it).expect_err("retired field must fail");
            assert!(err.to_string().contains(field), "{field}: {err}");
        }
    }

    #[test]
    fn registry_ready_requires_at_least_one_resolvable_provider() {
        let empty = PersistedState::default();
        assert_eq!(
            registry_ready(&empty),
            (false, Some(SEBAS_NO_PROVIDER_CAUSE.to_string()))
        );

        let ok = registry(&[(
            "deepseek",
            serde_json::json!({"base_url": "https://x", "models": ["m"]}),
        )]);
        assert_eq!(registry_ready(&ok), (true, None));
    }

    /// 注册表里只有不可用行（存量脏形状）时如实报不可达。
    #[test]
    fn unresolvable_rows_do_not_make_the_registry_ready() {
        let state = registry(&[(
            "legacy",
            serde_json::json!({"base_url_anthropic": "https://x", "api_key": "k"}),
        )]);
        assert!(resolve_from_registry(&state).is_none());
        assert!(!registry_ready(&state).0);
    }

    #[test]
    fn deleted_provider_does_not_count() {
        let mut state = registry(&[(
            "gone",
            serde_json::json!({"base_url": "https://x", "models": ["m"]}),
        )]);
        state.deleted.push("gone".into());
        assert!(!registry_ready(&state).0);
    }

    #[test]
    fn explicit_default_selection_wins_and_honors_model() {
        let mut state = registry(&[
            (
                "alpha",
                serde_json::json!({"base_url": "https://a", "models": ["a-model"]}),
            ),
            (
                "zeta",
                serde_json::json!({"base_url": "https://z", "models": ["z-model", "z-2"]}),
            ),
        ]);
        state.default_selection = Some(DefaultSelection::with_model("zeta", "z-2"));
        let r = resolve_from_registry(&state).expect("resolves");
        assert_eq!(r.name, "zeta");
        assert_eq!(r.default_model, "z-2");
    }

    /// 默认选择指向该行没声明的模型 → 回落首条（不把发不出去的模型名发出去）。
    #[test]
    fn default_selection_model_must_be_declared_by_the_row() {
        let mut state = registry(&[(
            "zeta",
            serde_json::json!({"base_url": "https://z", "models": ["z-model"]}),
        )]);
        state.default_selection = Some(DefaultSelection::with_model("zeta", "ghost"));
        let r = resolve_from_registry(&state).expect("resolves");
        assert_eq!(r.default_model, "z-model");
    }

    /// 默认选择指向不可用行 → 回落到第一个可解析行（不因脏行整体不可达）。
    #[test]
    fn default_selection_on_an_unusable_row_falls_back() {
        let mut state = registry(&[
            (
                "alpha",
                serde_json::json!({"base_url": "https://a", "models": ["a-model"]}),
            ),
            ("legacy", serde_json::json!({"preset": "anthropic"})),
        ]);
        state.default_selection = Some(DefaultSelection::new("legacy"));
        let r = resolve_from_registry(&state).expect("resolves");
        assert_eq!(r.name, "alpha");
    }

    // ---- 进程内 fake provider（base_url = "fake://"）----

    #[test]
    fn fake_row_resolves_without_endpoint_or_credential() {
        let it = item(serde_json::json!({"base_url": "fake://"}));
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
    fn fake_row_uses_its_model_face() {
        let it = item(serde_json::json!({
            "base_url": "fake://",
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
        let state = registry(&[("fake", serde_json::json!({"base_url": "fake://"}))]);
        assert_eq!(registry_ready(&state), (true, None));
    }

    #[test]
    fn fake_base_url_is_case_and_space_insensitive_but_not_a_bare_prefix() {
        assert!(resolve_provider_item("f", &item(serde_json::json!({"base_url": " FAKE:// "}))).is_ok());
        assert!(matches!(
            resolve_provider_item("f", &item(serde_json::json!({"base_url": "fakehost://x", "models": ["m"]}))),
            Err(ProviderResolutionError::Invalid { .. })
        ));
    }

    #[tokio::test]
    async fn fake_row_client_answers_in_process_without_any_transport() {
        let r = resolve_provider_item("fake", &item(serde_json::json!({"base_url": "fake://"})))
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

    /// model 级激活：HTTP 行上的 `fake/*` 模型不出网（端点指向**无人监听**的
    /// 端口——真拨号必然失败，回合成功即证明没有拨号）。
    #[tokio::test]
    async fn fake_models_on_an_http_row_never_dial_the_endpoint() {
        let r = resolve_provider_item(
            "dead",
            &item(serde_json::json!({
                "base_url": "http://127.0.0.1:1",
                "api_key": "sk-dead",
                "models": ["real-model"],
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
