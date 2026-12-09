//! Provider 管理卡 UI（`/provider` 命令主卡，bead sebas-63f.5，2026-08-17
//! 按用户实测反馈重构）。
//!
//! 单一「Provider 管理」卡，自上而下：
//!
//! 1. **Mode segmented control** — Off / Direct / Router 三按钮。
//!    当前模式以 `primary` 样式高亮，其余 `default`。点击写
//!    `~/.sebas/state.json` 并刷卡片。
//! 2. **Default provider for DIRECT** — `select_static`，选项 = 全 provider
//!    名（按字母序）。当前选中项以 `initial_value` 高亮。改动写
//!    `state.json.default_provider_for_direct` 并刷卡。
//! 3. **Provider 列表** — 每个 provider 一行：一个**默认折叠**的
//!    `CollapsiblePanel`，header 只显示一行摘要（名字 + 默认 model +
//!    「DIRECT 默认」标记）。展开/收起由飞书客户端本地完成，不走服务端
//!    回调，因此不再需要 per-session 的选择状态（旧 `ProviderSelectionMap`
//!    已删除）。面板内是 markdown 字段行（预设 / Base URL Anthropic /
//!    Base URL OpenAI / API Key 已配置/未配置 / 默认 model）+ 四按钮
//!    （🔍 探测 model 列表 / 编辑 / 删除 / 设为默认（DIRECT））。
//! 4. **新建子区**（常驻底部）— 「＋ 新增（预设）」 / 「＋ 新增
//!    （自定义）」两个按钮，走 `provider-create-preset` / `-custom`
//!    form 名，最终转交给 `forms.preset.handle()` / `custom.handle()`
//!    渲染创建表单。
//!
//! 「编辑」复用 `provider_forms.preset.handle()` / `custom.handle()` 走既
//! 有 create/edit 路径；「删除」直接调 `store.delete(name)`；「设为默认
//! （DIRECT）」写 state 并刷。
//!
//! 不在本卡处理：表单容器（form_value 路径）只在原有 `provider-preset` /
//! `provider-custom` 提交时由 `CrudForm::handle()` 路由，**新卡不内嵌 form
//! 容器**——所有交互（按钮 + select_static）走 button-callback / form-callback
//! 路径，新 form 名统一在 `dispatch()` 中分发。

use super::{DispatchHandle, Out};
use crate::crud::{CrudStore, Item};
use crate::provider_state::{self, ProviderMode, ProviderRuntimeState};
use crate::state_store::DefaultSelection;
use sebas_channels::ChannelKey;
use sebas_channels::card::{
    Behavior, ButtonSpec, ChannelCard, ChannelElement, CollapsiblePanel, RichText,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

// ---- form 名常量（behaviors[].value.form 的判别字段）----

pub const FORM_MODE: &str = "provider-mode";
pub const FORM_DEFAULT_DIRECT: &str = "provider-default-direct";
pub const FORM_SET_DEFAULT_DIRECT: &str = "provider-set-default-direct";
pub const FORM_DELETE_CONFIRM: &str = "provider-delete-confirm";
pub const FORM_CREATE_PRESET: &str = "provider-create-preset";
pub const FORM_CREATE_CUSTOM: &str = "provider-create-custom";
/// 「🔍 探测 model 列表」按钮（bead sebas-63f.7）：回调进 `handle_probe`。
pub const FORM_PROBE: &str = "provider-probe";
/// 探测结果卡里「使用 <model_id>」按钮：把选中 model 写回 provider 的
/// `default_model` 字段（不调用外部 form 容器，纯普通 callback）。
pub const FORM_PROBE_APPLY: &str = "provider-probe-apply";
/// 探测结果卡底部「← 返回 Provider 管理」按钮：把当前结果卡就地翻回主卡。
pub const FORM_BACK: &str = "provider-back";
/// openspec/specs/provider-management/spec.md：详情面板里「协议」radio 的 callback —— 选完直接
/// 把 `protocol` 字段写回 store（不经表单容器，详情面板内的快捷切换）。
pub const FORM_PROTOCOL: &str = "provider-set-protocol";

/// select_static 触发回调时 `form_value` 里键名（也是 widget `name`）。
pub const SELECT_NAME_DEFAULT_DIRECT: &str = "provider_default_direct";
/// openspec/specs/provider-management/spec.md：详情面板里「协议」radio 的 select_static `name`
/// （与表单 spec 里的 `protocol` 字段名不同——表单字段名走 CRUD 存储，
/// 这里走详情面板的就地 on_change 回调；两者最终写到同一份 item）。
pub const SELECT_NAME_PROTOCOL: &str = "provider_protocol";

/// 卡片标题。
const CARD_TITLE: &str = "Provider 管理";

/// 旧 preset/custom 表单名（route 到既有 `CrudForm::handle()` 时复用）。
const LEGACY_PRESET_FORM: &str = "provider-preset";
const LEGACY_CUSTOM_FORM: &str = "provider-custom";
/// 既有 `CrudForm` 操作的 op 字段。
const OP_CREATE: &str = "create";

// ===========================================================================
// 顶层入口：`/provider` 命令 → 渲染主卡
// ===========================================================================

/// `/provider` 命令主入口：渲染「Provider 管理」主卡并发新卡。
pub async fn render_main_card(handle: &DispatchHandle, key: &ChannelKey) -> Out {
    let state = provider_state::load();
    let items = match &handle.provider_forms {
        Some(forms) => forms.preset.store.list().await,
        None => Vec::new(),
    };
    let provider_names = sorted_names(&items);

    let card = build_card(&state, &provider_names, &items);
    let root_id = handle.reply_target(key).await;
    Out::SendCard {
        key: key.clone(),
        card,
        msg_id: None,
        perm_request_id: None,
        perm_meta: None,
        root_id,
    }
}

// ===========================================================================
// Callback 路由：按钮 + select_static 共用同一个分发点
// ===========================================================================

/// 统一分发点：`on_button` 与 `on_form_cb` 都调用此处。`form_value` 在按钮
/// 点击场景下为空（在 `on_button` 处显式传入 `BTreeMap::new()`）。
///
/// 返回 `Some(Out)` 表示已处理；`None` 表示 form 名不归本模块管，调用方
/// 应继续走默认路由（既有 `provider-preset` / `provider-custom` 表单提交
/// 兜底）。
pub async fn dispatch(
    handle: &DispatchHandle,
    key: &ChannelKey,
    value: &Value,
    form_value: &BTreeMap<String, Value>,
    message_id: Option<String>,
) -> Option<Out> {
    let form_name = value.get("form").and_then(Value::as_str).unwrap_or("");
    match form_name {
        FORM_MODE => Some(handle_mode(handle, key, value, message_id).await),
        FORM_DEFAULT_DIRECT => {
            Some(handle_default_direct(handle, key, form_value, message_id).await)
        }
        FORM_SET_DEFAULT_DIRECT => {
            Some(handle_set_default_direct(handle, key, value, message_id).await)
        }
        FORM_DELETE_CONFIRM => Some(handle_delete(handle, key, value, message_id).await),
        FORM_CREATE_PRESET => {
            Some(handle_create(handle, key, LEGACY_PRESET_FORM, message_id).await)
        }
        FORM_CREATE_CUSTOM => {
            Some(handle_create(handle, key, LEGACY_CUSTOM_FORM, message_id).await)
        }
        FORM_PROBE => Some(handle_probe(handle, key, value, message_id).await),
        FORM_PROBE_APPLY => Some(handle_probe_apply(handle, key, value, message_id).await),
        FORM_BACK => Some(handle_back(handle, key, message_id).await),
        FORM_PROTOCOL => Some(handle_protocol(handle, key, value, form_value, message_id).await),
        _ => None,
    }
}

// ===========================================================================
// Callback 处理（每个 form 名一个）
// ===========================================================================

/// Mode 按钮：把 `{form, mode}` 翻译成 `ProviderMode` 写盘。
async fn handle_mode(
    handle: &DispatchHandle,
    key: &ChannelKey,
    value: &Value,
    _message_id: Option<String>,
) -> Out {
    let mode_str = value.get("mode").and_then(Value::as_str).unwrap_or("off");
    let new_mode = match mode_str {
        "off" => ProviderMode::Off,
        "direct" => {
            let provider = value
                .get("provider")
                .and_then(Value::as_str)
                .map(str::to_owned);
            ProviderMode::Direct {
                provider: provider.unwrap_or_default(),
            }
        }
        // lean-workbench-phase1 D5：Router 模式已移出二期。旧卡片/旧事件
        // 仍可能发来 `router`——按无效请求拒绝（保持当前 off/direct 不变），
        // 不写盘、不启动任何网关。
        other => {
            tracing::warn!(mode = %other, "unknown provider mode, ignoring");
            return refresh_card(handle, key, None).await;
        }
    };

    // 切到 Direct 且 default_selection 仍为 None 时，自动填第一个
    // provider（设计意图：避免用户切到 Direct 后发现还没选默认）。
    let first_name = if matches!(new_mode, ProviderMode::Direct { .. }) {
        let items = match &handle.provider_forms {
            Some(forms) => forms.preset.store.list().await,
            None => Vec::new(),
        };
        sorted_names(&items).into_iter().next()
    } else {
        None
    };

    if let Err(e) = provider_state::update(|s| {
        if let Some(first) = &first_name
            && matches!(new_mode, ProviderMode::Direct { .. })
            && s.default_selection.is_none()
        {
            tracing::info!(
                default = %first,
                "switched to Direct with no default_selection, auto-filling first provider"
            );
            // 自动填的 selection 不带 model —— 用户还没显式选过 default model。
            s.default_selection = Some(DefaultSelection::new(first.clone()));
        }
        s.mode = new_mode.clone();
    }) {
        tracing::warn!(error = %e, "failed to update provider_state");
    }
    refresh_card(handle, key, None).await
}

/// 「Default provider for DIRECT」下拉变化：取 `form_value[name]` 写 state。
///
/// openspec/specs/provider-management/spec.md：下拉变更也走 [`build_default_selection`] —— 同步把 overlay
/// 里同名 provider 的 `default_model` 复制到 `default_selection.model`，让
/// spawn-time 自动加 `--model`。
async fn handle_default_direct(
    handle: &DispatchHandle,
    key: &ChannelKey,
    form_value: &BTreeMap<String, Value>,
    _message_id: Option<String>,
) -> Out {
    let selected = form_value
        .get(SELECT_NAME_DEFAULT_DIRECT)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|s| !s.is_empty());
    let selection = match selected.as_deref() {
        Some(name) => Some(build_default_selection(handle, name).await),
        None => None,
    };
    if let Err(e) = provider_state::update(|s| {
        s.default_selection = selection.clone();
    }) {
        tracing::warn!(error = %e, "failed to update default_selection");
    }
    refresh_card(handle, key, None).await
}

/// 折叠面板里「设为默认（DIRECT）」按钮。
///
/// openspec/specs/provider-management/spec.md：动作按钮 = 唯一把 overlay `default_model` 复制到
/// `default_selection.model` 的入口（[`build_default_selection`]）。
async fn handle_set_default_direct(
    handle: &DispatchHandle,
    key: &ChannelKey,
    value: &Value,
    _message_id: Option<String>,
) -> Out {
    let Some(name) = value.get("name").and_then(Value::as_str).map(str::to_owned) else {
        tracing::warn!("provider-set-default-direct missing name field");
        return refresh_card(handle, key, None).await;
    };
    let selection = build_default_selection(handle, &name).await;
    if let Err(e) = provider_state::update(|s| {
        s.default_selection = Some(selection.clone());
    }) {
        tracing::warn!(error = %e, "failed to update default_selection");
    }
    refresh_card(handle, key, None).await
}

/// 折叠面板里「删除」按钮。直接调 store.delete（与既有 form submit-delete
/// 走同一份存储），然后清掉 default_provider_for_direct 残留。
async fn handle_delete(
    handle: &DispatchHandle,
    key: &ChannelKey,
    value: &Value,
    _message_id: Option<String>,
) -> Out {
    let Some(name) = value.get("name").and_then(Value::as_str) else {
        tracing::warn!("provider-delete-confirm missing name field");
        return refresh_card(handle, key, None).await;
    };
    if let Some(forms) = &handle.provider_forms
        && let Err(e) = forms.preset.store.delete(name).await
    {
        tracing::warn!(name, error = %e, "provider delete failed");
    }
    if let Err(e) = provider_state::update(|s| {
        if s.default_selection.as_ref().map(|d| d.provider.as_str()) == Some(name) {
            s.default_selection = None;
        }
    }) {
        tracing::warn!(error = %e, "failed to clean up default_selection");
    }
    refresh_card(handle, key, None).await
}

/// openspec/specs/provider-management/spec.md：把「provider 名 + overlay 里同名 item 的 default_model」合并
/// 成 `DefaultSelection`。overlay 找不到 / 没 default_model → model = None。
///
/// 这是「设为默认（DIRECT）」动作 + 下拉变更的**唯一**入口，避免两处独立
/// 拼 `DefaultSelection` 时漂移。overlay 仍是 `default_model` 的 UI 源（`/provider`
/// 详情面板的「默认 model」文本框直接读 overlay），`default_selection.model`
/// 是 spawn 翻译的权威值。
async fn build_default_selection(handle: &DispatchHandle, name: &str) -> DefaultSelection {
    let model = if let Some(forms) = &handle.provider_forms {
        forms.preset.store.get(name).await.and_then(|item| {
            item.get("default_model")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        })
    } else {
        None
    };
    match model {
        Some(m) => DefaultSelection::with_model(name, m),
        None => DefaultSelection::new(name),
    }
}

/// 新建子区的「＋ 新增（预设/自定义）」按钮：复用既有 `CrudForm::handle()`
/// 的 OP_CREATE 路径——保证「取消」按钮、表单回填逻辑、容器提交协议都和
/// 旧 UI 一致。
async fn handle_create(
    handle: &DispatchHandle,
    key: &ChannelKey,
    legacy_form: &str,
    message_id: Option<String>,
) -> Out {
    let Some(forms) = &handle.provider_forms else {
        return Out::HelpText { key: key.clone() };
    };
    let Some(form) = forms.dispatch(legacy_form) else {
        tracing::warn!(form = legacy_form, "legacy form instance not found");
        return refresh_card(handle, key, message_id).await;
    };
    let payload = json!({ "form": legacy_form, "op": OP_CREATE });
    form.handle(key.clone(), &payload, &BTreeMap::new(), message_id)
        .await
}

/// 「🔍 探测 model 列表」按钮（bead sebas-63f.7；add-fetch-models 2.1 起探测
/// 由 core 承载）：条目从 store 读出后走 core 的 providers 域抓取实现
/// （`state_store::provider_fetch_target` + `sebas_provider::probe::fetch_models`
/// ——与 detached 形态的 channel op / webui seam 完全同一套解析与 HTTP），
/// 把成功 / 失败结果渲成一张新卡。
///
/// 抓取本身**不写任何字段**（op 从不 save）。成功（非空列表）时卡片仍按
/// openspec/specs/provider-management/spec.md 语义把列表写回 provider 的
/// `models` 目录字段（逗号分隔）——**仅自定义 provider** 的普通编辑步骤；
/// preset 派生条目的 models 跟随代码，只读呈现（结果卡展示 + 设默认 model
/// 不受影响）。`default_model` 由用户在结果卡里点「使用 <model>」显式回写。
///
/// 失败（含无可用 base url、上游错误）渲红色错误卡：正文只有 core 回的
/// 净化 reason（状态码/类别），绝无密钥——2.2。
async fn handle_probe(
    handle: &DispatchHandle,
    key: &ChannelKey,
    value: &Value,
    _message_id: Option<String>,
) -> Out {
    let Some(name) = value.get("name").and_then(Value::as_str) else {
        tracing::warn!("provider-probe missing name field");
        return refresh_card(handle, key, _message_id).await;
    };
    let Some(forms) = &handle.provider_forms else {
        return Out::HelpText { key: key.clone() };
    };
    let Some(item) = forms.preset.store.get(name).await else {
        // provider 已不在 store 里（同时被删过）→ 退化为主卡。
        return refresh_card(handle, key, _message_id).await;
    };

    // 结果卡的 URL 注脚（展示用；抓取动作本身由 core 抓取实现承载）。进程内
    // fake 没有上游端点——注脚如实写「进程内 fake（零网络）」，不发任何请求。
    // 解析失败即无可用 base url——不发上游请求，直接错误卡（spec：typed
    // rejection naming that reason）。
    let probe_url = if crate::state_store::is_fake_provider_item(&item) {
        "进程内 fake（零网络）".to_string()
    } else {
        match crate::state_store::provider_fetch_target(&item) {
            Ok((url, _key)) => url,
            Err(reason) => {
                let card = build_probe_error_card(name, &reason);
                return Out::SendCard {
                    key: key.clone(),
                    card,
                    msg_id: None,
                    perm_request_id: None,
                    perm_meta: None,
                    root_id: handle.reply_target(key).await,
                };
            }
        }
    };

    // core 抓取 op（卡片与 op 同在 core 进程；条目已从 store 读出，走同一
    // 共享实现的按条目入口）：一次只读 GET（5s 超时、无重试），错误 = 净化
    // 后的 typed rejection（状态码/类别）。
    let probe_result = fetch_models_for_item(&item).await;

    let card = match probe_result {
        Ok(models) if !models.is_empty() => {
            // 把官方返回的 model 列表写回 `models` 目录字段（best-effort 的
            // 普通编辑：写失败只记日志，不影响结果卡展示）。preset 派生条目
            // 的 models 跟随代码，不落盘（结果卡展示 + 设默认 model 不受
            // 影响）。
            if let Some(mut item) = forms.preset.store.get(name).await
                && item.get("preset").and_then(Value::as_str).is_none()
            {
                item.insert("models".into(), Value::String(models.join(",")));
                if let Err(e) = forms.preset.store.update(item).await {
                    tracing::warn!(name, error = %e, "failed to write probe results to models dir");
                }
            }
            build_probe_result_card(name, &probe_url, &models)
        }
        Ok(_) => {
            // 200 但 `data` 缺 / 空 → 当成探测失败（不渲染空列表冒充）。
            build_probe_error_card(name, "服务端未返回 model 列表")
        }
        Err(cause) => build_probe_error_card(name, &cause),
    };
    Out::SendCard {
        key: key.clone(),
        card,
        msg_id: None,
        perm_request_id: None,
        perm_meta: None,
        root_id: handle.reply_target(key).await,
    }
}

/// 探测结果卡里「使用 <model_id>」按钮：把 model 写回 store，然后原地翻
/// 回主卡（详情面板会显示新的 `default_model`）。
async fn handle_probe_apply(
    handle: &DispatchHandle,
    key: &ChannelKey,
    value: &Value,
    message_id: Option<String>,
) -> Out {
    let Some(name) = value.get("name").and_then(Value::as_str) else {
        tracing::warn!("provider-probe-apply missing name field");
        return refresh_card(handle, key, message_id).await;
    };
    let Some(model) = value.get("model").and_then(Value::as_str) else {
        tracing::warn!("provider-probe-apply missing model field");
        return refresh_card(handle, key, message_id).await;
    };
    let Some(forms) = &handle.provider_forms else {
        return Out::HelpText { key: key.clone() };
    };
    // 取旧 item 改一个字段再写回：保险起见不直接 `overrides`，避免覆盖
    // 其它由表单维护的字段（如 preset / base_url_*）。
    let res = match forms.preset.store.get(name).await {
        Some(mut item) => {
            item.insert("default_model".into(), Value::String(model.to_string()));
            forms.preset.store.update(item).await
        }
        None => Err(format!("provider '{name}' 已不存在")),
    };
    if let Err(e) = res {
        tracing::warn!(name, model, error = %e, "failed to write default model");
    }
    refresh_card(handle, key, message_id).await
}

/// 探测结果卡底部「← 返回 Provider 管理」按钮：原地把当前卡翻回主卡。
async fn handle_back(handle: &DispatchHandle, key: &ChannelKey, message_id: Option<String>) -> Out {
    refresh_card(handle, key, message_id).await
}

/// 详情面板里的「协议」radio（openspec/specs/provider-management/spec.md）：用户切换协议时
/// 直接把 `protocol` 字段写回 store（不经表单容器）。不存在的 provider
/// 走 refresh 兜底；非法值（不是 auto/anthropic/openai）也走兜底。
async fn handle_protocol(
    handle: &DispatchHandle,
    key: &ChannelKey,
    value: &Value,
    form_value: &BTreeMap<String, Value>,
    message_id: Option<String>,
) -> Out {
    let Some(name) = value.get("name").and_then(Value::as_str) else {
        tracing::warn!("provider-set-protocol missing name field");
        return refresh_card(handle, key, message_id).await;
    };
    // select_static on_change 把选中值回传到 `form_value[SELECT_NAME_PROTOCOL]`。
    let new_proto = form_value
        .get(SELECT_NAME_PROTOCOL)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|s| matches!(s.as_str(), "auto" | "anthropic" | "openai"));
    let Some(new_proto) = new_proto else {
        tracing::warn!(
            name,
            "provider-set-protocol got invalid or missing protocol value, ignoring"
        );
        return refresh_card(handle, key, message_id).await;
    };
    let Some(forms) = &handle.provider_forms else {
        return Out::HelpText { key: key.clone() };
    };
    let res = match forms.preset.store.get(name).await {
        Some(mut item) => {
            item.insert("protocol".into(), Value::String(new_proto));
            forms.preset.store.update(item).await
        }
        None => Err(format!("provider '{name}' 已不存在")),
    };
    if let Err(e) = res {
        tracing::warn!(name, error = %e, "failed to write protocol to detail panel");
    }
    refresh_card(handle, key, message_id).await
}

// ===========================================================================
// 卡片构建（每个 section 一个 helper）
// ===========================================================================

fn build_card(
    state: &ProviderRuntimeState,
    provider_names: &[String],
    items: &[Item],
) -> ChannelCard {
    let mut card = ChannelCard::new(CARD_TITLE, "blue");
    card.push_note("切换运行模式、设置默认 provider、增删 provider 条目。");
    card.push_divider();

    // ---- 1. Mode segmented control ----
    card.push_text("**模式**");
    card.push_text(format!("当前：**{}**", mode_display_label(&state.mode)));
    for el in render_mode_buttons(&state.mode) {
        card.elements.push(el);
    }
    card.push_divider();

    // ---- 2. Default provider for DIRECT ----
    card.push_text("**DIRECT 模式默认 provider**");
    card.elements.push(render_default_direct_select(
        provider_names,
        state.default_selection.as_ref(),
    ));
    card.push_divider();

    // ---- 3. Provider 列表：每个 provider 一行折叠面板（默认折叠）----
    card.push_text("**Provider 列表**");
    if provider_names.is_empty() {
        card.push_text("（暂无 provider，先在下方新建）");
    }
    for name in provider_names {
        let item = items
            .iter()
            .find(|i| i.get("name").and_then(Value::as_str) == Some(name.as_str()));
        card.elements.push(render_provider_row(
            name,
            item,
            state
                .default_selection
                .as_ref()
                .map(|d| d.provider.as_str()),
        ));
    }
    card.push_divider();

    // ---- 4. 新建子区（常驻）----
    for el in render_create_sub_section() {
        card.elements.push(el);
    }
    card
}

/// 「Off / Direct <name>」文本标签。Router 模式随模型网关移出二期。
fn mode_display_label(mode: &ProviderMode) -> String {
    match mode {
        ProviderMode::Off => "Off".into(),
        ProviderMode::Direct { provider } => {
            if provider.is_empty() {
                "Direct（未选 provider）".into()
            } else {
                format!("Direct ({provider})")
            }
        }
    }
}

/// 两个模式按钮。当前模式高亮（primary），其余 default。
/// 按顺序：Off / Direct。`behaviors[].value` 携带 `{form, mode}`，
/// 触发 `card.action.trigger` 路由到 `dispatch()`。
fn render_mode_buttons(current: &ProviderMode) -> Vec<ChannelElement> {
    let off_selected = matches!(current, ProviderMode::Off);
    let direct_selected = matches!(current, ProviderMode::Direct { .. });
    vec![
        button_from(
            "Off",
            if off_selected { "primary" } else { "default" },
            &mode_button_payload("off"),
        ),
        button_from(
            "Direct",
            if direct_selected {
                "primary"
            } else {
                "default"
            },
            &mode_button_payload("direct"),
        ),
    ]
}

/// 单个模式按钮的 callback 负载。
fn mode_button_payload(mode: &str) -> Value {
    let mut payload = Map::new();
    payload.insert("form".into(), Value::String(FORM_MODE.into()));
    payload.insert("mode".into(), Value::String(mode.into()));
    Value::Object(payload)
}

/// 包装一个带 callback behaviors 的中立 v2 Button。
fn button_from(label: &str, style: &str, value: &Value) -> ChannelElement {
    ChannelElement::Button {
        text: RichText::plain(label),
        style: style.into(),
        behaviors: vec![Behavior {
            r#type: "callback".into(),
            value: value.clone(),
        }],
    }
}

/// 详情面板里的「协议」select_static —— 标签 + 三档（auto / anthropic /
/// openai）。当前值取自 item.protocol（缺省 "auto"）。on_change 直接写
/// store（不经表单容器）。
fn render_protocol_select(name: &str, item: Option<&Item>) -> ChannelElement {
    let current = item
        .and_then(|i| i.get("protocol").and_then(Value::as_str))
        .filter(|s| matches!(*s, "auto" | "anthropic" | "openai"))
        .unwrap_or("auto");
    let options = vec![
        ("auto".to_string(), "Auto（Anthropic 优先）".to_string()),
        ("anthropic".to_string(), "Anthropic".to_string()),
        ("openai".to_string(), "OpenAI".to_string()),
    ];
    ChannelElement::SelectStatic {
        name: SELECT_NAME_PROTOCOL.into(),
        placeholder: RichText::plain("协议"),
        options,
        initial: Some(current.to_string()),
        on_change: json!({ "form": FORM_PROTOCOL, "name": name }),
    }
}

/// 「Default provider for DIRECT」下拉。
///
/// openspec/specs/provider-management/spec.md：每个选项的 label 包含 provider 名 + 该 provider 的 default_model
/// （若设置）。`current` 是 `Option<&DefaultSelection>`：`Some(d)` 时高亮
/// `d.provider`，placeholder 文案追加「· 默认 model: <d.model>」让用户看到
/// 当前选择会带哪个 `--model`。
fn render_default_direct_select(
    provider_names: &[String],
    current: Option<&DefaultSelection>,
) -> ChannelElement {
    // 当前选中的 provider 名（用于 `initial` 高亮 + 给每个 option 标注 default_model）。
    let current_provider = current.map(|d| d.provider.clone());
    // 当前 default_selection.model（None / 空都视作「未设」）。
    let current_model = current
        .and_then(|d| d.model.clone())
        .filter(|s| !s.is_empty());
    let mut options: Vec<(String, String)> = Vec::with_capacity(provider_names.len() + 1);
    // 第一项空字符串表示「不选」——与 state 文件的 None 语义一致。
    options.push((String::new(), "（未设置）".into()));
    for n in provider_names {
        options.push((n.clone(), n.clone()));
    }
    // placeholder 文案：默认「选择默认 provider」；有当前 model 时追加，让
    // 用户看到 spawn 时会传哪个 --model。
    let placeholder_text = match current_model.as_deref() {
        Some(m) => format!("选择默认 provider（当前默认 model: {m}）"),
        None => "选择默认 provider".into(),
    };
    ChannelElement::SelectStatic {
        name: SELECT_NAME_DEFAULT_DIRECT.into(),
        placeholder: RichText::plain(placeholder_text),
        options,
        // `current` 为 None 时 initial 也是 None（展示 placeholder）；
        // 当前有 selection 时 initial = provider 名（select_static 只能按
        // option 的 value 高亮）。
        initial: current_provider,
        on_change: json!({ "form": FORM_DEFAULT_DIRECT }),
    }
}

/// 新建子区：两个「＋ 新增」按钮。
fn render_create_sub_section() -> Vec<ChannelElement> {
    vec![
        ChannelElement::Markdown {
            content: "**新建 provider**".into(),
        },
        button_from(
            "＋ 新增（预设）",
            "primary",
            &json!({ "form": FORM_CREATE_PRESET }),
        ),
        button_from(
            "＋ 新增（自定义）",
            "default",
            &json!({ "form": FORM_CREATE_CUSTOM }),
        ),
    ]
}

/// 单行 provider 条目：`CollapsiblePanel`（**默认折叠**），header 一行摘要
/// （名字 + 「DIRECT 默认」标记 + 默认 model），面板内是 markdown 字段 +
/// 四个动作按钮。展开/收起由飞书客户端本地完成，不走服务端回调。
/// `item` 为 `None` 时只渲染折叠面板 + 「未找到该 provider」+「删除」按钮
/// （item 列表与名称来源不一致等异常场景的兜底）。
fn render_provider_row(
    name: &str,
    item: Option<&Item>,
    default_direct: Option<&str>,
) -> ChannelElement {
    let mut elements: Vec<ChannelElement> = Vec::new();

    // markdown 字段行：预设 / Base URL(Anthropic) / Base URL(OpenAI) /
    // API Key 已配置/未配置 / 默认 model。**严禁回显 api_key 明文**。
    let preset = item
        .and_then(|i| i.get("preset").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .unwrap_or("自定义");
    // preset 派生条目不落盘 url —— 从代码表物化展示（跟随代码）。
    let field_or_dash = |i: &Item, field: &str| -> String {
        effective_field(i, field).unwrap_or_else(|| "—".into())
    };
    let (url_anth, url_oai) = match item {
        Some(i) => (
            field_or_dash(i, "base_url_anthropic"),
            field_or_dash(i, "base_url_openai_chat"),
        ),
        None => ("—".into(), "—".into()),
    };
    let api_key_status = match item.and_then(|i| i.get("api_key")) {
        Some(v) if v.as_str().is_some_and(|s| !s.is_empty()) => "已配置",
        _ => "未配置",
    };
    let default_model = item
        .and_then(|i| i.get("default_model").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .unwrap_or("—");

    let body = format!(
        "**预设**：{preset}\n\
         **Base URL (Anthropic)**：{url_anth}\n\
         **Base URL (OpenAI)**：{url_oai}\n\
         **API Key**：{api_key_status}\n\
         **默认 model**：{default_model}"
    );
    elements.push(ChannelElement::Markdown { content: body });

    // 协议 radio（openspec/specs/provider-management/spec.md）：详情面板就地切换 Direct 模式的
    // 协议面（auto / anthropic / openai）。选完直接写 overlay（不走表单
    // 容器）；缺省 "auto" = 旧约定（Anthropic 优先）。
    elements.push(render_protocol_select(name, item));

    // 探测 model 按钮（bead sebas-63f.7 + openspec/specs/provider-management/spec.md）：
    // 仅当 provider 暴露 openai 端点（base_url_openai 非空）时才显示——
    // Anthropic 协议无 `/v1/models` 端点是已知坏掉的，按 spec 隐藏按钮
    // 避免给用户一个必失败的入口。两个端点都设了 → 仍显示（probe 优先
    // 打 OpenAI URL）。
    let has_openai_url = item
        .map(|i| effective_field(i, "base_url_openai_chat").is_some())
        .unwrap_or(false);
    if has_openai_url {
        let probe_value = json!({ "form": FORM_PROBE, "name": name });
        elements.push(button_from("🔍 探测 model 列表", "default", &probe_value));
    }

    // 三个动作按钮：编辑 / 删除 / 设为默认（DIRECT）。
    // 「编辑」走既有 form 的 OP_EDIT 路径：旧 `on_button` 的 provider_forms
    // 分发按 item.preset 自动路由到 preset 或 custom 表单；表单回填逻辑
    // （密钥不回显等）保持原样。
    let edit_value = json!({
        "form": LEGACY_PRESET_FORM,
        "op": "edit",
        "id": name,
    });
    let delete_value = json!({ "form": FORM_DELETE_CONFIRM, "name": name });
    let set_default_value = json!({ "form": FORM_SET_DEFAULT_DIRECT, "name": name });

    elements.push(button_from("编辑", "default", &edit_value));
    elements.push(button_from("删除", "danger", &delete_value));
    elements.push(button_from(
        "设为默认（DIRECT）",
        "primary",
        &set_default_value,
    ));

    // header 一行摘要：`name · <默认 model>`，是 DIRECT 默认时加标记。
    // 保持单行——列表的可扫读性全靠这一行。
    let mut title = name.to_string();
    if default_direct == Some(name) {
        title.push_str(" ✓DIRECT默认");
    }
    if default_model != "—" {
        title.push_str(&format!(" · {default_model}"));
    }

    ChannelElement::CollapsiblePanel(CollapsiblePanel {
        expanded: false,
        header_title: RichText::plain(title),
        icon_token: "down-small-ccm_outlined".into(),
        elements,
    })
}

// ===========================================================================
// Helpers
// ===========================================================================

/// 读条目的有效连接字段：自定义 provider 直接读条目；preset 派生条目
/// 不落盘 url/models——从代码内置 preset 表物化（跟随代码）。
pub(crate) fn effective_field(item: &Item, field: &str) -> Option<String> {
    if let Some(v) = item
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(v.to_string());
    }
    let preset_name = item.get("preset").and_then(Value::as_str)?;
    let p = sebas_provider::config::presets()
        .iter()
        .find(|p| p.name == preset_name)?;
    match field {
        "base_url_anthropic" => p.base_url_anthropic.map(str::to_string),
        "base_url_openai_chat" => p.base_url_openai_chat.map(str::to_string),
        "base_url_openai_responses" => p.base_url_openai_responses.map(str::to_string),
        // 条目 id 视图（卡片表单的 models 字段是逗号分隔文本；能力标记不进
        // 卡片——/provider 卡片 UI 布局按 redesign-provider-models-settings
        // 的 non-goal 不动，落库形状由 store 归一化承担）。
        "models" => Some(
            p.models
                .iter()
                .map(|m| m.id)
                .collect::<Vec<&str>>()
                .join(","),
        ),
        _ => None,
    }
}

/// 供表单「🔍 获取模型列表」按钮复用的取数入口（`crud::ModelFetcher` 的
/// provider 实现）：输入是**尚未入库**的表单值拼出的 item，故不能按名走
/// store op；与 core 抓取 op 共用同一套解析（[`crate::state_store::
/// provider_fetch_target`]：槽位优先级 + 密钥解析）与 HTTP 实现
/// （`sebas_provider::probe::fetch_models`：5s 超时、`data[].id`、错误净化）。
/// 成功返回 model id 列表，失败给单行净化原因。
pub async fn fetch_models_for_item(item: &Item) -> Result<Vec<String>, String> {
    // 进程内 fake：没有上游可抓，探测面给场景模型清单（零网络）。
    if crate::state_store::is_fake_provider_item(item) {
        return Ok(sebas_provider::inprocess::scenario_model_ids());
    }
    let (url, key) = crate::state_store::provider_fetch_target(item)?;
    sebas_provider::probe::fetch_models(&sebas_provider::probe::fetch_client(), &url, key.as_deref())
        .await
}

/// 探测成功结果卡：标题 + URL + bullet list + 每个 model 一个「使用」按钮
/// + 「← 返回」按钮。正文只有 id 列表与 URL 注脚——绝无密钥材料。
fn build_probe_result_card(provider_name: &str, probe_url: &str, models: &[String]) -> ChannelCard {
    let mut card = ChannelCard::new(format!("探测结果：{provider_name}"), "blue");
    card.push_note(format!("抓取端点：{probe_url}"));
    card.push_divider();

    // bullet list 用 markdown 一次性给，比逐行 push_text 紧凑。
    let bullets = models
        .iter()
        .map(|m| format!("- {m}"))
        .collect::<Vec<_>>()
        .join("\n");
    card.push_text(format!("**可用模型（{} 个）**\n{bullets}", models.len()));
    card.push_divider();
    card.push_text("选择一个作为默认 model：");
    card.push_actions(
        models
            .iter()
            .map(|m| {
                ButtonSpec::new(
                    format!("使用 {m}"),
                    "default",
                    json!({
                        "form": FORM_PROBE_APPLY,
                        "name": provider_name,
                        "model": m,
                    }),
                )
            })
            .collect(),
    );
    card.push_divider();
    card.push_actions(vec![ButtonSpec::new(
        "← 返回 Provider 管理",
        "default",
        json!({ "form": FORM_BACK }),
    )]);
    card
}

/// 探测失败 / 无 base_url 时的结果卡：单行说明 + 返回按钮。
fn build_probe_error_card(provider_name: &str, reason: &str) -> ChannelCard {
    let mut card = ChannelCard::new(format!("探测结果：{provider_name}"), "red");
    card.push_text(format!("探测失败：{reason}，请手填默认 model。"));
    card.push_divider();
    card.push_actions(vec![ButtonSpec::new(
        "← 返回 Provider 管理",
        "default",
        json!({ "form": FORM_BACK }),
    )]);
    card
}

/// 列出全部 provider 名（按字母序排序），用于下拉选项。
fn sorted_names(items: &[Item]) -> Vec<String> {
    let mut names: Vec<String> = items
        .iter()
        .filter_map(|i| i.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();
    names.sort();
    names
}

/// 重新渲染主卡并通过 `UpdateCardByMsgId`（有原 message_id）或 `SendCard`
/// （无原 message_id）发出去。
async fn refresh_card(
    handle: &DispatchHandle,
    key: &ChannelKey,
    message_id: Option<String>,
) -> Out {
    let state = provider_state::load();
    let items = match &handle.provider_forms {
        Some(forms) => forms.preset.store.list().await,
        None => Vec::new(),
    };
    let provider_names = sorted_names(&items);
    let card = build_card(&state, &provider_names, &items);
    match message_id {
        Some(msg_id) => Out::UpdateCardByMsgId {
            key: key.clone(),
            msg_id,
            card,
        },
        None => {
            let root_id = handle.reply_target(key).await;
            Out::SendCard {
                key: key.clone(),
                card,
                msg_id: None,
                perm_request_id: None,
                perm_meta: None,
                root_id,
            }
        }
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
// 测试用 STATE_FILE_LOCK 串行化 env 变更：每个 #[tokio::test] 独立 runtime，
// 跨 await 持 std 锁只会让其它测试等待，不构成死锁——这是刻意的。
#[allow(clippy::await_holding_lock)]
mod tests {
    use super::*;
    use crate::crud::{CrudForm, FileStore, ProviderForms};
    use crate::state::SessionMap;
    use sebas_channels::card::FormSpec;
    use std::sync::Arc;

    fn test_key() -> ChannelKey {
        ChannelKey::feishu("oc_test", None)
    }

    fn item(name: &str, preset: Option<&str>) -> Item {
        let mut m = Map::new();
        m.insert("name".into(), Value::String(name.into()));
        if let Some(p) = preset {
            // 新语义：preset 派生条目只带 preset 名 + 用户字段（url/models
            // 跟随代码，不落盘）。
            m.insert("preset".into(), Value::String(p.into()));
            m.insert("api_key".into(), Value::String("sk-secret".into()));
        } else {
            m.insert(
                "base_url_anthropic".into(),
                Value::String("https://custom.example".into()),
            );
            m.insert("api_key_env".into(), Value::String("MY_API_KEY".into()));
        }
        m.insert(
            "default_model".into(),
            Value::String(format!("{name}-model")),
        );
        m
    }

    /// 进程内 fake 行：表单的「获取模型列表」入口零网络返回场景清单（无端点、
    /// 无凭据也不拒绝）。
    #[tokio::test]
    async fn fake_item_fetch_returns_the_scenario_catalogue_without_network() {
        let mut m = Map::new();
        m.insert("name".into(), Value::String("fake".into()));
        m.insert("protocol".into(), Value::String("fake".into()));
        let models = fetch_models_for_item(&m).await.expect("fake probe");
        assert_eq!(models.len(), 9);
        assert!(models.contains(&"test/text".to_string()));
        assert!(models.contains(&"test/error".to_string()));
    }

    /// openspec/specs/provider-management/spec.md：所有走 FileStore / state_store 的测试需要
    /// 构造一个带 FileStore 的 DispatchHandle（与 provider_test.rs 一致）。
    ///
    /// retire-legacy-state-json 3.2/3.4 之后没有文件回退：隔离手段从
    /// 「把 `SEBAS_STATE_FILE` 指到临时文件」换成「装一个全新内存引擎」。
    /// 返回 `(handle, _guard)` —— 调用方必须把 `_guard` 绑到 test 局部：
    /// guard 既持有全局串行锁，也在 drop 时清空引擎。
    ///
    /// `_dir` 仅为调用点签名兼容保留（这些用例不再需要临时目录）。
    fn handle_with(
        _dir: &std::path::Path,
        seed: Vec<Item>,
    ) -> (DispatchHandle, crate::test_engine::EngineGuard) {
        let guard = crate::test_engine::install_fresh();
        let store = FileStore::load("(state store)", "name", seed).unwrap();
        let forms = ProviderForms {
            preset: Arc::new(CrudForm::new(
                FormSpec::new("provider-preset", "Provider（预设）", vec![]),
                "name",
                store.clone(),
            )),
            custom: Arc::new(CrudForm::new(
                FormSpec::new("provider-custom", "Provider（自定义）", vec![]),
                "name",
                store,
            )),
        };
        let (h, _rx) = DispatchHandle::new_with_provider_form(
            SessionMap::new(),
            Default::default(),
            16,
            Some(Arc::new(forms)),
            None,
        );
        (h, guard)
    }

    /// Serialize a neutral card and walk its wire JSON for button payloads.
    fn serialised_button_values(card: &ChannelCard) -> Vec<String> {
        let value = serde_json::to_value(card).expect("card serializes");
        fn walk(v: &Value, out: &mut Vec<String>) {
            if let Value::Object(map) = v {
                if map.get("tag").and_then(Value::as_str) == Some("button")
                    && let Some(Value::Array(beh)) = map.get("behaviors")
                    && let Some(b) = beh.first()
                    && let Some(v) = b.get("value")
                {
                    out.push(v.to_string());
                }
                if let Some(Value::Array(arr)) = map.get("elements") {
                    for child in arr {
                        walk(child, out);
                    }
                }
                if let Some(Value::Object(body)) = map.get("body")
                    && let Some(Value::Array(arr)) = body.get("elements")
                {
                    for child in arr {
                        walk(child, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&value, &mut out);
        out
    }

    fn button_mode_types(card: &ChannelCard) -> std::collections::HashMap<String, String> {
        let value = serde_json::to_value(card).expect("card serializes");
        let mut out = std::collections::HashMap::new();
        fn walk(v: &Value, out: &mut std::collections::HashMap<String, String>) {
            if let Value::Object(map) = v {
                if map.get("tag").and_then(Value::as_str) == Some("button") {
                    let r#type = map
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("default")
                        .to_string();
                    if let Some(Value::Array(beh)) = map.get("behaviors")
                        && let Some(b) = beh.first()
                        && let Some(mode) = b
                            .get("value")
                            .and_then(|v| v.get("mode"))
                            .and_then(Value::as_str)
                    {
                        out.insert(mode.to_string(), r#type);
                    }
                }
                if let Some(Value::Array(arr)) = map.get("elements") {
                    for child in arr {
                        walk(child, out);
                    }
                }
                if let Some(Value::Object(body)) = map.get("body")
                    && let Some(Value::Array(arr)) = body.get("elements")
                {
                    for child in arr {
                        walk(child, out);
                    }
                }
            }
        }
        walk(&value, &mut out);
        out
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn render_main_card_includes_all_sections_and_three_mode_buttons() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let Out::SendCard { card, .. } = out else {
            panic!("expected SendCard");
        };
        let serialised = serde_json::to_string(&card).unwrap();
        assert_eq!(card.title, "Provider 管理");

        // 序列化 JSON 里数 button + select_static 个数。
        // 2 模式 + 2 新建 + 详情面板 4（探测/编辑/删除/设为默认）= 8。
        let button_count = serialised.matches("\"tag\":\"button\"").count();
        assert_eq!(button_count, 8, "2 模式 + 2 新建 + 面板 4 = 8");
        // 两个 select_static：DIRECT 默认 provider（顶部）+ 详情面板的
        // 「协议」radio（openspec/specs/provider-management/spec.md）。
        let sel_count = serialised.matches("\"tag\":\"select_static\"").count();
        assert_eq!(
            sel_count, 2,
            "DIRECT 默认 provider + 详情面板协议 radio = 2"
        );

        // button payload 应携带 form + mode 名。
        for m in ["off", "direct"] {
            assert!(
                serialised.contains(&format!("\"mode\":\"{m}\"")),
                "应渲染模式按钮 {m}：{serialised}"
            );
        }
        assert!(
            !serialised.contains("\"mode\":\"router\""),
            "Router 模式按钮应已移除：{serialised}"
        );
        // 新建按钮。
        assert!(
            serialised.contains(FORM_CREATE_PRESET),
            "应渲染「＋ 新增（预设）」按钮"
        );
        assert!(
            serialised.contains(FORM_CREATE_CUSTOM),
            "应渲染「＋ 新增（自定义）」按钮"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn render_main_card_lists_provider_names_as_collapsed_panels() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(
            dir.path(),
            vec![
                item("openai", Some("openai")),
                item("deepseek", Some("deepseek")),
                item("anthropic", Some("anthropic")),
            ],
        );

        let out = render_main_card(&handle, &test_key()).await;
        let Out::SendCard { card, .. } = out else {
            panic!("expected SendCard");
        };
        let serialised = serde_json::to_string(&card).unwrap();

        for n in ["openai", "deepseek", "anthropic"] {
            assert!(
                serialised.contains(n),
                "列表应包含 provider 名 {n}：{serialised}"
            );
        }
        // 每个 provider 一个折叠面板，且全部默认折叠。
        let panel_count = serialised.matches("\"tag\":\"collapsible_panel\"").count();
        assert_eq!(panel_count, 3, "3 个 provider = 3 个折叠面板");
        assert!(
            !serialised.contains("\"expanded\":true"),
            "所有面板默认折叠：{serialised}"
        );

        // 字母序：anthropic < deepseek < openai。
        let anthropic_pos = serialised.find("anthropic").unwrap();
        let deepseek_pos = serialised.find("deepseek").unwrap();
        let openai_pos = serialised.find("openai").unwrap();
        assert!(
            anthropic_pos < deepseek_pos && deepseek_pos < openai_pos,
            "provider 名应按字母序排列"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mode_buttons_highlight_current_mode() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);

        // 1) Off 默认 → Off primary。
        let out = render_main_card(&handle, &test_key()).await;
        let card = match out {
            Out::SendCard { card, .. } => card,
            _ => panic!(),
        };
        let types = button_mode_types(&card);
        assert_eq!(types.get("off").map(String::as_str), Some("primary"));
        assert_eq!(types.get("direct").map(String::as_str), Some("default"));
        assert!(
            !types.contains_key("router"),
            "Router 模式已移出二期，卡片不应再有按钮"
        );

        // 2) 切到 Direct → Direct primary。
        provider_state::update(|s| {
            s.mode = ProviderMode::Direct {
                provider: "deepseek".into(),
            }
        })
        .unwrap();
        let out = render_main_card(&handle, &test_key()).await;
        let card = match out {
            Out::SendCard { card, .. } => card,
            _ => panic!(),
        };
        let types = button_mode_types(&card);
        assert_eq!(types.get("direct").map(String::as_str), Some("primary"));
        assert_eq!(types.get("off").map(String::as_str), Some("default"));

        // 重置回 Off，避免污染其他测试。
        provider_state::update(|s| s.mode = ProviderMode::Off).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn provider_row_renders_details_inside_collapsed_panel() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let Out::SendCard { card, .. } = out else {
            panic!();
        };
        let serialised = serde_json::to_string(&card).unwrap();

        // 折叠面板（默认折叠）+ 详情字段。
        assert!(
            serialised.contains("\"tag\":\"collapsible_panel\""),
            "每个 provider 应渲染折叠面板：{serialised}"
        );
        assert!(
            serialised.contains("\"expanded\":false"),
            "面板应默认折叠：{serialised}"
        );
        // header 一行摘要含默认 model。
        assert!(
            serialised.contains("deepseek · deepseek-model"),
            "面板 header 应为「name · model」一行摘要：{serialised}"
        );
        assert!(serialised.contains("**预设**"));
        assert!(
            serialised.contains("https://api.deepseek.com/anthropic"),
            "preset 派生条目展示代码表物化的 URL（跟随代码）：{serialised}"
        );
        assert!(serialised.contains("已配置"));
        assert!(serialised.contains("deepseek-model"));

        // api_key 明文绝不出现在卡里。
        assert!(
            !serialised.contains("sk-secret"),
            "api_key 明文不应出现在卡中：{serialised}"
        );

        // 三个动作按钮：编辑 / 删除 / 设为默认（DIRECT）。
        assert!(
            serialised.contains("\"op\":\"edit\"") && serialised.contains("\"id\":\"deepseek\""),
            "编辑按钮 payload 应含 op=edit + id=deepseek"
        );
        assert!(
            serialised.contains(FORM_DELETE_CONFIRM)
                && serialised.contains("\"name\":\"deepseek\""),
            "删除按钮 payload 应含 name=deepseek"
        );
        assert!(
            serialised.contains(FORM_SET_DEFAULT_DIRECT)
                && serialised.contains("\"name\":\"deepseek\""),
            "设为默认按钮 payload 应含 name=deepseek"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn create_buttons_always_rendered_and_empty_list_hint() {
        // 空列表：显示「暂无 provider」提示，新建按钮仍在。
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), Vec::new());
        let out = render_main_card(&handle, &test_key()).await;
        let card = match out {
            Out::SendCard { card, .. } => card,
            _ => panic!(),
        };
        let serialised = serde_json::to_string(&card).unwrap();
        assert!(
            serialised.contains("暂无 provider"),
            "空列表应显示提示：{serialised}"
        );
        assert!(
            serialised.contains(FORM_CREATE_PRESET),
            "应渲染「＋ 新增（预设）」按钮"
        );
        assert!(
            serialised.contains(FORM_CREATE_CUSTOM),
            "应渲染「＋ 新增（自定义）」按钮"
        );
        // 空列表时不应有删除 / 设为默认按钮。
        assert!(
            !serialised.contains(FORM_DELETE_CONFIRM),
            "空列表不应渲染删除按钮"
        );
        assert!(
            !serialised.contains(FORM_SET_DEFAULT_DIRECT),
            "空列表不应渲染设为默认按钮"
        );
    }

    /// lean-workbench-phase1 D5 / provider-management「router mode write」：
    /// 客户端再发 `mode = router` 时按无效请求拒绝，存储保持原值，不写盘。
    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_retired_router_mode_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let payload = json!({ "form": FORM_MODE, "mode": "router" });
        let out = dispatch(&handle, &key, &payload, &BTreeMap::new(), None).await;
        // 仍是刷新卡片（给出诚实反馈），但状态不变。
        assert!(matches!(out, Some(Out::SendCard { .. })));
        let state = provider_state::load();
        assert_eq!(state.mode, ProviderMode::Off, "Router 请求不得写盘");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_mode_to_direct_auto_fills_first_provider() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(
            dir.path(),
            vec![
                item("anthropic", Some("anthropic")),
                item("deepseek", Some("deepseek")),
            ],
        );
        let key = test_key();

        // default_selection 初始 None；切到 Direct 后应自动填
        // 字母序第一个 = "anthropic"。
        let payload = json!({ "form": FORM_MODE, "mode": "direct" });
        let _ = dispatch(&handle, &key, &payload, &BTreeMap::new(), None).await;
        let state = provider_state::load();
        assert_eq!(
            state
                .default_selection
                .as_ref()
                .map(|d| d.provider.as_str()),
            Some("anthropic"),
            "切到 Direct 应自动填字母序第一个 provider"
        );
        assert!(matches!(state.mode, ProviderMode::Direct { .. }));

        // 重置。
        provider_state::update(|s| {
            s.mode = ProviderMode::Off;
            s.default_selection = None;
        })
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_default_direct_writes_state() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let mut fv = BTreeMap::new();
        fv.insert(
            SELECT_NAME_DEFAULT_DIRECT.into(),
            Value::String("deepseek".into()),
        );
        let payload = json!({ "form": FORM_DEFAULT_DIRECT });
        let _ = dispatch(&handle, &key, &payload, &fv, None).await;
        let state = provider_state::load();
        assert_eq!(
            state
                .default_selection
                .as_ref()
                .map(|d| d.provider.as_str()),
            Some("deepseek")
        );

        // 重置。
        provider_state::update(|s| s.default_selection = None).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_delete_removes_item_and_clears_default() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        provider_state::update(|s| {
            s.default_selection = Some(DefaultSelection::new("deepseek"));
        })
        .unwrap();

        let payload = json!({ "form": FORM_DELETE_CONFIRM, "name": "deepseek" });
        let _ = dispatch(&handle, &key, &payload, &BTreeMap::new(), None).await;

        let items = handle
            .provider_forms
            .as_ref()
            .unwrap()
            .preset
            .store
            .list()
            .await;
        assert!(items.is_empty(), "删除后 store 应为空");
        let state = provider_state::load();
        assert!(state.default_selection.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_set_default_direct_writes_state() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let payload = json!({ "form": FORM_SET_DEFAULT_DIRECT, "name": "deepseek" });
        let _ = dispatch(&handle, &key, &payload, &BTreeMap::new(), None).await;
        let state = provider_state::load();
        assert_eq!(
            state
                .default_selection
                .as_ref()
                .map(|d| d.provider.as_str()),
            Some("deepseek")
        );

        // 重置。
        provider_state::update(|s| s.default_selection = None).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_returns_none_for_unknown_form_name() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), Vec::new());
        let key = test_key();
        let payload = json!({ "form": "totally-unknown" });
        let out = dispatch(&handle, &key, &payload, &BTreeMap::new(), None).await;
        assert!(out.is_none(), "未知 form 名应返回 None 让调用方兜底");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn edit_button_payload_uses_legacy_form_name() {
        // 「编辑」按钮必须发 `provider-preset` / `provider-custom` 老 form 名，
        // 让 `on_button` 的旧 provider_forms 分发按 item.preset 路由到正确表单。
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let card = match out {
            Out::SendCard { card, .. } => card,
            _ => panic!(),
        };
        let payloads = serialised_button_values(&card);
        let edit_payload = payloads
            .iter()
            .find(|p| p.contains("\"op\":\"edit\""))
            .expect("应渲染编辑按钮");
        assert!(
            edit_payload.contains(LEGACY_PRESET_FORM)
                && edit_payload.contains("\"id\":\"deepseek\""),
            "编辑按钮 payload 应为 {{form: provider-preset, op: edit, id}}: {edit_payload}"
        );
    }

    /// openspec/specs/provider-management/spec.md：「DIRECT 模式默认 provider」下拉显示 default_selection
    /// 的当前状态：provider 名出现在 placeholder 之外的位置（select_static
    /// 的 initial 字段），有 model 时 placeholder 追加「· 当前默认 model:
    /// <model>」。验证 dropdown 反映新字段。
    #[tokio::test(flavor = "multi_thread")]
    async fn default_direct_dropdown_shows_model_in_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        // 设 default_selection 带 model。
        provider_state::update(|s| {
            s.default_selection = Some(DefaultSelection::with_model("deepseek", "deepseek-chat"));
        })
        .unwrap();

        let out = render_main_card(&handle, &key).await;
        let Out::SendCard { card, .. } = out else {
            panic!("expected SendCard");
        };
        let s = serde_json::to_string(&card).unwrap();

        // placeholder 应包含「当前默认 model: deepseek-chat」。
        assert!(
            s.contains("当前默认 model: deepseek-chat"),
            "placeholder 应包含 default_selection.model：{s}"
        );

        // 重置。
        provider_state::update(|s| s.default_selection = None).unwrap();
    }

    /// openspec/specs/provider-management/spec.md：default_selection 只设 provider 没设 model → placeholder
    /// 用普通版本（不含「· 默认 model」），让用户看不到「虚假的 model」。
    #[tokio::test(flavor = "multi_thread")]
    async fn default_direct_dropdown_placeholder_omits_model_when_none() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        provider_state::update(|s| {
            s.default_selection = Some(DefaultSelection::new("deepseek"));
        })
        .unwrap();

        let out = render_main_card(&handle, &key).await;
        let Out::SendCard { card, .. } = out else {
            panic!("expected SendCard");
        };
        let s = serde_json::to_string(&card).unwrap();

        // 没 model → placeholder 不应出现「当前默认 model」。
        assert!(
            !s.contains("当前默认 model:"),
            "model=None 时 placeholder 不应包含 model 提示：{s}"
        );
        // 但仍应有 placeholder 文本。
        assert!(
            s.contains("选择默认 provider"),
            "应保留 placeholder 基础文本：{s}"
        );

        provider_state::update(|s| s.default_selection = None).unwrap();
    }

    // -------------------------------------------------------------------
    // 探测功能（bead sebas-63f.7）相关测试
    // -------------------------------------------------------------------

    /// provider 行的折叠面板里应出现「🔍 探测 model 列表」按钮，
    /// payload 携带 form=provider-probe 和 name。
    #[tokio::test(flavor = "multi_thread")]
    async fn provider_row_renders_probe_button() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let Out::SendCard { card, .. } = out else {
            panic!();
        };
        let serialised = serde_json::to_string(&card).unwrap();

        assert!(
            serialised.contains(FORM_PROBE) && serialised.contains("\"name\":\"deepseek\""),
            "应渲染「🔍 探测 model 列表」按钮且带 name=deepseek 的 payload：{serialised}"
        );
        assert!(
            serialised.contains("探测 model 列表"),
            "按钮文案应包含「探测 model 列表」：{serialised}"
        );
    }

    /// 抓取 URL 槽位优先级（add-fetch-models 1.1 起 URL 选择/HTTP/解析收敛到
    /// `sebas_provider::probe` + `state_store::provider_fetch_target`，此处只测
    /// 解析入口）：优先 base_url_openai_chat，回退 responses、anthropic。
    #[test]
    fn provider_fetch_target_prefers_openai_then_anthropic() {
        let mut item = Map::new();
        item.insert(
            "base_url_openai_chat".into(),
            Value::String("https://api.openai.com/v1".into()),
        );
        let (url, _key) = crate::state_store::provider_fetch_target(&item).unwrap();
        assert_eq!(url, "https://api.openai.com/v1/models");

        // 同时给两个：openai chat 胜出（单 URL 选择，失败不回退 anthropic）。
        item.insert(
            "base_url_anthropic".into(),
            Value::String("https://api.anthropic.com".into()),
        );
        let (url, _key) = crate::state_store::provider_fetch_target(&item).unwrap();
        assert_eq!(url, "https://api.openai.com/v1/models");

        // 只有 anthropic：best-effort 探测 /v1/models。
        let mut item = Map::new();
        item.insert(
            "base_url_anthropic".into(),
            Value::String("https://api.anthropic.com/".into()),
        );
        let (url, _key) = crate::state_store::provider_fetch_target(&item).unwrap();
        assert_eq!(url, "https://api.anthropic.com/v1/models");
    }

    /// 抓取目标解析：两个 base_url 都没设 → 错误（不发上游请求）。
    #[test]
    fn provider_fetch_target_errors_when_no_base_url() {
        let item = Map::new();
        assert!(crate::state_store::provider_fetch_target(&item).is_err());

        let mut item = Map::new();
        item.insert("base_url_openai_chat".into(), Value::String("".into()));
        item.insert("base_url_anthropic".into(), Value::String("".into()));
        assert!(crate::state_store::provider_fetch_target(&item).is_err());
    }

    /// dispatch 路径：FORM_PROBE_APPLY 把 `default_model` 写到 store。
    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_probe_apply_updates_default_model() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let payload = json!({
            "form": FORM_PROBE_APPLY,
            "name": "deepseek",
            "model": "deepseek-reasoner",
        });
        let _ = dispatch(&handle, &key, &payload, &BTreeMap::new(), None).await;

        let store = &handle.provider_forms.as_ref().unwrap().preset.store;
        let updated = store.get("deepseek").await.unwrap();
        assert_eq!(
            updated.get("default_model").and_then(Value::as_str),
            Some("deepseek-reasoner"),
            "应用结果应把 default_model 写回 store"
        );
    }

    /// dispatch 路径：FORM_BACK 直接刷回主卡（Out::SendCard / UpdateCard）。
    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_back_refreshes_main_card() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();
        let payload = json!({ "form": FORM_BACK });
        let out = dispatch(&handle, &key, &payload, &BTreeMap::new(), None).await;
        assert!(out.is_some(), "FORM_BACK 应被 provider_card 接管");
    }

    /// dispatch 路径：probe 按钮路由存在（FORM_PROBE）。走本地 mock 上游
    /// （add-fetch-models 起 card 探测改调 core 抓取 op，绝不外联真实
    /// provider URL）：mock 可达 → 成功结果卡。
    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_probe_emits_card() {
        // 最小 HTTP server：返回 openai-compatible models 列表。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in listener.incoming().flatten() {
                let mut s = stream;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let body = r#"{"object":"list","data":[{"id":"card-m1"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let mut custom_item = item("card-probe", None);
        custom_item.insert(
            "base_url_openai_chat".into(),
            Value::String(format!("http://{addr}/v1")),
        );
        let (handle, _guard) = handle_with(dir.path(), vec![custom_item]);
        let key = test_key();

        let payload = json!({ "form": FORM_PROBE, "name": "card-probe" });
        let out = dispatch(&handle, &key, &payload, &BTreeMap::new(), None).await;
        let out = out.expect("FORM_PROBE 应被 provider_card 接管");
        let Out::SendCard { card, .. } = &out else {
            panic!("expected SendCard, got {out:?}");
        };
        let s = serde_json::to_string(card).unwrap();
        assert!(s.contains("card-m1"), "成功结果卡列出 mock 返回的 id: {s}");
    }

    /// build_probe_error_card：reason 文本进入卡片正文（用户能看见原因）。
    #[test]
    fn build_probe_error_card_includes_reason() {
        let card = build_probe_error_card("deepseek", "timeout after 5s");
        let s = serde_json::to_string(&card).unwrap();
        assert!(s.contains("deepseek"), "卡片标题含 provider 名: {s}");
        assert!(s.contains("timeout after 5s"), "卡片正文含 reason: {s}");
        assert!(s.contains("请手填默认 model"), "卡片正文含兜底提示: {s}");
        assert!(s.contains(FORM_BACK), "卡片底部应有返回按钮: {s}");
    }

    /// openspec/specs/provider-management/spec.md：详情面板里的「协议」radio。选项 = auto /
    /// anthropic / openai；initial 跟随 item.protocol（缺省 auto）。
    #[tokio::test(flavor = "multi_thread")]
    async fn provider_row_renders_protocol_radio_with_three_options() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let Out::SendCard { card, .. } = out else {
            panic!("expected SendCard");
        };
        let serialised = serde_json::to_string(&card).unwrap();

        // select_static 节点：name=provider_protocol，payload form=provider-set-protocol + name=deepseek。
        assert!(
            serialised.contains("provider_protocol"),
            "详情面板应渲染协议 radio：{serialised}"
        );
        assert!(
            serialised.contains(FORM_PROTOCOL) && serialised.contains("\"name\":\"deepseek\""),
            "协议 radio 的 on_change payload 应带 form=provider-set-protocol + name：{serialised}"
        );
        // 三档选项都应出现（label 文案）。
        assert!(
            serialised.contains("Auto（Anthropic 优先）"),
            "应含 auto 选项 label：{serialised}"
        );
        assert!(
            serialised.contains("\"Anthropic\""),
            "应含 anthropic 选项 label：{serialised}"
        );
        assert!(
            serialised.contains("\"OpenAI\""),
            "应含 openai 选项 label：{serialised}"
        );
        // 缺省值（item 没 protocol）→ initial=auto。
        assert!(
            serialised.contains("\"initial\":\"auto\""),
            "缺省 initial 应为 auto：{serialised}"
        );
    }

    /// openspec/specs/provider-management/spec.md：item 已有 `protocol=openai` → initial 也跟
    /// 显式值（刷新后下拉不会重置回 auto）。
    #[tokio::test(flavor = "multi_thread")]
    async fn protocol_radio_reflects_existing_value() {
        let dir = tempfile::tempdir().unwrap();
        let mut ds_item = item("deepseek", Some("deepseek"));
        ds_item.insert("protocol".into(), Value::String("openai".into()));
        let (handle, _guard) = handle_with(dir.path(), vec![ds_item]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let card = match out {
            Out::SendCard { card, .. } => card,
            _ => panic!(),
        };
        let serialised = serde_json::to_string(&card).unwrap();
        assert!(
            serialised.contains("\"initial\":\"openai\""),
            "initial 应跟 item.protocol：{serialised}"
        );
    }

    /// openspec/specs/provider-management/spec.md：dispatch FORM_PROTOCOL 把选中的 protocol
    /// 写回 store，其它字段不动。
    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_protocol_writes_to_store() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _guard) = handle_with(dir.path(), vec![item("deepseek", Some("deepseek"))]);
        let key = test_key();

        let mut fv = BTreeMap::new();
        fv.insert(SELECT_NAME_PROTOCOL.into(), Value::String("openai".into()));
        let payload = json!({ "form": FORM_PROTOCOL, "name": "deepseek" });
        let out = dispatch(&handle, &key, &payload, &fv, None).await;
        assert!(out.is_some(), "FORM_PROTOCOL 应被 provider_card 接管");

        let store = &handle.provider_forms.as_ref().unwrap().preset.store;
        let updated = store.get("deepseek").await.unwrap();
        assert_eq!(
            updated.get("protocol").and_then(Value::as_str),
            Some("openai"),
            "dispatch 应把 openai 写回 store"
        );
        // 其它用户字段（api_key）原样不动；preset 派生条目不落盘 url。
        assert!(
            updated.contains_key("api_key"),
            "其它字段不应被 protocol 写入抹掉"
        );
        assert!(
            !updated.contains_key("base_url_anthropic"),
            "preset 派生条目不应落盘 base_url"
        );
    }

    /// openspec/specs/provider-management/spec.md：dispatch FORM_PROTOCOL 收到非法值（不在
    /// auto/anthropic/openai 三档内）→ 忽略（store 不变）。
    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_protocol_rejects_invalid_value() {
        let dir = tempfile::tempdir().unwrap();
        let mut ds_item = item("deepseek", Some("deepseek"));
        ds_item.insert("protocol".into(), Value::String("anthropic".into()));
        let (handle, _guard) = handle_with(dir.path(), vec![ds_item]);
        let key = test_key();

        let mut fv = BTreeMap::new();
        fv.insert(SELECT_NAME_PROTOCOL.into(), Value::String("bogus".into()));
        let payload = json!({ "form": FORM_PROTOCOL, "name": "deepseek" });
        let _ = dispatch(&handle, &key, &payload, &fv, None).await;

        let store = &handle.provider_forms.as_ref().unwrap().preset.store;
        let updated = store.get("deepseek").await.unwrap();
        assert_eq!(
            updated.get("protocol").and_then(Value::as_str),
            Some("anthropic"),
            "非法 protocol 值应被忽略，不覆盖原值"
        );
    }

    /// 没有 preset 字段的 custom provider，其折叠面板里仍出探测按钮
    /// （custom provider 也可探测 /v1/models）。
    #[tokio::test(flavor = "multi_thread")]
    async fn details_panel_shows_probe_button_for_custom_provider() {
        // 构造无 preset 字段的 custom provider item。
        let dir = tempfile::tempdir().unwrap();
        let mut custom_item = item("my-proxy", None);
        custom_item.insert(
            "base_url_openai_chat".into(),
            Value::String("https://my-proxy.example/v1".into()),
        );
        let (handle, _guard) = handle_with(dir.path(), vec![custom_item]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let card_json = match &out {
            Out::SendCard { card, .. } => serde_json::to_string(card).unwrap(),
            _ => panic!("expected SendCard, got {out:?}"),
        };
        assert!(
            card_json.contains(FORM_PROBE),
            "custom provider 的详情面板也应含探测按钮: {card_json}"
        );
    }

    /// openspec/specs/provider-management/spec.md：仅 OpenAI 端点的 provider 仍渲染探测按钮。
    /// 双协议 provider 的探测优先打 OpenAI URL，所以有 openai URL 即显示。
    #[tokio::test(flavor = "multi_thread")]
    async fn details_panel_shows_probe_button_when_only_openai_url_set() {
        // 自定义 provider：只有 base_url_openai、无 base_url_anthropic。
        let dir = tempfile::tempdir().unwrap();
        let mut custom_item = item("oai-only", None);
        custom_item.insert(
            "base_url_openai_chat".into(),
            Value::String("https://oai-only.example/v1".into()),
        );
        // 显式移除 anthropic URL（item() helper 默认会填它）。
        custom_item.remove("base_url_anthropic");
        let (handle, _guard) = handle_with(dir.path(), vec![custom_item]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let card_json = match &out {
            Out::SendCard { card, .. } => serde_json::to_string(card).unwrap(),
            _ => panic!("expected SendCard, got {out:?}"),
        };
        assert!(
            card_json.contains(FORM_PROBE),
            "openai-only provider 的详情面板应含探测按钮: {card_json}"
        );
    }

    /// openspec/specs/provider-management/spec.md：仅 Anthropic 端点的 provider **不**渲染
    /// 探测按钮——Anthropic 协议无 `/v1/models` 端点是已知坏掉的，按
    /// spec 隐藏入口避免用户点必失败的按钮。
    #[tokio::test(flavor = "multi_thread")]
    async fn details_panel_hides_probe_button_when_only_anthropic_url_set() {
        // 自定义 provider：只有 base_url_anthropic、无 base_url_openai。
        let dir = tempfile::tempdir().unwrap();
        let mut custom_item = item("anth-only", None);
        // item() helper 在 preset=None 时填了 base_url_anthropic；
        // 显式确认没有 base_url_openai（应一直都没有），并写一个干净的 anthropic URL。
        custom_item.remove("base_url_openai_chat");
        custom_item.insert(
            "base_url_anthropic".into(),
            Value::String("https://anth-only.example".into()),
        );
        let (handle, _guard) = handle_with(dir.path(), vec![custom_item]);
        let key = test_key();

        let out = render_main_card(&handle, &key).await;
        let card_json = match &out {
            Out::SendCard { card, .. } => serde_json::to_string(card).unwrap(),
            _ => panic!("expected SendCard, got {out:?}"),
        };
        assert!(
            !card_json.contains(FORM_PROBE),
            "anthropic-only provider 的详情面板**不**应含探测按钮: {card_json}"
        );
        // 编辑 / 删除 / 设默认 这三个动作按钮仍应出现（条件渲染仅影响探测按钮）。
        assert!(
            card_json.contains(FORM_DELETE_CONFIRM) && card_json.contains("\"name\":\"anth-only\""),
            "动作按钮应正常渲染: {card_json}"
        );
    }

    /// dispatch FORM_PROBE：探测响应是 HTTP 401 → 错误卡里含 401 信息。
    /// 用 std::net::TcpListener 起一个最小 HTTP server 返回 401。
    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_probe_handles_401_with_error_card() {
        // 起一个最小 HTTP server：任何路径都回 401 + 一个固定 JSON。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in listener.incoming().flatten() {
                let mut s = stream;
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let body = r#"{"error":{"message":"invalid api key","type":"auth"}}"#;
                let resp = format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let mut custom_item = item("test401", None);
        custom_item.insert(
            "base_url_openai_chat".into(),
            Value::String(format!("http://{addr}/v1")),
        );
        let (handle, _guard) = handle_with(dir.path(), vec![custom_item]);
        let key = test_key();

        let payload = json!({ "form": FORM_PROBE, "name": "test401" });
        let out = dispatch(&handle, &key, &payload, &BTreeMap::new(), None)
            .await
            .expect("FORM_PROBE 路由存在");
        let card = match out {
            Out::SendCard { card, .. } => serde_json::to_string(&card).unwrap(),
            _ => panic!("expected SendCard"),
        };
        // 错误卡：标题红色 + reason 含 401
        assert!(card.contains("401"), "错误卡应含 HTTP 状态码: {card}");
        assert!(card.contains("探测失败"), "错误卡应有失败前缀: {card}");
    }

    /// add-fetch-models 2.2 验收：成功结果卡与失败错误卡都绝不携带密钥
    /// 材料（明文 api_key、api_key_env 名、env 值均不出现在卡片文本）。
    #[tokio::test(flavor = "multi_thread")]
    async fn probe_cards_never_carry_key_material() {
        // 失败场景：mock 401（reason 只含状态码）。
        let fail_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let fail_addr = fail_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in fail_listener.incoming().flatten() {
                let mut s = stream;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let body = r#"{"error":{"message":"upstream auth bomb"}}"#;
                let resp = format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        // 成功场景：mock 200。
        let ok_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ok_addr = ok_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in ok_listener.incoming().flatten() {
                let mut s = stream;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let body = r#"{"object":"list","data":[{"id":"secret-check-m"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        for (name, base, expect_id) in [
            ("key-leak-fail", format!("http://{fail_addr}/v1"), false),
            ("key-leak-ok", format!("http://{ok_addr}/v1"), true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut custom_item = item(name, None);
            custom_item.insert("base_url_openai_chat".into(), Value::String(base));
            custom_item.insert("api_key".into(), Value::String("sk-card-secret-77".into()));
            custom_item.insert(
                "api_key_env".into(),
                Value::String("CARD_TEST_SECRET_ENV".into()),
            );
            let (handle, _guard) = handle_with(dir.path(), vec![custom_item]);
            let key = test_key();

            let payload = json!({ "form": FORM_PROBE, "name": name });
            let out = dispatch(&handle, &key, &payload, &BTreeMap::new(), None)
                .await
                .expect("FORM_PROBE 路由存在");
            let card = match out {
                Out::SendCard { card, .. } => serde_json::to_string(&card).unwrap(),
                _ => panic!("expected SendCard"),
            };
            assert!(
                !card.contains("sk-card-secret-77"),
                "卡片不含明文 key: {card}"
            );
            assert!(
                !card.contains("CARD_TEST_SECRET_ENV"),
                "卡片不含 env 名: {card}"
            );
            if expect_id {
                assert!(card.contains("secret-check-m"), "成功卡列出 id: {card}");
                assert!(!card.contains("Bearer"), "成功卡不含认证头痕迹: {card}");
            } else {
                assert!(card.contains("401"), "失败卡只显示净化状态码: {card}");
                assert!(
                    !card.contains("upstream auth bomb"),
                    "失败卡不回显上游 body: {card}"
                );
            }
        }
    }

    /// dispatch FORM_PROBE：探测成功时把官方返回的 model 列表写回 store 的
    /// `models` 目录字段（官方 `/models` 接口是 model 列表的权威来源）。
    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_route_for_probe_writes_models_catalog_on_success() {
        // 最小 HTTP server：返回 openai-compatible 的 models 列表。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in listener.incoming().flatten() {
                let mut s = stream;
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let body = r#"{"object":"list","data":[{"id":"m-pro"},{"id":"m-flash"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let mut custom_item = item("local", None);
        custom_item.insert(
            "base_url_openai_chat".into(),
            Value::String(format!("http://{addr}/v1")),
        );
        let (handle, _guard) = handle_with(dir.path(), vec![custom_item]);
        let key = test_key();

        let payload = json!({ "form": FORM_PROBE, "name": "local" });
        let out = dispatch(&handle, &key, &payload, &BTreeMap::new(), None)
            .await
            .expect("FORM_PROBE 路由存在");
        let card = match out {
            Out::SendCard { card, .. } => serde_json::to_string(&card).unwrap(),
            _ => panic!("expected SendCard"),
        };
        assert!(card.contains("m-pro"), "结果卡应列出探测到的 model: {card}");

        let store = &handle.provider_forms.as_ref().unwrap().preset.store;
        let updated = store.get("local").await.unwrap();
        assert_eq!(
            updated.get("models").and_then(Value::as_str),
            Some("m-pro,m-flash"),
            "探测成功应把 model 列表写回 models 目录字段"
        );
    }
}
