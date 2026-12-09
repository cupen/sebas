//! Route handlers: pure helpers for the JSON API + the router BFF proxies.

use crate::models::{SessionRow, SessionStatus};
use crate::server::WebUiState;
use axum::extract::{Path, State};
use axum::response::IntoResponse;
use sebas_channels::key::ChannelKey;
use sebas_dispatch::SessionInfo;
// （revamp-provider-editor 1.1）PUT merge 与域层写入校验共用同一份字段清单。
use sebas_dispatch::state_store::PROVIDER_ITEM_KNOWN_FIELDS;
use sebas_domain::session::SessionPhase;

// ---- Helper functions ----

/// Build `SessionRow`s from backend session info, returning counts. Marks
/// each row with `is_active` so the client can render the active indicator.
pub(crate) fn build_session_rows(
    infos: &[SessionInfo],
    focused: Option<&ChannelKey>,
) -> (Vec<SessionRow>, usize, usize, usize) {
    let mut active = 0usize;
    let mut dormant = 0usize;
    let mut spawning = 0usize;

    let mut rows: Vec<SessionRow> = infos
        .iter()
        .map(|info| {
            // add-domain-layer 3.4：行字段全部经唯一 From 转换产出，不再
            // 手写逐字段罗列；这里只补调用方上下文（计数桶 + 聚焦态）。
            let mut row = SessionRow::from(info);
            // （type-session-vocabularies 2.5）计数桶按**类型化相位**分类，不再拿
            // 派生出来的 raw status 词做字面量比较：新增相位必须在这里表态，而不是
            // 静默落进 `_`。桶语义与 `SessionRow::from` 的 raw 词表逐字一致
            // （active→active、dormant→dormant，其余含 spawning/spawn-failed→spawning）。
            match info.status {
                SessionPhase::Active => active += 1,
                SessionPhase::Dormant => dormant += 1,
                // （session-parallel-liveness-and-unread-polish 1.3）spawn-failed
                // 计数桶沿用 spawning（DashboardData 形状不变）。
                _ => spawning += 1,
            }
            row.is_active = focused
                .map(|a| a.channel.as_str() == info.channel && a.reference == info.key)
                .unwrap_or(false);
            row
        })
        .collect();

    // Sort: focused first, then by most-recent activity. Activity compares
    // the underlying unix timestamps — the rendered relative-time string is
    // for humans, and text-comparing "20694d ago" > "0s ago" inverted the
    // intended order.
    rows.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| b.last_active_unix.cmp(&a.last_active_unix))
    });
    (rows, active, dormant, spawning)
}

/// Compact summary used by the dashboard's focused-session banner.
///
/// fix-webui-streaming-liveness 3.1（D3，BREAKING）：**不再内嵌**聚焦会话的
/// transcript（`entries` 键移除）——正文一律走 `/api/sessions/{key}
/// ?entries_after=<cursor>` detail 游标路径。此前 summary 随聚焦会话体积线性
/// 膨胀（实测 2.8MB/1074 条），是「每帧全量 refetch」放大回路的载荷大头；
/// 拆分后单响应回到 KB 级。会话元信息（状态/模型/pending/段计数等）原样保留。
pub(crate) fn session_summary(info: &SessionInfo) -> serde_json::Value {
    let derived = SessionStatus::derive(&info.status, info.phase.as_ref())
        // （review 3c 补口）泊车维度本地/远端合并（与会话行投影同一规则）。
        .with_parked_approvals(match info.remote.as_ref() {
            Some(r) => r.parked_approvals,
            None => info.parked_approvals,
        });
    let mut summary = serde_json::json!({
        "channel": info.channel,
        "reference": info.key,
        "session_id": info.session_id,
        "status": info.status,
        "status_label": derived.label(),
        "status_slug": derived.slug(),
        "status_glyph": derived.glyph(),
        "encoded_key": encode_channel_key(&info.channel, &info.key),
        "current_model": info.current_model,
        "available_models": info.available_models,
        "agent_kind": info.agent_kind,
        // 绑定项目的稳定 id（workbench-agent-wire-fix 2.5）；null = inbox。
        // 8.1：按 `(节点, 路径)` 派生——远端会话不属于本机同路径项目。
        "project_id": crate::projects::project_id_for_session(info),
        // 8.2/8.3/8.4/8.5：节点/状态/成因/mode/悬空审批整块透传（null = 本机）。
        "remote": info.remote,
        // workbench-turn-queue 6.1：聚焦会话的待生效提交全量视图（投递序）。
        "pending": serde_json::to_value(&info.pending).unwrap_or_default(),
        // rail-declutter-unread：聚焦会话的段计数（transcript 标记已读时
        // 推进浏览器读锚用，保证 seam 与徽标一致）。
        "msg_count": info.msg_count,
        // （add-webui-round7-gaps 1.1）会话累计 token 用量（引擎快照透传）；
        // null = 引擎尚无 usage 事件（通用 ACP 无 token 上报——前端如实标
        // 「未上报」，不以 0 冒充）。
        "usage": info.usage,
    });
    // （session-slash-commands 2.2）聚焦会话的命令表（composer 面板数据源）。
    // 空表不插键——旧前端看到的 summary 形状不变（新 core + 旧前端兼容）。
    if !info.available_commands.is_empty() {
        summary["available_commands"] =
            serde_json::to_value(&info.available_commands).unwrap_or_default();
    }
    // fix-pending-queue-liveness 2.3：回合占用事实（只在 true 时插键——键
    // 缺省 = 前端回退 status_slug 判定；false 上 wire 会破坏旧 core 组合的
    // 回退语义，working 相位在旧 core 下无键可读）。
    if info.turn_engaged {
        summary["turn_engaged"] = serde_json::Value::Bool(true);
    }
    summary
}

// 会话键编解码唯一实现在 `sebas_channels::key`（add-domain-layer 2.2/2.3）；
// 既有调用点（`crate::routes::*`）经原位再导出零改动。
pub(crate) use sebas_channels::key::{decode_session_key, encode_channel_key, encode_session_key};

/// Format a unix timestamp as a relative time string.
pub(crate) fn format_relative_time(unix_ts: i64) -> String {
    let diff = chrono::Utc::now().timestamp() - unix_ts;
    if diff < 60 {
        format!("{diff}s ago")
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86400)
    }
}

/// Format a Duration as a human-readable string.
pub(crate) fn format_uptime(d: std::time::Duration) -> String {
    let secs = d.as_secs();
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

// ---- router BFF 路由（make-core-own-provider-data 3.2）：provider 管理
// ---- 面改由 core 状态库承载，不再代理 router 进程。路径名与鉴权姿态不变。
//
// 数据面：读 = `backend.state_snapshot(domain)`，写 =
// `backend.state_mutate(domain, payload)`（detached 形态经 core session
// channel，内嵌形态直连引擎——同一 seam）。core 不可达时读 503、写 503，
// 绝不回退陈快照（design D2 consequence）。
//
// mutation 状态码契约（把 core 的 rejection cause 映射回 HTTP 语义）：
// - cause 含域 op 前缀（`put:` / `delete:` / `save:` / `set_defaults` /
//   `clear_defaults` / `providers: ` / `aliases: `）→ 业务拒绝：
//   含「不存在」→ 404，含「已存在」→ 409，其余 → 400；
// - 其余（socket not found / 连接失败 / state store 不可用 …）→ 503。

/// 拉取 providers 域快照；不可达（None）或快照自带 error（引擎降级）→ None。
/// 调用方对 None 如实 503，绝不拿陈数据充数。
async fn providers_snapshot(state: &WebUiState) -> Option<serde_json::Value> {
    let v = state.backend.state_snapshot("providers").await?;
    if v.get("error").is_some() {
        return None;
    }
    Some(v)
}

/// 单个 provider 条目 → admin 列表行（对外形状与旧 router `/admin/providers`
/// 一致：name + preset + 三槽位 + api_key_env + api_key_configured + models）。
/// preset 派生条目的槽位/models 从代码表物化（preset 数据跟随代码）；密钥
/// 永不出现在响应里，只给 `api_key_configured` 布尔。
fn admin_provider_row(
    name: &str,
    item: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let preset_name = item
        .get("preset")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let preset = preset_name.as_deref().and_then(|pn| {
        sebas_provider::config::presets()
            .iter()
            .find(|p| p.name == pn)
    });
    let from_item_or_preset = |key: &str, preset_v: Option<&str>| -> serde_json::Value {
        match item
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| preset_v.map(str::to_string))
        {
            Some(v) => serde_json::Value::String(v),
            None => serde_json::Value::Null,
        }
    };
    // models：条目自带优先，否则 preset 代码表。形状是条目列表（id +
    // 能力标记；redesign-provider-models-settings）：条目对象原样读，遗留
    // 裸字符串 / 逗号分隔字符串归一化为仅隐含 text 的条目。
    let models = item
        .get("models")
        .and_then(models_value_to_entries)
        .filter(|list| !list.is_empty())
        .or_else(|| {
            preset.map(|p| {
                p.models
                    .iter()
                    .map(sebas_provider::config::PresetModel::to_entry)
                    .collect::<Vec<_>>()
            })
        })
        .unwrap_or_default();
    // api_key_configured：条目明文 key，或 env 名（条目 api_key_env → preset
    // 默认名）在**本进程**有值。与 spawn 侧密钥解析同一优先级。
    let env_name = item
        .get("api_key_env")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| preset.map(|p| p.api_key_env.to_string()));
    let has_plain = item
        .get("api_key")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|k| !k.is_empty());
    let env_set = env_name
        .as_deref()
        .map(std::env::var)
        .is_some_and(|v| v.is_ok_and(|val| !val.is_empty()));
    serde_json::json!({
        "name": name,
        "preset": preset_name,
        "base_url_anthropic": from_item_or_preset(
            "base_url_anthropic",
            preset.and_then(|p| p.base_url_anthropic),
        ),
        "base_url_openai_chat": from_item_or_preset(
            "base_url_openai_chat",
            preset.and_then(|p| p.base_url_openai_chat),
        ),
        "base_url_openai_responses": from_item_or_preset(
            "base_url_openai_responses",
            preset.and_then(|p| p.base_url_openai_responses),
        ),
        "api_key_env": env_name,
        "api_key_configured": has_plain || env_set,
        "models": models,
        // add-fetch-models：条目上可编辑字段的回填视图——挑选抓取结果的
        // 「普通编辑」PUT 需要完整字段集，否则整体替换会静默丢字段。
        "default_model": item
            .get("default_model")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| serde_json::Value::String(s.to_string()))
            .unwrap_or(serde_json::Value::Null),
        "protocol": item
            .get("protocol")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| serde_json::Value::String(s.to_string()))
            .unwrap_or(serde_json::Value::Null),
        // redesign-provider-models-settings 3.2：模型改名映射在编辑器
        // Advanced 折叠区编辑——投影回传供编辑回填（put 整体替换，回填
        // 防静默丢字段）。
        "model_map": item
            .get("model_map")
            .and_then(serde_json::Value::as_object)
            .filter(|m| !m.is_empty())
            .map(|m| serde_json::Value::Object(m.clone()))
            .unwrap_or(serde_json::Value::Null),
    })
}

/// GET /api/providers：provider 列表（core 状态库快照投影，管理页
/// 数据源）。墓碑不出现；core 不可达 → 503。
/// （fix-webui-qa-findings M7）响应扩展 `config_providers` 段：config.toml
/// 的 `[provider.*]` 种子行随响应可见（本页只读，`source: "config"` 标注）
/// ——两来源一页可读，config 行 governing 行为时不再「静默隐身」。
pub async fn providers_list(State(state): State<WebUiState>) -> axum::response::Response {
    let Some(snapshot) = providers_snapshot(&state).await else {
        return err_503_core_unreachable();
    };
    let providers = snapshot
        .get("providers")
        .and_then(serde_json::Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(name, item)| (name.clone(), item.as_object().cloned().unwrap_or_default()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let deleted: Vec<String> = snapshot
        .get("deleted")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let out: Vec<serde_json::Value> = providers
        .iter()
        .filter(|(name, _)| !deleted.contains(name))
        .map(|(name, item)| admin_provider_row(name, item))
        .collect();
    // （fix-webui-qa-findings M7）config 种子行：来自装配时注入的
    // RouterInfo.providers（config.toml `[provider.*]` 的读面）。store 行与
    // config 行同名时 store 赢（store 是运行时权威），config 段照列并以
    // `also_in_store` 如实标注。本页对 config 行只读——编辑引导由前端呈现。
    let config_providers: Vec<serde_json::Value> = state
        .router
        .providers
        .iter()
        .map(|p| {
            serde_json::json!({
                "name": p.name,
                "preset": p.preset,
                "base_url_anthropic": p.base_url_anthropic,
                "base_url_openai_chat": p.base_url_openai_chat,
                "base_url_openai_responses": p.base_url_openai_responses,
                "source": "config",
                "editable": false,
                "also_in_store": out.iter().any(|row| row.get("name").and_then(serde_json::Value::as_str) == Some(p.name.as_str())),
            })
        })
        .collect();
    // （fix-webui-qa-round8 6.1，router-model-aliases「模型别名管理有 WebUI
    // 入口」）别名清单随 providers 读面一并下发（快照的 `model_aliases` 段
    // 原样透传；空/缺省 = 空表）——别名分区不另造读 API，写面走既有
    // POST/PUT/DELETE /api/model-aliases。
    let model_aliases = snapshot
        .get("model_aliases")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    axum::Json(serde_json::json!({
        "providers": out,
        "config_providers": config_providers,
        "model_aliases": model_aliases,
    }))
    .into_response()
}

/// GET /api/provider-defaults：默认 provider/model 预选数据（workbench-
/// conversation-view 4.1）。路径名保留（路由面稳定），数据面随 make-core-own-
/// provider-data 的契约走：router 的 `/admin/defaults` 已是 404 下线面，
/// defaults 真源在 core 状态库（providers 域快照的 `default_selection` 段，
/// 沿 providers_snapshot 同一 seam 读）。未设置 → 双 null（语义照旧）；
/// core 不可达 → 503（不回退陈快照、不伪造默认值）。
pub async fn provider_defaults(State(state): State<WebUiState>) -> axum::response::Response {
    let Some(snapshot) = providers_snapshot(&state).await else {
        return err_503_core_unreachable();
    };
    let selection = snapshot.get("default_selection");
    let non_empty = |v: Option<&serde_json::Value>| -> Option<String> {
        v.and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let provider = non_empty(selection.and_then(|s| s.get("provider")));
    let model = non_empty(selection.and_then(|s| s.get("model")));
    axum::Json(serde_json::json!({
        "default_provider": provider,
        "default_model": model,
    }))
    .into_response()
}

/// UI fake 入口门（fake-provider-upstream「UI fake provider entry is gated by
/// build or environment」）：debug 构建，或进程环境
/// `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1`。门只作用于 settings UI 的渲染面——
/// provider store 仍接受任何客户端写入的 `protocol = "fake"` 行，内核照常
/// 解析（下游前端按本标志决定是否渲染开关）。
pub fn fake_entry_enabled() -> bool {
    fake_entry_enabled_with(
        cfg!(debug_assertions),
        std::env::var("SEBAS_WEBUI_ALLOW_FAKE_PROVIDER")
            .ok()
            .as_deref(),
    )
}

/// 门判定的纯函数（三态可测：debug 构建为真、release 无 env 为假、release
/// 带 `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1` 为真）。
fn fake_entry_enabled_with(debug: bool, env_value: Option<&str>) -> bool {
    debug || env_value.is_some_and(|v| v.trim() == "1")
}

/// preset 的 `api_key_env` 是否已在进程环境中就绪（纯函数，注入 lookup 便于
/// 测三态）。空/缺失名、空值 → false。
fn preset_env_set(name: &str, lookup: impl Fn(&str) -> Option<String>) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    lookup(name).is_some_and(|v| !v.trim().is_empty())
}

/// 给 preset 表每个条目注入 `api_key_env_set`（编辑器的「环境里已有 key」提示）；
/// 条目缺少 `api_key_env` 或值非字符串按未设置处理。
fn insert_preset_env_flags(presets: &mut [serde_json::Value]) {
    for entry in presets.iter_mut() {
        let name = entry
            .get("api_key_env")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let set = preset_env_set(name, |n| std::env::var(n).ok());
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("api_key_env_set".into(), serde_json::Value::Bool(set));
        }
    }
}

/// GET /api/provider-presets：内置 preset 表只读视图（seam 直出代码表；detached
/// 形态经 core channel 的 presets 域，同一形状）。core 不可达 → 503（表本身
/// 是代码数据，但 preserve「真源可达才服务」的读姿态——快照 seam 同时是
/// core 可达性探测）。响应追加 `fake_entry_enabled`（3.1）：settings 编辑器的
/// fake 开关按它渲染；且每个 preset 条目追加 `api_key_env_set`（3.2）：
/// 该 preset 的 env 名在当前进程环境中是否就绪。
pub async fn provider_presets(State(state): State<WebUiState>) -> axum::response::Response {
    match state.backend.state_snapshot("presets").await {
        Some(mut v) if v.get("error").is_none() => {
            if let Some(obj) = v.as_object_mut() {
                obj.insert(
                    "fake_entry_enabled".into(),
                    serde_json::Value::Bool(fake_entry_enabled()),
                );
            }
            if let Some(presets) = v
                .get_mut("presets")
                .and_then(serde_json::Value::as_array_mut)
            {
                insert_preset_env_flags(presets);
            }
            axum::Json(v).into_response()
        }
        _ => err_503_core_unreachable(),
    }
}

/// 把 core 的 mutation 结果映射成 HTTP 响应。`ok_body` 在成功时返回
/// (status, body)；业务拒绝按 cause 映射 400/404/409；传输类失败 → 503。
fn map_mutation_result(
    result: Result<(), String>,
    ok: impl FnOnce() -> (axum::http::StatusCode, serde_json::Value),
) -> axum::response::Response {
    match result {
        Ok(()) => {
            let (status, body) = ok();
            (status, axum::Json(body)).into_response()
        }
        Err(cause) => map_mutation_error(&cause).into_response(),
    }
}

/// rejection cause → HTTP 状态（见模块头注释的状态码契约）。先判
/// 「不存在 / 已存在」（core delete 类拒绝的 cause 不带 op 前缀），再判
/// op 前缀（业务校验拒绝），都不中 = 传输类失败 → 503。
fn map_mutation_error(cause: &str) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    if cause.contains("不存在") {
        return not_found(cause);
    }
    if cause.contains("已存在") {
        return (
            axum::http::StatusCode::CONFLICT,
            axum::Json(serde_json::json!({"error": cause})),
        );
    }
    let business = [
        "put:",
        "delete:",
        "save:",
        "set_defaults",
        "clear_defaults",
        "providers: ",
        "aliases: ",
    ]
    .iter()
    .any(|prefix| cause.contains(prefix));
    if business {
        return bad_request(cause);
    }
    // 传输类失败：core 不可达。诚实 503，不伪装、不回退。
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({"error": cause})),
    )
}

fn bad_request(cause: &str) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    (
        axum::http::StatusCode::BAD_REQUEST,
        axum::Json(serde_json::json!({"error": cause})),
    )
}

fn not_found(cause: &str) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    (
        axum::http::StatusCode::NOT_FOUND,
        axum::Json(serde_json::json!({"error": cause})),
    )
}

/// core 不可达的统一 503（读路径）。
pub(crate) fn err_503_core_unreachable() -> axum::response::Response {
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({"error": "core 状态库不可达：provider 数据真源离线，拒绝返回可能过期的快照"})),
    )
        .into_response()
}

/// 统一 409（重名；store 快照预检）。
fn conflict(msg: impl Into<String>) -> axum::response::Response {
    (
        axum::http::StatusCode::CONFLICT,
        axum::Json(serde_json::json!({"error": msg.into()})),
    )
        .into_response()
}

/// 快照里 store 段的 provider 条目（幂等取 Map）。
fn stored_providers(snapshot: &serde_json::Value) -> &serde_json::Map<String, serde_json::Value> {
    static EMPTY: std::sync::OnceLock<serde_json::Map<String, serde_json::Value>> =
        std::sync::OnceLock::new();
    snapshot
        .get("providers")
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| EMPTY.get_or_init(Default::default))
}

/// 条目 `models` 值 → 条目列表（admin 行投影的兼容读取）。条目对象原样
/// 保留（id + 能力标记）；遗留裸字符串 → 仅隐含 text 的条目；逗号分隔
/// 字符串 → 逐段成条目。元素非法（未知能力标记等）→ None（整段按「条目
/// 未自带目录」处理，回落 preset 代码表——display 投影不因脏数据 500）。
fn models_value_to_entries(v: &serde_json::Value) -> Option<Vec<sebas_provider::models::ModelEntry>> {
    use sebas_provider::models::ModelEntry;
    match v {
        serde_json::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for el in arr {
                out.push(serde_json::from_value::<ModelEntry>(el.clone()).ok()?);
            }
            Some(out)
        }
        serde_json::Value::String(s) => Some(
            s.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ModelEntry::text_only)
                .collect(),
        ),
        _ => None,
    }
}

pub async fn provider_create(
    State(state): State<WebUiState>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    let Some(snapshot) = providers_snapshot(&state).await else {
        return err_503_core_unreachable();
    };
    let Some(name) = body
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return bad_request("缺少 name 字段").into_response();
    };
    // 重名检查以 store 为准（旧语义：409）。
    if stored_providers(&snapshot).contains_key(&name) {
        return conflict(format!("provider '{name}' 已存在"));
    }
    let item = body;
    map_mutation_result(
        state
            .backend
            .state_mutate(
                "providers",
                serde_json::json!({"op": "put", "name": name, "item": item}),
            )
            .await,
        || {
            (
                axum::http::StatusCode::CREATED,
                serde_json::json!({"created": name}),
            )
        },
    )
}

/// PUT 载荷 → 合并后的 mutation item（revamp-provider-editor 1.1；
/// provider-management「Editing preserves fields the editor does not expose」）。
///
/// 以 store 旧条目为基底，套用请求体里**出现**的键：
/// - 缺省键保留旧值（编辑器不暴露的字段——`base_url_openai_*`、
///   `model_map`、`protocol`、模型目录——因此不会被一次保存抹掉）；
/// - 显式 `null` 或空串清除该键；`models: []` 是合法空目录，原样保留；
/// - `api_key` 例外：缺省或空串保留旧值，仅 `null` 移除；
/// - 未知键原样透传给域层（`validate_and_normalize_provider_item` 负责
///   400 拒绝，与 create 同口径——不在这里静默吞掉）。
fn merge_provider_item(
    stored: &serde_json::Map<String, serde_json::Value>,
    body: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let body_obj = body
        .as_object()
        .ok_or_else(|| "put: provider 载荷必须是对象".to_string())?;
    let mut merged = stored.clone();
    for (key, submitted) in body_obj {
        if !PROVIDER_ITEM_KNOWN_FIELDS.contains(&key.as_str()) {
            merged.insert(key.clone(), submitted.clone());
            continue;
        }
        if key == "api_key" {
            match submitted {
                // 仅显式 null 清除已存 key。
                serde_json::Value::Null => {
                    merged.remove("api_key");
                }
                // 空串 = 编辑器未回显密钥框的保存 → 保留旧值。
                serde_json::Value::String(s) if s.is_empty() => {}
                value => {
                    merged.insert(key.clone(), value.clone());
                }
            }
            continue;
        }
        let clears = submitted.is_null() || submitted.as_str() == Some("");
        if clears {
            merged.remove(key);
        } else {
            merged.insert(key.clone(), submitted.clone());
        }
    }
    Ok(serde_json::Value::Object(merged))
}

pub async fn provider_update(
    State(state): State<WebUiState>,
    Path(name): Path<String>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    let Some(snapshot) = providers_snapshot(&state).await else {
        return err_503_core_unreachable();
    };
    // 未知 provider → 404（不静默 upsert）。存在性以 store 为准：config 种子
    // provider 不经 WebUI 管理（真源只有 store）。
    if !stored_providers(&snapshot).contains_key(&name) {
        return not_found(&format!(
            "provider '{name}' 不存在（store 无此条目；config 种子 provider 不经 WebUI 管理）"
        ))
        .into_response();
    }
    // （revamp-provider-editor 1.1）部分更新：store 旧条目为基底，只套用请求
    // 出现的键（缺省保留 / null 与空串清除 / api_key 空串保留）。不再整体
    // 替换——编辑器不暴露的字段（OpenAI 两槽、model_map、模型目录）因此不会
    // 被一次保存静默抹掉。
    let stored = stored_providers(&snapshot)
        .get(&name)
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    let item = match merge_provider_item(&stored, body) {
        Ok(item) => item,
        Err(cause) => return bad_request(&cause).into_response(),
    };
    map_mutation_result(
        state
            .backend
            .state_mutate(
                "providers",
                serde_json::json!({"op": "put", "name": name, "item": item}),
            )
            .await,
        || {
            (
                axum::http::StatusCode::OK,
                serde_json::json!({"updated": name}),
            )
        },
    )
}

pub async fn provider_delete(
    State(state): State<WebUiState>,
    Path(name): Path<String>,
) -> axum::response::Response {
    if providers_snapshot(&state).await.is_none() {
        return err_503_core_unreachable();
    }
    map_mutation_result(
        state
            .backend
            .state_mutate(
                "providers",
                serde_json::json!({"op": "delete", "name": name}),
            )
            .await,
        || {
            (
                axum::http::StatusCode::OK,
                serde_json::json!({"deleted": name}),
            )
        },
    )
}

/// POST /api/providers/{name}/probe：上游 model 列表抓取（add-fetch-models）。
/// 由 core 的 providers 域抓取 op 承载（seam 直调内嵌引擎，detached 形态经
/// core channel 同一 op）。**只读**：抓取不改 provider 任何字段、不持久化；
/// 选中某个 id 是后续的普通编辑（PUT）。响应只含 id 列表，绝无 key 材料。
pub async fn provider_probe(
    State(state): State<WebUiState>,
    Path(name): Path<String>,
) -> axum::response::Response {
    match state.backend.fetch_provider_models(&name).await {
        Ok(models) => {
            axum::Json(serde_json::json!({ "provider": name, "models": models })).into_response()
        }
        // rejection cause 契约（providers_fetch_models）：`fetch_models: ` 前缀
        // = core 的业务级拒绝——不存在 → 404，未配置 base url → 400，上游失败
        // → 502（坏网关，如实）；其余（store 未初始化 / 通道不可达）→ 503。
        Err(cause) => {
            let sanitized = cause
                .strip_prefix("state mutation rejected: ")
                .unwrap_or(&cause);
            if sanitized.contains("state store 未初始化")
                || sanitized.contains("core 不可达")
                || sanitized.contains("core providers 域未由此后端承载")
            {
                return err_503_core_unreachable();
            }
            if sanitized.contains("不存在") {
                return not_found(sanitized).into_response();
            }
            if sanitized.contains("未配置任何 base URL") {
                return bad_request(sanitized).into_response();
            }
            if sanitized.starts_with("fetch_models:") {
                return (
                    axum::http::StatusCode::BAD_GATEWAY,
                    axum::Json(serde_json::json!({"error": sanitized})),
                )
                    .into_response();
            }
            (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({"error": sanitized})),
            )
                .into_response()
        }
    }
}

/// 草稿探测的密钥解析（revamp-provider-editor 2.2，安全修复）。只认请求体
/// 明文 `api_key`（trim 后非空）；`api_key_env` 一律忽略——该字段不得触发
/// 任何进程环境读取（否则未入库草稿可借 `base_url` 把任意环境变量当凭据
/// 外发）。无明文 key → `None`（上游请求不带 Authorization 头，由
/// `fetch_models` 承担）。
fn draft_probe_key(body: &serde_json::Value) -> Option<String> {
    body.get("api_key")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// POST /api/providers/probe-draft：草稿探测（revamp-provider-editor 2.1）。
///
/// 请求体 `{base_url, api_key?, protocol?}`；`base_url` 是编辑器的单个
/// Anthropic 端点，按 `base_url_anthropic` 槽位解析为 `{base_url}/v1/models`
/// （复用 `sebas_provider::probe`，不复制协议形状）。允许“未入库”的草稿在
/// 保存前试探上游。`api_key` 是唯一凭据来源（明文，trim 后非空才发出）；
/// 旧客户端可能仍提交 `api_key_env`，该字段被静默忽略——绝不以它解析进程
/// 环境（见 `draft_probe_key`）。
///
/// **只读**：不落库、不经 `state_mutate`（连 store 都不读——draft 端点与凭据
/// 全在请求体里）。响应只含 `{models}`；失败回净化原因（`fetch_models` 的
/// 错误只含类别/状态码，绝无 key 材料与上游 body）。
pub async fn provider_probe_draft(
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    // `protocol = "fake"` 的草稿没有上游：场景清单、零网络、零凭据。
    if body
        .get("protocol")
        .and_then(serde_json::Value::as_str)
        .is_some_and(sebas_provider::inprocess::is_fake_protocol)
    {
        return axum::Json(serde_json::json!({
            "models": sebas_provider::inprocess::scenario_model_ids(),
        }))
        .into_response();
    }
    let base_url = body
        .get("base_url")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(base_url) = base_url else {
        return bad_request("草稿探测需要一个可用的 base_url").into_response();
    };
    let Some((url, _kind)) = sebas_provider::probe::resolve_fetch_url(None, None, Some(base_url))
    else {
        return bad_request("草稿探测需要一个可用的 base_url").into_response();
    };
    let key = draft_probe_key(&body);
    match sebas_provider::probe::fetch_models(
        &sebas_provider::probe::fetch_client(),
        &url,
        key.as_deref(),
    )
    .await
    {
        Ok(models) => axum::Json(serde_json::json!({ "models": models })).into_response(),
        // 上游失败 = 坏网关（与编辑态 probe 同口径）；原因已脱敏。
        Err(cause) => (
            axum::http::StatusCode::BAD_GATEWAY,
            axum::Json(serde_json::json!({"error": format!("草稿探测失败: {cause}")})),
        )
            .into_response(),
    }
}

/// router mutation 守卫（Task 6.3，语义与 admin_mutation_guard 一致但
/// 不依赖 AdminState）：POST-only（405）+ loopback origin 检查（403）。
pub async fn provider_mutation_guard(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::Method;
    // 只放行变更语义（POST/PUT/DELETE）；GET/HEAD 等读方法 405。
    if !matches!(req.method(), &Method::POST | &Method::PUT | &Method::DELETE) {
        return (axum::http::StatusCode::METHOD_NOT_ALLOWED, "mutation only").into_response();
    }
    let origin_ok = req
        .headers()
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(|o| {
            o.is_empty()
                || o.strip_prefix("http://")
                    .map(|rest| {
                        let host = rest.split(':').next().unwrap_or(rest);
                        host == "127.0.0.1" || host == "localhost" || host == "::1"
                    })
                    .unwrap_or(false)
        })
        .unwrap_or(true); // 无 origin（CLI/curl）放行——router 侧另有 bearer 鉴权
    if !origin_ok {
        return (axum::http::StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    next.run(req).await
}

// ---- agent 管理面（add-agent-settings-and-session-titles 4.1）----
//
// 数据面与 provider 管理同一 seam：读 = `backend.state_snapshot("agents")`，
// 写 = `backend.state_mutate("agents", payload)`；错误映射复用
// `map_mutation_error`（不存在 → 404、已存在 → 409、业务校验 → 400、传输类
// → 503）。catalog 的 `GET /api/agents` 是 driver-free 的（api::agent_kinds）；
// 这里只承载增删改。

/// 拉取 agents 域快照；不可达（None）或快照自带 error → None（调用方 503）。
async fn agents_snapshot(state: &WebUiState) -> Option<serde_json::Value> {
    let v = state.backend.state_snapshot("agents").await?;
    if v.get("error").is_some() {
        return None;
    }
    Some(v)
}

/// 快照里 agents 段的条目列表（幂等取数组）。
fn stored_agents(snapshot: &serde_json::Value) -> Vec<serde_json::Map<String, serde_json::Value>> {
    snapshot
        .get("agents")
        .and_then(serde_json::Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_object().cloned()).collect())
        .unwrap_or_default()
}

/// agents 条目的可写字段集（与 core 侧 `agents_mutation` 校验同词表）；
/// PUT 的合并只认这些键，身份/账目键（id/source/created_at/updated_at）是
/// 只读投影，写入即 400。
const AGENT_WRITABLE_FIELDS: &[&str] = &[
    "driver",
    "path",
    "args",
    "display",
    "models",
    "startup_timeout_secs",
    "idle_kill_secs",
    "work_dir",
    "sessions_dir",
];

/// PUT 载荷 → 合并后的 mutation item：body 键逐个覆盖 store 行同名字段，
/// 未出现的键保留存量（部分更新——编辑表单只提交改动面；catalog 是
/// driver-free 的，浏览器没有存量 launch 字段可回填，合并语义是唯一不撒谎
/// 的编辑路径）。显式 `null` = 清除该可选槽位。身份/账目键（id/source/
/// created_at/updated_at）是只读投影——即使存量条目带有它们，合并结果也只
/// 含 launch 字段（core 侧 mutation 以同词表校验）。
fn merge_agent_item(
    stored: &serde_json::Map<String, serde_json::Value>,
    body: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let body_obj = body
        .as_object()
        .ok_or_else(|| "agent 载荷必须是对象".to_string())?;
    for key in body_obj.keys() {
        if !AGENT_WRITABLE_FIELDS.contains(&key.as_str()) {
            return Err(format!("put: agent 含未知字段 '{key}'"));
        }
    }
    let mut merged = serde_json::Map::new();
    for key in AGENT_WRITABLE_FIELDS {
        if let Some(v) = body_obj.get(*key) {
            if !v.is_null() {
                merged.insert((*key).to_string(), v.clone());
            }
        } else if let Some(v) = stored.get(*key) {
            merged.insert((*key).to_string(), v.clone());
        }
    }
    Ok(serde_json::Value::Object(merged))
}

/// POST /api/agents：创建一个 agent（完整 launch 定义；同 id → 409）。
pub async fn agent_create(
    State(state): State<WebUiState>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    let Some(snapshot) = agents_snapshot(&state).await else {
        return err_503_core_unreachable();
    };
    let Some(id) = body
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return bad_request("缺少 id 字段").into_response();
    };
    if stored_agents(&snapshot)
        .iter()
        .any(|r| r.get("id").and_then(serde_json::Value::as_str) == Some(id.as_str()))
    {
        return conflict(format!("agent '{id}' 已存在"));
    }
    let mut item = body;
    if let Some(obj) = item.as_object_mut() {
        obj.remove("id"); // id 走路径/外层字段，不进 launch 定义
    }
    map_mutation_result(
        state
            .backend
            .state_mutate(
                "agents",
                serde_json::json!({"op": "put", "id": id, "agent": item}),
            )
            .await,
        || {
            (
                axum::http::StatusCode::CREATED,
                serde_json::json!({"created": id}),
            )
        },
    )
}

/// PUT /api/agents/{id}：部分更新（合并语义见 [`merge_agent_item`]）。
/// 未知 id → 404；`sebas` 是内置内核保留 id → 拒绝。
pub async fn agent_update(
    State(state): State<WebUiState>,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    let Some(snapshot) = agents_snapshot(&state).await else {
        return err_503_core_unreachable();
    };
    let id = id.trim().to_string();
    // sebas 是内置内核保留 id：身份判断先于存在性（不可占用也不可伪装成
    // 「不存在」——那会让探测面把保留 id 当普通未知条目）。
    if id == "sebas" {
        return bad_request("put: 'sebas' 是内置内核保留 id，不可占用").into_response();
    }
    let Some(stored) = stored_agents(&snapshot)
        .into_iter()
        .find(|r| r.get("id").and_then(serde_json::Value::as_str) == Some(id.as_str()))
    else {
        return not_found(&format!("agent '{id}' 不存在")).into_response();
    };
    let item = match merge_agent_item(&stored, body) {
        Ok(item) => item,
        Err(cause) => return bad_request(&cause).into_response(),
    };
    map_mutation_result(
        state
            .backend
            .state_mutate(
                "agents",
                serde_json::json!({"op": "put", "id": id, "agent": item}),
            )
            .await,
        || {
            (
                axum::http::StatusCode::OK,
                serde_json::json!({"updated": id}),
            )
        },
    )
}

/// DELETE /api/agents/{id}：删除 + core 侧清除项目默认引用（删除守卫在
/// agents 域 mutation 内）。未知 id → 404；`sebas` → 400。
pub async fn agent_delete(
    State(state): State<WebUiState>,
    Path(id): Path<String>,
) -> axum::response::Response {
    let Some(snapshot) = agents_snapshot(&state).await else {
        return err_503_core_unreachable();
    };
    let id = id.trim().to_string();
    if id == "sebas" {
        return bad_request("delete: 'sebas' 是内置内核，不可删除").into_response();
    }
    if !stored_agents(&snapshot)
        .iter()
        .any(|r| r.get("id").and_then(serde_json::Value::as_str) == Some(id.as_str()))
    {
        return not_found(&format!("agent '{id}' 不存在")).into_response();
    }
    map_mutation_result(
        state
            .backend
            .state_mutate("agents", serde_json::json!({"op": "delete", "id": id}))
            .await,
        || {
            (
                axum::http::StatusCode::OK,
                serde_json::json!({"deleted": id}),
            )
        },
    )
}

/// POST /api/agents/install：一键 npm 安装已知配方（add-agent-auto-install）。
///
/// 流程（design D1–D7）：
/// 1. 封闭配方表解析——未知 recipe = typed 400，**不 spawn 任何子进程**；
/// 2. per-recipe in-flight 锁——并发同 recipe = 409；
/// 3. `npm --version` 在场探测——缺失 = typed 400 + 最小指引，目录零变化；
/// 4. 同步执行 `npm install --global --prefix <私有前缀> <包>`（300s 超时）；
///    非零退出 = 400 携带 stderr 尾部摘要，不建行、不报成功；
/// 5. 装后按目录探测同一口径复核私有 bin，返回绝对路径与版本；
/// 6. 按 spawn 解析口径（store ∪ config，扣除墓碑）判缺失，无定义才建标准行
///    （已有定义一律不动，`agent_created=false`）。
///
/// 配方清单只剩 `opencode`：`pi` / `claude` 在配方查找前即 typed 400
/// （own-sebas-agent 5.5；两端驱动均已退役）。
pub async fn agent_install(
    State(state): State<WebUiState>,
    axum::Json(body): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    use crate::agent_install as install;

    // 1. 配方解析（封闭表；未知即拒绝，不 spawn）。
    let Some(name) = body
        .get("recipe")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return bad_request("缺少 recipe 字段").into_response();
    };
    if name == "pi" || name == "claude" {
        return bad_request(&format!(
            "recipe '{name}' 已退役：仅支持内置安装配方（opencode）"
        ))
        .into_response();
    }
    let Some(recipe) = install::recipe(&name) else {
        return bad_request(&format!("未知 recipe '{name}'：仅支持内置安装配方")).into_response();
    };

    // 2. per-recipe in-flight 锁（并发同 recipe → 409）。
    let Some(_guard) = install::try_acquire(recipe.name) else {
        return conflict(format!("recipe '{}' 正在安装中，请稍候", recipe.name));
    };

    // 3. npm 在场探测（缺失即拒，不落任何文件）。
    if !install::npm_available().await {
        return bad_request(&install::InstallFailure::NpmMissing.message()).into_response();
    }

    // 4. 同步执行安装（超时/非零退出 → 诚实失败，不建行）。
    let prefix = install::install_prefix(recipe.name);
    if let Err(failure) = install::run_npm_install(&prefix, recipe.package).await {
        return bad_request(&failure.message()).into_response();
    }

    // 5. 复核探测（与目录探测同一口径）。
    let bin = install::bin_path(&prefix, recipe.bin);
    let (reachable, version, cause) = install::probe_recipe_bin(recipe, &bin).await;
    if !reachable {
        return bad_request(&format!(
            "安装完成但二进制不可达（{}）：{}",
            bin.display(),
            cause.unwrap_or_else(|| "探测失败".to_string())
        ))
        .into_response();
    }

    // 6. 建行判定（store ∪ config 注册表，扣除墓碑）。
    let Some(snapshot) = agents_snapshot(&state).await else {
        return err_503_core_unreachable();
    };
    let store_ids = install::store_ids_from_snapshot(&snapshot);
    let deleted_ids = install::deleted_ids_from_snapshot(&snapshot);
    let config_ids: std::collections::HashSet<String> = state
        .agent_kinds
        .agent_kinds()
        .await
        .into_iter()
        .map(|a| a.id)
        .collect();
    let agent_created =
        if install::has_existing_definition(&store_ids, &config_ids, &deleted_ids, recipe.name) {
            false
        } else {
            let def = install::recipe_agent_definition(recipe, &bin);
            match state
                .backend
                .state_mutate(
                    "agents",
                    serde_json::json!({"op": "put", "id": recipe.name, "agent": def}),
                )
                .await
            {
                Ok(()) => true,
                Err(cause) => return map_mutation_error(&cause).into_response(),
            }
        };

    let mut payload = serde_json::Map::new();
    payload.insert("installed".into(), serde_json::json!(true));
    payload.insert(
        "path".into(),
        serde_json::json!(bin.to_string_lossy().to_string()),
    );
    if let Some(v) = version {
        payload.insert("version".into(), serde_json::json!(v));
    }
    payload.insert("agent_created".into(), serde_json::json!(agent_created));
    (
        axum::http::StatusCode::OK,
        axum::Json(serde_json::Value::Object(payload)),
    )
        .into_response()
}

/// Health probe: `GET /health`.
pub async fn health() -> &'static str {
    "ok\n"
}

#[cfg(test)]
mod usage_projection_tests {
    //! （add-webui-round7-gaps 1.1）会话级 token 用量的投影形状：summary 行
    //! 与 rail 行都透传引擎快照的 usage——`None` = 引擎尚无 usage 事件
    //! （通用 ACP 无 token 上报），键语义是「null/缺省 = 未上报」，绝不以 0 冒充。

    use super::*;
    use sebas_channels::AppUsage;
    use sebas_dispatch::SessionInfo;
    use sebas_domain::session::{SessionMode, SessionPhase};

    fn session_info(usage: Option<AppUsage>) -> SessionInfo {
        SessionInfo {
            channel: "web".into(),
            key: "k".into(),
            session_id: Some("s1".into()),
            status: SessionPhase::Active,
            phase: None,
            user_prompt: None,
            last_active_unix: 7,
            project_dir: None,
            current_model: None,
            available_models: None,
            agent_kind: None,
            usage,
            backend: None,
            pending: Vec::new(),
            remote: None,
            desired_mode: SessionMode::Ask,
            effective_mode: None,
            msg_count: 0,
            available_commands: Vec::new(),
            turn_engaged: false,
            spawn_failure_reason: None,
            parked_approvals: 0,
            label: None,
            first_prompt_preview: None,
            task_id: None,
        }
    }

    #[test]
    fn summary_carries_usage_totals_when_reported() {
        let info = session_info(Some(AppUsage {
            model: Some("claude-sonnet-4-20250514".into()),
            total_input: 5200,
            total_output: 310,
        }));
        let v = session_summary(&info);
        assert_eq!(v["usage"]["total_input"], 5200);
        assert_eq!(v["usage"]["total_output"], 310);
        assert_eq!(v["usage"]["model"], "claude-sonnet-4-20250514");
    }

    #[test]
    fn summary_usage_is_null_when_never_reported() {
        // 未上报 token（通用 ACP）→ null：消费端据此呈现「未上报」而非 0。
        let v = session_summary(&session_info(None));
        assert!(v["usage"].is_null());
    }

    #[test]
    fn rail_row_omits_usage_key_when_unreported() {
        let none = crate::models::SessionRow::from(&session_info(None));
        let v = serde_json::to_value(&none).unwrap();
        assert!(
            v.get("usage").is_none(),
            "None 不上 wire（skip_serializing_if）"
        );

        let some = crate::models::SessionRow::from(&session_info(Some(AppUsage {
            model: None,
            total_input: 42,
            total_output: 7,
        })));
        let v = serde_json::to_value(&some).unwrap();
        assert_eq!(v["usage"]["total_input"], 42);
        assert_eq!(v["usage"]["total_output"], 7);
        assert!(v["usage"].get("model").is_none());
    }
}

#[cfg(test)]
mod provider_edit_tests {
    //! （revamp-provider-editor 1.1/2.2/3.1）provider 编辑器后端的纯函数单测：
    //! PUT merge 的保全语义（缺省保留 / null 与空串清除 / api_key 例外 /
    //! `models: []` 保全 / 未知字段透传），以及 fake 入口门与草稿探测的密钥
    //! 解析边界。路由级往返（create 只写提交字段、草稿探测不落库/405/403/
    //! 无 Authorization 头）在 `server.rs` 的 `provider_editor_route_tests`。

    use super::*;

    fn stored_item() -> serde_json::Map<String, serde_json::Value> {
        serde_json::json!({
            "name": "p",
            "preset": null,
            "protocol": "openai",
            "model_map": {"a": "b"},
            "models": [{"id": "m1", "tags": ["text", "vision"]}],
            "base_url_anthropic": "https://anth.example",
            "base_url_openai_chat": "https://chat.example/v1",
            "api_key": "sk-stored",
            "default_model": "m1",
        })
        .as_object()
        .expect("stored item is an object")
        .clone()
    }

    fn merge(body: serde_json::Value) -> serde_json::Value {
        merge_provider_item(&stored_item(), body).expect("object payload merges")
    }

    /// 省略的字段保留存量：编辑器不暴露的 protocol/model_map/模型目录/OpenAI
    /// 槽位在只提交 default_model 时原样保留。
    #[test]
    fn omitted_fields_keep_stored_values() {
        let merged = merge(serde_json::json!({"default_model": "m2"}));
        assert_eq!(merged["default_model"], "m2");
        assert_eq!(merged["protocol"], "openai");
        assert_eq!(merged["model_map"], serde_json::json!({"a": "b"}));
        assert_eq!(
            merged["models"],
            serde_json::json!([{"id": "m1", "tags": ["text", "vision"]}])
        );
        assert_eq!(merged["base_url_openai_chat"], "https://chat.example/v1");
        assert_eq!(merged["base_url_anthropic"], "https://anth.example");
    }

    /// 显式空串清除单个槽位，其余字段不动。
    #[test]
    fn explicit_empty_string_clears_a_field() {
        let merged = merge(serde_json::json!({"base_url_openai_chat": ""}));
        assert!(
            merged.get("base_url_openai_chat").is_none(),
            "空串 = 清除该键：{merged}"
        );
        assert_eq!(merged["base_url_anthropic"], "https://anth.example");
        assert_eq!(merged["protocol"], "openai");
    }

    /// 显式 null 同样清除（不限 api_key）。
    #[test]
    fn explicit_null_clears_a_field() {
        let merged = merge(serde_json::json!({"model_map": null, "default_model": null}));
        assert!(merged.get("model_map").is_none(), "{merged}");
        assert!(merged.get("default_model").is_none(), "{merged}");
        assert_eq!(merged["base_url_anthropic"], "https://anth.example");
    }

    /// api_key：缺省或空串保留存量 key（编辑器密码框不回显）。
    #[test]
    fn empty_or_omitted_key_preserves_stored_key() {
        for body in [
            serde_json::json!({"default_model": "m2"}),
            serde_json::json!({"api_key": ""}),
        ] {
            let merged = merge(body.clone());
            assert_eq!(
                merged["api_key"], "sk-stored",
                "api_key 必须保留（{body}）：{merged}"
            );
        }
    }

    /// api_key：仅显式 null 移除存量 key。
    #[test]
    fn null_key_clears_stored_key() {
        let merged = merge(serde_json::json!({"api_key": null}));
        assert!(merged.get("api_key").is_none(), "null 必须清 key：{merged}");
        assert_eq!(merged["protocol"], "openai");
    }

    /// `models: []` 是合法空目录（不是「清除」）——保留为空数组。
    #[test]
    fn explicit_empty_model_list_is_kept_as_empty_array() {
        let merged = merge(serde_json::json!({"models": []}));
        assert_eq!(merged["models"], serde_json::json!([]), "{merged}");
        assert_eq!(merged["protocol"], "openai");
    }

    /// `models: ""` 与 `models: null` 走普通键的清除语义（与 `models: []` 不同）：
    /// 移除该键，其余字段不变（provider-management「explicit empty clears a
    /// field」覆盖 `models` 这一普通键）。
    #[test]
    fn empty_string_or_null_model_list_clears_the_field() {
        for body in [
            serde_json::json!({"models": ""}),
            serde_json::json!({"models": null}),
        ] {
            let merged = merge(body.clone());
            assert!(
                merged.get("models").is_none(),
                "空串/null 必须清 models（{body}）：{merged}"
            );
            assert_eq!(merged["protocol"], "openai", "{merged}");
            assert_eq!(
                merged["base_url_anthropic"], "https://anth.example",
                "{merged}"
            );
        }
    }

    /// 未知字段原样透传，交给域层拒绝（不在这里静默吞掉）。
    #[test]
    fn unknown_fields_pass_through_to_the_domain_layer() {
        let merged = merge(serde_json::json!({"surprise_field": 1}));
        assert_eq!(merged["surprise_field"], 1, "{merged}");
        assert_eq!(merged["protocol"], "openai");
    }

    /// 非对象载荷被拒绝（400 口径；域层同样要求 item 是对象）。
    #[test]
    fn non_object_payload_is_rejected() {
        let err = merge_provider_item(&stored_item(), serde_json::json!("not-an-object"))
            .expect_err("non-object payload must be rejected");
        assert!(err.starts_with("put:"), "{err}");
    }

    /// fake 入口门三态：debug 为真；release 无 env 为假；release 带
    /// `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1` 为真。
    #[test]
    fn fake_entry_gate_three_states() {
        assert!(fake_entry_enabled_with(true, None), "debug 构建恒开");
        assert!(
            !fake_entry_enabled_with(false, None),
            "release 无 env 必须关"
        );
        assert!(
            fake_entry_enabled_with(false, Some("1")),
            "release 带 env=1 必须开"
        );
        assert!(!fake_entry_enabled_with(false, Some("0")), "env 非 1 仍关");
    }

    /// 草稿探测无 key / 无 key 材料 → None（上游不带 Authorization 头）。
    #[test]
    fn draft_probe_key_absent_means_no_auth_header() {
        for body in [
            serde_json::json!({}),
            serde_json::json!({"api_key": ""}),
            serde_json::json!({"api_key": null}),
            serde_json::json!({"api_key_env": ""}),
            // 不存在的 env 名也不得回显成凭据。
            serde_json::json!({"api_key_env": "SEBAS_TEST_ENV_THAT_DOES_NOT_EXIST"}),
        ] {
            assert!(draft_probe_key(&body).is_none(), "无 key：{body}");
        }
    }

    /// `api_key_env` 绝不触发环境读取：`PATH` 恒在进程中，若仍解析 env 这条
    /// 就会把宿主环境值当凭据（安全回归的守卫）。
    #[test]
    fn draft_probe_key_never_reads_environment_names() {
        assert!(draft_probe_key(&serde_json::json!({"api_key_env": "PATH"})).is_none());
    }

    /// 明文 key 优先且 trim；空/空白视同未提供；与 `api_key_env` 并存时取明文。
    #[test]
    fn draft_probe_key_prefers_plain_text_and_ignores_blank() {
        assert_eq!(
            draft_probe_key(&serde_json::json!({"api_key": "  sk-plain  "})).as_deref(),
            Some("sk-plain")
        );
        assert!(draft_probe_key(&serde_json::json!({"api_key": "   "} )).is_none());
        assert_eq!(
            draft_probe_key(&serde_json::json!({"api_key": "  k  ", "api_key_env": "PATH"}))
                .as_deref(),
            Some("k"),
            "明文 api_key 必须压过 api_key_env"
        );
    }

    /// preset 的 env 就绪判定三态：非空名 + 非空值 → true；空名/缺失名/空值
    /// （含纯空白）→ false。
    #[test]
    fn preset_env_set_reports_the_three_states() {
        let lookup = |_name: &str| Some("sk-env-value".to_string());
        assert!(preset_env_set("ANTHROPIC_API_KEY", lookup));
        assert!(!preset_env_set("", lookup), "空名恒 false");
        assert!(!preset_env_set("   ", lookup), "空白名恒 false");
        assert!(
            !preset_env_set("ANTHROPIC_API_KEY", |_| None),
            "env 缺失 → false"
        );
        assert!(
            !preset_env_set("ANTHROPIC_API_KEY", |_| Some(String::new())),
            "空值 → false"
        );
        assert!(
            !preset_env_set("ANTHROPIC_API_KEY", |_| Some("   ".to_string())),
            "空白值 → false"
        );
    }

    /// 注入器只加字段、不动条目其余字段；缺失/非字符串的 `api_key_env` 视为未设置。
    #[test]
    fn insert_preset_env_flags_covers_every_entry_without_mutation() {
        let mut presets = vec![
            serde_json::json!({"name": "kept", "api_key_env": "PATH"}),
            serde_json::json!({"name": "no-env"}),
            serde_json::json!({"name": "bad", "api_key_env": 7}),
        ];
        insert_preset_env_flags(&mut presets);
        assert_eq!(presets[0]["name"], "kept");
        assert!(presets[0]["api_key_env_set"].is_boolean(), "{}", presets[0]);
        assert!(
            presets[0]["api_key_env_set"].as_bool().unwrap_or(false),
            "PATH 恒在进程环境中: {}",
            presets[0]
        );
        for entry in &presets[1..] {
            assert_eq!(
                entry["api_key_env_set"],
                serde_json::Value::Bool(false),
                "{entry}"
            );
        }
    }
}
