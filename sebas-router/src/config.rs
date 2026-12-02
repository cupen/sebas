//! router 配置模型与解析（见 openspec/specs/router-core/spec.md）。
//!
//! provider 统一放在顶层 `[provider.<name>]`（run 与 router 共用），不再支持
//! 复数 `[providers.*]` 或 `[router.providers.*]` 旧写法。
//! 只有顶层 provider、无 `[router]` 段时，其余字段全部走默认值。
//!
//! provider 支持「名称即 preset」（可选显式 `preset = "..."` 别名）：
//! preset 数据跟随代码表——base_url 三槽位（anthropic / openai_chat /
//! openai_responses）在 resolve 期从内置表物化，preset 派生条目显式写这些
//! 字段即配置错误；模型列表是实例级条目目录（条目自带非空列表优先，缺省
//! 物化代码表，见 `resolve_providers`）；用户仅拥有 api_key / api_key_env /
//! default_model / protocol。统一槽 `base_url_openai` 已移除（未发布，
//! 不留别名），出现即拒绝。
//! 下游客户端鉴权用 `[router] auth_token`（单个字符串或字符串数组），只做
//! Bearer/x-api-key 匹配，无 per-key 限流/配额/模型白名单等特性。
//! 不配置则路由不校验下游 token（裸奔，启动时 warn）。

use serde::Deserialize;
use std::collections::HashMap;

use crate::error::{Result, RouterError};
use crate::key_resolver::{EnvKeyResolver, KeyResolver, hint_from_provider};
use crate::proto::WireProtocol;

/// 顶层包装：容忍同一 config.toml 中的 `[feishu]` / `[acp.*]` 等无关段，
/// 只取 `[router]`。有意不复用 root `Config::parse`——router 的运行边界
/// 与配置 schema 独立于 sebas 主进程（见 openspec/specs/router-core/spec.md）。
///
/// provider 采用「raw → resolved」两段解析：TOML 先落到 `RawRouterConfig`
/// （provider 字段全 Option），再经 `resolve_providers` 应用 preset 得到对外
/// `RouterConfig`。对外结构不含 preset 痕迹，routing/proxy 零改动。
#[derive(Deserialize)]
struct RouterFile {
    #[serde(default)]
    router: Option<RawRouterConfig>,
    /// 顶层 provider 表（唯一写法）：`[provider.<name>]`，与 `run` 共用。
    #[serde(default)]
    provider: HashMap<String, RawProviderConfig>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RouterConfig {
    #[serde(default = "default_listen")]
    pub listen: String,
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: u64,
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: u64,
    #[serde(default = "default_read_timeout_secs")]
    pub read_timeout_secs: u64,
    /// 用量库落点（persist-router-usage D1/D5）：router **自有**的 SQLite
    /// 库文件，缺省落在状态目录下（`single-state-dir` 的逻辑名
    /// `StatePath::UsageDb` → `<状态目录>/usage.db`，`SEBAS_ROUTER_USAGE_DB`
    /// 可覆盖）。旧的 `usage_file`（NDJSON）键**已删除**——出现在配置里会以
    /// 未知键报错（`RawRouterConfig` 尚无 `deny_unknown_fields`，因此这里
    /// 额外做一次 raw-TOML 扫描显式拒绝，理由见 `reject_retired_usage_file`）。
    #[serde(default = "default_usage_db")]
    pub usage_db: String,
    /// 保留期的时间闸（persist-router-usage D2）：早于该窗口的记录被后台
    /// 清理。`0` = 关闭时间闸，只留行数闸。
    #[serde(default = "default_usage_retention_days")]
    pub usage_retention_days: u64,
    /// 保留期的行数闸（persist-router-usage D2）：行数超过该上限时清理最旧
    /// 记录。`0` = 关闭行数闸（不推荐：库会无限增长）。
    #[serde(default = "default_usage_max_rows")]
    pub usage_max_rows: u64,
    /// 后台清理间隔（秒）。`0` = 关闭后台清理（保留期闸不再被触发）。
    #[serde(default = "default_usage_prune_interval_secs")]
    pub usage_prune_interval_secs: u64,
    /// debug 模式（`--debug` 启动参数触发，parse 后注入内置 test provider）：
    /// 由 router 自身应答（固定文字 + 回显输入），不转发外部上游。
    pub debug: bool,
    #[serde(default)]
    pub default_provider: Option<String>,
    /// 下游客户端鉴权 token：单个字符串或字符串数组（TOML 两者都接受）。
    /// 只做 Bearer/x-api-key 匹配，无 per-key 限流/配额/模型白名单等特性。
    /// 不配置则不校验（裸奔，启动时 warn）。
    #[serde(default, deserialize_with = "de_auth_token")]
    pub auth_token: Vec<String>,
    /// 限流配置（`[router.rate_limit]`）。缺省不限流。
    #[serde(default)]
    pub rate_limit: RateLimitConfig,
    #[serde(default)]
    pub providers: HashMap<String, ProviderConfig>,
    /// 编译后的路由条目：model alias（core 通道快照 `model_aliases` 经
    /// `apply_overlay_value` 编译而来）与
    /// debug 注入的 `test` 路由。**TOML 配置不可达**——`[router.routes]`
    /// 已作废（simplify-service-config）：RawRouterConfig 不再携带 routes，
    /// 旧键命中时警告忽略。`RouteTable` 只做精确匹配（别名/调试均精确）。
    pub routes: Vec<RouteGroup>,
    /// 模型别名 → upstream model（`None` = 别名透传）。由 core 通道快照的
    /// `model_aliases` 段编译而来；`RouteTable` 用它在非 namespace 路径
    /// 做 rename。对外结构体序列化用 `serde(skip)`——这是派生数据。
    #[serde(skip)]
    pub model_aliases: HashMap<String, Option<String>>,
    /// 本配置来自的 config.toml 路径（reload 用）。`#[serde(skip)]`：
    /// wire 上不存在；由调用方（router_cmd / admin reload）注入。
    /// 缺省读 `SEBAS_ROUTER_CONFIG`，再退 `<SEBAS_HOME>/config.toml`。
    #[serde(skip)]
    pub config_source: String,
}

/// `[router.rate_limit]`：token-bucket 限流。缺省不限流。
///
/// - `rpm`: 每分钟请求数（便捷写法，本实现忽略）
/// - `capacity` + `refill_per_sec`: token-bucket 原始参数：
///   容量 = 瞬时允许的突发请求数；refill_per_sec = 每秒补充速率。
///
/// 都未设（capacity=None 且 rpm=None）→ 不限流。
#[derive(Debug, Clone, Copy, Deserialize, Default)]
pub struct RateLimitConfig {
    /// 每分钟请求数简便写法。仅占位：语义与 capacity/refill_per_sec 一致，
    /// 由 `RateLimiter` 统一解析；此处保留字段供配置书写。
    #[serde(default)]
    pub rpm: Option<u64>,
    /// token-bucket 容量（允许的最大突发）。
    #[serde(default)]
    pub capacity: Option<u64>,
    /// 每秒补充速率。
    #[serde(default = "default_refill_per_sec")]
    pub refill_per_sec: f64,
}

fn default_refill_per_sec() -> f64 {
    1.0
}

impl RateLimitConfig {
    /// 是否启用限流：capacity 或 rpm 任一设置即启用。
    pub fn enabled(&self) -> bool {
        self.capacity.is_some() || self.rpm.is_some()
    }

    /// 解析成 (capacity, refill_per_sec)。缺省均不限流时返回 None。
    /// `rpm` 优先：capacity=rpm、refill=rpm/60。
    pub fn bucket_params(&self) -> Option<(u64, f64)> {
        if let Some(rpm) = self.rpm {
            return Some((rpm, rpm as f64 / 60.0));
        }
        self.capacity.map(|cap| (cap, self.refill_per_sec))
    }
}

fn default_listen() -> String {
    "127.0.0.1:8787".into()
}
fn default_max_body_bytes() -> u64 {
    67_108_864 // 64 MiB
}
fn default_connect_timeout_secs() -> u64 {
    10
}
fn default_read_timeout_secs() -> u64 {
    600
}
/// 用量库缺省落点：状态目录下的 `usage.db`（single-state-dir 逻辑名表）。
fn default_usage_db() -> String {
    sebas_domain::state_paths::StatePath::UsageDb
        .resolve()
        .to_string_lossy()
        .into_owned()
}
/// 保留期时间闸缺省：30 天（保守值——足够长，且让库有界）。
fn default_usage_retention_days() -> u64 {
    30
}
/// 保留期行数闸缺省：200_000 行（典型部署下远超 30 天窗口，实际很少触发）。
fn default_usage_max_rows() -> u64 {
    200_000
}
/// 后台清理间隔缺省：1 小时。清理是后台动作，不影响请求路径。
fn default_usage_prune_interval_secs() -> u64 {
    3600
}
/// reload 用的 config.toml 来源：`SEBAS_ROUTER_CONFIG` env 最优先；缺席时
/// 退 `<SEBAS_HOME>/config.toml`（unify-sebas-home D3：与 `-c` 缺省共用
/// `state_paths::default_config_path()` 同一解析器，不再写死
/// `~/.sebas/config.toml`）。调用方（router_cmd）可在 parse 后覆盖。
fn default_config_source() -> String {
    std::env::var("SEBAS_ROUTER_CONFIG")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            sebas_domain::state_paths::default_config_path()
                .display()
                .to_string()
        })
}

/// 上游 provider。`api_key_env` 优先；明文 `api_key` 由 UI/overlay 正常
/// 写入（resolve 时 debug 提示，不再告警）。两者均无 → Config 错误。
///
/// 三个 base_url 槽位各自独立：同一 provider 可同时暴露三种协议面
/// （anthropic / openai chat completions / openai responses），请求按协议取
/// 对应槽位，缺位 → `ProtocolMismatch`。至少一项必填。
/// `preset` 记录派生来源（resolve 期物化，供 admin 展示与 probe 跳过回写）。
#[derive(Debug, Clone, Deserialize)]
pub struct ProviderConfig {
    /// 派生本 provider 的 preset 名；`None` = 自定义 provider。
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub base_url_anthropic: Option<String>,
    #[serde(default)]
    pub base_url_openai_chat: Option<String>,
    #[serde(default)]
    pub base_url_openai_responses: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    /// 上游 model id 改名映射：`{旧名: 新名}`。router 收到旧名时改写成
    /// 新名再走路由；用于同一 provider 多名（同模型被官方重命名或别名）。
    /// 与 `models` 功能部分重合但独立——
    /// `models` 决定 OPUS/SONNET/HAIKU 赋值，`model_map` 决定请求时
    /// model 字段的最终名字。
    #[serde(default)]
    pub model_map: HashMap<String, String>,
    /// 按从强到弱排列的模型**条目**列表（手写或 preset 物化；条目 = id +
    /// 能力标记，见 `crate::models::ModelEntry`）。`[n]` 后缀（如 `[1m]`）
    /// 既是模型名一部分，也表示上下文长度。`models` 顺序 = 强→弱，作为
    /// 目录/探测元数据（首条即默认模型）；与 `model_map` 不重复，前者定
    /// model 列表的强弱档位，后者定上游 id 重命名。
    ///
    /// （add-claude-model-slots 2.1）provider 模型清单**不再**派生子进程
    /// 模型 env——spawn 模型 env 的唯一来源是 claude agent 的档位映射。
    ///
    /// 兼容读取：遗留的裸字符串条目反序列化为仅隐含 `text` 的条目，写入
    /// 一律是条目对象（redesign-provider-models-settings task 1.1）。
    #[serde(default)]
    pub models: Vec<crate::models::ModelEntry>,
}

/// 给定请求协议返回对应槽位 URL；三槽全空视为未配置（由 validate 拒绝）。
impl ProviderConfig {
    pub fn url_for(&self, proto: WireProtocol) -> Option<&str> {
        match proto {
            WireProtocol::Anthropic => self.base_url_anthropic.as_deref(),
            WireProtocol::OpenAiChat => self.base_url_openai_chat.as_deref(),
            WireProtocol::OpenAiResponses => self.base_url_openai_responses.as_deref(),
        }
    }

    /// 解析某个模型的静态能力（上下文 / 输出上限）。`[n]` 后缀自动覆盖上下文。
    pub fn model_caps(&self, model: &str) -> crate::models::ModelCaps {
        crate::models::resolve_caps(model)
    }

    /// 最强模型（列表首条条目的 id）＝ provider 的默认模型。空列表 → `None`。
    /// task 1.3：默认模型取首条**条目的 id**，顺序语义与字符串时代一致。
    pub fn default_model(&self) -> Option<&str> {
        self.models.first().map(|m| m.id.as_str())
    }

    /// 条目 id 视图（顺序保持强→弱）。供需要纯 id 列表的消费方（卡片表单、
    /// spawn env、admin 投影）复用，避免各自内联映射。
    pub fn model_ids(&self) -> Vec<&str> {
        self.models.iter().map(|m| m.id.as_str()).collect()
    }
}

/// 路由：model（可含 glob）→ 有序 provider 列表。数组顺序即优先级，
/// 第一个为主 provider；后续为备选。
/// TODO(故障转移): 当前路由只取第一个，切换逻辑见 routing.rs 的 TODO。
#[derive(Debug, Clone, Deserialize)]
pub struct RouteGroup {
    pub model: String,
    pub providers: Vec<String>,
}

/// TOML 原始形态的 `[router]` 段：字段全 Option / 默认值，供 preset 解析。
/// 与对外 `RouterConfig` 的区别仅在 `providers`（raw 字段可缺省）。
#[derive(Deserialize)]
struct RawRouterConfig {
    #[serde(default = "default_listen")]
    listen: String,
    #[serde(default = "default_max_body_bytes")]
    max_body_bytes: u64,
    #[serde(default = "default_connect_timeout_secs")]
    connect_timeout_secs: u64,
    #[serde(default = "default_read_timeout_secs")]
    read_timeout_secs: u64,
    #[serde(default = "default_usage_db")]
    usage_db: String,
    #[serde(default = "default_usage_retention_days")]
    usage_retention_days: u64,
    #[serde(default = "default_usage_max_rows")]
    usage_max_rows: u64,
    #[serde(default = "default_usage_prune_interval_secs")]
    usage_prune_interval_secs: u64,
    #[serde(default)]
    default_provider: Option<String>,
    #[serde(default, deserialize_with = "de_auth_token")]
    auth_token: Vec<String>,
    #[serde(default)]
    rate_limit: RateLimitConfig,
    // `[router.routes]` 已作废（simplify-service-config）：字段删除后 serde
    // 静默忽略未知键，废弃提示由 parse 入口的 raw-TOML 扫描负责。
}

/// `auth_token` 反序列化：接受单个字符串或字符串数组（`auth_token = "sk-..."`
/// 或 `auth_token = ["sk-a", "sk-b"]`）。
fn de_auth_token<'de, D>(de: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;
    let v = serde_json::Value::deserialize(de)?;
    match v {
        serde_json::Value::String(s) => Ok(vec![s]),
        serde_json::Value::Array(items) => items
            .into_iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| D::Error::custom("auth_token 数组元素必须是字符串"))
            })
            .collect(),
        _ => Err(D::Error::custom("auth_token 必须是字符串或字符串数组")),
    }
}

/// TOML 原始形态的 provider 段：字段全 Option，preset 物化后收敛成
/// 对外 `ProviderConfig`（preset 派生禁写 url；自定义至少一槽）。
/// `base_url_openai` 统一槽已移除，字段保留仅为显式拒绝（见 resolve）。
/// `models` 条目经 `ModelEntry` 的兼容反序列化：裸字符串（旧写法）与
/// `{id, tags}` 表（新写法）都接受。
#[derive(Deserialize)]
struct RawProviderConfig {
    /// 显式 preset 别名；缺省时「名称即 preset」。
    #[serde(default)]
    preset: Option<String>,
    #[serde(default)]
    base_url_anthropic: Option<String>,
    /// 已移除的统一槽：出现即配置错误（无别名、不迁移）。
    #[serde(default)]
    base_url_openai: Option<String>,
    #[serde(default)]
    base_url_openai_chat: Option<String>,
    #[serde(default)]
    base_url_openai_responses: Option<String>,
    #[serde(default)]
    api_key_env: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    model_map: HashMap<String, String>,
    #[serde(default)]
    models: Vec<crate::models::ModelEntry>,
}

/// provider 惯例默认（见 openspec/specs/provider-management/spec.md 的 Provider 格局调研）。
/// preset 数据跟随代码表：三槽位与 models 全部在 resolve 期物化，派生条目
/// 不可覆盖。默认 env 名均可被 `api_key_env` 覆盖。pub 暴露供 bot 侧
/// `/provider` 表单预填默认值（见 `src/provider.rs` 的 preset 规范化）。
pub struct ProviderPreset {
    pub name: &'static str,
    /// anthropic 协议端点；`None` = 该 preset 不提供 anthropic 端点。
    pub base_url_anthropic: Option<&'static str>,
    /// openai chat-completions 端点；`None` = 该 preset 不提供。
    pub base_url_openai_chat: Option<&'static str>,
    /// openai Responses API 端点；仅供应商公开支持时填写。
    pub base_url_openai_responses: Option<&'static str>,
    /// 默认 env 变量名（可被 `api_key_env` 覆盖）。
    pub api_key_env: &'static str,
    /// 该 provider 提供的 model 条目列表（静态约定，覆盖主页宣传的常用
    /// model；不调 /v1/models 动态拉取）。条目携带能力标记（task 1.2）：
    /// `text` 隐含不写，`vision` 等显式标注。
    pub models: &'static [PresetModel],
}

/// preset 代码表的单个模型条目（静态形态的 `crate::models::ModelEntry`）。
pub struct PresetModel {
    pub id: &'static str,
    /// 显式能力标记；`text` 隐含、永不出现。空 = 纯文本模型。
    pub tags: &'static [crate::models::ModelCapability],
}

impl PresetModel {
    /// 条目视图（wire 形状由 `ModelEntry` 的 Serialize 统一承载）。
    pub fn to_entry(&self) -> crate::models::ModelEntry {
        crate::models::ModelEntry {
            id: self.id.to_string(),
            tags: self.tags.to_vec(),
        }
    }
}

/// 常用标记简写，保持 preset 表可读。
const VISION: &[crate::models::ModelCapability] = &[crate::models::ModelCapability::Vision];
const VISION_AUDIO: &[crate::models::ModelCapability] = &[
    crate::models::ModelCapability::Vision,
    crate::models::ModelCapability::Audio,
];

const PROVIDER_PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        name: "anthropic",
        base_url_anthropic: Some("https://api.anthropic.com"),
        base_url_openai_chat: None,
        base_url_openai_responses: None,
        api_key_env: "ANTHROPIC_API_KEY",
        models: &[
            PresetModel {
                id: "claude-opus-4-20250514",
                tags: VISION,
            },
            PresetModel {
                id: "claude-sonnet-4-20250514",
                tags: VISION,
            },
            PresetModel {
                id: "claude-haiku-4-20250514",
                tags: VISION,
            },
            PresetModel {
                id: "claude-3-7-sonnet-20250219",
                tags: VISION,
            },
            PresetModel {
                id: "claude-3-5-haiku-20241022",
                tags: &[],
            },
        ],
    },
    ProviderPreset {
        name: "openai",
        base_url_anthropic: None,
        base_url_openai_chat: Some("https://api.openai.com/v1"),
        base_url_openai_responses: Some("https://api.openai.com/v1"),
        api_key_env: "OPENAI_API_KEY",
        models: &[
            PresetModel {
                id: "gpt-4o",
                tags: VISION_AUDIO,
            },
            PresetModel {
                id: "gpt-4o-mini",
                tags: VISION,
            },
            PresetModel {
                id: "gpt-4-turbo",
                tags: VISION,
            },
            PresetModel {
                id: "o1",
                tags: &[],
            },
            PresetModel {
                id: "o1-mini",
                tags: &[],
            },
            PresetModel {
                id: "o3-mini",
                tags: &[],
            },
            PresetModel {
                id: "gpt-3.5-turbo",
                tags: &[],
            },
        ],
    },
    ProviderPreset {
        name: "deepseek",
        base_url_anthropic: Some("https://api.deepseek.com/anthropic"),
        base_url_openai_chat: Some("https://api.deepseek.com"),
        base_url_openai_responses: None,
        api_key_env: "DEEPSEEK_API_KEY",
        models: &[
            PresetModel {
                id: "deepseek-chat",
                tags: &[],
            },
            PresetModel {
                id: "deepseek-reasoner",
                tags: &[],
            },
        ],
    },
    ProviderPreset {
        name: "kimi",
        base_url_anthropic: Some("https://api.moonshot.cn/anthropic"),
        base_url_openai_chat: Some("https://api.moonshot.cn/v1"),
        base_url_openai_responses: None,
        api_key_env: "MOONSHOT_API_KEY",
        models: &[
            PresetModel {
                id: "moonshot-v1-8k",
                tags: &[],
            },
            PresetModel {
                id: "moonshot-v1-32k",
                tags: &[],
            },
            PresetModel {
                id: "moonshot-v1-128k",
                tags: &[],
            },
            PresetModel {
                id: "kimi-k2-0711-preview",
                tags: &[],
            },
        ],
    },
    ProviderPreset {
        name: "glm",
        base_url_anthropic: Some("https://open.bigmodel.cn/api/anthropic"),
        base_url_openai_chat: Some("https://open.bigmodel.cn/api/paas/v4"),
        base_url_openai_responses: None,
        api_key_env: "ZHIPU_API_KEY",
        models: &[
            PresetModel {
                id: "glm-4-plus",
                tags: &[],
            },
            PresetModel {
                id: "glm-4-0520",
                tags: VISION,
            },
            PresetModel {
                id: "glm-4-air",
                tags: &[],
            },
            PresetModel {
                id: "glm-4-airx",
                tags: &[],
            },
            PresetModel {
                id: "glm-4-flash",
                tags: VISION,
            },
        ],
    },
    ProviderPreset {
        name: "minimax",
        base_url_anthropic: Some("https://api.minimaxi.com/anthropic"),
        base_url_openai_chat: Some("https://api.minimaxi.com/v1"),
        base_url_openai_responses: None,
        api_key_env: "MINIMAX_API_KEY",
        // TODO: 实际 ids 待确认 (MiniMax 官方 model 命名常变)
        models: &[
            PresetModel {
                id: "MiniMax-Text-01",
                tags: &[],
            },
            PresetModel {
                id: "MiniMax-VL-01",
                tags: VISION,
            },
            PresetModel {
                id: "abab6.5s-chat",
                tags: &[],
            },
            PresetModel {
                id: "abab6.5g-chat",
                tags: &[],
            },
        ],
    },
    ProviderPreset {
        name: "ark",
        base_url_anthropic: Some("https://ark.cn-beijing.volces.com/api/plan"),
        base_url_openai_chat: Some("https://ark.cn-beijing.volces.com/api/plan/v3"),
        base_url_openai_responses: None,
        api_key_env: "ARK_API_KEY",
        // TODO: 实际 endpoint ids (doubao-pro / lite 等含版本号后缀) 待确认
        models: &[
            PresetModel {
                id: "doubao-pro",
                tags: VISION,
            },
            PresetModel {
                id: "doubao-lite",
                tags: &[],
            },
            PresetModel {
                id: "doubao-1-5-pro",
                tags: &[],
            },
        ],
    },
    ProviderPreset {
        name: "dashscope",
        base_url_anthropic: None,
        base_url_openai_chat: Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
        base_url_openai_responses: None,
        api_key_env: "DASHSCOPE_API_KEY",
        models: &[
            PresetModel {
                id: "qwen-turbo",
                tags: &[],
            },
            PresetModel {
                id: "qwen-plus",
                tags: &[],
            },
            PresetModel {
                id: "qwen-max",
                tags: &[],
            },
            PresetModel {
                id: "qwen-long",
                tags: &[],
            },
        ],
    },
    ProviderPreset {
        name: "gemini",
        base_url_anthropic: None,
        base_url_openai_chat: Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        base_url_openai_responses: None,
        api_key_env: "GEMINI_API_KEY",
        models: &[
            PresetModel {
                id: "gemini-1.5-pro",
                tags: VISION,
            },
            PresetModel {
                id: "gemini-1.5-flash",
                tags: VISION,
            },
            PresetModel {
                id: "gemini-1.5-flash-8b",
                tags: &[],
            },
            PresetModel {
                id: "gemini-2.0-flash-exp",
                tags: VISION_AUDIO,
            },
        ],
    },
];

fn find_preset(name: &str) -> Option<&'static ProviderPreset> {
    PROVIDER_PRESETS.iter().find(|p| p.name == name)
}

/// 内置 provider preset 表（供 bot 侧表单选项与默认值预填使用）。
pub fn presets() -> &'static [ProviderPreset] {
    PROVIDER_PRESETS
}

/// raw → resolved：把每个 provider 收敛成对外 `ProviderConfig`。
/// - 名称即 preset（或显式 `preset = "..."` 别名）：preset 数据跟随代码，
///   三槽位在 resolve 期物化；派生条目显式写任一 url 槽 → 配置错误；
///   `models` 自 redesign-provider-models-settings 起是实例级目录：条目
///   自带（非空）优先，否则物化 preset 代码表（「模型列表对 preset 派生
///   provider 可编辑，但不改代码表本身」——webui spec delta 场景）；
/// - 无 preset（自定义 provider）→ 三个 url 槽至少一个必填。
fn resolve_providers(
    raw: HashMap<String, RawProviderConfig>,
) -> Result<HashMap<String, ProviderConfig>> {
    let mut out = HashMap::with_capacity(raw.len());
    for (name, r) in raw {
        if r.base_url_openai.is_some() {
            return Err(RouterError::Config(format!(
                "provider.{name}: base_url_openai 已移除，请改用 base_url_openai_chat / base_url_openai_responses"
            )));
        }
        let preset_name = r.preset.clone().unwrap_or_else(|| name.clone());
        let preset = find_preset(&preset_name);
        let (base_url_anthropic, base_url_openai_chat, base_url_openai_responses, models) =
            match preset {
                Some(p) => {
                    // preset 连接数据跟随代码：任何 url 槽覆盖都拒绝。
                    for (field, v) in [
                        ("base_url_anthropic", &r.base_url_anthropic),
                        ("base_url_openai_chat", &r.base_url_openai_chat),
                        ("base_url_openai_responses", &r.base_url_openai_responses),
                    ] {
                        if v.is_some() {
                            return Err(RouterError::Config(format!(
                                "provider.{name}: preset '{preset_name}' 的数据跟随代码，不能写 {field}"
                            )));
                        }
                    }
                    (
                        p.base_url_anthropic.unwrap_or_default().to_string(),
                        p.base_url_openai_chat.unwrap_or_default().to_string(),
                        p.base_url_openai_responses.unwrap_or_default().to_string(),
                        // 条目自带目录优先；缺省物化代码表（跟随代码更新）。
                        if r.models.is_empty() {
                            p.models.iter().map(PresetModel::to_entry).collect()
                        } else {
                            r.models
                        },
                    )
                }
                None => {
                    let a = r.base_url_anthropic.unwrap_or_default();
                    let c = r.base_url_openai_chat.unwrap_or_default();
                    let rs = r.base_url_openai_responses.unwrap_or_default();
                    if a.is_empty() && c.is_empty() && rs.is_empty() {
                        return Err(RouterError::Config(format!(
                            "provider.{name}: 自定义 provider 至少需要 base_url_anthropic / base_url_openai_chat / base_url_openai_responses 之一"
                        )));
                    }
                    (a, c, rs, r.models)
                }
            };
        // 默认 env 名只在「未显式指定任何 key 来源」时注入：显式 `api_key_env`
        // 优先；显式 `api_key`（明文）则不应被 preset 默认 env 覆盖。
        let api_key_env = r.api_key_env.clone().or_else(|| {
            if r.api_key.is_none() {
                preset.map(|p| p.api_key_env.to_string())
            } else {
                None
            }
        });
        out.insert(
            name,
            ProviderConfig {
                preset: preset.map(|p| p.name.to_string()),
                base_url_anthropic: option_string(base_url_anthropic),
                base_url_openai_chat: option_string(base_url_openai_chat),
                base_url_openai_responses: option_string(base_url_openai_responses),
                api_key_env,
                api_key: r.api_key,
                model_map: r.model_map,
                models,
            },
        );
    }
    Ok(out)
}

/// 校验候选 provider 条目：overlay JSON Map 在内存里完整跑 resolve 管线
/// （preset 解析、URL 校验），不碰文件。admin 写路径（providers CRUD、
/// reload）用它做「写前 400」判定；返回解析后的 ProviderConfig 供进一步检查。
/// 错误信息恒含 provider 名（admin 400 body 直接可读）。
pub fn validate_provider_entry(
    name: &str,
    item: &serde_json::Map<String, serde_json::Value>,
) -> Result<ProviderConfig> {
    if item.contains_key("base_url_openai") {
        return Err(RouterError::Config(format!(
            "provider.{name}: base_url_openai 已移除，请改用 base_url_openai_chat / base_url_openai_responses"
        )));
    }
    let raw = RawProviderConfig {
        preset: item
            .get("preset")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        base_url_anthropic: item
            .get("base_url_anthropic")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        base_url_openai: None,
        base_url_openai_chat: item
            .get("base_url_openai_chat")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        base_url_openai_responses: item
            .get("base_url_openai_responses")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        api_key_env: item
            .get("api_key_env")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        api_key: item
            .get("api_key")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        model_map: HashMap::new(),
        models: parse_models_list(name, item)?,
    };
    let mut resolved = resolve_providers(HashMap::from([(name.to_string(), raw)]))?;
    resolved
        .remove(name)
        .ok_or_else(|| RouterError::Config(format!("provider.{name}: 解析结果丢失")))
}

/// 空字符串归 None（非空为 Some）。
fn option_string(s: String) -> Option<String> {
    if s.is_empty() { None } else { Some(s) }
}

/// 从 provider overlay JSON 条目里读 `models`（task 1.1 兼容读取）。支持：
/// - 条目对象数组（新写法）：`[{"id":"a","tags":["vision"]}, …]`
/// - 裸字符串数组（遗留写法）：`["a", "b"]` → 仅隐含 `text` 的条目
/// - 逗号分隔字符串（来自 `/provider` 表单提交）：`"a,b"`
///
/// 每个元素经 `ModelEntry` 反序列化：未知能力标记 / 形状非法 → Err
/// （task 1.4「拒绝」语义；错误信息含 provider 名）。保持书写顺序 = 强→弱。
/// 缺省 → 空列表。
fn parse_models_list(
    name: &str,
    item: &serde_json::Map<String, serde_json::Value>,
) -> Result<Vec<crate::models::ModelEntry>> {
    let entries: Vec<crate::models::ModelEntry> = match item.get("models") {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for el in arr {
                out.push(serde_json::from_value(el.clone()).map_err(|e| {
                    RouterError::Config(format!("provider.{name}: models 条目非法: {e}"))
                })?);
            }
            out
        }
        Some(serde_json::Value::String(s)) => s
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::models::ModelEntry::text_only)
            .collect(),
        Some(_) => {
            return Err(RouterError::Config(format!(
                "provider.{name}: models 必须是条目数组或逗号分隔字符串"
            )));
        }
    };
    Ok(entries)
}

// 按 preset 物化 base_url/models 的旧「显式覆盖」分支已随跟随代码语义移除
// （见 `resolve_providers`：覆盖即配置错误）。

/// `[router.routes]` 是否出现在原始 TOML（simplify-service-config：该键
/// 作废，解析层不再消费）。
fn deprecated_routes_key_hit(raw: &str) -> bool {
    raw.parse::<toml::Table>()
        .ok()
        .and_then(|v| {
            v.get("router")
                .and_then(|r| r.as_table())
                .map(|r| r.contains_key("routes"))
        })
        .unwrap_or(false)
}

/// persist-router-usage D5：`[router] usage_file` 键**已删除**（存量为
/// `usage_db`）。`RawRouterConfig` 没有 `deny_unknown_fields`（它要容忍
/// `[feishu]` / `[acp.*]` 等同文件无关段），所以 serde 会静默吞掉这个键；
/// 这里对 raw TOML 做一次显式扫描，把「能解析但不生效」的假键变成启动期
/// **报错**——这比静默忽略更诚实（操作员会以为配置还在起作用）。
///
/// **不是**过渡期保留：没有 warn-only 分支，命中即拒绝。
fn reject_retired_usage_file(raw: &str) -> Result<()> {
    let hit = raw
        .parse::<toml::Table>()
        .ok()
        .and_then(|v| {
            v.get("router")
                .and_then(|r| r.as_table())
                .map(|r| r.contains_key("usage_file"))
        })
        .unwrap_or(false);
    if hit {
        return Err(RouterError::Config(
            "config [router] usage_file is retired (persist-router-usage): usage records now \
             live in the router's own SQLite usage database; replace the key with `usage_db` \
             (default: <state dir>/usage.db, override: SEBAS_ROUTER_USAGE_DB)"
                .into(),
        ));
    }
    Ok(())
}

/// `[router] provider_overlay` 是否出现在原始 TOML（retire-legacy-state-json
/// 3.5：该键已退休，解析层不再消费）。
fn deprecated_provider_overlay_key_hit(raw: &str) -> bool {
    raw.parse::<toml::Table>()
        .ok()
        .and_then(|v| {
            v.get("router")
                .and_then(|r| r.as_table())
                .map(|r| r.contains_key("provider_overlay"))
        })
        .unwrap_or(false)
}

/// 废弃键告警：stderr + tracing 双通道——router 进程的 parse 同样可能先于
/// tracing 初始化执行（与根配置 warn_deprecated_watchdog_keys 同一理由）。
///
/// **warn-only，不是拒绝**：`[router]` 没有 `deny_unknown_fields`，serde 会
/// 静默吞掉这个键（design D5 点名的「静默失效」陷阱）。命中即拒绝会让带该
/// 键的既有部署无法启动，而该键今天已完全惰性——告警是这里正确的取舍。
fn warn_deprecated_provider_overlay_key(raw: &str) {
    if deprecated_provider_overlay_key_hit(raw) {
        let msg = "config [router] provider_overlay is retired and ignored: the router no longer reads any provider overlay file; provider state comes from the core state channel (and the top-level [provider.*] seed); remove the key";
        tracing::warn!("{msg}");
        eprintln!("warning: {msg}");
    }
}

/// 废弃键告警：stderr + tracing 双通道——router 进程的 parse 同样可能先于
/// tracing 初始化执行（与根配置 warn_deprecated_watchdog_keys 同一理由）。
fn warn_deprecated_routes_key(raw: &str) {
    if deprecated_routes_key_hit(raw) {
        let msg = "config [router.routes] is deprecated and ignored: routing resolves via provider namespace, model aliases, and the default provider; remove the key";
        tracing::warn!("{msg}");
        eprintln!("warning: {msg}");
    }
}

/// config 是否显式声明了 `[router]` 段。`RouterConfig::parse` 对缺段也给全
/// 默认（纯会话核心是合法态），所以 parse 成败不能当「router 未随部署启用」
/// 的信号——usage 反代等消费方以本函数为准判定 None。
pub fn declares_router_section(raw: &str) -> bool {
    toml::from_str::<RouterFile>(raw)
        .map(|f| f.router.is_some())
        .unwrap_or(false)
}

/// 只解析顶层 `[provider.*]` 种子，**不**消费 `[router]` 段、不应用
/// `SEBAS_ROUTER_LISTEN` 等 router 运行参数。
///
/// lean-workbench-phase1 D5：root 进程不再持有 router 配置（`router` provider
/// 模式已退役），但 `/provider` 表单种子与 webui 的 provider 静态信息仍来自
/// config.toml 的顶层 provider 表。这个入口把「provider 种子」与「router 运行
/// 配置」切开，root 无须 `RouterConfig::parse`。
pub fn parse_provider_seeds(raw: &str) -> Result<HashMap<String, ProviderConfig>> {
    let file: RouterFile =
        toml::from_str(raw).map_err(|e| RouterError::Config(format!("toml parse: {e}")))?;
    resolve_providers(file.provider)
}

impl RouterConfig {
    /// 解析顺序对齐 root house style（src/config.rs）：
    /// toml → preset 填充（raw → resolved）→ env 覆盖（`SEBAS_ROUTER_LISTEN`）
    /// → validate → tilde 展开（`usage_db`）。
    pub fn parse(raw: &str) -> Result<Self> {
        warn_deprecated_routes_key(raw);
        warn_deprecated_provider_overlay_key(raw);
        reject_retired_usage_file(raw)?;
        let file: RouterFile =
            toml::from_str(raw).map_err(|e| RouterError::Config(format!("toml parse: {e}")))?;

        // provider 唯一来源：顶层 `[provider.*]`。`[router]` / `[provider.*]`
        // 都是可选段：纯会话核心（只有 [feishu] / [acp.*] 等）没有 router 配置
        // 是合法状态，全部字段走默认、providers 为空。
        let providers = resolve_providers(file.provider)?;
        let raw_cfg = file.router;

        let mut cfg = match raw_cfg {
            Some(g) => RouterConfig {
                listen: g.listen,
                max_body_bytes: g.max_body_bytes,
                connect_timeout_secs: g.connect_timeout_secs,
                read_timeout_secs: g.read_timeout_secs,
                usage_db: g.usage_db,
                usage_retention_days: g.usage_retention_days,
                usage_max_rows: g.usage_max_rows,
                usage_prune_interval_secs: g.usage_prune_interval_secs,
                debug: false,
                default_provider: g.default_provider,
                auth_token: g.auth_token,
                rate_limit: g.rate_limit,
                providers,
                // 编译期装载：model alias（apply_overlay）与 debug 注入。
                // TOML 的 `[router.routes]` 不再是来源（已作废，警告忽略）。
                routes: Vec::new(),
                model_aliases: HashMap::new(),
                config_source: default_config_source(),
            },
            // 只有顶层 `[provider.*]`：无 [router] 段，其余字段全部走默认。
            None => RouterConfig {
                listen: default_listen(),
                max_body_bytes: default_max_body_bytes(),
                connect_timeout_secs: default_connect_timeout_secs(),
                read_timeout_secs: default_read_timeout_secs(),
                usage_db: default_usage_db(),
                usage_retention_days: default_usage_retention_days(),
                usage_max_rows: default_usage_max_rows(),
                usage_prune_interval_secs: default_usage_prune_interval_secs(),
                debug: false,
                default_provider: None,
                auth_token: Vec::new(),
                rate_limit: RateLimitConfig::default(),
                providers,
                routes: Vec::new(),
                model_aliases: HashMap::new(),
                config_source: default_config_source(),
            },
        };
        cfg.apply_env_overrides();
        let cfg = cfg.with_expanded_paths();
        cfg.validate()?;
        Ok(cfg)
    }

    /// env 覆盖（优先级高于 TOML）。空值忽略，避免
    /// `SEBAS_ROUTER_LISTEN=` 抹掉已配置的 listen。在 validate 之前运行。
    fn apply_env_overrides(&mut self) {
        if let Ok(v) = std::env::var("SEBAS_ROUTER_LISTEN")
            && !v.is_empty()
        {
            self.listen = v;
        }
    }

    /// 把 overlay 值合并进当前配置（providers 覆盖 + deleted 墓碑 + 模型别名
    /// 编译）。**唯一入口是 core 通道快照**（`apply_overlay_value`，5.3 投影）
    /// ——provider 数据的写入方是 core 状态库，router 不再读任何 overlay 文件
    /// （retire-legacy-state-json D6）。
    fn apply_overlay(&mut self, file: ProviderOverlay) -> Result<()> {
        for name in &file.deleted {
            self.providers.remove(name);
        }
        for (name, item) in file.providers {
            // overlay 条目与顶层 `[provider.*]` 同语义：preset / *_base_url /
            // api_key_env / api_key，交给同一个 raw→resolved 管线，支持「选
            // preset + 填密钥」的最小写法（地址由 preset 补全）。
            // 注：旧 overlay 里若残留 `protocol` 字段会被静默忽略——schema
            // 已切到 per-protocol base_url。
            let provider = validate_provider_entry(&name, &item).map_err(|e| {
                RouterError::Config(format!("provider overlay 里 '{name}' 无效: {e}"))
            })?;
            self.providers.insert(name, provider);
        }
        // 模型别名编译（D2）：每别名一条精确 RouteGroup（config routes 已
        // 作废，routes 里只剩别名与 debug 注入）；rename 记入 cfg.model_aliases
        // （RouteTable 在非 namespace 路径改写——namespace rest 不吃别名改写）。
        // 引用不存在 provider 的别名 drop + warn（外部写入的自愈，不 fail fast）。
        let mut alias_routes: Vec<RouteGroup> = Vec::new();
        for (alias, entry) in file.model_aliases {
            if !self.providers.contains_key(&entry.provider) {
                tracing::warn!(
                    alias = %alias,
                    provider = %entry.provider,
                    "model alias references unknown provider, dropped"
                );
                continue;
            }
            self.model_aliases
                .insert(alias.clone(), entry.upstream_model.clone());
            alias_routes.push(RouteGroup {
                model: alias,
                providers: vec![entry.provider],
            });
        }
        if !alias_routes.is_empty() {
            // 字典序稳定排列后整体前置（别名之间确定性次序）。
            alias_routes.sort_by(|a, b| a.model.cmp(&b.model));
            alias_routes.append(&mut self.routes);
            self.routes = alias_routes;
        }
        Ok(())
    }

    /// 从 core channel 的 state snapshot（PersistedState 形状，含
    /// providers/deleted/model_aliases 段）应用 overlay 合并（5.3 投影）。
    /// 返回 Err 由调用方记入 reload_status（校验失败保旧内核）。
    pub fn apply_overlay_value(&mut self, snapshot: &serde_json::Value) -> Result<()> {
        let overlay: ProviderOverlay = serde_json::from_value(snapshot.clone())
            .map_err(|e| RouterError::Config(format!("state snapshot 不是合法 overlay: {e}")))?;
        self.apply_overlay(overlay)
    }

    fn validate(&self) -> Result<()> {
        // providers 为空是合法状态（router/provider 段皆可选）；空配置下
        // 路由全部 no_route，debug 模式由注入的 test provider 兜底。
        for (name, p) in &self.providers {
            if p.base_url_anthropic.is_none()
                && p.base_url_openai_chat.is_none()
                && p.base_url_openai_responses.is_none()
            {
                return Err(RouterError::Config(format!(
                    "provider.{name}: base_url_anthropic / base_url_openai_chat / base_url_openai_responses 至少需要一项"
                )));
            }
        }
        if let Some(dp) = &self.default_provider
            && !self.providers.contains_key(dp)
        {
            return Err(RouterError::Config(format!(
                "router.default_provider 引用了未定义的 provider '{dp}'"
            )));
        }
        for (i, t) in self.auth_token.iter().enumerate() {
            if t.is_empty() {
                return Err(RouterError::Config(format!(
                    "router.auth_token[{i}] 不能为空字符串"
                )));
            }
        }
        if let Some(rpm) = self.rate_limit.rpm
            && rpm == 0
        {
            return Err(RouterError::Config("router.rate_limit.rpm 必须 ≥ 1".into()));
        }
        if let Some(cap) = self.rate_limit.capacity
            && cap == 0
        {
            return Err(RouterError::Config(
                "router.rate_limit.capacity 必须 ≥ 1".into(),
            ));
        }
        if self.rate_limit.enabled() && self.rate_limit.refill_per_sec <= 0.0 {
            return Err(RouterError::Config(
                "router.rate_limit.refill_per_sec 必须 > 0".into(),
            ));
        }
        Ok(())
    }

    fn with_expanded_paths(mut self) -> Self {
        self.usage_db = expand_tilde(&self.usage_db);
        self
    }

    /// 解析每个 provider 的上游 api key：
    /// - `api_key_env` 指向的 env 变量必须存在且非空（错误信息只含变量名，绝不含 key 值）；
    /// - 否则回退明文 `api_key`（UI/overlay 正常写入，resolve 时 debug 提示一次）；
    /// - 两者都缺 → Config 错误。
    ///
    /// 解析走 `KeyResolver` trait，默认 impl 是
    /// `EnvKeyResolver`（env → plain → none）。未来接 vault / 1Password /
    /// KMS 时可在 `build_state` 之前注入 `Arc<dyn KeyResolver>` 替代默认；
    /// 当前调用方（`server::build_state` / `debug::tests`）签名不变，
    /// 行为不变。
    pub fn resolve_api_keys(&self) -> Result<HashMap<String, String>> {
        self.resolve_api_keys_with(&EnvKeyResolver)
    }

    /// 同 `resolve_api_keys`，但接受注入的 resolver —— 给测试用 stub
    /// 或未来真接外部密钥后端时复用同一条路径。
    pub fn resolve_api_keys_with(
        &self,
        resolver: &dyn KeyResolver,
    ) -> Result<HashMap<String, String>> {
        let mut out = HashMap::with_capacity(self.providers.len());
        for (name, p) in &self.providers {
            // 内置 test provider（debug 模式注入）不触达外部上游，无需 key。
            if self.debug && name == "test" {
                continue;
            }
            let hint = hint_from_provider(p.api_key.as_deref(), p.api_key_env.as_deref());
            match resolver.resolve(&hint) {
                Ok(key) => {
                    out.insert(name.clone(), key);
                }
                Err(reason) => {
                    return Err(RouterError::Config(format!("provider.{name}: {reason}")));
                }
            }
        }
        Ok(out)
    }
}

// provider overlay 的 wire 结构与别名条目已迁往 `sebas_domain::provider`
// （add-domain-layer 3.3）：原「与 dispatch 各持一份」的私有副本删除，
// 路径形状（providers/deleted/model_aliases 三段、字段缺省）逐字不变。
use sebas_domain::provider::ProviderOverlay;

// tilde 展开唯一实现在 `sebas_domain::prim`（add-domain-layer 2.4）；
// 既有调用点经 `use` 零改动。
use sebas_domain::prim::expand_tilde;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // 所有 config 测试都经此锁串行：env 覆盖测试会 set/remove
    // `SEBAS_ROUTER_LISTEN`，单进程内并行跑会与其他调用 parse 的测试竞争。
    // 跨模块共享锁（crate::test_util::CONFIG_ENV_LOCK 的别名）——debug.rs 与本
    // 模块的测试都动 SEBAS_ROUTER_LISTEN，必须互斥。
    // （`SEBAS_ROUTER_PROVIDER_OVERLAY` 已随 retire-legacy-state-json 3.5
    // 退休，不再是竞态源；锁本身仍被 parse 的 listen 覆盖路径需要。）
    static LOCK: &Mutex<()> = &crate::test_util::CONFIG_ENV_LOCK;

    /// 隔离后解析：调用方必须已持有 LOCK（串行化所有 env 访问）。
    /// 历史上还会把 `SEBAS_ROUTER_PROVIDER_OVERLAY` 指向不存在的路径以避开
    /// 开发机 `~/.sebas/providers.json`——该 env 与 overlay 文件读取已随
    /// retire-legacy-state-json 3.5 一并退休，这里不再需要 env 操作，只保留
    /// 作为「经 parse 且受 LOCK 保护」的调用点收口。
    fn parse_isolated(raw: &str) -> Result<RouterConfig> {
        RouterConfig::parse(raw)
    }

    /// unify-sebas-home 2.1：reload 的 config 来源优先级——
    /// `SEBAS_ROUTER_CONFIG` 仍最优先；缺席时退 `<SEBAS_HOME>/config.toml`
    /// （与 CLI `-c` 缺省共用 `default_config_path()`，不再写死
    /// `~/.sebas/config.toml`）。
    #[test]
    fn reload_config_source_env_wins_then_falls_back_to_home() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved_router = std::env::var("SEBAS_ROUTER_CONFIG").ok();
        let saved_home = std::env::var("SEBAS_HOME").ok();
        let saved_alias = std::env::var("SEBAS_STATE_DIR").ok();
        let dir = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("SEBAS_HOME", dir.path());
            std::env::remove_var("SEBAS_STATE_DIR");
            std::env::remove_var("SEBAS_ROUTER_CONFIG");
        }
        // env 缺席 → home 派生（与 -c 缺省同源）。
        assert_eq!(
            default_config_source(),
            dir.path().join("config.toml").display().to_string(),
            "SEBAS_ROUTER_CONFIG 缺席时 reload 回落 <SEBAS_HOME>/config.toml"
        );
        // env 在场 → 仍最优先。
        unsafe { std::env::set_var("SEBAS_ROUTER_CONFIG", "/elsewhere/router.toml") };
        assert_eq!(
            default_config_source(),
            "/elsewhere/router.toml",
            "SEBAS_ROUTER_CONFIG 必须压过 home 派生"
        );
        for (var, prev) in [
            ("SEBAS_ROUTER_CONFIG", saved_router),
            ("SEBAS_HOME", saved_home),
            ("SEBAS_STATE_DIR", saved_alias),
        ] {
            unsafe {
                match prev {
                    Some(v) => std::env::set_var(var, v),
                    None => std::env::remove_var(var),
                }
            }
        }
    }

    #[test]
    fn declares_router_section_tracks_the_raw_section_not_parse_success() {
        // 缺段时 parse 也成功（全默认），但声明判定必须是 false——usage 反代
        // 的「router 未随部署启用」以它为准。
        assert!(!declares_router_section("[feishu]\nenabled = false\n"));
        assert!(declares_router_section(
            "[router]\nlisten = \"127.0.0.1:18787\"\n"
        ));
        // 解析失败按未声明处理。
        assert!(!declares_router_section("not toml at all [[["));
    }

    const FULL_EXAMPLE: &str = r#"
[router]
default_provider = "anthropic"

auth_token = "sk-gw-local-dev"

[provider.anthropic]
api_key_env = "ANTHROPIC_API_KEY"

[provider.deepseek]
api_key_env = "DEEPSEEK_API_KEY"
"#;

    #[test]
    fn parses_full_example_with_defaults() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let cfg = parse_isolated(FULL_EXAMPLE).expect("full example should parse");
        assert_eq!(cfg.listen, "127.0.0.1:8787");
        assert_eq!(cfg.max_body_bytes, 67_108_864);
        assert_eq!(cfg.connect_timeout_secs, 10);
        assert_eq!(cfg.read_timeout_secs, 600);
        // 缺省落点 = 状态目录下的 usage.db（single-state-dir 逻辑名）。
        assert_eq!(
            std::path::Path::new(&cfg.usage_db),
            sebas_domain::state_paths::StatePath::UsageDb.resolve(),
            "usage_db 缺省必须由状态目录逻辑名派生"
        );
        assert_eq!(
            std::path::Path::new(&cfg.usage_db)
                .file_name()
                .and_then(|s| s.to_str()),
            Some("usage.db")
        );
        assert_eq!(cfg.default_provider.as_deref(), Some("anthropic"));
        assert_eq!(cfg.auth_token, vec!["sk-gw-local-dev".to_string()]);
        assert_eq!(cfg.providers.len(), 2);
        let anth = cfg.providers.get("anthropic").expect("anthropic provider");
        assert_eq!(
            anth.base_url_anthropic.as_deref(),
            Some("https://api.anthropic.com")
        );
        assert!(anth.base_url_openai_chat.is_none());
        assert_eq!(anth.api_key_env.as_deref(), Some("ANTHROPIC_API_KEY"));
        // simplify-service-config：[router.routes] 作废——无 overlay 时
        // routes 为空（只剩别名与 debug 注入两个程序化来源）。
        assert!(cfg.routes.is_empty());
    }

    #[test]
    fn tolerates_unrelated_sections() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = format!("{FULL_EXAMPLE}\n[feishu]\napp_id = \"x\"\napp_secret = \"y\"\n");
        let cfg = parse_isolated(&raw).expect("should parse with [feishu] present");
        assert_eq!(cfg.providers.len(), 2);
    }

    // [router] / [provider.*] 皆可选：纯会话核心的 config（只有别的段的）
    // 解析成全默认 + 零 provider，不再报 config error。
    #[test]
    fn missing_router_and_provider_sections_parse_to_defaults() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let cfg = parse_isolated("[feishu]\napp_id = \"x\"\n").expect("sections are optional");
        assert_eq!(cfg.listen, "127.0.0.1:8787");
        assert!(cfg.providers.is_empty());
        assert!(cfg.routes.is_empty());
    }

    #[test]
    fn env_overrides_listen() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::set_var("SEBAS_ROUTER_LISTEN", "0.0.0.0:9999");
        }
        let cfg = parse_isolated(FULL_EXAMPLE).expect("parse");
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        assert_eq!(cfg.listen, "0.0.0.0:9999");
    }

    /// simplify-service-config：`[router.routes]` 作废——解析不报错，键被
    /// 警告忽略（含引用未知 provider 的条目），路由全走兜底链。
    #[test]
    fn deprecated_routes_key_is_warned_and_ignored() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = "sk-test"
default_provider = "anthropic"
[provider.anthropic]
api_key = "test-key"
[router.routes]
"gpt-*" = ["openai"]
"#;
        let cfg = parse_isolated(raw).expect("deprecated routes key must not fail parse");
        assert!(
            deprecated_routes_key_hit(raw),
            "raw scan must detect the legacy key"
        );
        assert!(cfg.routes.is_empty(), "legacy routes must not compile in");
    }

    #[test]
    fn usage_db_tilde_is_expanded() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let home = dirs::home_dir().expect("HOME must be set for this test");
        let raw = r#"
[router]
usage_db = "~/sebas/usage.db"
auth_token = "sk-test"
[provider.anthropic]
api_key = "test-key"
"#;
        let cfg = parse_isolated(raw).expect("parse");
        assert_eq!(
            cfg.usage_db,
            home.join("sebas/usage.db").to_string_lossy().into_owned()
        );
    }

    /// persist-router-usage 1.1：`[router] usage_file` **已删除**——残留该键
    /// 的配置必须以未知键报错（不留「能解析但不生效」的假键，design D5）。
    #[test]
    fn retired_usage_file_key_is_rejected() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
usage_file = "/tmp/router-usage.jsonl"
auth_token = "sk-test"
[provider.anthropic]
api_key = "test-key"
"#;
        let err = parse_isolated(raw).expect_err("usage_file 必须被拒绝");
        let msg = err.to_string();
        assert!(
            msg.contains("usage_file"),
            "报错必须点名退休键，实际: {msg}"
        );
        assert!(msg.contains("usage_db"), "报错必须指出替代键，实际: {msg}");
    }

    /// persist-router-usage 3.1/3.2/3.3：保留期三个键的保守默认值与可配置性。
    #[test]
    fn usage_retention_defaults_and_overrides() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let base = parse_isolated(FULL_EXAMPLE).expect("parse");
        assert_eq!(base.usage_retention_days, 30, "默认时间闸保守（30 天）");
        assert_eq!(base.usage_max_rows, 200_000, "默认行数闸");
        assert_eq!(base.usage_prune_interval_secs, 3600, "默认清理间隔 1 小时");

        let raw = r#"
[router]
usage_retention_days = 0
usage_max_rows = 500
usage_prune_interval_secs = 5
auth_token = "sk-test"
[provider.anthropic]
api_key = "test-key"
"#;
        let cfg = parse_isolated(raw).expect("parse");
        assert_eq!(cfg.usage_retention_days, 0, "0 = 关闭时间闸");
        assert_eq!(cfg.usage_max_rows, 500);
        assert_eq!(cfg.usage_prune_interval_secs, 5);
    }

    // -------------------- provider preset --------------------

    #[test]
    fn preset_fills_all_slots_and_models_from_code_table() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // 名称即 preset：三槽位 + models 全部按代码表物化，条目零配置。
        let raw = r#"
[router]
auth_token = "sk-test"
[provider.deepseek]
"#;
        let cfg = parse_isolated(raw).expect("preset config should parse");
        let ds = cfg.providers.get("deepseek").expect("deepseek provider");
        assert_eq!(
            ds.base_url_anthropic.as_deref(),
            Some("https://api.deepseek.com/anthropic")
        );
        assert_eq!(
            ds.base_url_openai_chat.as_deref(),
            Some("https://api.deepseek.com")
        );
        assert!(ds.base_url_openai_responses.is_none());
        // models 物化为条目（id + 能力标记）；deepseek 全是纯文本条目。
        assert_eq!(
            ds.model_ids(),
            vec!["deepseek-chat", "deepseek-reasoner"],
            "models must materialize from the code table"
        );
        assert!(
            ds.models.iter().all(|m| m.tags.is_empty()),
            "text-only presets materialize entries with no explicit tags"
        );
        assert_eq!(ds.api_key_env.as_deref(), Some("DEEPSEEK_API_KEY"));
        assert_eq!(ds.preset.as_deref(), Some("deepseek"));
    }

    /// task 1.2：preset 代码表条目携带能力标记——能从 preset 读到带
    /// `vision` 的条目，且 `text` 永不显式出现。
    #[test]
    fn preset_table_carries_vision_entries() {
        let openai = find_preset("openai").expect("openai preset");
        let gpt4o = openai
            .models
            .iter()
            .find(|m| m.id == "gpt-4o")
            .expect("gpt-4o");
        let e = gpt4o.to_entry();
        assert_eq!(
            e.tags,
            vec![
                crate::models::ModelCapability::Vision,
                crate::models::ModelCapability::Audio
            ]
        );
        // resolve 管线物化后仍然带着标记。
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let cfg = parse_isolated("[provider.openai]\n").expect("parse");
        let p = cfg.providers.get("openai").expect("openai provider");
        let vision = p
            .models
            .iter()
            .find(|m| m.id == "gpt-4o")
            .expect("gpt-4o entry");
        assert!(
            vision
                .tags
                .contains(&crate::models::ModelCapability::Vision)
        );
        // text 隐含、永不落盘：条目序列化形状里没有 text 一词。
        for m in &p.models {
            let v = serde_json::to_value(m).expect("entry serializes");
            let tags = v
                .get("tags")
                .and_then(serde_json::Value::as_array)
                .expect("tags array");
            assert!(
                !tags.iter().any(|t| t.as_str() == Some("text")),
                "text must never be stored explicitly"
            );
        }
    }

    #[test]
    fn preset_explicit_url_override_errors() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // preset 连接数据跟随代码：显式 url 一律配置错误（models 自
        // redesign-provider-models-settings 起改为实例级目录，不再拒绝）。
        for raw in [
            r#"
[router]
auth_token = "sk-test"
[provider.deepseek]
base_url_anthropic = "https://mirror.example/anthropic"
"#,
            r#"
[router]
auth_token = "sk-test"
[provider.deepseek]
base_url_openai_chat = "https://mirror.example/v1"
"#,
            r#"
[router]
auth_token = "sk-test"
[provider.deepseek]
base_url_openai_responses = "https://mirror.example/v1"
"#,
        ] {
            let err = parse_isolated(raw).expect_err("preset override must error");
            let msg = err.to_string();
            assert!(
                msg.contains("跟随代码"),
                "error must explain follow-the-code semantics: {msg}"
            );
            assert!(
                msg.contains("deepseek"),
                "error must name the provider: {msg}"
            );
        }
    }

    /// preset 派生条目写 models = 实例级目录（webui spec delta「model list
    /// is editable for a preset-derived provider」）：非空条目列表优先于
    /// 代码表物化，代码表数据本身不动。
    #[test]
    fn preset_derived_explicit_models_form_instance_catalog() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // 新写法：条目对象数组。
        let raw = r#"
[provider.deepseek]
models = [
    { id = "my-deepseek-pro", tags = ["vision"] },
    { id = "my-deepseek-flash" },
]
"#;
        let cfg = parse_isolated(raw).expect("instance catalog should parse");
        let ds = cfg.providers.get("deepseek").expect("deepseek provider");
        assert_eq!(ds.model_ids(), vec!["my-deepseek-pro", "my-deepseek-flash"]);
        assert_eq!(
            ds.models[0].tags,
            vec![crate::models::ModelCapability::Vision],
            "instance entries keep their capability tags"
        );
        // 首条即默认（task 1.3）。
        assert_eq!(ds.default_model(), Some("my-deepseek-pro"));
        // 代码表数据不动。
        assert_eq!(find_preset("deepseek").unwrap().models.len(), 2);
    }

    #[test]
    fn removed_unified_openai_slot_is_rejected() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // 统一槽 base_url_openai 已移除：出现即拒绝，绝不静默服务任何协议。
        let raw = r#"
[router]
auth_token = "sk-test"
[provider.my-openai]
base_url_openai = "http://localhost:9099/v1"
"#;
        let err = parse_isolated(raw).expect_err("removed slot must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("base_url_openai") && msg.contains("base_url_openai_chat"),
            "error should name the removed field and its replacements: {msg}"
        );
    }

    #[test]
    fn preset_alias_reuses_table_defaults() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = "sk-test"
[provider.my-openai]
preset = "openai"
"#;
        let cfg = parse_isolated(raw).expect("preset alias should parse");
        let p = cfg.providers.get("my-openai").expect("aliased provider");
        assert!(p.base_url_anthropic.is_none());
        assert_eq!(
            p.base_url_openai_chat.as_deref(),
            Some("https://api.openai.com/v1")
        );
        assert_eq!(
            p.base_url_openai_responses.as_deref(),
            Some("https://api.openai.com/v1"),
            "openai preset serves both openai slots from the same endpoint"
        );
        assert_eq!(p.api_key_env.as_deref(), Some("OPENAI_API_KEY"));
        assert_eq!(p.preset.as_deref(), Some("openai"));
    }

    #[test]
    fn custom_provider_without_any_url_errors() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = "sk-test"
[provider.my-custom]
api_key_env = "MY_KEY"
"#;
        let err = parse_isolated(raw).expect_err("custom provider without URLs");
        assert!(
            err.to_string().contains("base_url_openai_responses")
                && err.to_string().contains("provider.my-custom"),
            "custom provider must require at least one of the three slots: {err}"
        );
    }

    #[test]
    fn custom_provider_single_response_slot_suffices() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // 自定义 provider 只配 responses 槽：合法；chat/anthropic 缺位即
        // 对应协议 400（路由层行为，此处只验证解析通过）。
        let raw = r#"
[router]
auth_token = "sk-test"
[provider.resp-only]
base_url_openai_responses = "https://resp.example/v1"
api_key = "test-key"
"#;
        let cfg = parse_isolated(raw).expect("responses-only custom provider parses");
        let p = cfg.providers.get("resp-only").expect("provider");
        assert!(p.base_url_anthropic.is_none() && p.base_url_openai_chat.is_none());
        assert_eq!(p.preset, None, "custom provider carries no preset");
    }

    #[test]
    fn preset_explicit_api_key_skips_default_env() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // anthropic preset + 显式明文 api_key（UI/overlay 正常写入）：不得再注入
        // ANTHROPIC_API_KEY 默认 env，否则 resolve_api_keys 会误读 env。
        let raw = r#"
[router]
auth_token = "sk-test"
[provider.anthropic]
api_key = "test-key"
"#;
        let cfg = parse_isolated(raw).expect("preset + api_key should parse");
        let p = cfg.providers.get("anthropic").expect("anthropic provider");
        assert_eq!(
            p.base_url_anthropic.as_deref(),
            Some("https://api.anthropic.com")
        );
        assert!(p.base_url_openai_chat.is_none());
        assert_eq!(
            p.api_key_env, None,
            "explicit api_key must not get preset env"
        );
        assert_eq!(p.api_key.as_deref(), Some("test-key"));
    }

    // -------------------- 顶层 [provider.*] --------------------

    #[test]
    fn top_level_provider_table_parses_with_router_section() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
default_provider = "deepseek"

auth_token = "sk-test"
[provider.deepseek]
"#;
        let cfg = parse_isolated(raw).expect("top-level provider should parse");
        assert_eq!(cfg.default_provider.as_deref(), Some("deepseek"));
        assert_eq!(cfg.auth_token, vec!["sk-test".to_string()]);
        let ds = cfg.providers.get("deepseek").expect("deepseek provider");
        assert_eq!(
            ds.base_url_anthropic.as_deref(),
            Some("https://api.deepseek.com/anthropic")
        );
        assert_eq!(
            ds.base_url_openai_chat.as_deref(),
            Some("https://api.deepseek.com")
        );
        assert_eq!(ds.api_key_env.as_deref(), Some("DEEPSEEK_API_KEY"));
    }

    #[test]
    fn provider_models_metadata_and_caps() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // 自定义 provider 手写 models（TOML 裸字符串 = 遗留写法，兼容读取
        // 为仅隐含 text 的条目，task 1.1）。
        let raw = r#"
[router]
default_provider = "ds-custom"

[provider.ds-custom]
base_url_anthropic = "https://ds.example"
models = ["deepseek-v4-pro[1m]", "deepseek-v4-flash"]
"#;
        let cfg = parse_isolated(raw).expect("provider with models should parse");
        let ds = cfg.providers.get("ds-custom").expect("custom provider");
        // models 手写列表按从强到弱保留（条目 id 视图）。
        assert_eq!(
            ds.model_ids(),
            vec!["deepseek-v4-pro[1m]", "deepseek-v4-flash"]
        );
        assert!(ds.models.iter().all(|m| m.tags.is_empty()));
        // 最强 = 默认 = 首条条目的 id（task 1.3「首条即默认」）。
        assert_eq!(ds.default_model(), Some("deepseek-v4-pro[1m]"));
        // （add-claude-model-slots 2.1）provider 模型清单不再派生模型 env
        // ——模型 env 的唯一来源是 claude agent 的档位映射。
        // 能力：无名 model 的 [1m] 后缀推导上下文，flash 查静态注册表
        let pro = ds.model_caps("deepseek-v4-pro[1m]");
        assert_eq!(pro.context_window, Some(1_000_000));
        let flash = ds.model_caps("deepseek-v4-flash");
        assert_eq!(flash.context_window, Some(1_000_000));
    }

    #[test]
    fn top_level_provider_without_router_section_uses_defaults() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // 独立进程场景（`sebas router -c …`）：只有顶层 [provider.*]，无 [router] 段。
        let raw = r#"
[feishu]
app_id = "x"

[provider.anthropic]
"#;
        let cfg = parse_isolated(raw).expect("provider-only config should parse");
        assert_eq!(cfg.listen, "127.0.0.1:8787");
        assert_eq!(cfg.auth_token.len(), 0);
        assert_eq!(cfg.routes.len(), 0);
        let p = cfg.providers.get("anthropic").expect("anthropic provider");
        assert_eq!(
            p.base_url_anthropic.as_deref(),
            Some("https://api.anthropic.com")
        );
        assert!(p.base_url_openai_chat.is_none());
        assert_eq!(p.api_key_env.as_deref(), Some("ANTHROPIC_API_KEY"));
    }

    #[test]
    fn top_level_provider_table_with_explicit_url_and_plain_key() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        // 顶层 `[provider.*]`：自定义 provider 显式 url + 明文 key；preset
        // 派生条目（deepseek）零配置物化。
        let raw = r#"
[provider.deepseek]

[provider.my-ark]
base_url_anthropic = "https://ark.cn-beijing.volces.com/api/plan"
api_key = "test-ark-key"
"#;
        let cfg = parse_isolated(raw).expect("top-level provider table should parse");
        let ds = cfg.providers.get("deepseek").expect("deepseek provider");
        assert_eq!(
            ds.base_url_anthropic.as_deref(),
            Some("https://api.deepseek.com/anthropic")
        );
        assert_eq!(
            ds.base_url_openai_chat.as_deref(),
            Some("https://api.deepseek.com")
        );
        assert_eq!(ds.api_key_env.as_deref(), Some("DEEPSEEK_API_KEY"));

        let ark = cfg.providers.get("my-ark").expect("custom provider");
        assert_eq!(
            ark.base_url_anthropic.as_deref(),
            Some("https://ark.cn-beijing.volces.com/api/plan")
        );
        assert_eq!(ark.api_key.as_deref(), Some("test-ark-key"));
        assert_eq!(ark.api_key_env, None);
        assert_eq!(ark.preset, None);
    }

    // -------------------- rate_limit --------------------

    #[test]
    fn rate_limit_defaults_to_disabled() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let cfg = parse_isolated(FULL_EXAMPLE).expect("parse");
        assert!(!cfg.rate_limit.enabled(), "缺省必须不限流");
        assert_eq!(cfg.rate_limit.bucket_params(), None);
    }

    #[test]
    fn rate_limit_rpm_parses_and_derives_bucket() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = "sk-test"
[router.rate_limit]
rpm = 60
[provider.anthropic]
api_key = "test-key"
"#;
        let cfg = parse_isolated(raw).expect("parse");
        assert!(cfg.rate_limit.enabled());
        let (cap, refill) = cfg.rate_limit.bucket_params().expect("bucket params");
        assert_eq!(cap, 60);
        assert!(
            (refill - 1.0).abs() < 1e-9,
            "rpm/60 = 1 token/s, got {refill}"
        );
    }

    #[test]
    fn rate_limit_capacity_and_refill_parse() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = "sk-test"
[router.rate_limit]
capacity = 100
refill_per_sec = 5.0
[provider.anthropic]
api_key = "test-key"
"#;
        let cfg = parse_isolated(raw).expect("parse");
        let (cap, refill) = cfg.rate_limit.bucket_params().expect("bucket params");
        assert_eq!(cap, 100);
        assert_eq!(refill, 5.0);
    }

    #[test]
    fn rate_limit_rpm_zero_errors() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = "sk-test"
[router.rate_limit]
rpm = 0
[provider.anthropic]
api_key = "test-key"
"#;
        let err = parse_isolated(raw).expect_err("rpm=0 must error");
        assert!(
            err.to_string().contains("rpm"),
            "error should mention rpm: {err}"
        );
    }

    #[test]
    fn rate_limit_capacity_zero_errors() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = "sk-test"
[router.rate_limit]
capacity = 0
[provider.anthropic]
api_key = "test-key"
"#;
        let err = parse_isolated(raw).expect_err("capacity=0 must error");
        assert!(
            err.to_string().contains("capacity"),
            "error should mention capacity: {err}"
        );
    }

    #[test]
    fn rate_limit_zero_refill_errors() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = "sk-test"
[router.rate_limit]
capacity = 10
refill_per_sec = 0.0
[provider.anthropic]
api_key = "test-key"
"#;
        let err = parse_isolated(raw).expect_err("refill=0 must error");
        assert!(
            err.to_string().contains("refill_per_sec"),
            "error should mention refill_per_sec: {err}"
        );
    }

    // -------------------- auth_token --------------------

    #[test]
    fn auth_token_accepts_single_string_or_array() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let single = r#"
[router]
auth_token = "sk-one"
[provider.anthropic]
api_key = "test-key"
"#;
        let cfg = parse_isolated(single).expect("single auth_token should parse");
        assert_eq!(cfg.auth_token, vec!["sk-one".to_string()]);

        let many = r#"
[router]
auth_token = ["sk-a", "sk-b"]
[provider.anthropic]
api_key = "test-key"
"#;
        let cfg = parse_isolated(many).expect("array auth_token should parse");
        assert_eq!(cfg.auth_token, vec!["sk-a".to_string(), "sk-b".to_string()]);
    }

    #[test]
    fn auth_token_empty_string_errors() {
        let _g = LOCK.lock().unwrap();
        // SAFETY: 本测试文件用 LOCK 串行化所有 env 访问（见 tests 模块注释）。
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
auth_token = ""
[provider.anthropic]
api_key = "test-key"
"#;
        let err = parse_isolated(raw).expect_err("empty auth_token must error");
        assert!(
            err.to_string().contains("auth_token"),
            "error should mention auth_token: {err}"
        );
    }

    /// provider/alias 合并的唯一入口是 core 通道投影：`apply_overlay_value`
    /// （即订阅循环每帧调用的那个函数）。文件读取已随 retire-legacy-state-json
    /// 3.5 退休——这些用例改从该公开 API 驱动同一份 `apply_overlay` 语义。
    #[test]
    fn projection_merges_providers_and_deleted() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }

        // 新语法：顶层 [provider.*]；快照条目走同一个 preset 解析管线。
        let raw = r#"
[provider.anthropic]
[provider.openai]
"#;
        let mut cfg = parse_isolated(raw).expect("parse seed");
        cfg.apply_overlay_value(&serde_json::json!({
            "providers": {
                "deepseek": { "preset": "deepseek", "protocol": "anthropic", "api_key": "sk-ds" },
                "anthropic": { "api_key_env": "ANTHROPIC_API_KEY_V2" }
            },
            "deleted": ["openai"]
        }))
        .expect("project snapshot");

        assert!(
            !cfg.providers.contains_key("openai"),
            "tombstone must remove openai"
        );
        let ds = cfg
            .providers
            .get("deepseek")
            .expect("snapshot added deepseek");
        assert_eq!(
            ds.base_url_anthropic.as_deref(),
            Some("https://api.deepseek.com/anthropic"),
            "preset must fill the anthropic endpoint from the hardcoded table"
        );
        assert_eq!(
            ds.base_url_openai_chat.as_deref(),
            Some("https://api.deepseek.com"),
            "preset must fill the openai endpoint from the hardcoded table"
        );
        assert_eq!(
            ds.api_key.as_deref(),
            Some("sk-ds"),
            "projected api_key must be consumed"
        );
        assert_eq!(
            ds.api_key_env, None,
            "explicit api_key must not get preset env"
        );
        let anth = cfg.providers.get("anthropic").expect("anthropic kept");
        assert_eq!(
            anth.base_url_anthropic.as_deref(),
            Some("https://api.anthropic.com")
        );
        assert!(anth.base_url_openai_chat.is_none());
        assert_eq!(anth.api_key_env.as_deref(), Some("ANTHROPIC_API_KEY_V2"));
    }

    /// 快照带 model_aliases：编译为前置精确 RouteGroup + model_map 插入。
    /// 用 RouteTable::from_config + resolve 验证完整路由语义。
    #[test]
    fn projection_model_aliases_compile_into_routes_and_model_map() {
        use crate::routing::RouteTable;
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[provider.anthropic]
[provider.openai]
"#;
        let mut cfg = parse_isolated(raw).expect("parse seed");
        cfg.apply_overlay_value(&serde_json::json!({
            "providers": {
                "beta": { "preset": "deepseek", "api_key": "sk-b" }
            },
            "model_aliases": {
                "my-claude": { "provider": "beta", "upstream_model": "deepseek-chat" },
                "bare": { "provider": "beta" }
            }
        }))
        .expect("project alias snapshot");

        // 带 upstream_model：resolve 后改写为 upstream；缺省：别名透传。
        let table = RouteTable::from_config(&cfg);
        let d = table
            .resolve(Some("my-claude"), crate::proto::WireProtocol::Anthropic)
            .expect("alias resolves");
        assert_eq!(d.provider, "beta");
        assert_eq!(d.upstream_model.as_deref(), Some("deepseek-chat"));

        let d = table
            .resolve(Some("bare"), crate::proto::WireProtocol::Anthropic)
            .expect("bare alias resolves");
        assert_eq!(d.provider, "beta");
        assert_eq!(
            d.upstream_model.as_deref(),
            Some("bare"),
            "缺省 upstream 透传别名"
        );

        // 别名 RouteGroup 编译进 routes（config routes 已作废，routes 只剩
        // 别名与 debug 注入）；字典序确定性排列。
        assert_eq!(
            cfg.routes
                .iter()
                .map(|r| r.model.as_str())
                .collect::<Vec<_>>(),
            vec!["bare", "my-claude"]
        );
    }

    /// 别名胜过同名 legacy config route：`[router.routes]` 已作废忽略，
    /// alias 保持权威。
    #[test]
    fn projection_alias_beats_same_named_config_route() {
        use crate::routing::RouteTable;
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[provider.anthropic]
[provider.openai]
[router.routes]
m1 = ["anthropic"]
"#;
        let mut cfg = parse_isolated(raw).expect("parse");
        cfg.apply_overlay_value(&serde_json::json!({
            "providers": { "beta": { "preset": "deepseek", "api_key": "sk-b" } },
            "model_aliases": { "m1": { "provider": "beta" } }
        }))
        .expect("project");
        let table = RouteTable::from_config(&cfg);
        let d = table
            .resolve(Some("m1"), crate::proto::WireProtocol::Anthropic)
            .expect("m1 resolves");
        assert_eq!(
            d.provider, "beta",
            "alias stays authoritative over legacy route"
        );
    }

    /// 命名空间仍优先于别名：`beta/m1` 走 beta 的 rest 而非 alias 改写。
    #[test]
    fn projection_namespace_still_beats_alias() {
        use crate::routing::RouteTable;
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[provider.anthropic]
"#;
        let mut cfg = parse_isolated(raw).expect("parse");
        cfg.apply_overlay_value(&serde_json::json!({
            "providers": { "beta": { "preset": "deepseek", "api_key": "sk-b" } },
            "model_aliases": { "m1": { "provider": "beta", "upstream_model": "renamed" } }
        }))
        .expect("project");
        let table = RouteTable::from_config(&cfg);
        let d = table
            .resolve(Some("beta/m1"), crate::proto::WireProtocol::Anthropic)
            .expect("namespace resolves");
        assert_eq!(d.provider, "beta");
        assert_eq!(
            d.upstream_model.as_deref(),
            Some("m1"),
            "namespace rest 不吃 alias 的 model_map 改写"
        );
    }

    /// 引用不存在 provider 的别名 drop + warn，不启动失败。
    #[test]
    fn projection_alias_to_missing_provider_dropped() {
        use crate::routing::RouteTable;
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[provider.anthropic]
"#;
        let mut cfg = parse_isolated(raw).expect("parse");
        cfg.apply_overlay_value(&serde_json::json!({
            "providers": {},
            "model_aliases": { "ghost": { "provider": "nonexistent" } }
        }))
        .expect("坏别名不导致启动失败");
        assert!(
            cfg.routes.iter().all(|r| r.model != "ghost"),
            "坏别名不得编译进 routes"
        );
        let table = RouteTable::from_config(&cfg);
        // ghost 落到 anthropic（唯一 provider 隐式默认）而非 502。
        let d = table
            .resolve(Some("ghost"), crate::proto::WireProtocol::Anthropic)
            .expect("fallback default");
        assert_eq!(d.provider, "anthropic");
    }

    /// retire-legacy-state-json 3.5：`[router] provider_overlay` 已退休——
    /// `[router]` 无 `deny_unknown_fields`，键会被静默吞掉（design D5 的
    /// 「静默失效」陷阱）。这里钉住两件事：① raw 扫描能识别该键（告警依据）；
    /// ② 带该键的 config 仍然解析成功（既有部署不会因升级而无法启动）。
    #[test]
    fn retired_provider_overlay_key_is_warned_and_ignored() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("SEBAS_ROUTER_LISTEN");
        }
        let raw = r#"
[router]
provider_overlay = "/tmp/whatever-providers.json"
[provider.anthropic]
api_key = "test-key"
"#;
        assert!(
            deprecated_provider_overlay_key_hit(raw),
            "raw scan must detect the retired key"
        );
        let cfg = parse_isolated(raw).expect("retired key must not fail parse");
        assert_eq!(cfg.providers.len(), 1);
        // 该键不再产生任何文件读取：不存在的路径也无副作用。
        assert!(cfg.routes.is_empty());
    }

    /// 校验辅助：无效候选（无 preset 无 URL）Err 且错误信息含 provider 名；
    /// 有效 preset 候选解析出 URL；旧统一槽名拒绝；遗留字符串 models 与
    /// 逗号字符串 models 均兼容读取为条目；条目对象携带标记；未知标记拒绝。
    #[test]
    fn validate_provider_entry_rejects_invalid_and_names_provider() {
        let mut bad = serde_json::Map::new();
        bad.insert("name".into(), serde_json::json!("mystery"));
        let err = validate_provider_entry("mystery", &bad).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("mystery"), "错误信息须含 provider 名: {msg}");
        assert!(msg.contains("base_url"), "错误信息须说明缺 URL: {msg}");

        let mut good = serde_json::Map::new();
        good.insert("preset".into(), serde_json::json!("deepseek"));
        let cfg = validate_provider_entry("deepseek", &good).expect("preset 候选有效");
        assert!(cfg.base_url_openai_chat.is_some(), "preset 补全 URL");
        assert_eq!(
            cfg.model_ids(),
            vec!["deepseek-chat", "deepseek-reasoner"],
            "preset models 物化自代码表"
        );

        let mut legacy = serde_json::Map::new();
        legacy.insert("base_url_openai".into(), serde_json::json!("http://x"));
        let err = validate_provider_entry("legacy", &legacy).unwrap_err();
        assert!(
            err.to_string().contains("base_url_openai_chat"),
            "旧统一槽必须显式拒绝: {err}"
        );

        // 遗留字符串数组（task 1.1）：读取无错、归一化为仅 text 条目。
        let mut legacy_models = serde_json::Map::new();
        legacy_models.insert("base_url_anthropic".into(), serde_json::json!("https://x"));
        legacy_models.insert("models".into(), serde_json::json!(["m1", "m2"]));
        let cfg = validate_provider_entry("lm", &legacy_models).expect("legacy list reads");
        assert_eq!(cfg.model_ids(), vec!["m1", "m2"]);
        assert!(cfg.models.iter().all(|m| m.tags.is_empty()));

        // 逗号分隔字符串（/provider 卡片提交形态）同样兼容。
        let mut comma = serde_json::Map::new();
        comma.insert("base_url_anthropic".into(), serde_json::json!("https://x"));
        comma.insert("models".into(), serde_json::json!("m1, m2"));
        let cfg = validate_provider_entry("cm", &comma).expect("comma list reads");
        assert_eq!(cfg.model_ids(), vec!["m1", "m2"]);

        // 条目对象数组：id + 能力标记原样保留。
        let mut entries = serde_json::Map::new();
        entries.insert("base_url_anthropic".into(), serde_json::json!("https://x"));
        entries.insert(
            "models".into(),
            serde_json::json!([{"id": "m1", "tags": ["vision"]}, {"id": "m2"}]),
        );
        let cfg = validate_provider_entry("em", &entries).expect("entry objects read");
        assert_eq!(cfg.models[0].id, "m1");
        assert_eq!(
            cfg.models[0].tags,
            vec![crate::models::ModelCapability::Vision]
        );
        assert_eq!(cfg.models[1].tags, Vec::new());

        // 未知能力标记 → 显式拒绝（task 1.4），错误含 provider 名与原词。
        let mut unknown = serde_json::Map::new();
        unknown.insert("base_url_anthropic".into(), serde_json::json!("https://x"));
        unknown.insert(
            "models".into(),
            serde_json::json!([{"id": "m1", "tags": ["telepathy"]}]),
        );
        let err = validate_provider_entry("um", &unknown).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("um") && msg.contains("telepathy"), "{msg}");
    }
}
