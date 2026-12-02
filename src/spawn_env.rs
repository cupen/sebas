//! Spawn-time env/args translation from `ProviderMode` + `DefaultSelection`.
//!
//! Sits between two already-built pieces:
//!
//! - `sebas_dispatch::provider_state::ProviderRuntimeState`（bead sebas-63f.3）：runtime 决策
//!   ——「当前走 Off / Direct / Router」。
//! - `sebas_acp::claude::ClaudeCodeDriver`（bead sebas-63f.2）：把 `ProviderResolution`
//!   翻成 agent 进程看得懂的 env vars + CLI args。
//!
//! 这里只负责「中间环节」：从 state 拿到语义意图 → 解析上游 URL + 密钥 → 喂
//! 给 driver。对调用方（`acp_spawn_and_activate` / `acp_resume_and_activate`）
//! 暴露一个统一的 [`resolve_spawn_overrides`]，返回 `(extra_env, extra_args)`，
//! 追加到 `claude_args` 上送进 `SessionManager::create_session`。
//!
//! 失败语义（openspec/specs/provider-management/spec.md）：spawn-time 解析失败（router URL 没配、
//! named provider 在 overlay 里找不到、api_key_env 没值）一律返回
//! `ProviderResolution::Error { reason }`。driver 把这个变体翻译成单条
//! `SEBAS_PROVIDER_ERROR=<reason>` env var，spawn wrapper（`session_boot`）
//! 看到这条 var 就立刻 `print` + `exit(1)`，不真的去 fork claude 子进程。
//! 旧行为是回退到 `ProviderResolution::Off`，让 claude 用自己 env / config
//! —— 用户看到"启动了但啥都没发生"时无法定位是 sebas 的问题还是 claude
//! 自己环境的问题。新行为把错误直接喂给用户。

use sebas_acp::claude::{ClaudeCodeDriver, ProviderResolution};
use sebas_dispatch::provider_state::{ProviderMode, ProviderRuntimeState};
use sebas_models::agent::ModelSlotMapping;
use sebas_router::config::RouterConfig;
use serde_json::{Map, Value};

/// Claude Code 模型 env 覆盖集的 4 个 `ANTHROPIC_MODEL` 键 + 1 个
/// `CLAUDE_CODE_SUBAGENT_MODEL` 键（add-claude-model-slots 2.2）。
///
/// 档位语义：claude agent 的档位映射（`ModelSlotMapping`）逐档产
/// `ANTHROPIC_DEFAULT_<SLOT>_MODEL`；`ANTHROPIC_MODEL` = 默认档值；
/// `CLAUDE_CODE_SUBAGENT_MODEL` = 最弱启用档值。未配映射 → 一个模型键都不出
/// （provider 解析只产凭据键）。
const CLAUDE_SUBAGENT_MODEL_ENV: &str = "CLAUDE_CODE_SUBAGENT_MODEL";

/// （embed-pi-agent-runtime 4.1/4.3）pi 驱动装配：从 settings.db providers
/// 注册表解析出 pi 侧条目（provider 名 + 端点 + 密钥真值），写
/// `<SEBAS_HOME>/pi-agent/models.json` 桥（仅 provider 级 `baseUrl`，密钥
/// **不落盘**），返回注入 `EmbeddedPiDriver` 的内存凭据快照。
///
/// 每次装配（启动建注册表 + 每次 spawn 的 re-registration）都重解析：
/// provider 轮换因此只影响之后创建的会话。空注册表 → 无凭据（native 槽位如
/// 实不可达）；桥文件仍走一次 [`write_bridge`]（空条目时它会清掉陈旧桥，
/// 避免旧端点残留）。
pub async fn resolve_pi_credentials(
    router_cfg: Option<&RouterConfig>,
) -> Vec<sebas_pi_embedded::ProviderCredential> {
    let persisted = sebas_dispatch::state_store::load_async().await;
    let state = ProviderRuntimeState::from(&persisted);
    let (entries, diagnostics) = pi_bridge_entries(&state, &persisted, router_cfg);
    for d in &diagnostics {
        tracing::warn!(detail = %d, "pi bridge: provider 跳过");
    }
    // 总是写桥：非空 → 写 baseUrl；空 → 删除陈旧文件（provider 注销后不留旧端点）。
    let dir = crate::pi_provider_bridge::pi_agent_dir();
    if let Err(e) = crate::pi_provider_bridge::write_bridge(&dir, &entries) {
        tracing::warn!(error = %e, dir = %dir.display(), "pi bridge 写入失败");
    }
    entries
        .into_iter()
        .map(|e| sebas_pi_embedded::ProviderCredential::new(e.provider, e.key_value))
        .collect()
}

/// （4.5）内置 PI 槽位不可达时的操作者指引：只指向配置面（Settings →
/// Models），不提安装、二进制或 env 变量名（spec pi-embedded-runtime /
/// agent-workbench）。
pub const PI_NO_PROVIDER_CAUSE: &str = "未配置 provider — 到 Settings → Models 配置";

/// （4.5 / 3c-fix）内置 PI 槽位可用性**纯函数**：给定已加载的 provider 注册表
/// 判定「至少一个 provider 能解析出 endpoint + key」。core 执行体与 CLI
/// （`sebas agent-kinds list`，无进程级 state engine）共用同一口径。
///
/// 纯注册表判定——不探测 `pi` 二进制、不跑 `pi auth check`。返回
/// `(ok, cause)`；`ok=false` 时 cause 恒为 [`PI_NO_PROVIDER_CAUSE`]。
pub fn pi_provider_ready_with(
    persisted: &sebas_dispatch::state_store::PersistedState,
    router_cfg: Option<&RouterConfig>,
) -> (bool, Option<String>) {
    let state = ProviderRuntimeState::from(persisted);
    let (entries, _diagnostics) = pi_bridge_entries(&state, persisted, router_cfg);
    if entries.is_empty() {
        (false, Some(PI_NO_PROVIDER_CAUSE.to_string()))
    } else {
        (true, None)
    }
}

/// （4.5）内置 PI 槽位可用性：从进程内 state engine 读注册表后按
/// [`pi_provider_ready_with`] 判定。CLI 面没有 engine，改用只读库快照 + 纯函数。
pub async fn pi_provider_ready(router_cfg: Option<&RouterConfig>) -> (bool, Option<String>) {
    let persisted = sebas_dispatch::state_store::load_async().await;
    pi_provider_ready_with(&persisted, router_cfg)
}

/// （1.2）provider 注册表 → pi 桥条目。返回 `(entries, diagnostics)`。
///
/// `persisted` 由调用方预先加载（async 路径用 `state_store::load_async`，
/// 避免在 current-thread 运行时里走同步桥接 panic）；`state` 是它的
/// mode/default_selection 投影。
fn pi_bridge_entries(
    state: &ProviderRuntimeState,
    persisted: &sebas_dispatch::state_store::PersistedState,
    router_cfg: Option<&RouterConfig>,
) -> (Vec<crate::pi_provider_bridge::BridgeEntry>, Vec<String>) {
    use crate::pi_provider_bridge::{ProviderFamily, ResolvedProvider, bridge_entries};

    let mut diagnostics: Vec<String> = Vec::new();

    // Router 模式：单一 anthropic 目标（不枚举 provider）。
    if matches!(state.mode, ProviderMode::Router) {
        let Some(cfg) = router_cfg else {
            diagnostics.push("router 模式但无 router 配置，pi 桥未生成".into());
            return (Vec::new(), diagnostics);
        };
        let listen = cfg.listen.trim();
        if listen.is_empty() {
            diagnostics.push("router 模式但 router.listen 为空，pi 桥未生成".into());
            return (Vec::new(), diagnostics);
        }
        let key = cfg.auth_token.first().cloned().unwrap_or_default();
        if key.is_empty() {
            diagnostics.push("router 模式但 router.auth_token 为空，pi 将以无凭据调用".into());
        }
        let provider = ResolvedProvider {
            name: "router".into(),
            family: ProviderFamily::Anthropic,
            base_url: format!("http://{listen}"),
            api_key: key,
        };
        let (entries, skipped) = bridge_entries(&[provider], Some("router"));
        diagnostics.extend(skipped);
        return (entries, diagnostics);
    }

    // Direct / 隐式 Direct：枚举注册表；默认 provider 优先占名。
    //
    // （pi-embedded-runtime「Availability reflects provider configuration」）
    // Off 且**无默认**时不再直接返回空：只要注册表里有可解析 provider，pi 就该
    // 可用。WebUI 只建 provider、没有设置默认的入口（default_selection 的唯一
    // 写入面是 IM 卡片），首次使用者不能被卡在门外。无默认 → 纯字典序枚举，
    // 由 `bridge_entries` 的 `unwrap_or(same_family[0])` 按族取第一个。
    let default_provider = match &state.mode {
        ProviderMode::Direct { provider } => Some(provider.clone()),
        ProviderMode::Off => state.default_selection.as_ref().map(|d| d.provider.clone()),
        ProviderMode::Router => unreachable!("handled above"),
    };

    // 枚举顺序：有默认 → 默认第一（占名），其余按名字典序（确定性）；
    // 无默认 → 纯字典序。
    let mut names: Vec<String> = persisted.providers.keys().cloned().collect();
    names.sort();
    if let Some(default_provider) = &default_provider {
        names.retain(|n| n != default_provider);
        names.insert(0, default_provider.clone());
    } else {
        diagnostics.push("无默认 provider，按注册表顺序取第一个可解析项".into());
    }

    let mut resolved: Vec<ResolvedProvider> = Vec::new();
    for name in names {
        if persisted.deleted.iter().any(|d| d == &name) {
            continue;
        }
        let Some(item) = persisted.providers.get(&name) else {
            continue;
        };
        match direct_resolution_from_overlay(&name, item) {
            ProviderResolution::Direct {
                proto,
                base_url,
                auth_token,
            } => {
                let family = match proto {
                    sebas_acp::claude::AgentProtocol::Anthropic => ProviderFamily::Anthropic,
                    sebas_acp::claude::AgentProtocol::OpenAi => ProviderFamily::OpenAi,
                };
                resolved.push(ResolvedProvider {
                    name,
                    family,
                    base_url,
                    api_key: auth_token,
                });
            }
            ProviderResolution::Error { reason } => {
                diagnostics.push(format!(
                    "provider '{name}' 无法映射为 pi 桥（{reason}），已跳过"
                ));
            }
            // Router/Off 由本函数前半段处理；Direct 枚举里不该出现。
            _ => continue,
        }
    }
    let (entries, skipped) = bridge_entries(&resolved, default_provider.as_deref());
    diagnostics.extend(skipped);
    (entries, diagnostics)
}

/// 读单个 provider 的原始 Item（含 `default_model`）。
///
/// retire-legacy-state-json 3.4：状态库是**唯一**权威——`state_store::load()`
/// 只走 core 的 state store engine。退休之后没有文件回退层：库不可用时按空
/// 状态呈现（`deleted` 为空、`providers` 为空），本函数因此返回 `None`，上层
/// 按既有 graceful 语义回退到 `Off`。**绝不**去读 `state.json` /
/// `providers.json`。
///
/// 名字不在 providers 里 / 已 tombstone → `None`（不报错，让上层决定 graceful
/// fallback 到 `Off`）。
///
/// `default_model` 只在条目上（router `ProviderConfig` 没有这字段，故意不向
/// router 同步 —— sebas-63f.4 设计决定），所以必须从这里读，不能从
/// `router_cfg.providers` 拿。
fn read_overlay_item(name: &str) -> Option<Map<String, Value>> {
    if sebas_dispatch::state_store::engine().is_none() {
        // 库不可用：如实上报成因，不冒充权威、也不去找文件。
        tracing::warn!(
            provider = %name,
            "{}；Direct provider 数据不可读，按 Off 兜底",
            sebas_dispatch::state_store::unavailable_cause().unwrap_or("state store 不可用")
        );
    }
    let state = sebas_dispatch::state_store::load();
    if state.deleted.iter().any(|d| d == name) {
        return None;
    }
    state.providers.get(name).cloned()
}

/// 把 overlay Item 映射到 `ProviderResolution::Direct`。
///
/// URL 来源：自定义 provider 直接读条目上的 `base_url_anthropic` /
/// `base_url_openai_chat`；preset 派生条目不落盘 url —— 从代码内置 preset
/// 表物化（跟随代码，openspec/specs/provider-management/spec.md）。
/// Responses 槽位不参与 Direct spawn——agent 不说 Responses 协议，
/// responses-only provider 显式报错。
///
/// 协议选择（UI 在 `/provider` 详情面板里暴露的「协议」radio 写到这里）：
/// - `"anthropic"` → 强制走 anthropic 槽；缺失 → `Error` + warn。
/// - `"openai"`    → 强制走 chat 槽；缺失 → `Error` + warn。
/// - `"auto"` / 缺省 → 优先 anthropic 槽，其次 chat 槽。两者都缺 → `Error` + warn。
///
/// 密钥优先级：`api_key` 明文（debug 提示）> `api_key_env` 读 env（preset
/// 派生条目缺省继承 preset 的默认 env 名）；env 缺失/空 → `Error` + warn。
/// 和 `RouterConfig::resolve_api_keys` 走同一套优先级，行为一致。
fn direct_resolution_from_overlay(name: &str, item: &Map<String, Value>) -> ProviderResolution {
    // preset 物化源：条目带 `preset` 字段时从代码表取连接数据。
    let preset = item.get("preset").and_then(Value::as_str).and_then(|pn| {
        sebas_router::config::presets()
            .iter()
            .find(|p| p.name == pn)
    });
    let item_url = |key: &str| -> Option<String> {
        item.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let base_url_anthropic = item_url("base_url_anthropic").or_else(|| {
        preset
            .and_then(|p| p.base_url_anthropic)
            .map(str::to_string)
    });
    let base_url_openai_chat = item_url("base_url_openai_chat").or_else(|| {
        preset
            .and_then(|p| p.base_url_openai_chat)
            .map(str::to_string)
    });
    // 协议选择：UI 在详情面板的 radio。缺省 = "auto" = anthropic 优先。
    let protocol = item
        .get("protocol")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto");

    let (proto, base_url) = match protocol {
        "anthropic" => match base_url_anthropic {
            Some(u) => (sebas_acp::claude::AgentProtocol::Anthropic, u),
            None => {
                let reason = format!(
                    "direct provider '{name}' has explicit protocol=anthropic but no base_url_anthropic"
                );
                tracing::warn!(
                    provider = %name,
                    "direct provider sets protocol=anthropic but base_url_anthropic is missing, aborting spawn"
                );
                return ProviderResolution::Error { reason };
            }
        },
        "openai" => match base_url_openai_chat {
            Some(u) => (sebas_acp::claude::AgentProtocol::OpenAi, u),
            None => {
                let reason = format!(
                    "direct provider '{name}' has explicit protocol=openai but no base_url_openai_chat (a responses-only provider is not spawnable in Direct mode)"
                );
                tracing::warn!(
                    provider = %name,
                    "direct provider sets protocol=openai but base_url_openai_chat is missing, aborting spawn"
                );
                return ProviderResolution::Error { reason };
            }
        },
        // "auto" 或未知值：anthropic > openai chat。
        _ => {
            if let Some(u) = base_url_anthropic {
                (sebas_acp::claude::AgentProtocol::Anthropic, u)
            } else if let Some(u) = base_url_openai_chat {
                (sebas_acp::claude::AgentProtocol::OpenAi, u)
            } else {
                let reason = format!(
                    "direct provider '{name}' has no base_url_anthropic or base_url_openai_chat"
                );
                tracing::warn!(
                    provider = %name,
                    "Direct provider has no base_url_anthropic / base_url_openai_chat; aborting spawn"
                );
                return ProviderResolution::Error { reason };
            }
        }
    };

    // 密钥：api_key 明文优先，否则读 api_key_env（preset 派生缺省继承
    // preset 的默认 env 名）；都没有 → Error。
    let preset_env = preset.map(|p| p.api_key_env);
    let auth_token = if let Some(key) = item
        .get("api_key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        tracing::debug!(
            provider = %name,
            "Direct provider uses plaintext api_key (overlay-supplied); prefer api_key_env"
        );
        key.to_string()
    } else if let Some(env_var) = item
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or(preset_env)
    {
        match std::env::var(env_var) {
            Ok(v) if !v.is_empty() => v,
            _ => {
                let reason =
                    format!("direct provider '{name}' api_key_env '{env_var}' is unset or empty");
                tracing::warn!(
                    provider = %name,
                    env_var = %env_var,
                    "Direct provider api_key_env unset/empty; aborting spawn"
                );
                return ProviderResolution::Error { reason };
            }
        }
    } else {
        let reason = format!("direct provider '{name}' has neither api_key nor api_key_env");
        tracing::warn!(
            provider = %name,
            "Direct provider missing both api_key and api_key_env; aborting spawn"
        );
        return ProviderResolution::Error { reason };
    };

    ProviderResolution::Direct {
        proto,
        base_url,
        auth_token,
    }
}

/// 从 `RouterConfig` 派生 `ProviderResolution::Router`。
///
/// URL 取 `router_cfg.listen`（如 `127.0.0.1:8787`），前面补 `http://`。
/// Auth token 取 `auth_token[0]`（空数组或空字符串 → 不带 auth，但 warn）。
/// 至少 `listen` 必须非空 —— 否则 `Off` + warn。
fn router_resolution(cfg: &RouterConfig) -> ProviderResolution {
    let listen = cfg.listen.trim();
    if listen.is_empty() {
        let reason = "ProviderMode::Router but router.listen is empty in config".to_string();
        tracing::warn!("ProviderMode::Router but router.listen is empty; aborting spawn");
        return ProviderResolution::Error { reason };
    }
    let url = format!("http://{listen}");
    let auth_token = cfg.auth_token.first().cloned().unwrap_or_default();
    if auth_token.is_empty() {
        tracing::warn!(
            listen = %listen,
            "ProviderMode::Router but router.auth_token is empty; agent will call without Bearer/x-api-key"
        );
    }
    ProviderResolution::Router { url, auth_token }
}

/// 解析 `ProviderMode` + `DefaultSelection` → `ProviderResolution`（**仅凭据
/// 半边**；add-claude-model-slots 2.1 起不再派生 `--model` 模型 id）。
///
/// openspec/specs/provider-management/spec.md 三处决策点：
///
/// 1. **Off + default_selection 已设** → 视为隐式 Direct，按
///    `default_selection.provider` 解析（同 Direct{...} 路径）。
/// 2. **Off + default_selection 未设** → `ProviderResolution::Off`（保持
///    旧行为，claude 用自己的默认）。
/// 3. **Direct / 隐式 Direct**：只解析端点/凭据；provider 的 `default_model`
///    与 `default_selection.model` 不再钉扎 claude 子进程的模型（provider
///    元数据仅作目录/探测用）。
///
/// 失败语义（openspec/specs/provider-management/spec.md）：一律 `Error { reason }` + warn。绝不
/// panic / 绝不静默回退 `Off` —— 旧 silent Off 让用户看到「claude 启动了
/// 但啥都没发生」时无法定位是 sebas 配置问题还是 claude 自己 env 的问题。
/// 新行为：spawn wrapper 检测 `SEBAS_PROVIDER_ERROR` 后 print + exit(1)。
pub fn compute_provider_resolution(
    state: &ProviderRuntimeState,
    router_cfg: Option<&RouterConfig>,
) -> ProviderResolution {
    // 把「Off 但 default_selection.provider 已设」归一为隐式 Direct。
    let effective_mode: ProviderMode = match &state.mode {
        ProviderMode::Off => state
            .default_selection
            .as_ref()
            .map(|d| ProviderMode::Direct {
                provider: d.provider.clone(),
            })
            .unwrap_or(ProviderMode::Off),
        other => other.clone(),
    };
    match &effective_mode {
        ProviderMode::Off => ProviderResolution::Off,
        ProviderMode::Router => match router_cfg {
            Some(cfg) => router_resolution(cfg),
            // 没有可用的 router（config.toml 没有 [router] 段）→ 回退 Off +
            // warn，而不是拒绝启动。mode=router 但 router 没起来时，让 claude
            // 走自己 env 配置（Off 的语义）比整 bot 卡死在「refusing to
            // launch」强。真把 router 配坏了（listen 空）仍由 router_resolution
            // 返回 Error（显式失败语义保留）。
            None => {
                tracing::warn!(
                    "ProviderMode::Router but no router config provided; falling back to Off"
                );
                ProviderResolution::Off
            }
        },
        ProviderMode::Direct { provider } => {
            // 优先读 overlay（用户 bot 里改的）；overlay 缺则回退到
            // router_cfg 里的同名 provider（仅 config.toml 种子，没经过
            // /provider 编辑的 provider 走这条路径）。
            if let Some(item) = read_overlay_item(provider) {
                direct_resolution_from_overlay(provider, &item)
            } else if let Some(cfg) = router_cfg
                && let Some(p) = cfg.providers.get(provider)
            {
                // router 侧 resolution：已经过 preset 解析与 overlay 合并。
                // 这里用 router 自己的 ProviderConfig 反推 Direct 给 agent：
                //   - base_url_anthropic/openai 决定协议；
                //   - api_key_env 读 env，api_key 明文兜底。
                build_direct_from_router_config(provider, p)
            } else {
                // 两者都缺 → 这位 provider 名既不指向 overlay 项、也不指向
                // router seed。按持久化层的约定（state_store.rs 的契约：「必须
                // 存在于 providers 或 router_cfg，否则 spawn-time 兜底回退
                // Off + warn」），回退 Off + warn，而不是拒绝启动。
                tracing::warn!(
                    provider = %provider,
                    "Direct provider not found in overlay or router config; falling back to Off"
                );
                ProviderResolution::Off
            }
        }
    }
}

/// 从 `sebas_router::config::ProviderConfig` 构造 `ProviderResolution::Direct`。
/// 与 `direct_resolution_from_overlay` 语义一致，只是输入形状不同 —— 复用
/// 同一套协议选择 + 密钥优先级，避免两套逻辑漂移。
fn build_direct_from_router_config(
    name: &str,
    p: &sebas_router::config::ProviderConfig,
) -> ProviderResolution {
    // anthropic 槽优先，其次 chat 槽；responses-only provider 不可 spawn
    // （agent 不说 Responses 协议）。
    let (proto, base_url) = if let Some(u) = p.base_url_anthropic.as_deref() {
        (sebas_acp::claude::AgentProtocol::Anthropic, u.to_string())
    } else if let Some(u) = p.base_url_openai_chat.as_deref() {
        (sebas_acp::claude::AgentProtocol::OpenAi, u.to_string())
    } else {
        let reason = format!(
            "direct provider '{name}' in router config has no base_url_anthropic or base_url_openai_chat (a responses-only provider is not spawnable in Direct mode)"
        );
        tracing::warn!(
            provider = %name,
            "Direct provider missing spawnable URLs in router config; aborting spawn"
        );
        return ProviderResolution::Error { reason };
    };
    let auth_token = if let Some(env_var) = &p.api_key_env {
        match std::env::var(env_var) {
            Ok(v) if !v.is_empty() => v,
            _ => {
                let reason =
                    format!("direct provider '{name}' api_key_env '{env_var}' is unset or empty");
                tracing::warn!(
                    provider = %name,
                    env_var = %env_var,
                    "Direct provider api_key_env unset/empty; aborting spawn"
                );
                return ProviderResolution::Error { reason };
            }
        }
    } else if let Some(plain) = &p.api_key {
        tracing::debug!(
            provider = %name,
            "Direct provider uses plaintext api_key (config.toml-supplied); prefer api_key_env"
        );
        plain.clone()
    } else {
        let reason = format!(
            "direct provider '{name}' has neither api_key_env nor api_key in router config"
        );
        tracing::warn!(
            provider = %name,
            "Direct provider has neither api_key_env nor api_key; aborting spawn"
        );
        return ProviderResolution::Error { reason };
    };

    ProviderResolution::Direct {
        proto,
        base_url,
        auth_token,
    }
}

/// 给 claude code 子进程的模型 env（add-claude-model-slots 2.2）。
///
/// 由 claude agent 的档位映射导出：
/// - `ANTHROPIC_MODEL` = 默认档值；
/// - `ANTHROPIC_DEFAULT_{FABLE,OPUS,SONNET,HAIKU}_MODEL` = 各**启用**档值
///   （未启用档不出键）；
/// - `CLAUDE_CODE_SUBAGENT_MODEL` = 最弱启用档值（档位强弱序
///   fable > opus > sonnet > haiku）。
///
/// 无映射（`None`）→ 返回空 Vec：模型键一个都不出，child 用自身默认。
/// 与 provider 模式正交（Direct/Router/Off 同构——映射值就是普通目录模型
/// 条目，router 别名同权可选）。
///
/// 覆盖语义：SDK 最终用 `Command::envs` 增量合并，同键时 extra_env 里的值
/// 会压掉父进程残留（`claude/driver.rs` + cc-agent-sdk `build_env`），符合
/// spec 的 "Override beats inherited values"。
pub fn slot_mapping_env(mapping: &ModelSlotMapping) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::with_capacity(mapping.slots.len() + 2);
    if let Some(default_model) = mapping.default_model() {
        out.push(("ANTHROPIC_MODEL".to_string(), default_model.to_string()));
    }
    for (slot, model) in &mapping.slots {
        out.push((
            format!("ANTHROPIC_DEFAULT_{}_MODEL", slot.env_suffix()),
            model.clone(),
        ));
    }
    if let Some(weakest) = mapping.weakest_model() {
        out.push((CLAUDE_SUBAGENT_MODEL_ENV.to_string(), weakest.to_string()));
    }
    out
}

/// 触发 abort 的 env var 名（openspec/specs/provider-management/spec.md）。
/// 定义收拢在 spawn_env（本模块文档即该信号的语义出处）；`session_boot`
/// 经 `pub(crate) use` 复用同一常量。
pub(crate) const SEBAS_PROVIDER_ERROR_ENV: &str = "SEBAS_PROVIDER_ERROR";

/// env posture 启动检测的被检变量全集（close-acceptance-blind-spots 盲区 2，
/// openspec/changes/close-acceptance-blind-spots/specs/cli-service/spec.md）。
///
/// 这些变量一旦继承自 shell 且不被 cover 语义覆盖，就会原样进入 Claude 子进程，
/// 把请求引向继承值指向的网关 / 模型（真实事故：shell 导出的
/// `ANTHROPIC_BASE_URL`/`ANTHROPIC_MODEL` 经 sebas 继承进子进程，请求被引向
/// 公司网关上未路由的模型名）。与 cover 集的差异：`ANTHROPIC_SMALL_FAST_MODEL`
/// 只检测不覆盖（当前没有任何解析路径强制它）；`CLAUDE_CODE_SUBAGENT_MODEL`
/// 只覆盖不检测（不在引导请求去向的变量之列）。
pub const PROVIDER_ENV_POSTURE_VARS: [&str; 7] = [
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_SMALL_FAST_MODEL",
];

/// env posture 纯检测（close-acceptance-blind-spots 2.1）：给定 spawn 将要
/// 强制注入子进程的 env（`extra_env` 的键集 = cover 语义的覆盖面，与
/// [`resolve_spawn_overrides`] 同一产物）和继承 env 的只读视图，返回「被检
/// 变量中继承自环境且不会被覆盖」的清单，按 [`PROVIDER_ENV_POSTURE_VARS`]
/// 顺序排列。
///
/// 纯函数：不读不改任何进程 env——继承视图由调用方注入（生产传
/// `std::env::var` 的包装，测试传闭包 / 查表）。空字符串继承值视同未设置
/// （`export FOO=` 不引导任何请求，告警它纯属噪音）。
pub fn inherited_uncovered_provider_env(
    spawn_env: &[(String, String)],
    inherited: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    PROVIDER_ENV_POSTURE_VARS
        .iter()
        .filter(|var| {
            inherited(var).filter(|value| !value.is_empty()).is_some()
                && !spawn_env.iter().any(|(k, _)| k == *var)
        })
        .map(|var| (*var).to_string())
        .collect()
}

/// 启动 posture 检测（不复述日志）：以当前 provider 解析为准，返回「继承自
/// 进程 env 且不会被 cover 语义覆盖」的被检变量清单。解析与 spawn 路径共用
/// [`resolve_spawn_overrides`] 同一产物，杜绝两套 cover 判定漂移（design D1）。
///
/// 解析为 `Error` 时返回空清单：该形态下 spawn 本身会以
/// `SEBAS_PROVIDER_ERROR` 显式失败（见 [`SEBAS_PROVIDER_ERROR_ENV`]），
/// 继承 env 不会真的在 Claude 子进程生效——此时告警 env posture 只会把
/// 注意力从真正的配置错误上引开。
pub fn inherited_provider_env_posture(
    state: &ProviderRuntimeState,
    router_cfg: Option<&RouterConfig>,
) -> Vec<String> {
    let driver = ClaudeCodeDriver;
    // 启动期 posture 无具体 spawn agent 的映射上下文（映射在 spawn 装配点
    // 才可知）：按「无映射」检测——无映射时模型键确实一个都不出，继承的
    // 模型变量会如实进入子进程，点名它们是真话。
    let (extra_env, _args) = resolve_spawn_overrides(&driver, state, router_cfg, None);
    if extra_env.iter().any(|(k, _)| k == SEBAS_PROVIDER_ERROR_ENV) {
        return Vec::new();
    }
    inherited_uncovered_provider_env(&extra_env, |k| std::env::var(k).ok())
}

/// core 启动接线（close-acceptance-blind-spots 2.2）：存在未覆盖的继承变量
/// → WARN 一条、逐变量点名「继承自 shell、将在 Claude 子进程生效」；covering
/// 模式全覆盖时完全静默。只报告不篡改——env 的实际传递行为归 claude-env-cover
/// 管，这里只补可观测性（design D1）。
///
/// **只在 core 进程调用**（run.rs，state store 初始化之后——provider 解析
/// 走库权威）。webui 侧用 [`warn_inherited_provider_env_via_channel`]：无引擎
/// 进程走 [`provider_state::load`](sebas_dispatch::provider_state::load) 会在
/// 每次启动打出误导性的「state store engine 未初始化」告警（state_store spec：
/// unavailability is reported, not hidden——报告给真正读库的读者）。
pub fn warn_inherited_provider_env(router_cfg: Option<&RouterConfig>) {
    let state = sebas_dispatch::provider_state::load();
    report_env_posture(router_cfg, &state);
}

/// webui 侧的同一份 posture 报告：本进程无状态库（引擎归 core），provider
/// 真相经核心状态通道的 `providers` 域快照读取（有界重试覆盖 core 的启动
/// 窗口）；通道不可达时按空状态呈现——继承变量照常点名，不冒充库权威，
/// 也绝不触发「state store engine 未初始化」的本地降级告警。
pub async fn warn_inherited_provider_env_via_channel(
    router_cfg: Option<&RouterConfig>,
    path: &std::path::Path,
    secret: &crate::core_channel::secret::ChannelSecret,
) {
    let state = match crate::core_channel::client::snapshot_domain_with_retry(
        path,
        secret,
        "providers",
        10,
        std::time::Duration::from_millis(400),
    )
    .await
    {
        Some(v) if !v.is_null() => {
            match serde_json::from_value::<sebas_dispatch::state_store::PersistedState>(v) {
                Ok(persisted) => ProviderRuntimeState::from(&persisted),
                Err(e) => {
                    tracing::warn!(error = %e, "providers 域快照解析失败；env posture 按空状态呈现");
                    ProviderRuntimeState::default()
                }
            }
        }
        _ => ProviderRuntimeState::default(),
    };
    report_env_posture(router_cfg, &state);
}

fn report_env_posture(router_cfg: Option<&RouterConfig>, state: &ProviderRuntimeState) {
    let uncovered = inherited_provider_env_posture(state, router_cfg);
    if uncovered.is_empty() {
        return;
    }
    let list = uncovered.join(", ");
    tracing::warn!(
        vars = %list,
        "env posture：以下变量继承自 shell 且当前 provider 解析不会覆盖，将在 Claude 子进程生效：{list}\
         （如非本意请 unset 这些变量，或在 provider 设置里改用 Direct/Router 模式覆盖）"
    );
}

/// 给 agent 进程的额外 env vars + 额外 CLI args。
///
/// 设计（openspec/specs/provider-management/spec.md + add-claude-model-slots）：
/// - `extra_env` 来自 driver 的 `resolve_env`（已按 `ProviderMode` 翻译，只
///   含凭据半边），再追加 [`slot_mapping_env`] 由 claude agent 档位映射导出
///   的模型键（有映射才出；无映射零模型键）。`Error` 变体下 driver 已经把
///   `SEBAS_PROVIDER_ERROR=<reason>` 放进来——这是 in-band signal，spawn wrapper
///   看到就 abort。
/// - `extra_args` 来自 driver 的 `resolve_args`；**不再**追加 `--model`
///   （provider 派生的 argv 钉扎通道随自动排位一并退役）。
/// - 单条 warn log "spawn aborted: provider config error: <reason>"
///   在这里打（不是每个 fallback 分支都打），避免重复 / 漏打。
pub fn resolve_spawn_overrides(
    driver: &ClaudeCodeDriver,
    state: &ProviderRuntimeState,
    router_cfg: Option<&RouterConfig>,
    mapping: Option<&ModelSlotMapping>,
) -> (Vec<(String, String)>, Vec<String>) {
    let resolution = compute_provider_resolution(state, router_cfg);
    if let ProviderResolution::Error { reason } = &resolution {
        tracing::warn!(
            reason = %reason,
            "spawn aborted: provider config error: {reason}"
        );
    }
    let mut env = driver.resolve_env(&resolution);
    if let Some(m) = mapping {
        env.extend(slot_mapping_env(m));
    }
    let args = driver.resolve_args(&resolution);
    (env, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sebas_acp::claude::{AgentProtocol, ClaudeCodeDriver};
    use sebas_dispatch::provider_state::{ProviderMode, ProviderRuntimeState};
    use sebas_dispatch::state_store::DefaultSelection;
    use sebas_models::agent::ModelSlot;
    use sebas_router::config::RouterConfig;
    use std::sync::Mutex;

    // 串行化所有 env 访问（`SEBAS_ROUTER_LISTEN` 等全局变量跨测试并发跑会撞；
    // 与 `router/src/config.rs::tests` 同惯例）。两个 legacy 状态文件变量
    // （`SEBAS_STATE_FILE` / `SEBAS_ROUTER_PROVIDER_OVERLAY`）已随
    // retire-legacy-state-json 3.5 退休，但本锁仍被其它 env 读写点
    // （ANTHROPIC_* 等）需要。
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn driver() -> ClaudeCodeDriver {
        ClaudeCodeDriver
    }

    fn off_state() -> ProviderRuntimeState {
        ProviderRuntimeState::default()
    }

    fn direct_state(name: &str) -> ProviderRuntimeState {
        ProviderRuntimeState {
            mode: ProviderMode::Direct {
                provider: name.into(),
            },
            default_selection: Some(DefaultSelection::new(name)),
        }
    }

    fn router_state() -> ProviderRuntimeState {
        ProviderRuntimeState {
            mode: ProviderMode::Router,
            default_selection: None,
        }
    }

    /// Build a minimal `RouterConfig` for tests — RouterConfig has no
    /// `Default` impl (out of scope for this task), so we set the fields
    /// the spawn-env resolver actually touches (`listen`, `auth_token`,
    /// `providers`) and leave the rest at their defaults via `parse`.
    fn test_router(listen: &str, auth_token: Vec<String>) -> RouterConfig {
        let raw = format!(
            r#"
[router]
listen = "{listen}"
auth_token = {auth_token:?}
[provider.anthropic]
"#
        );
        RouterConfig::parse(&raw).expect("test router config parses")
    }

    /// 装一个以 `body`（旧 overlay 的 JSON 形状）为初值的内存状态引擎，
    /// 返回 guard —— 调用方必须把它绑到测试局部变量（`let _store = ...`）：
    /// guard 持有全局锁，drop 时清空引擎。
    ///
    /// retire-legacy-state-json 3.4：没有文件回退了，所以「写一个 overlay
    /// 文件」这件夹具事就地改写成「把同样的数据放进状态库」。`body` 的 JSON
    /// 形状照旧（`{"providers": {...}, "deleted": [...]}`），因此所有调用点
    /// 的 payload 一字未改。
    ///
    /// `_dir` 只为调用点签名兼容保留。
    fn write_overlay(
        _dir: &std::path::Path,
        body: &str,
    ) -> sebas_dispatch::test_engine::EngineGuard {
        #[derive(serde::Deserialize, Default)]
        struct Seed {
            #[serde(default)]
            providers: std::collections::BTreeMap<String, Map<String, Value>>,
            #[serde(default)]
            deleted: Vec<String>,
        }
        let seed: Seed = serde_json::from_str(body).expect("test seed parses as an overlay body");
        let state = sebas_dispatch::state_store::PersistedState {
            providers: seed.providers,
            deleted: seed.deleted,
            ..Default::default()
        };
        let (_engine, guard) = sebas_dispatch::test_engine::install_fresh_with(state);
        guard
    }

    fn clear_overlay_env() {
        // 引擎由 EngineGuard 的 Drop 清空；保留空函数让调用点零改动。
    }

    // ---- Off ----

    #[test]
    fn off_mode_resolves_to_off_with_no_env_no_args() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_overlay_env();
        let state = off_state();
        let resolution = compute_provider_resolution(&state, None);
        assert!(matches!(resolution, ProviderResolution::Off));
        let (env, args) = resolve_spawn_overrides(&driver(), &state, None, None);
        assert!(env.is_empty());
        assert!(args.is_empty());
    }

    // ---- Direct: overlay-supplied ----

    #[test]
    fn direct_overlay_picks_anthropic_url_and_resolves_api_key_env() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "preset": "deepseek",
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "DEEPSEEK_API_KEY"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("DEEPSEEK_API_KEY", "sk-ds-test");
        }
        let state = direct_state("deepseek");
        let resolution = compute_provider_resolution(&state, None);
        match resolution {
            ProviderResolution::Direct {
                proto,
                base_url,
                auth_token,
            } => {
                assert_eq!(proto, AgentProtocol::Anthropic);
                assert_eq!(base_url, "https://api.deepseek.com/anthropic");
                assert_eq!(auth_token, "sk-ds-test");
            }
            other => panic!("expected Direct, got {other:?}"),
        }
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("DEEPSEEK_API_KEY");
        }
    }

    #[test]
    fn direct_overlay_falls_back_to_openai_url_when_anthropic_missing() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "dashscope": {
                        "base_url_openai_chat": "https://dashscope.aliyuncs.com/compatible-mode/v1",
                        "api_key_env": "DASHSCOPE_API_KEY"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("DASHSCOPE_API_KEY", "sk-dash");
        }
        let state = direct_state("dashscope");
        let resolution = compute_provider_resolution(&state, None);
        match resolution {
            ProviderResolution::Direct {
                proto,
                base_url,
                auth_token,
            } => {
                assert_eq!(proto, AgentProtocol::OpenAi);
                assert_eq!(
                    base_url,
                    "https://dashscope.aliyuncs.com/compatible-mode/v1"
                );
                assert_eq!(auth_token, "sk-dash");
            }
            other => panic!("expected Direct(OpenAI), got {other:?}"),
        }
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("DASHSCOPE_API_KEY");
        }
    }

    /// （add-claude-model-slots 2.1）provider 的 `default_model` 不再派生
    /// `--model` argv——spawn 模型钉扎只经档位映射的 `ANTHROPIC_MODEL`。
    #[test]
    fn direct_overlay_default_model_no_longer_emits_model_arg() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "DEEPSEEK_API_KEY",
                        "default_model": "deepseek-reasoner"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("DEEPSEEK_API_KEY", "sk-ds");
        }
        let state = direct_state("deepseek");
        let (env, args) = resolve_spawn_overrides(&driver(), &state, None, None);
        assert!(
            args.is_empty(),
            "provider default_model 不再派生 --model：{args:?}"
        );
        // env 仍包含 ANTHROPIC_BASE_URL / ANTHROPIC_AUTH_TOKEN，证明 driver 也跑了。
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_BASE_URL"));
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("DEEPSEEK_API_KEY");
        }
    }

    /// （add-claude-model-slots 2.1）`default_selection.model` 同样不再进
    /// argv——provider 元数据不再钉扎 claude 模型。
    #[test]
    fn direct_default_selection_model_no_longer_emits_model_arg() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "DEEPSEEK_API_KEY",
                        "default_model": "deepseek-reasoner"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("DEEPSEEK_API_KEY", "sk-ds");
        }
        let mut state = direct_state("deepseek");
        state.default_selection = Some(DefaultSelection::with_model("deepseek", "deepseek-chat"));
        let (env, args) = resolve_spawn_overrides(&driver(), &state, None, None);
        assert!(
            args.is_empty(),
            "default_selection.model 不再派生 --model：{args:?}"
        );
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_BASE_URL"));
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("DEEPSEEK_API_KEY");
        }
    }

    /// openspec/specs/provider-management/spec.md：Off 模式 + default_selection 已设 → 视为隐式 Direct，
    /// 用 default_selection.provider 解析，spawn 出对应 provider 的 env。
    /// 这是 openspec/specs/provider-management/spec.md 新行为：用户没显式切 Direct 但已「设为默认」时也
    /// 应该让默认 provider 生效。
    #[test]
    fn off_with_default_selection_implicit_direct_emits_provider_env() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "DEEPSEEK_API_KEY"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("DEEPSEEK_API_KEY", "sk-ds");
        }
        let state = ProviderRuntimeState {
            mode: ProviderMode::Off,                                    // 显式 Off
            default_selection: Some(DefaultSelection::new("deepseek")), // 但有默认
        };
        let resolution = compute_provider_resolution(&state, None);
        match resolution {
            ProviderResolution::Direct {
                proto,
                base_url,
                auth_token,
            } => {
                assert_eq!(proto, AgentProtocol::Anthropic);
                assert_eq!(base_url, "https://api.deepseek.com/anthropic");
                assert_eq!(auth_token, "sk-ds");
            }
            other => panic!("Off+default 应归一为隐式 Direct；got {other:?}"),
        }
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("DEEPSEEK_API_KEY");
        }
    }

    /// （add-claude-model-slots 2.1）Off + default_selection 已设 → 隐式
    /// Direct 的凭据 env 照旧，但不再派生 `--model` argv。
    #[test]
    fn off_with_default_selection_implicit_direct_no_model_arg() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "DEEPSEEK_API_KEY"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("DEEPSEEK_API_KEY", "sk-ds");
        }
        let state = ProviderRuntimeState {
            mode: ProviderMode::Off,
            default_selection: Some(DefaultSelection::with_model("deepseek", "deepseek-chat")),
        };
        let (env, args) = resolve_spawn_overrides(&driver(), &state, None, None);
        assert!(args.is_empty(), "隐式 Direct 不再派生 --model：{args:?}");
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_BASE_URL"));
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("DEEPSEEK_API_KEY");
        }
    }

    /// openspec/specs/provider-management/spec.md：default_selection.provider 与 mode.provider 不一致时，
    /// spawn 用 mode.provider（mode 永远胜出），但 model 仍读
    /// default_selection.model（如果存在且 provider 名匹配）。
    /// 现实场景：用户切到 Direct{anthropic} 但 default_selection 还指向
    /// deepseek —— mode 决策优先；但用户给 default_selection 设过的 model
    /// 偏好不会被错绑到 anthropic。
    #[test]
    fn direct_uses_mode_provider_over_default_selection_provider() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "anthropic": {
                        "base_url_anthropic": "https://api.anthropic.com",
                        "api_key_env": "ANTHROPIC_API_KEY"
                    },
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "DEEPSEEK_API_KEY"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("ANTHROPIC_API_KEY", "sk-anth");
        }
        let state = ProviderRuntimeState {
            mode: ProviderMode::Direct {
                provider: "anthropic".into(),
            },
            default_selection: Some(DefaultSelection::with_model("deepseek", "deepseek-chat")),
        };
        let resolution = compute_provider_resolution(&state, None);
        match resolution {
            ProviderResolution::Direct { base_url, .. } => {
                assert_eq!(base_url, "https://api.anthropic.com");
            }
            other => panic!("expected Direct(anthropic), got {other:?}"),
        }
        // mode.provider = "anthropic" 与 default_selection.provider = "deepseek"
        // 不一致 → default_selection.model 不被采用（避免「给 anthropic 加
        // deepseek 的 model」这种诡异行为）。overlay 没设 default_model →
        // 兜底 None。
        // （add-claude-model-slots 2.1）provider 元数据不再派生模型钉扎通道。
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("ANTHROPIC_API_KEY");
        }
    }

    #[test]
    fn direct_overlay_plain_api_key_wins_over_env() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "anthropic": {
                        "base_url_anthropic": "https://api.anthropic.com",
                        "api_key": "sk-anthropic-plain"
                    }
                }
            }"#,
        );
        let state = direct_state("anthropic");
        let resolution = compute_provider_resolution(&state, None);
        match resolution {
            ProviderResolution::Direct { auth_token, .. } => {
                assert_eq!(auth_token, "sk-anthropic-plain", "api_key 明文应优先");
            }
            other => panic!("expected Direct, got {other:?}"),
        }
    }

    #[test]
    fn direct_overlay_missing_provider_falls_back_to_off() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{ "providers": { "deepseek": { "preset": "deepseek" } } }"#,
        );
        let state = direct_state("nonexistent");
        let resolution = compute_provider_resolution(&state, None);
        // 幽灵 / 拼错的 provider：overlay 与 router 都没有 → 兜底 Off + warn，
        // 不拒绝启动（持久化层约定的 backoff）。
        assert!(
            matches!(resolution, ProviderResolution::Off),
            "missing provider must fall back to Off, got {resolution:?}"
        );
    }

    #[test]
    fn direct_overlay_tombstoned_provider_falls_back_to_off() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": { "deepseek": { "preset": "deepseek" } },
                "deleted": ["openai"]
            }"#,
        );
        let state = direct_state("openai");
        let resolution = compute_provider_resolution(&state, None);
        // 已 tombstone 的 provider 视同「找不到」→ 兜底 Off + warn。
        assert!(
            matches!(resolution, ProviderResolution::Off),
            "tombstoned provider must fall back to Off, got {resolution:?}"
        );
    }

    #[test]
    fn direct_overlay_api_key_env_unset_returns_error() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "THIS_KEY_IS_NOT_SET_63F8"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("THIS_KEY_IS_NOT_SET_63F8");
        }
        let state = direct_state("deepseek");
        let resolution = compute_provider_resolution(&state, None);
        match &resolution {
            ProviderResolution::Error { reason } => {
                assert!(
                    reason.contains("deepseek"),
                    "reason must name the provider; got: {reason}"
                );
                assert!(
                    reason.contains("THIS_KEY_IS_NOT_SET_63F8"),
                    "reason must name the env var that is unset; got: {reason}"
                );
            }
            other => panic!("unset api_key_env must yield Error, got {other:?}"),
        }
        // SAFETY: ENV_LOCK held.
        // (no env var to remove since we never set it)
    }

    #[test]
    fn direct_overlay_no_url_returns_error() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "weird": {
                        "api_key_env": "WEIRD_KEY"
                    }
                }
            }"#,
        );
        let state = direct_state("weird");
        let resolution = compute_provider_resolution(&state, None);
        match &resolution {
            ProviderResolution::Error { reason } => {
                assert!(
                    reason.contains("weird"),
                    "reason must name the provider; got: {reason}"
                );
                assert!(
                    reason.contains("no base_url"),
                    "reason must explain which field is missing; got: {reason}"
                );
            }
            other => panic!("missing URLs must yield Error, got {other:?}"),
        }
    }

    #[test]
    fn direct_overlay_missing_api_key_env_returns_error() {
        // 第 5 个 fallback 用例：overlay 配了 base_url 但完全没配密钥
        // （既没 api_key 也没 api_key_env）。旧行为：静默回退 Off；
        // 新行为：返回 Error，spawn wrapper abort。
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic"
                    }
                }
            }"#,
        );
        let state = direct_state("deepseek");
        let resolution = compute_provider_resolution(&state, None);
        match &resolution {
            ProviderResolution::Error { reason } => {
                assert!(
                    reason.contains("deepseek"),
                    "reason must name the provider; got: {reason}"
                );
                assert!(
                    reason.contains("api_key"),
                    "reason must explain missing credential; got: {reason}"
                );
            }
            other => panic!("missing credential must yield Error, got {other:?}"),
        }
    }

    // ---- Direct: router_cfg fallback (no overlay entry) ----

    #[test]
    fn direct_falls_back_to_router_cfg_when_overlay_missing() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(dir.path(), r#"{ "providers": {} }"#);
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("ANTHROPIC_API_KEY", "sk-anth-gw");
        }
        // 显式构造一份带 `anthropic` provider 的 router config，让
        // 「overlay 没找到 → router_cfg 兜底」分支被命中。
        let raw = r#"
[router]
listen = "127.0.0.1:8787"
auth_token = "x"
[provider.anthropic]
api_key_env = "ANTHROPIC_API_KEY"
"#;
        let cfg = RouterConfig::parse(raw).expect("test router parses");
        let state = direct_state("anthropic");
        let resolution = compute_provider_resolution(&state, Some(&cfg));
        match resolution {
            ProviderResolution::Direct {
                proto,
                base_url,
                auth_token,
            } => {
                assert_eq!(proto, AgentProtocol::Anthropic);
                assert_eq!(base_url, "https://api.anthropic.com");
                assert_eq!(auth_token, "sk-anth-gw");
            }
            other => panic!("expected Direct via router_cfg, got {other:?}"),
        }
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("ANTHROPIC_API_KEY");
        }
    }

    // ---- Router ----

    #[test]
    fn router_mode_uses_http_listen_url_and_first_auth_token() {
        let _g = ENV_LOCK.lock().unwrap();
        let cfg = test_router("127.0.0.1:8787", vec!["sk-gw".to_string()]);
        let state = router_state();
        let resolution = compute_provider_resolution(&state, Some(&cfg));
        match resolution {
            ProviderResolution::Router { url, auth_token } => {
                assert_eq!(url, "http://127.0.0.1:8787");
                assert_eq!(auth_token, "sk-gw");
            }
            other => panic!("expected Router, got {other:?}"),
        }
    }

    #[test]
    fn router_mode_without_cfg_falls_back_to_off() {
        let _g = ENV_LOCK.lock().unwrap();
        let state = router_state();
        let resolution = compute_provider_resolution(&state, None);
        // mode=router 但没有任何可用 router → 兜底 Off，不拒绝启动（与
        // Phantom Direct provider 同理：runtime 状态与可解析配置脱节时，
        // 让 claude 走自己的配置，而不是整 bot 卡在 refusing to launch）。
        assert!(
            matches!(resolution, ProviderResolution::Off),
            "Router mode without cfg must fall back to Off, got {resolution:?}"
        );
    }

    #[test]
    fn router_mode_empty_listen_returns_error() {
        let _g = ENV_LOCK.lock().unwrap();
        // parse 走一遍拿到合法 cfg，再把 listen 改成空——这样我们精确覆盖
        // `router_mode_uses_http_listen_url_and_first_auth_token` 的反向分支。
        let mut cfg = test_router("127.0.0.1:8787", vec!["sk-gw".to_string()]);
        cfg.listen = "".to_string();
        let state = router_state();
        let resolution = compute_provider_resolution(&state, Some(&cfg));
        match &resolution {
            ProviderResolution::Error { reason } => {
                assert!(
                    reason.contains("listen"),
                    "reason must mention listen field; got: {reason}"
                );
            }
            other => panic!("Router mode with empty listen must yield Error, got {other:?}"),
        }
    }

    /// openspec/specs/provider-management/spec.md：Error 变体经过 driver 翻译后，
    /// `resolve_spawn_overrides` 必须把 `SEBAS_PROVIDER_ERROR=<reason>`
    /// 放进 `extra_env`，spawn wrapper 据此 abort + exit(1)。
    #[test]
    fn resolve_spawn_overrides_error_emits_sebas_provider_error_env() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_overlay_env();
        // 触发 Error：用 router_state() 配 listen="" 的 RouterConfig。
        // 注：2e5ba41 之后 router_state()+None 改为回退 Off（旧路径不再
        // 产生 Error），所以这里走 empty-listen 分支拿 Error 变体。
        let state = router_state();
        let cfg = test_router("", vec!["sk-gw".to_string()]);
        let (env, args) = resolve_spawn_overrides(&driver(), &state, Some(&cfg), None);
        assert!(
            env.iter().any(|(k, _)| k == "SEBAS_PROVIDER_ERROR"),
            "Error variant must inject SEBAS_PROVIDER_ERROR; got env = {env:?}"
        );
        // 没解析出 provider → 不应有 --model / 其他 args。
        assert!(
            args.is_empty(),
            "Error variant must not emit any args; got {args:?}"
        );
        // 也不应有 provider-shaped env（不能给 agent 看 partial state）。
        assert!(
            !env.iter().any(|(k, _)| k.starts_with("ANTHROPIC_")),
            "Error variant must not leak ANTHROPIC_* env; got {env:?}"
        );
        assert!(
            !env.iter().any(|(k, _)| k.starts_with("OPENAI_")),
            "Error variant must not leak OPENAI_* env; got {env:?}"
        );
        // env 里只有 SEBAS_PROVIDER_ERROR 一条。
        assert_eq!(
            env.len(),
            1,
            "Error variant env must contain only the signal"
        );
    }

    #[test]
    fn router_mode_emits_anthropic_env_via_driver() {
        let _g = ENV_LOCK.lock().unwrap();
        let cfg = test_router("127.0.0.1:8787", vec!["sk-gw".to_string()]);
        let state = router_state();
        let (env, args) = resolve_spawn_overrides(&driver(), &state, Some(&cfg), None);
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANTHROPIC_BASE_URL" && v == "http://127.0.0.1:8787")
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANTHROPIC_AUTH_TOKEN" && v == "sk-gw")
        );
        assert!(args.is_empty());
    }

    // ---- resolve_spawn_overrides integration ----

    #[test]
    fn resolve_spawn_overrides_off_returns_empty() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_overlay_env();
        let state = off_state();
        let (env, args) = resolve_spawn_overrides(&driver(), &state, None, None);
        assert!(env.is_empty());
        assert!(args.is_empty());
    }

    #[test]
    fn resolve_spawn_overrides_direct_does_not_emit_args_without_default_model() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "DEEPSEEK_API_KEY"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("DEEPSEEK_API_KEY", "sk-ds");
        }
        let state = direct_state("deepseek");
        let (env, args) = resolve_spawn_overrides(&driver(), &state, None, None);
        assert!(args.is_empty(), "no default_model → no --model arg");
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_BASE_URL"));
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_AUTH_TOKEN"));
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("DEEPSEEK_API_KEY");
        }
    }

    // ---- End-to-end (bead sebas-63f.9) ----

    /// 端到端集成测试：从「状态库里的 mode」到「spawn 时拿到的
    /// `(extra_env, extra_args)`」跑一遍完整链路，不真的 fork 进程。
    ///
    /// 为什么需要单独写这个：单测已经覆盖了「每条分支输出什么」，但缺一个
    /// 走「状态库里改 mode → `load()` 读到 → `compute_provider_resolution`
    /// 解析 → `resolve_spawn_overrides` 喂给 driver → 拿到真实 subprocess
    /// env」的贯通路径。这条链路上任何一个环节拼错（比如读了别的来源）都会
    /// 让单测全过但生产 spawn 走错分支。
    ///
    /// retire-legacy-state-json 3.4：准备数据的方式从「写 state.json 文件 +
    /// 重定向 `SEBAS_STATE_FILE`」改成「直接换一个预置好的内存引擎」——
    /// 这两个变量都已退休，行为面因此被完整保留而耦合面消失。
    #[test]
    fn end_to_end_mode_setting_flows_through_to_spawn_env() {
        let _g = ENV_LOCK.lock().unwrap();

        fn seed(mode: Value, providers: Value, deleted: Vec<String>, selection: Value) -> Value {
            serde_json::json!({
                "version": sebas_dispatch::state_store::STATE_VERSION_V2,
                "providers": providers,
                "deleted": deleted,
                "mode": mode,
                "default_selection": selection,
                "model_aliases": {},
            })
        }

        let direct_providers = serde_json::json!({
            "test_prov": {
                "base_url_anthropic": "https://example.test/anthropic",
                "api_key": "sk-test-direct"
            }
        });

        // --- Scenario A: Off → Off，无 env 无 args ---
        let (_e, _store) = sebas_dispatch::test_engine::install_fresh_with(
            serde_json::from_value(seed(
                serde_json::json!({"kind": "off"}),
                direct_providers.clone(),
                vec![],
                Value::Null,
            ))
            .unwrap(),
        );
        let st = sebas_dispatch::provider_state::load();
        let (env, args) = resolve_spawn_overrides(&driver(), &st, None, None);
        assert!(matches!(
            compute_provider_resolution(&st, None),
            ProviderResolution::Off
        ));
        assert!(env.is_empty(), "Off 不应给 driver 任何 env");
        assert!(args.is_empty(), "Off 不应给 driver 任何 args");

        // --- Scenario B: Direct + 状态库命中 → Direct(Anthropic) ---
        let (_e, _store) = sebas_dispatch::test_engine::install_fresh_with(
            serde_json::from_value(seed(
                serde_json::json!({"kind": "direct", "provider": "test_prov"}),
                direct_providers.clone(),
                vec![],
                serde_json::json!({"provider": "test_prov"}),
            ))
            .unwrap(),
        );
        let st = sebas_dispatch::provider_state::load();
        let (env, args) = resolve_spawn_overrides(&driver(), &st, None, None);
        match compute_provider_resolution(&st, None) {
            ProviderResolution::Direct {
                proto,
                base_url,
                auth_token,
            } => {
                assert_eq!(proto, AgentProtocol::Anthropic);
                assert_eq!(base_url, "https://example.test/anthropic");
                assert_eq!(auth_token, "sk-test-direct");
            }
            other => panic!("expected Direct, got {other:?}"),
        }
        // driver 必须把 Direct 翻译成 ANTHROPIC_BASE_URL + ANTHROPIC_AUTH_TOKEN，
        // 并把这两个变量送给 subprocess。args 空因为条目没设 default_model。
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANTHROPIC_BASE_URL" && v == "https://example.test/anthropic")
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANTHROPIC_AUTH_TOKEN" && v == "sk-test-direct")
        );
        assert!(args.is_empty(), "no default_model → no --model args");

        // --- Scenario C: Router → Router ---
        let (_e, _store) = sebas_dispatch::test_engine::install_fresh_with(
            serde_json::from_value(seed(
                serde_json::json!({"kind": "router"}),
                serde_json::json!({}),
                vec![],
                Value::Null,
            ))
            .unwrap(),
        );
        let st = sebas_dispatch::provider_state::load();
        let cfg = test_router("127.0.0.1:8888", vec!["sk-gw-test".to_string()]);
        match compute_provider_resolution(&st, Some(&cfg)) {
            ProviderResolution::Router { url, auth_token } => {
                assert_eq!(url, "http://127.0.0.1:8888");
                assert_eq!(auth_token, "sk-gw-test");
            }
            other => panic!("expected Router, got {other:?}"),
        }

        // --- Scenario D: Direct + 不存在的 provider → 兜底 Off（持久化层约定
        //     「找不到就回退 Off + warn」，契约见 openspec/specs/provider-management/spec.md）。此前这里返回
        //     `ProviderResolution::Error` → spawn wrapper `exit(1)`，用户因一个
        //     幽灵 provider 名（如泄漏的测试字面量 env-override）连 claude 都
        //     拉不起来；改成回退 Off 后启动不被阻断。---
        let (_e, _store) = sebas_dispatch::test_engine::install_fresh_with(
            serde_json::from_value(seed(
                serde_json::json!({"kind": "direct", "provider": "nonexistent"}),
                serde_json::json!({}),
                vec![],
                Value::Null,
            ))
            .unwrap(),
        );
        let st = sebas_dispatch::provider_state::load();
        let (env, args) = resolve_spawn_overrides(&driver(), &st, None, None);
        match compute_provider_resolution(&st, None) {
            ProviderResolution::Off => {}
            other => {
                panic!(
                    "missing Direct provider 必须兜底回退 Off（不再 Error/abort）；got {other:?}"
                )
            }
        }
        // 兜底 Off：env / args 都空（driver 不发 provider env），且绝无
        // SEBAS_PROVIDER_ERROR —— 否则 spawn wrapper 仍会拒绝启动。
        assert!(
            env.is_empty(),
            "兜底 Off 不应给 driver 任何 env；got {env:?}"
        );
        assert!(args.is_empty(), "兜底 Off 不应有任何 args；got {args:?}");
        assert!(
            !env.iter().any(|(k, _)| k == "SEBAS_PROVIDER_ERROR"),
            "兜底 Off 不应注入 SEBAS_PROVIDER_ERROR（否则仍会 abort）；got {env:?}"
        );
    }

    /// Direct provider 的 overlay item 同时填了 anthropic + openai base_url
    /// 且**未显式指定 `protocol` 字段**时，走「auto」默认（协议面选择契约见
    /// openspec/specs/provider-management/spec.md）：优先 Anthropic 协议面。该测试锁定 auto 默认值，避免日后
    /// 被偷改。显式 `protocol=openai` 走 OpenAI 由另一个测试覆盖。
    #[tokio::test(flavor = "multi_thread")]
    async fn direct_prefers_anthropic_when_both_base_urls_set() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
              "providers": {
                "dual": {
                  "name": "dual",
                  "base_url_anthropic": "https://example.com/anthropic",
                  "base_url_openai_chat": "https://example.com/openai",
                  "api_key": "sk-test"
                }
              }
            }"#,
        );
        let state = direct_state("dual");
        let resolution = compute_provider_resolution(&state, None);
        match resolution {
            ProviderResolution::Direct {
                proto, base_url, ..
            } => {
                assert_eq!(
                    proto,
                    AgentProtocol::Anthropic,
                    "anthropic 协议优先于 openai"
                );
                assert_eq!(base_url, "https://example.com/anthropic");
            }
            other => panic!("expected Direct, got {other:?}"),
        }
    }

    /// openspec/specs/provider-management/spec.md：overlay 里 `protocol=openai` 显式声明 +
    /// 两个 URL 都配了 → 强制走 OpenAI（不再走 auto 的 anthropic 优先）。
    #[tokio::test(flavor = "multi_thread")]
    async fn direct_explicit_protocol_openai_with_both_urls_uses_openai() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
              "providers": {
                "dual": {
                  "name": "dual",
                  "base_url_anthropic": "https://example.com/anthropic",
                  "base_url_openai_chat": "https://example.com/openai",
                  "api_key": "sk-test",
                  "protocol": "openai"
                }
              }
            }"#,
        );
        let state = direct_state("dual");
        let resolution = compute_provider_resolution(&state, None);
        match resolution {
            ProviderResolution::Direct {
                proto, base_url, ..
            } => {
                assert_eq!(
                    proto,
                    AgentProtocol::OpenAi,
                    "显式 protocol=openai 必须强制 OpenAI"
                );
                assert_eq!(base_url, "https://example.com/openai");
            }
            other => panic!("expected Direct, got {other:?}"),
        }
    }

    /// openspec/specs/provider-management/spec.md.2：overlay 里 `protocol=anthropic` 但只配了
    /// openai URL → 显式选择必须能命中；命中失败时不再静默回退 Off，
    /// 而是返回 Error（spawn wrapper abort + 用户看到错误）。
    #[tokio::test(flavor = "multi_thread")]
    async fn direct_explicit_protocol_anthropic_with_only_openai_url_returns_error() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
              "providers": {
                "oai-only": {
                  "name": "oai-only",
                  "base_url_openai_chat": "https://example.com/openai",
                  "api_key": "sk-test",
                  "protocol": "anthropic"
                }
              }
            }"#,
        );
        let state = direct_state("oai-only");
        let resolution = compute_provider_resolution(&state, None);
        match &resolution {
            ProviderResolution::Error { reason } => {
                assert!(
                    reason.contains("oai-only"),
                    "reason must name the provider; got: {reason}"
                );
                assert!(
                    reason.contains("anthropic"),
                    "reason must mention the protocol; got: {reason}"
                );
                assert!(
                    reason.contains("base_url_anthropic"),
                    "reason must explain which URL field is missing; got: {reason}"
                );
            }
            other => panic!(
                "显式 protocol=anthropic 缺 base_url_anthropic → 必须 Error，不能 fallback 到 OpenAI；got {other:?}"
            ),
        }
    }

    /// openspec/specs/provider-management/spec.md.2：overlay 里 `protocol=openai` 但只配了
    /// anthropic URL → 同样返回 Error（对称分支）。
    #[tokio::test(flavor = "multi_thread")]
    async fn direct_explicit_protocol_openai_with_only_anthropic_url_returns_error() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
              "providers": {
                "anth-only": {
                  "name": "anth-only",
                  "base_url_anthropic": "https://example.com/anthropic",
                  "api_key": "sk-test",
                  "protocol": "openai"
                }
              }
            }"#,
        );
        let state = direct_state("anth-only");
        let resolution = compute_provider_resolution(&state, None);
        match &resolution {
            ProviderResolution::Error { reason } => {
                assert!(
                    reason.contains("anth-only"),
                    "reason must name the provider; got: {reason}"
                );
                assert!(
                    reason.contains("openai"),
                    "reason must mention the protocol; got: {reason}"
                );
                assert!(
                    reason.contains("base_url_openai_chat"),
                    "reason must explain which URL field is missing; got: {reason}"
                );
            }
            other => {
                panic!("显式 protocol=openai 缺 base_url_openai_chat → 必须 Error；got {other:?}")
            }
        }
    }

    /// openspec/specs/provider-management/spec.md：overlay 里 `protocol=anthropic` 显式 +
    /// 两个 URL 都配了 → 强制走 Anthropic（覆盖 auto 优先级）。
    #[tokio::test(flavor = "multi_thread")]
    async fn direct_explicit_protocol_anthropic_with_both_urls_uses_anthropic() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
              "providers": {
                "dual": {
                  "name": "dual",
                  "base_url_anthropic": "https://example.com/anthropic",
                  "base_url_openai_chat": "https://example.com/openai",
                  "api_key": "sk-test",
                  "protocol": "anthropic"
                }
              }
            }"#,
        );
        let state = direct_state("dual");
        let resolution = compute_provider_resolution(&state, None);
        match resolution {
            ProviderResolution::Direct {
                proto, base_url, ..
            } => {
                assert_eq!(proto, AgentProtocol::Anthropic);
                assert_eq!(base_url, "https://example.com/anthropic");
            }
            other => panic!("expected Direct, got {other:?}"),
        }
    }

    /// Router 模式 + router config 里有 listen 但 auth_token 是空数组：
    /// 不应 panic / 不应拒绝；URL 仍构造，auth_token 是空字符串（agent 会
    /// 在没 Bearer 的情况下调 router，router 自己拒）。这是用户故意不配
    /// auth 的合法状态。
    #[tokio::test(flavor = "multi_thread")]
    async fn router_with_empty_auth_token_still_constructs_url() {
        let _g = ENV_LOCK.lock().unwrap();
        let raw = r#"
[router]
listen = "127.0.0.1:8787"
auth_token = []
[provider.anth-mock]
base_url_anthropic = "https://api.anthropic.com"
"#;
        let cfg = RouterConfig::parse(raw).expect("test router parses");
        let state = ProviderRuntimeState {
            mode: ProviderMode::Router,
            default_selection: None,
        };
        let resolution = compute_provider_resolution(&state, Some(&cfg));
        match resolution {
            ProviderResolution::Router { url, auth_token } => {
                assert_eq!(url, "http://127.0.0.1:8787");
                assert_eq!(
                    auth_token, "",
                    "空 auth_token 数组 → 空字符串（agent 调 router 不带 Bearer）"
                );
            }
            other => panic!("expected Router, got {other:?}"),
        }
    }

    // ---- add-claude-model-slots 2.2：slot_mapping_env ----

    fn slot_mapping(slots: &[(ModelSlot, &str)], default_slot: ModelSlot) -> ModelSlotMapping {
        ModelSlotMapping::new(
            slots.iter().map(|(s, m)| (*s, m.to_string())).collect(),
            default_slot,
        )
        .expect("test mapping is valid")
    }

    /// 全映射：ANTHROPIC_MODEL = 默认档值、四档 DEFAULT 键齐备、
    /// SUBAGENT = 最弱启用档值。
    #[test]
    fn slot_mapping_env_full_mapping_injects_complete_set() {
        let m = slot_mapping(
            &[
                (ModelSlot::Fable, "fable-x"),
                (ModelSlot::Opus, "opus-y"),
                (ModelSlot::Sonnet, "sonnet-z"),
                (ModelSlot::Haiku, "haiku-w"),
            ],
            ModelSlot::Sonnet,
        );
        let map: std::collections::HashMap<String, String> =
            slot_mapping_env(&m).into_iter().collect();
        assert_eq!(map["ANTHROPIC_MODEL"], "sonnet-z");
        assert_eq!(map["ANTHROPIC_DEFAULT_FABLE_MODEL"], "fable-x");
        assert_eq!(map["ANTHROPIC_DEFAULT_OPUS_MODEL"], "opus-y");
        assert_eq!(map["ANTHROPIC_DEFAULT_SONNET_MODEL"], "sonnet-z");
        assert_eq!(map["ANTHROPIC_DEFAULT_HAIKU_MODEL"], "haiku-w");
        assert_eq!(map["CLAUDE_CODE_SUBAGENT_MODEL"], "haiku-w");
        assert_eq!(map.len(), 6, "5 模型键 + ANTHROPIC_MODEL 之一 = 6");
    }

    /// 停用档不出键；SUBAGENT = 最弱启用档（此例 sonnet，非停用的 haiku）。
    #[test]
    fn slot_mapping_env_disabled_slot_omits_variable() {
        let m = slot_mapping(
            &[
                (ModelSlot::Fable, "fable-x"),
                (ModelSlot::Opus, "opus-y"),
                (ModelSlot::Sonnet, "sonnet-z"),
            ],
            ModelSlot::Opus,
        );
        let map: std::collections::HashMap<String, String> =
            slot_mapping_env(&m).into_iter().collect();
        assert_eq!(map["ANTHROPIC_MODEL"], "opus-y");
        assert!(
            !map.contains_key("ANTHROPIC_DEFAULT_HAIKU_MODEL"),
            "停用档不得出键：{map:?}"
        );
        assert_eq!(map["CLAUDE_CODE_SUBAGENT_MODEL"], "sonnet-z", "最弱启用档");
    }

    /// 覆盖语义：extra_env 里的值压掉 OS 继承残留（SDK .envs 合并）。
    #[test]
    fn slot_mapping_env_overrides_inherited_value_semantics() {
        let m = slot_mapping(&[(ModelSlot::Opus, "glm-5.3")], ModelSlot::Opus);
        let env = slot_mapping_env(&m);
        let stale = ("ANTHROPIC_MODEL".to_string(), "stale".to_string());
        assert!(env.iter().any(|(k, _)| *k == stale.0));
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANTHROPIC_MODEL" && v == "glm-5.3")
        );
        assert!(
            !env.iter()
                .any(|(k, v)| k == "ANTHROPIC_MODEL" && v == &stale.1)
        );
    }

    /// 无映射零模型键（任意 provider 模式一致）。
    #[test]
    fn resolve_spawn_overrides_no_mapping_injects_no_model_keys() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_overlay_env();
        // Off：无 env。
        let (env, _args) = resolve_spawn_overrides(&driver(), &off_state(), None, None);
        assert!(env.is_empty(), "裸 Off 无映射零键：{env:?}");
        // Router：只有凭据键，无模型键。
        let cfg = test_router("127.0.0.1:8787", vec!["sk-gw".to_string()]);
        let (env, _args) = resolve_spawn_overrides(&driver(), &router_state(), Some(&cfg), None);
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_BASE_URL"));
        assert!(
            !env.iter().any(|(k, _)| k.starts_with("ANTHROPIC_MODEL")
                || k.starts_with("ANTHROPIC_DEFAULT_")
                || k == "CLAUDE_CODE_SUBAGENT_MODEL"),
            "无映射不得出任何模型键：{env:?}"
        );
    }

    /// 映射注入与 provider 模式正交：Direct 与 Router 拿到同一组模型键
    /// （Router 就是普通 provider）。
    #[test]
    fn slot_mapping_applies_identically_in_router_and_direct() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_overlay_env();
        let m = slot_mapping(
            &[(ModelSlot::Opus, "o"), (ModelSlot::Sonnet, "s")],
            ModelSlot::Sonnet,
        );
        // Router 模式。
        let cfg = test_router("127.0.0.1:8787", vec!["sk-gw".to_string()]);
        let (router_env, _) =
            resolve_spawn_overrides(&driver(), &router_state(), Some(&cfg), Some(&m));
        // 无 provider 的裸 Off 模式：凭据半边为空，但模型键照旧注入。
        let (off_env, _) = resolve_spawn_overrides(&driver(), &off_state(), None, Some(&m));
        let model_keys = |env: &[(String, String)]| -> Vec<(String, String)> {
            let mut v: Vec<(String, String)> = env
                .iter()
                .filter(|(k, _)| {
                    k == "ANTHROPIC_MODEL"
                        || k.starts_with("ANTHROPIC_DEFAULT_")
                        || k == "CLAUDE_CODE_SUBAGENT_MODEL"
                })
                .cloned()
                .collect();
            v.sort();
            v
        };
        assert_eq!(
            model_keys(&router_env),
            model_keys(&off_env),
            "映射注入与 provider 模式正交"
        );
        assert_eq!(model_keys(&router_env).len(), 4, "2 档 + MODEL + SUBAGENT");
    }

    /// 端到端：Direct + 有映射 → 模型键 + 凭据键同现；无 `--model` argv。
    #[test]
    fn resolve_spawn_overrides_direct_with_mapping_emits_model_env_no_argv() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key_env": "DEEPSEEK_API_KEY",
                        "default_model": "deepseek-reasoner"
                    }
                }
            }"#,
        );
        unsafe {
            std::env::set_var("DEEPSEEK_API_KEY", "sk-ds-test");
        }
        let m = slot_mapping(&[(ModelSlot::Sonnet, "sonnet-z")], ModelSlot::Sonnet);
        let state = direct_state("deepseek");
        let (env, args) = resolve_spawn_overrides(&driver(), &state, None, Some(&m));
        unsafe {
            std::env::remove_var("DEEPSEEK_API_KEY");
        }
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANTHROPIC_MODEL" && v == "sonnet-z")
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANTHROPIC_DEFAULT_SONNET_MODEL" && v == "sonnet-z")
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "CLAUDE_CODE_SUBAGENT_MODEL" && v == "sonnet-z")
        );
        // 凭据键仍在。
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_BASE_URL"));
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_AUTH_TOKEN"));
        // provider default_model 不再派生 --model argv。
        assert!(args.is_empty(), "不再有 --model argv：{args:?}");
    }

    // ---- env posture 启动检测（close-acceptance-blind-spots 盲区 2）----

    /// 纯函数：无覆盖（Off 形态的空 spawn env）时，继承清单原样全列。
    /// 非 `ANTHROPIC_*` 引导面（OPENAI_*、SUBAGENT）不在被检全集，永不入列。
    #[test]
    fn posture_pure_uncovered_lists_inherited_vars() {
        let inherited = |k: &str| match k {
            "ANTHROPIC_BASE_URL" => Some("https://corp-gw.internal".to_string()),
            "ANTHROPIC_MODEL" => Some("corp-model".to_string()),
            "CLAUDE_CODE_SUBAGENT_MODEL" => Some("noise".to_string()),
            "OPENAI_BASE_URL" => Some("noise".to_string()),
            _ => None,
        };
        let listed = inherited_uncovered_provider_env(&[], inherited);
        assert_eq!(
            listed,
            vec![
                "ANTHROPIC_BASE_URL".to_string(),
                "ANTHROPIC_MODEL".to_string()
            ],
            "继承且未覆盖的变量逐一点名，顺序随被检全集"
        );
    }

    /// 纯函数：全覆盖时完全静默（spec 场景「全覆盖时保持安静」的判定核心）。
    #[test]
    fn posture_pure_fully_covered_is_silent() {
        // Direct{Anthropic} + 双模型 provider 的完整覆盖面（driver 2 键 +
        // model cover 4 键；SUBAGENT 覆盖但不在被检全集）。
        let spawn_env: Vec<(String, String)> = [
            ("ANTHROPIC_BASE_URL", "https://example.test/anthropic"),
            ("ANTHROPIC_AUTH_TOKEN", "sk-cover"),
            ("ANTHROPIC_MODEL", "m-strong"),
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", "m-strong"),
            ("ANTHROPIC_DEFAULT_SONNET_MODEL", "m-weak"),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "m-weak"),
            ("CLAUDE_CODE_SUBAGENT_MODEL", "m-weak"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let listed = inherited_uncovered_provider_env(&spawn_env, |k| {
            (k != "ANTHROPIC_SMALL_FAST_MODEL").then(|| "inherited".to_string())
        });
        assert!(
            listed.is_empty(),
            "六个被检变量全部被覆盖且 SMALL_FAST 未继承 → 清单必须为空；got {listed:?}"
        );
    }

    /// 纯函数：部分覆盖只列未覆盖者——既包括从未被任何模式覆盖的
    /// `ANTHROPIC_SMALL_FAST_MODEL`，也包括 cover 集之外的漏网变量。
    #[test]
    fn posture_pure_partial_cover_lists_only_uncovered() {
        let spawn_env: Vec<(String, String)> = [
            ("ANTHROPIC_BASE_URL", "https://example.test/anthropic"),
            ("ANTHROPIC_AUTH_TOKEN", "sk-cover"),
            ("ANTHROPIC_MODEL", "m-strong"),
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", "m-strong"),
            ("ANTHROPIC_DEFAULT_SONNET_MODEL", "m-weak"),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "m-weak"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        // 继承了全部 7 个被检变量 → 只有 SMALL_FAST 漏网（无任何路径覆盖它）。
        let listed =
            inherited_uncovered_provider_env(&spawn_env, |k| Some(format!("inherited-{k}")));
        assert_eq!(
            listed,
            vec!["ANTHROPIC_SMALL_FAST_MODEL".to_string()],
            "被覆盖的变量不得入列；got {listed:?}"
        );
        // 反向：只覆盖 MODEL 一键 → BASE_URL 与 OPUS 漏网（顺序随全集）。
        let partial = vec![("ANTHROPIC_MODEL".to_string(), "m".to_string())];
        let listed = inherited_uncovered_provider_env(&partial, |k| {
            (k == "ANTHROPIC_BASE_URL" || k == "ANTHROPIC_DEFAULT_OPUS_MODEL")
                .then(|| "inherited".to_string())
        });
        assert_eq!(
            listed,
            vec![
                "ANTHROPIC_BASE_URL".to_string(),
                "ANTHROPIC_DEFAULT_OPUS_MODEL".to_string()
            ]
        );
    }

    /// 纯函数：空字符串继承值视同未设置（`export FOO=` 不引导请求，告警它是噪音）。
    #[test]
    fn posture_pure_ignores_empty_inherited_values() {
        let listed = inherited_uncovered_provider_env(&[], |k| {
            (k == "ANTHROPIC_BASE_URL").then(String::new)
        });
        assert!(listed.is_empty(), "空值继承不入列；got {listed:?}");
    }

    /// 接线层：检测只报告不篡改——跑检测前后进程 env 与 spawn 产物逐字节
    /// 相同（spec：MUST NOT 改变 env 的实际传递行为）。
    #[test]
    fn posture_detection_leaves_process_env_and_spawn_output_untouched() {
        let _g = ENV_LOCK.lock().unwrap();
        // 默认 Off 形态的库（provider 空表、无 tombstone）。
        let _store = sebas_dispatch::test_engine::install_fresh();
        unsafe {
            std::env::set_var("ANTHROPIC_MODEL", "stale-from-shell");
            std::env::set_var("ANTHROPIC_BASE_URL", "https://corp-gw.internal");
        }
        let state = off_state();
        let before = resolve_spawn_overrides(&driver(), &state, None, None);
        let first = inherited_provider_env_posture(&state, None);
        let second = inherited_provider_env_posture(&state, None);
        let after = resolve_spawn_overrides(&driver(), &state, None, None);
        assert_eq!(first, second, "检测必须幂等：两次结果一致");
        assert_eq!(before, after, "检测不得改变 spawn env/args 产物");
        assert_eq!(
            first,
            vec![
                "ANTHROPIC_BASE_URL".to_string(),
                "ANTHROPIC_MODEL".to_string()
            ],
            "Off 形态下继承变量全部漏网并逐一点名"
        );
        // 进程 env 断言：检测前后继承值原样（不 remove、不改写）。
        assert_eq!(
            std::env::var("ANTHROPIC_MODEL").as_deref(),
            Ok("stale-from-shell")
        );
        assert_eq!(
            std::env::var("ANTHROPIC_BASE_URL").as_deref(),
            Ok("https://corp-gw.internal")
        );
        // SAFETY: ENV_LOCK held。
        unsafe {
            std::env::remove_var("ANTHROPIC_MODEL");
            std::env::remove_var("ANTHROPIC_BASE_URL");
        }
    }

    /// 接线层（add-claude-model-slots 2.2 后语义）：provider 凭据 env 被覆盖，
    /// 但模型变量不再由 provider 派生——启动期 posture 无 agent 映射上下文，
    /// 继承的模型变量如实点名（不再因 provider 有 models 而静默）。
    #[test]
    fn posture_wiring_covers_credentials_but_lists_inherited_model_vars() {
        let _g = ENV_LOCK.lock().unwrap();
        // Direct 指向带 models 的 provider（预置进状态库）。
        let (_e, _store) = sebas_dispatch::test_engine::install_fresh_with(
            serde_json::from_value(serde_json::json!({
                "version": sebas_dispatch::state_store::STATE_VERSION_V2,
                "deleted": [],
                "providers": {
                    "cover": {
                        "base_url_anthropic": "https://example.test/anthropic",
                        "api_key": "sk-cover",
                        "models": ["m-strong", "m-weak"]
                    }
                },
                "mode": { "kind": "direct", "provider": "cover" },
                "default_selection": { "provider": "cover" },
                "model_aliases": {},
            }))
            .unwrap(),
        );
        // SAFETY: ENV_LOCK held。
        unsafe {
            std::env::set_var("ANTHROPIC_BASE_URL", "https://corp-gw.internal");
            std::env::set_var("ANTHROPIC_AUTH_TOKEN", "stale-token");
            std::env::set_var("ANTHROPIC_MODEL", "stale-model");
            std::env::set_var("ANTHROPIC_DEFAULT_OPUS_MODEL", "stale-opus");
            std::env::set_var("ANTHROPIC_DEFAULT_SONNET_MODEL", "stale-sonnet");
            std::env::set_var("ANTHROPIC_DEFAULT_HAIKU_MODEL", "stale-haiku");
        }
        let state = sebas_dispatch::provider_state::load();
        let listed = inherited_provider_env_posture(&state, None);
        // 凭据键（BASE_URL / AUTH_TOKEN）被 Direct 解析覆盖，不入列；模型键
        // 无 provider 派生来源，如实入列。
        assert!(
            !listed.contains(&"ANTHROPIC_BASE_URL".to_string()),
            "凭据键被覆盖：{listed:?}"
        );
        assert!(
            !listed.contains(&"ANTHROPIC_AUTH_TOKEN".to_string()),
            "凭据键被覆盖：{listed:?}"
        );
        assert_eq!(
            listed,
            vec![
                "ANTHROPIC_MODEL".to_string(),
                "ANTHROPIC_DEFAULT_OPUS_MODEL".to_string(),
                "ANTHROPIC_DEFAULT_SONNET_MODEL".to_string(),
                "ANTHROPIC_DEFAULT_HAIKU_MODEL".to_string(),
            ],
            "provider models 不再覆盖模型变量，继承值如实点名"
        );
        // SAFETY: ENV_LOCK held。
        unsafe {
            std::env::remove_var("ANTHROPIC_BASE_URL");
            std::env::remove_var("ANTHROPIC_AUTH_TOKEN");
            std::env::remove_var("ANTHROPIC_MODEL");
            std::env::remove_var("ANTHROPIC_DEFAULT_OPUS_MODEL");
            std::env::remove_var("ANTHROPIC_DEFAULT_SONNET_MODEL");
            std::env::remove_var("ANTHROPIC_DEFAULT_HAIKU_MODEL");
        }
    }

    // ── make-pi-ride-sebas-provider 1.1/1.2：pi 桥文件路径 ──

    /// 1.1 Anthropic 协议 provider → `models.json` 的 anthropic 块（仅
    /// baseUrl；密钥真值只留在内存凭据里，**不**落盘）。
    #[test]
    fn pi_anthropic_provider_emits_bridge_entry() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key": "sk-ds-plain"
                    }
                }
            }"#,
        );
        let state = direct_state("deepseek");
        let (entries, diags) =
            pi_bridge_entries(&state, &sebas_dispatch::state_store::load(), None);
        assert!(diags.is_empty(), "单 provider 无跳过: {diags:?}");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider, "anthropic");
        assert_eq!(entries[0].base_url, "https://api.deepseek.com/anthropic");
        assert_eq!(entries[0].key_value, "sk-ds-plain");

        let value = crate::pi_provider_bridge::render_models_json(&entries);
        assert_eq!(
            value["providers"]["anthropic"]["baseUrl"],
            "https://api.deepseek.com/anthropic"
        );
        // 真值不落盘，桥里也没有任何密钥字段。
        let bytes = serde_json::to_string(&value).unwrap();
        assert!(!bytes.contains("sk-ds-plain"), "密钥不得进桥: {bytes}");
        assert!(
            value["providers"]["anthropic"].get("apiKey").is_none(),
            "桥不再写 apiKey（密钥走内存注入）: {value}"
        );
    }

    /// 1.1 OpenAI-chat 协议 provider → openai 块；`api_key_env` 来源（env 读值）
    /// 同样生效。
    #[test]
    fn pi_openai_provider_emits_bridge_entry_from_api_key_env() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "dashscope": {
                        "base_url_openai_chat": "https://dashscope.aliyuncs.com/compatible-mode/v1",
                        "api_key_env": "DASHSCOPE_PI_KEY"
                    }
                }
            }"#,
        );
        // SAFETY: ENV_LOCK held。
        unsafe {
            std::env::set_var("DASHSCOPE_PI_KEY", "sk-dash");
        }
        let state = direct_state("dashscope");
        let (entries, _diags) =
            pi_bridge_entries(&state, &sebas_dispatch::state_store::load(), None);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider, "openai");
        assert!(
            entries[0].base_url.contains("dashscope"),
            "端点来自 base_url_openai_chat: {entries:?}"
        );
        assert_eq!(entries[0].key_value, "sk-dash");
        // SAFETY: ENV_LOCK held。
        unsafe {
            std::env::remove_var("DASHSCOPE_PI_KEY");
        }
    }

    /// 1.1 无法映射的协议（无 base_url）跳过 + 诊断记录，不产条目。
    #[test]
    fn pi_unmappable_provider_is_skipped_with_diagnostic() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "weird": { "api_key": "sk-x" }
                }
            }"#,
        );
        let state = direct_state("weird");
        let (entries, diags) =
            pi_bridge_entries(&state, &sebas_dispatch::state_store::load(), None);
        assert!(
            entries.is_empty(),
            "无 base_url 的 provider 不进桥: {entries:?}"
        );
        assert!(
            diags.iter().any(|d| d.contains("weird")),
            "跳过事实进诊断: {diags:?}"
        );
    }

    /// 1.2 同族冲突：默认 provider 优先占名，其余同协议 provider 跳过 + 诊断。
    #[test]
    fn pi_default_provider_wins_bridge_family_collision() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "alpha": {
                        "base_url_anthropic": "https://alpha.example/anthropic",
                        "api_key": "sk-alpha"
                    },
                    "beta": {
                        "base_url_anthropic": "https://beta.example/anthropic",
                        "api_key": "sk-beta"
                    }
                }
            }"#,
        );
        // 默认 = beta（default_selection）；beta 应占 anthropic 块。
        let state = direct_state("beta");
        let (entries, diags) =
            pi_bridge_entries(&state, &sebas_dispatch::state_store::load(), None);
        assert_eq!(entries.len(), 1, "同族只留一条: {entries:?}");
        assert_eq!(entries[0].source_provider, "beta");
        assert!(entries[0].base_url.contains("beta"));
        assert_eq!(entries[0].key_value, "sk-beta");
        assert!(
            diags
                .iter()
                .any(|d| d.contains("alpha") && d.contains("跳过")),
            "冲突跳过进诊断: {diags:?}"
        );
    }

    /// 1.2 Router 模式：pi 经 router 走 anthropic 协议（base_url = listen）。
    #[test]
    fn pi_router_mode_emits_router_bridge_entry() {
        let _g = ENV_LOCK.lock().unwrap();
        let cfg = test_router("127.0.0.1:8787", vec!["sk-gw-pi".to_string()]);
        let state = router_state();
        let (entries, diags) =
            pi_bridge_entries(&state, &sebas_dispatch::state_store::load(), Some(&cfg));
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider, "anthropic");
        assert_eq!(entries[0].base_url, "http://127.0.0.1:8787");
        assert_eq!(entries[0].key_value, "sk-gw-pi");
    }

    /// 1.2 Off + 空注册表（无默认）→ 空条目；仍记「无默认」诊断。
    #[test]
    fn pi_off_empty_registry_emits_no_bridge_entry() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(dir.path(), r#"{"providers":{}}"#);
        let state = off_state();
        let persisted = sebas_dispatch::state_store::load();
        let (entries, diags) = pi_bridge_entries(&state, &persisted, None);
        assert!(entries.is_empty());
        assert!(
            diags.iter().any(|d| d.contains("无默认")),
            "无默认的降级路径要进诊断: {diags:?}"
        );
    }

    /// （返修 1）Off + 无 `default_selection` + 注册表有可解析 provider：不再
    /// 返回空——按纯字典序取第一个（`bridge_entries` 的 `same_family[0]`），
    /// 内置 PI 槽位如实可达。这是纯 WebUI 用户（只建 provider、无默认入口）
    /// 的首次可用路径。
    #[test]
    fn pi_off_without_default_uses_first_resolvable_provider() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "alpha": {
                        "base_url_anthropic": "https://alpha.example/anthropic",
                        "api_key": "sk-alpha"
                    },
                    "beta": {
                        "base_url_anthropic": "https://beta.example/anthropic",
                        "api_key": "sk-beta"
                    }
                }
            }"#,
        );
        sebas_dispatch::provider_state::update(|rs| {
            rs.mode = ProviderMode::Off;
            rs.default_selection = None;
        })
        .expect("off without default");

        let persisted = sebas_dispatch::state_store::load();
        let state = ProviderRuntimeState::from(&persisted);
        let (entries, diags) = pi_bridge_entries(&state, &persisted, None);
        assert_eq!(entries.len(), 1, "同族只留一条: {entries:?}");
        assert_eq!(
            entries[0].source_provider, "alpha",
            "无默认 → 纯字典序第一个可解析项: {entries:?}"
        );
        assert!(
            diags.iter().any(|d| d.contains("无默认")),
            "降级顺序要进诊断: {diags:?}"
        );

        let (ok, cause) = pi_provider_ready_with(&persisted, None);
        assert!(ok, "注册表有可解析 provider → 可达: {cause:?}");
        assert!(cause.is_none());
    }

    /// （返修 3）有 provider 名字但解析不出 key/endpoint → 仍不可达（不能把
    /// 「有 provider 条目」误判成可达）。
    #[test]
    fn pi_off_without_default_and_unresolvable_provider_stays_unreachable() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let _store = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "nokey": { "base_url_anthropic": "https://nokey.example/anthropic" }
                }
            }"#,
        );
        sebas_dispatch::provider_state::update(|rs| {
            rs.mode = ProviderMode::Off;
            rs.default_selection = None;
        })
        .expect("off without default");

        let persisted = sebas_dispatch::state_store::load();
        let (entries, _diags) = pi_bridge_entries(
            &ProviderRuntimeState::from(&persisted),
            &persisted,
            None,
        );
        assert!(entries.is_empty(), "无 key 的条目不能进桥: {entries:?}");

        let (ok, cause) = pi_provider_ready_with(&persisted, None);
        assert!(!ok, "无 key → 不可达");
        assert_eq!(cause.as_deref(), Some(PI_NO_PROVIDER_CAUSE));
    }

    /// 4.5：内置 PI 槽位可用性 = 注册表里至少一个可解析 endpoint+key 的
    /// provider；空注册表 → 不可达 + 指向 Settings → Models 的 cause。
    #[tokio::test(flavor = "multi_thread")]
    async fn pi_provider_ready_follows_registry() {
        let _g = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let empty = write_overlay(dir.path(), r#"{"providers":{}}"#);
        sebas_dispatch::provider_state::update(|rs| {
            rs.mode = ProviderMode::Off;
            rs.default_selection = None;
        })
        .expect("reset provider state");
        let (ok, cause) = pi_provider_ready(None).await;
        assert!(!ok, "空注册表 → 不可达");
        assert_eq!(cause.as_deref(), Some(PI_NO_PROVIDER_CAUSE));
        drop(empty);

        let with_provider = write_overlay(
            dir.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key": "sk-ds-ready"
                    }
                }
            }"#,
        );
        sebas_dispatch::provider_state::update(|rs| {
            rs.mode = ProviderMode::Direct {
                provider: "deepseek".into(),
            };
            rs.default_selection = Some(DefaultSelection::new("deepseek"));
        })
        .expect("install direct provider state");
        let (ok, cause) = pi_provider_ready(None).await;
        assert!(ok, "有可解析 provider → 可达: {cause:?}");
        assert!(cause.is_none());
        drop(with_provider);
    }

    /// 4.1：装配期凭据来自注册表真值；桥只写 baseUrl，密钥只进内存。
    #[tokio::test(flavor = "multi_thread")]
    async fn resolve_pi_credentials_returns_memory_keys_and_writes_base_url_only() {
        let _g = ENV_LOCK.lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let saved_home = std::env::var_os("SEBAS_HOME");
        // SAFETY: ENV_LOCK held; SEBAS_HOME pinned to a temp dir.
        unsafe { std::env::set_var("SEBAS_HOME", home.path()) };

        let store = write_overlay(
            home.path(),
            r#"{
                "providers": {
                    "deepseek": {
                        "base_url_anthropic": "https://api.deepseek.com/anthropic",
                        "api_key": "sk-ds-mem"
                    }
                }
            }"#,
        );
        sebas_dispatch::provider_state::update(|rs| {
            rs.mode = ProviderMode::Direct {
                provider: "deepseek".into(),
            };
            rs.default_selection = Some(DefaultSelection::new("deepseek"));
        })
        .expect("install direct provider state");

        let creds = resolve_pi_credentials(None).await;
        assert_eq!(creds.len(), 1);
        assert_eq!(creds[0].provider, "anthropic");
        assert_eq!(creds[0].api_key, "sk-ds-mem");

        let bridge = home.path().join("pi-agent").join("models.json");
        let body = std::fs::read_to_string(&bridge).expect("bridge written");
        assert!(body.contains("https://api.deepseek.com/anthropic"));
        assert!(!body.contains("sk-ds-mem"), "密钥不得落盘: {body}");

        // 注册表清空 → 无凭据，且陈旧桥必须被清掉（write_bridge 空条目即删）。
        drop(store);
        let empty = write_overlay(home.path(), r#"{"providers":{}}"#);
        let creds = resolve_pi_credentials(None).await;
        assert!(creds.is_empty(), "空注册表 → 无内存凭据: {creds:?}");
        assert!(
            !bridge.exists(),
            "provider 注销后陈旧桥文件必须删除: {}",
            bridge.display()
        );
        drop(empty);

        // SAFETY: ENV_LOCK held.
        match saved_home {
            Some(v) => unsafe { std::env::set_var("SEBAS_HOME", v) },
            None => unsafe { std::env::remove_var("SEBAS_HOME") },
        }
    }

    /// 接线层：解析为 `Error` 时即使有继承变量也保持静默——spawn 会以
    /// `SEBAS_PROVIDER_ERROR` 显式失败，继承 env 根本不会在子进程生效。
    #[test]
    fn posture_error_resolution_stays_silent() {
        let _g = ENV_LOCK.lock().unwrap();
        // SAFETY: ENV_LOCK held。
        unsafe {
            std::env::set_var("ANTHROPIC_BASE_URL", "https://corp-gw.internal");
        }
        // listen 为空的 RouterConfig → resolution Error（显式失败语义）。
        let cfg = test_router("", vec!["sk-gw".to_string()]);
        let state = router_state();
        let listed = inherited_provider_env_posture(&state, Some(&cfg));
        assert!(
            listed.is_empty(),
            "Error 解析下 env posture 必须让位于配置错误；got {listed:?}"
        );
        // SAFETY: ENV_LOCK held。
        unsafe {
            std::env::remove_var("ANTHROPIC_BASE_URL");
        }
    }
}
