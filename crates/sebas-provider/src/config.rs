//! provider 定义与内置 preset 表（原 `sebas-router::config` 的 provider 部分）。
//!
//! 顶层 `[provider.<name>]` 是 provider 定义的唯一写法：名称即 preset（或显式
//! `preset = \"...\"` 别名）。preset 数据跟随代码表——base_url 三槽位
//! （anthropic / openai_chat / openai_responses）与缺省模型目录在 resolve 期物化，
//! preset 派生条目显式写这些字段即配置错误。用户仅拥有 api_key / api_key_env /
//! default_model / protocol。统一槽 `base_url_openai` 已移除（未发布，不留别名），
//! 出现即拒绝。
//!
//! router 的运行配置（listen / 鉴权 / 限流 / 用量库）不在这里：留在 `sebas-router`。

use serde::Deserialize;
use std::collections::HashMap;

use crate::proto::WireProtocol;

/// provider 定义解析错误。消息与原 `RouterError::Config` 的载荷逐字一致
/// （router 侧映射回 `RouterError::Config`，行为与错误文案不变）。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(pub String);

pub type Result<T> = std::result::Result<T, ConfigError>;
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

/// TOML 原始形态的 provider 段：字段全 Option，preset 物化后收敛成
/// 对外 `ProviderConfig`（preset 派生禁写 url；自定义至少一槽）。
/// `base_url_openai` 统一槽已移除，字段保留仅为显式拒绝（见 resolve）。
/// `models` 条目经 `ModelEntry` 的兼容反序列化：裸字符串（旧写法）与
/// `{id, tags}` 表（新写法）都接受。
#[derive(Deserialize)]
pub struct RawProviderConfig {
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

pub fn find_preset(name: &str) -> Option<&'static ProviderPreset> {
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
pub fn resolve_providers(
    raw: HashMap<String, RawProviderConfig>,
) -> Result<HashMap<String, ProviderConfig>> {
    let mut out = HashMap::with_capacity(raw.len());
    for (name, r) in raw {
        if r.base_url_openai.is_some() {
            return Err(ConfigError(format!(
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
                            return Err(ConfigError(format!(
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
                        return Err(ConfigError(format!(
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
        return Err(ConfigError(format!(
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
        .ok_or_else(|| ConfigError(format!("provider.{name}: 解析结果丢失")))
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
    let entries: Vec<crate::models::ModelEntry> =
        match item.get("models") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(arr)) => {
                let mut out = Vec::with_capacity(arr.len());
                for el in arr {
                    out.push(serde_json::from_value(el.clone()).map_err(|e| {
                        ConfigError(format!("provider.{name}: models 条目非法: {e}"))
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
                return Err(ConfigError(format!(
                    "provider.{name}: models 必须是条目数组或逗号分隔字符串"
                )));
            }
        };
    Ok(entries)
}

/// 顶层 `[provider.*]` 的只读视图：**不**消费 `[router]` 段，也不应用任何
/// router 运行参数（listen / 鉴权 / 限流）。root 进程与 webui 的 provider
/// 静态信息经此入口取得，无须构造 router 配置。
#[derive(Deserialize)]
struct ProviderFile {
    #[serde(default)]
    provider: HashMap<String, RawProviderConfig>,
}

/// 只解析顶层 `[provider.*]` 种子，不应用 router 运行参数。
///
/// lean-workbench-phase1 D5：root 进程不再持有 router 配置（`router` provider
/// 模式已退役），但 `/provider` 表单种子与 webui 的 provider 静态信息仍来自
/// config.toml 的顶层 provider 表。这个入口把「provider 种子」与「router 运行
/// 配置」切开，root 无须 `RouterConfig::parse`。
pub fn parse_provider_seeds(raw: &str) -> Result<HashMap<String, ProviderConfig>> {
    let file: ProviderFile =
        toml::from_str(raw).map_err(|e| ConfigError(format!("toml parse: {e}")))?;
    resolve_providers(file.provider)
}
