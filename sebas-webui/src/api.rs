//! JSON API for the WebUI frontend: HTTP endpoints under `/api/*` and the
//! WebSocket realtime channel at `/ws`.
//!
//! This module is the client-agnostic contract documented in the
//! `webui-api` capability: every SPA view (and any future local client)
//! consumes it. All session data flows through the `SessionBackend` seam —
//! handlers never know whether the session authority is in-process
//! (`core --webui`) or across the core session channel (standalone webui).

use crate::auth::Identity;
use crate::events::{WebUiEvent, notification_frame};
use crate::models::{CardConfigInfo, ConversationEntryView, SessionStatus};
use crate::routes::{
    build_session_rows, decode_session_key, encode_channel_key, encode_session_key,
    format_relative_time, format_uptime, session_summary,
};
use crate::server::WebUiState;
use crate::session_backend::{Reachability, SessionRejection};
use crate::user_store::StoreError;
use crate::ws_rpc::{Frame, JsonCodec, ResponseFrame, WsCodec};
use axum::Extension;
use axum::Json;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use sebas_dispatch::{SessionEvent, SessionInfo};
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

/// How often the server pings connected WebSocket clients to keep the
/// connection (and intermediaries) alive.
const WS_PING_INTERVAL: Duration = Duration::from_secs(15);

/// Uniform JSON error body: `{ "error": "..." }` with a status code.
pub(crate) fn api_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

/// Map a typed backend rejection onto the HTTP surface. Rejections never
/// mutate state, so the error text can be the rejection's own wording.
fn rejection_response(rej: SessionRejection) -> Response {
    let status = match &rej {
        SessionRejection::UnknownSession { .. } => StatusCode::NOT_FOUND,
        SessionRejection::Unavailable { .. } => StatusCode::SERVICE_UNAVAILABLE,
        SessionRejection::BackendUnavailable { .. } => StatusCode::CONFLICT,
        SessionRejection::UnusableProjectDir | SessionRejection::Capacity { .. } => {
            StatusCode::BAD_REQUEST
        }
        // workbench-turn-queue 5.1/D7：满队列 409（4xx 点名上限）；pending
        // 管理拒绝按原因映射——未知 404、已开始/越优先 409、越界 400。
        SessionRejection::QueueFull { .. } => StatusCode::CONFLICT,
        SessionRejection::PendingRejected { reason } => match reason {
            crate::session_backend::PendingReason::Unknown => StatusCode::NOT_FOUND,
            crate::session_backend::PendingReason::AlreadyStarted
            | crate::session_backend::PendingReason::PriorityConflict => StatusCode::CONFLICT,
            crate::session_backend::PendingReason::OutOfRange => StatusCode::BAD_REQUEST,
        },
        // workbench-interaction-polish 1.1：空闲会话的取消是可重试的冲突——
        // 会话还在、只是没有在飞 turn 可停（409 而非 404，与「未知会话」区分）。
        SessionRejection::Idle { .. } => StatusCode::CONFLICT,
        // （unify-ipc-protocol-home 6.1）看不懂的拒绝码：不能假装它是 4xx
        // 语义（那会把"我不认识"说成"你的请求有问题"）。502 如实表达
        // "上游（core）给了一个我解释不了的答复"，文案由 rejection 自己给。
        SessionRejection::Unknown => StatusCode::BAD_GATEWAY,
    };
    api_error(status, rej.to_string())
}

// ---- Read endpoints ----

/// GET /api/summary — dashboard overview: counts, uptime, focused session.
pub async fn summary(State(state): State<WebUiState>) -> Response {
    let infos = state.backend.snapshot().await;
    let focused = state.backend.focused().await;
    let reachability = state.backend.reachability().await;
    let (rows, active, dormant, spawning) = build_session_rows(&infos, focused.as_ref());
    // fix-webui-streaming-liveness 3.1（D3）：聚焦会话只带元信息，**不带**
    // transcript（entries 键移除）——正文一律走 detail 游标路径
    // （/api/sessions/{key}?entries_after=<cursor>），summary 响应回到 KB 级。
    let active_session = focused.as_ref().and_then(|f| {
        infos
            .iter()
            .find(|i| i.channel == f.channel.as_str() && i.key == f.reference)
            .map(session_summary)
    });

    let data = json!({
        "active_count": active,
        "dormant_count": dormant,
        "spawning_count": spawning,
        "total_sessions": active + dormant + spawning,
        "uptime": format_uptime(state.started_at.elapsed()),
        "recent_sessions": rows,
        "active_session": active_session,
        "active_session_key": focused.as_ref().map(encode_session_key),
        "reachability": reachability_payload(&reachability),
        // wire-webui-sebas-agent-e2e：双执行体的逐体可用性。前端 composer 按
        // 此渲染（缺凭据的 native 禁选 + cause 标注）；后端不区分执行体时
        // 省略该段（前端降级为只看整体 reachability）。
        "execution_bodies": state
            .backend
            .execution_bodies()
            .await
            .map(|bodies| serde_json::to_value(bodies).unwrap_or_default()),
    });
    Json(data).into_response()
}

/// Serialize the reachability report for the composer gate. Only the
/// unreachable branches carry a cause plus the machine-readable `kind`
/// discriminator (cover-core-channel-test-gaps A1.1, design D1: the frontend
/// picks its banner wording from `kind`, never from cause string matching);
/// reachable is just `{}`.
fn reachability_payload(r: &Reachability) -> serde_json::Value {
    match r {
        Reachability::Reachable => json!({ "ok": true }),
        Reachability::StartupFailed { cause } => {
            json!({ "ok": false, "kind": "startup_failed", "cause": cause })
        }
        Reachability::AuthRejected { cause } => {
            json!({ "ok": false, "kind": "auth_rejected", "cause": cause })
        }
        Reachability::Disconnected { cause } => {
            json!({ "ok": false, "kind": "disconnected", "cause": cause })
        }
    }
}

/// （add-core-reachability-ws-push D5）`Reachability` → 翻转推送事件的转换。
/// 与 [`reachability_payload`] 是同一映射的两张皮——drift 由 ws 集成测试
/// 钉死（推送帧 params 必须逐字段等于 get 响应）。
fn reachability_event(r: Reachability) -> WebUiEvent {
    match r {
        Reachability::Reachable => WebUiEvent::CoreReachability {
            ok: true,
            kind: None,
            cause: None,
        },
        Reachability::StartupFailed { cause } => WebUiEvent::CoreReachability {
            ok: false,
            kind: Some("startup_failed"),
            cause: Some(cause),
        },
        Reachability::AuthRejected { cause } => WebUiEvent::CoreReachability {
            ok: false,
            kind: Some("auth_rejected"),
            cause: Some(cause),
        },
        Reachability::Disconnected { cause } => WebUiEvent::CoreReachability {
            ok: false,
            kind: Some("disconnected"),
            cause: Some(cause),
        },
    }
}

/// GET /api/sessions — every session row plus counts, focused-first.
/// Runs archive cleanup before returning.
pub async fn sessions_list(State(state): State<WebUiState>) -> Response {
    crate::archive::cleanup_expired();
    let infos = state.backend.snapshot().await;
    let focused = state.backend.focused().await;
    let (rows, active, dormant, spawning) = build_session_rows(&infos, focused.as_ref());

    let data = json!({
        "recent_sessions": rows,
        "active_count": active,
        "dormant_count": dormant,
        "spawning_count": spawning,
        "total_sessions": active + dormant + spawning,
        "active_session_key": focused.as_ref().map(encode_session_key),
    });
    Json(data).into_response()
}

/// （conversation-incremental-sync 1.1）`GET /api/sessions/{key}` 的 query
/// 参数。`entries_after` 有值 = 增量读；缺省/无参 = 全量（现行为）。
#[derive(Deserialize)]
pub struct SessionDetailQuery {
    /// 增量游标：只返回 `position` 严格大于该值的条目。非数字值由 axum
    /// 的 Query 提取器直接 400 拒绝（不静默当全量）。
    #[serde(default)]
    pub entries_after: Option<u64>,
}

/// GET /api/sessions/{key} — session detail with the rendered transcript.
/// A successful read focuses the session, same as the former detail page
/// visit (a display pointer only; it never changes message routing).
pub async fn session_detail(
    State(state): State<WebUiState>,
    Path(key): Path<String>,
    Query(query): Query<SessionDetailQuery>,
) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    // add-workspace-root 2.3：越界本机项目的会话拒绝查看（先于聚焦——拒绝
    // 不改变任何状态，包括 focus 指针）。
    if let Some(rej) = out_of_scope_session_rejection(&state, &session_key).await {
        return rej;
    }

    let infos = state.backend.snapshot().await;
    let info = match infos
        .iter()
        .find(|i| i.channel == session_key.channel.as_str() && i.key == session_key.reference)
    {
        Some(i) => i,
        None => return api_error(StatusCode::NOT_FOUND, "Session not found"),
    };

    // Reading the detail focuses this session in the dashboard.
    state.backend.set_focus(Some(session_key.clone())).await;

    // A known session with no readable transcript yet renders empty
    // rather than failing the view.
    // conversation-incremental-sync 1.1：`entries_after` 有值 = 增量读——
    // 只回 position 严格大于游标的条目。注意 seam `turns(key, from)` 是
    // `>= from` 闭区间语义，这里 +1 对齐成开区间；缺省传 0 = 全量（现
    // 行为）。游标超过最大 position 时得到空序列，其余 payload 字段照常。
    let from = query.entries_after.map_or(0, |n| n.saturating_add(1));
    let entries: Vec<sebas_dispatch::TurnEntry> = state
        .backend
        .turns(session_key.clone(), from)
        .await
        .unwrap_or_default();
    // workbench-conversation-view 1.1/1.2（design D1/D2）：payload 是一条
    // 有序条目序列（提交与 agent 输出同序，position 单调），`user_prompt` 与
    // `body` 退役。`kind` 随条目透传（prompt = 操作员提交），渲染类型
    // `element_type` 保留 core 的 thinking/tool/error 标记，让前端把回合内
    // 的 thinking 折叠、工具收组、错误单独呈现。时间戳随条目走，前端据此
    // 渲染 flush-left 时间并把未读 seam 锚到稳定身份上。
    // add-domain-layer 3.4：字段罗列收进唯一 From 转换；遗留类型归一策略
    // 见 `with_normalized_element_type`。
    let conversation: Vec<ConversationEntryView> = entries
        .iter()
        .map(|e| ConversationEntryView::from(e).with_normalized_element_type())
        .collect();

    // （round3 7.1 review 补口，与 session_phase_frame 同款合并）泊车维度
    // 本地/远端二选一后并入派生——detail 漏并会让 dashboard 把泊车中的会话
    // 喂成 working，前端 waiting 退避对账永远到不了位。
    let parked = info
        .remote
        .as_ref()
        .map_or(info.parked_approvals, |r| r.parked_approvals);
    let derived =
        SessionStatus::derive(&info.status, info.phase.as_ref()).with_parked_approvals(parked);

    let mut data = json!({
        "channel": info.channel,
        "reference": info.key,
        "session_id": info.session_id,
        "status": info.status,
        "status_label": derived.label(),
        "status_slug": derived.slug(),
        "status_glyph": derived.glyph(),
        "entries": conversation,
        // The seam does not transport the core's msg-id bookkeeping; the
        // SPA tolerates a null here.
        "msg_id": Option::<String>::None,
        "last_active": format_relative_time(info.last_active_unix),
        // （fix-webui-qa-round2 3.3）unix 原值随 detail 下发：前端按本机时钟
        // 持续重渲「last active」相对时间——服务端预格式化串只在数据事件时
        // 刷新，曾把头部计时冻结在取值瞬间。
        "last_active_unix": info.last_active_unix,
        "encoded_key": encode_session_key(&session_key),
        // （add-acp-model-selection）会话模型面：无模型选项的 agent（如
        // Claude）这两个字段为 null —— 前端不显示模型 UI。
        "current_model": info.current_model,
        "available_models": info.available_models,
        // （add-agent-mode-selection）权限模式：desired = 操作者期望（创建/
        // 切换立即反映），effective = 执行体回报的实际生效值；两者都可能为
        // null（agent 默认行为 / 执行体未声称生效）。远端会话另有 remote
        // 视图的同名字段，值同源。
        "desired_mode": info.desired_mode,
        "effective_mode": info.effective_mode,
        // （add-composer-agent-binding）创建时绑定的 agent kind；null = 默认。
        "agent_kind": info.agent_kind,
        // （agent-task-center 6.1/9.1）会话推进的 beads 任务 id；null = 非任务
        // 会话。会话头「Task bd-XX」回链的数据源。
        "task_id": info.task_id,
        // （add-webui-round7-gaps 1.1）会话累计 token 用量（引擎快照透传）。
        // null = 引擎尚无 usage 事件（通用 ACP 无 token 上报——前端如实标
        // 「未上报」，不以 0 冒充）。
        "usage": info.usage,
        // 绑定的项目，按稳定 id（workbench-agent-wire-fix 2.5）；null = inbox。
        // 8.1：id 由 `(节点, 路径)` 派生（远端会话不属于本机同路径项目）。
        "project_id": crate::projects::project_id_for_session(info),
        // 8.2/8.3/8.4/8.5：节点/状态/成因/mode/悬空审批整块透传（null = 本机）。
        "remote": info.remote,
        // workbench-turn-queue 6.1：待生效提交全量视图（投递序，staging 先于
        // turn；每条带稳定 id/文本/位置/处置/优先标记）。
        "pending": serde_json::to_value(&info.pending).unwrap_or_default(),
        // rail-declutter-unread：会话的可见回复段数——transcript 标记已读时
        // 以它推进浏览器读锚（seam 与徽标共用，D3）。
        "msg_count": info.msg_count,
        // （session-parallel-liveness-and-unread-polish 1.3）spawn 失败原因
        // 原文（SessionInfo 透传）。None 不插键——非失败会话的 wire 干净。
    });
    if let Some(reason) = &info.spawn_failure_reason {
        data["spawn_failure_reason"] = serde_json::Value::String(reason.clone());
    }
    // （session-slash-commands 2.2）会话命令表（composer 面板数据源）。空表
    // 不插键——旧前端看到的 detail 形状不变（新 core + 旧前端兼容）。
    if !info.available_commands.is_empty() {
        data["available_commands"] =
            serde_json::to_value(&info.available_commands).unwrap_or_default();
    }
    // fix-pending-queue-liveness 2.3：回合占用事实（同 summary 的插键规则：
    // 只在 true 时上 wire，键缺省 = 前端回退 status_slug === 'working'）。
    if info.turn_engaged {
        data["turn_engaged"] = serde_json::Value::Bool(true);
    }
    Json(data).into_response()
}

/// GET /api/settings — card config and basic router info. 状态库可用时（
/// add-state-store 5.2）card config 从 backend 实时读取；否则回退启动快照。
pub async fn settings(State(state): State<WebUiState>) -> Response {
    // 尝试从后端状态库读最新 settings（CardConfig 形状）。
    let card_config_info = match state.backend.state_snapshot("settings").await {
        Some(v) => {
            // v 是 CardConfig 的形状；转成 CardConfigInfo。
            let theme_color = v
                .get("theme_color")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&state.card_config.theme_color)
                .to_string();
            let fold_long_output = v
                .get("fold_long_output")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(state.card_config.fold_long_output);
            let thinking = v
                .get("thinking")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("{:?}", state.card_config.thinking));
            let max_user_text_chars = v
                .get("max_user_text_chars")
                .and_then(serde_json::Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(state.card_config.max_user_text_chars);
            let max_tool_output_chars = v
                .get("max_tool_output_chars")
                .and_then(serde_json::Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(state.card_config.max_tool_output_chars);
            CardConfigInfo {
                theme_color,
                fold_long_output,
                thinking_display: thinking,
                max_user_text_chars,
                max_tool_output_chars,
            }
        }
        None => CardConfigInfo {
            theme_color: state.card_config.theme_color.clone(),
            fold_long_output: state.card_config.fold_long_output,
            thinking_display: format!("{:?}", state.card_config.thinking),
            max_user_text_chars: state.card_config.max_user_text_chars,
            max_tool_output_chars: state.card_config.max_tool_output_chars,
        },
    };

    // fix-webui-detached-status：provider 列表取状态库真源（两种部署形态
    // 同源，运行期经 admin API 的增删改免重启可见）；真源不可达时如实标注
    // `providers_available: false`，不把空集冒充"未配置"。
    let (providers_value, providers_available) =
        match state.backend.state_snapshot("providers").await {
            Some(v) if v.get("error").is_none() => {
                let list: Vec<serde_json::Value> = v
                    .get("providers")
                    .and_then(serde_json::Value::as_object)
                    .map(|cards| {
                        cards
                        .iter()
                        .map(|(id, card)| {
                            json!({
                                "name": id,
                                "preset": card.get("preset"),
                                "base_url_anthropic": card.get("base_url_anthropic"),
                                "base_url_openai_chat": card.get("base_url_openai_chat"),
                                "base_url_openai_responses": card.get("base_url_openai_responses"),
                            })
                        })
                        .collect()
                    })
                    .unwrap_or_default();
                (serde_json::Value::Array(list), true)
            }
            _ => (json!([]), false),
        };
    let mut router = serde_json::to_value(&state.router).unwrap_or_else(|_| json!({}));
    if let Some(obj) = router.as_object_mut() {
        obj.insert("providers".into(), providers_value.clone());
        obj.insert(
            "provider_count".into(),
            json!(providers_value.as_array().map(|a| a.len()).unwrap_or(0)),
        );
        obj.insert("providers_available".into(), json!(providers_available));
    }

    let data = json!({
        "card_config": card_config_info,
        "router": router,
    });
    Json(data).into_response()
}

/// （fix-webui-qa-findings M9）Rust toolchain 探测的三态结果：
/// `ok`（检出版本）/ `missing`（未安装）/ `error`（探测失败，携带成因）。
/// About 据此区分「没装」与「没探测到」，不再显示裸「未知」。
#[derive(Debug, Clone, Serialize)]
pub struct ToolchainProbe {
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

/// 运行 `rustc --version`（2s 超时）解析第一行版本输出。探测按请求执行
/// （About 打开频度极低；进程 spawn 失败即「未安装」如实上报，不缓存
/// 「没装」——装上 toolchain 后下一次 About 立即可见）。
pub(crate) async fn probe_rust_toolchain() -> ToolchainProbe {
    match tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::process::Command::new("rustc")
            .arg("--version")
            .output(),
    )
    .await
    {
        Err(_) => ToolchainProbe {
            state: "error",
            version: None,
            cause: Some("探测超时（2s）".to_string()),
        },
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => ToolchainProbe {
            state: "missing",
            version: None,
            cause: Some("未安装（找不到 rustc 可执行文件）".to_string()),
        },
        Ok(Err(e)) => ToolchainProbe {
            state: "error",
            version: None,
            cause: Some(format!("无法启动 rustc：{e}")),
        },
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let first = parse_rustc_version_line(&stdout).unwrap_or_default();
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                ToolchainProbe {
                    state: "error",
                    version: None,
                    cause: Some(format!(
                        "rustc 退出码 {:?}：{}",
                        out.status.code(),
                        stderr.lines().next().unwrap_or("").trim()
                    )),
                }
            } else if first.is_empty() {
                ToolchainProbe {
                    state: "error",
                    version: None,
                    cause: Some("rustc 无版本输出".to_string()),
                }
            } else {
                ToolchainProbe {
                    state: "ok",
                    version: Some(first),
                    cause: None,
                }
            }
        }
    }
}

/// 解析 `rustc --version` 输出的第一行（M9 单测锚）：合法输出返回版本行
/// 原文；空输出返回 None。探测的**状态**判定（ok/missing/error）在
/// [`probe_rust_toolchain`]，这里只钉「行 → 版本」的解析口径。
pub(crate) fn parse_rustc_version_line(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

/// GET /api/about — version info and system status.
pub async fn about(State(state): State<WebUiState>) -> Response {
    let rustc = probe_rust_toolchain().await;
    let data = json!({
        "uptime": format_uptime(state.started_at.elapsed()),
        // add-about-build-info 2.2：version 改读装配点传入的 BuildInfo，与
        // `sebas --version` 同源（design D1）；BUILD 段三字段只增不改，缺省
        // 路径（薄包装/最小装配）如实 `"unknown"`（D3）。
        "version": state.build.version,
        "build_time": state.build.build_time,
        "git_branch": state.build.git_branch,
        "git_hash": state.build.git_hash,
        // （M9）toolchain 三态：{state: ok|missing|error, version?, cause?}。
        // 编译期要求的最低 rust-version 保留在 `rustc_required`，与运行时
        // 探测是两个语义（前者是构建门槛，后者是本机可用性）。
        "rustc": rustc,
        "rustc_required": env!("CARGO_PKG_RUST_VERSION"),
        "router_listen": state.router.listen,
        "provider_count": state.router.provider_count,
        // preselect-last-used-model 3.2：About INSTANCE 段的 default agent
        // kind 读运行时真值——装配点从 cfg.acp.default_kind() 注入
        // AgentKindProvider，这里原样透出（不再由前端写死字面量）。
        "default_agent_kind": state.agent_kinds.default_agent_kind(),
    });
    Json(data).into_response()
}

// ---- Usage timeseries（add-usage-statistics 3.1 / add-local-usage-statistics 4.1）----

/// `GET /api/usage/timeseries`：usage 时序聚合的 webui 读面。登录（四角色
/// 一致——`required_permission` 对它无额外权限词）即可见；参数经
/// `SessionBackend::usage_timeseries` 缝透传 core，聚合载荷原样回传。
///
/// `source` 词表（`router` | `local` | `all`，缺省 all 合计）：`router` =
/// 既有反代语义；`local` = core 本地账本聚合；`all` = 本地聚合 + 尽力反代
/// 合并——router 不可达**仍 200**，载荷带 `router_cause` 如实标注缺席源
/// （前端呈局部警示条，不是整页空态）。
///
/// 响应契约（design D7/D4）：
/// - 200 = 聚合载荷（原样 JSON；`source=all` 降级态带 `router_cause`）；
/// - 503 + `cause: "router_unreachable"` = router 不可达（仅显式
///   `source=router` 走这条；结构化 cause，前端据此呈「router 不可达」空态，
///   其余 API 不受影响）；
/// - 非 200 的 `cause: "router_error"`（router 参数 400 透传等）与
///   `cause: "invalid_param"`（本层的 days/tz_offset/source 参数校验）。
pub async fn usage_timeseries(
    State(state): State<WebUiState>,
    Query(params): Query<std::collections::BTreeMap<String, String>>,
) -> Response {
    // source：缺省 all（合并口径）；非法拼写本层 400（不劳 core）。
    let source = params.get("source").filter(|s| !s.is_empty());
    let source = match source {
        None => "all".to_string(),
        Some(s) => {
            if sebas_domain::usage::usage_source::is_valid(s) {
                s.clone()
            } else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": format!("invalid source {s:?}: expected \"router\", \"local\" or \"all\""),
                        "cause": "invalid_param"
                    })),
                )
                    .into_response();
            }
        }
    };
    // 参数透传：granularity 缺省 day（与 router 端点同缺省；非 day/hour 的
    // 拼写由 core 校验并合成 router 同形 400）；days / tz_offset 缺省走 wire
    // 默认（14 / 0），非数字在本层 400（wire 类型是数值，走不到 core）。
    let granularity = match params.get("granularity").filter(|g| !g.is_empty()) {
        None => "day".to_string(),
        Some(g) => g.clone(),
    };
    let days = match params.get("days").filter(|d| !d.is_empty()) {
        None => 14,
        Some(d) => match d.parse::<u32>() {
            Ok(v) => v,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": format!("invalid days {d:?}: expected a number"), "cause": "invalid_param"})),
                )
                    .into_response()
            }
        },
    };
    let tz_offset = match params.get("tz_offset").filter(|t| !t.is_empty()) {
        None => 0,
        Some(t) => match t.parse::<i32>() {
            Ok(v) => v,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": format!("invalid tz_offset {t:?}: expected minutes as a number"), "cause": "invalid_param"})),
                )
                    .into_response()
            }
        },
    };
    match state
        .backend
        .usage_timeseries(&source, &granularity, days, tz_offset)
        .await
    {
        Ok(payload) => Json(payload).into_response(),
        Err(crate::session_backend::UsageQueryError::RouterError { status, message }) => {
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
            (
                status,
                Json(json!({"error": message, "cause": "router_error"})),
            )
                .into_response()
        }
        Err(crate::session_backend::UsageQueryError::RouterUnreachable { cause }) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": cause,
                "code": "router_unreachable",
                "cause": "router_unreachable",
            })),
        )
            .into_response(),
    }
}

// ---- Env endpoint（split-env-vars-settings-section 1.1）----

/// `/api/env` 的变量分类（design D2）：`plain` = 非敏感（路径/开关类），已
/// 设置显示实际值；`set_unset` = 敏感（凭据类），只表达已设置/未设置。
#[derive(Clone, Copy, PartialEq)]
enum EnvVarKind {
    Plain,
    SetUnset,
}

impl EnvVarKind {
    fn as_str(self) -> &'static str {
        match self {
            EnvVarKind::Plain => "plain",
            EnvVarKind::SetUnset => "set_unset",
        }
    }
}

/// 策划清单的静态条目（design D1）：名字、人读解释、分类、未设置时的默认值
/// 说明。清单迁自前端硬编码表（settings-modal.ts 的 ENV_VARS，描述文案原样
/// 保留）；single-state-dir 起以 `SEBAS_STATE_DIR`（状态目录）替代退休的
/// `SEBAS_STATE_DB`。未设置默认值与各读取点逐一核对
/// （sebas-router config.rs、sebas-dispatch state_store.rs、acp claude
/// driver、run.rs）。内部管道与测试专用变量（`SEBAS_IPC`、
/// `SEBAS_CORE_SOCKET` 等）不在表内，即整体不出现（design Non-Goals）。
struct EnvVarSpec {
    name: &'static str,
    what: &'static str,
    kind: EnvVarKind,
    /// 未设置时追加进 `what` 的默认值说明；None = 无固定默认值说明。
    unset_default: Option<&'static str>,
}

const ENV_VAR_SPECS: &[EnvVarSpec] = &[
    EnvVarSpec {
        name: "SEBAS_ROUTER_CONFIG",
        what: "Router config file path",
        kind: EnvVarKind::Plain,
        unset_default: Some("<SEBAS_HOME>/config.toml"),
    },
    EnvVarSpec {
        name: "SEBAS_ROUTER_LISTEN",
        what: "Router listen address override",
        kind: EnvVarKind::Plain,
        unset_default: Some("127.0.0.1:8787"),
    },
    EnvVarSpec {
        name: "SEBAS_HOME",
        what: "Sebas home: every sebas-owned file location derives from it (per-file vars override)",
        kind: EnvVarKind::Plain,
        unset_default: Some("~/.sebas"),
    },
    EnvVarSpec {
        name: "SEBAS_STATE_DIR",
        what: "Legacy alias of SEBAS_HOME (still honored; startup warns; SEBAS_HOME wins when both are set)",
        kind: EnvVarKind::Plain,
        unset_default: Some("~/.sebas"),
    },
    // 凭据类（*_PASSWORD / *_SECRET）一律 set_unset：
    // 值不出现在响应的任何字段（design D2）。
    EnvVarSpec {
        name: "SEBAS_WEBUI_PASSWORD",
        what: "WebUI root bootstrap password (used with SEBAS_WEBUI_USER at first start)",
        kind: EnvVarKind::SetUnset,
        unset_default: None,
    },
    EnvVarSpec {
        name: "SEBAS_CONTROL_SECRET",
        what: "Router control-plane secret",
        kind: EnvVarKind::SetUnset,
        unset_default: None,
    },
    EnvVarSpec {
        name: "SEBAS_LOG_LEVEL",
        what: "Core log filter",
        kind: EnvVarKind::Plain,
        unset_default: Some("info"),
    },
    EnvVarSpec {
        name: "SEBAS_HANG_TIMEOUT_SECS",
        what: "Agent driver hang timeout (seconds)",
        kind: EnvVarKind::Plain,
        unset_default: Some("300 (5 min)"),
    },
    EnvVarSpec {
        name: "SEBAS_FEISHU_APP_ID",
        what: "Feishu app id",
        kind: EnvVarKind::Plain,
        unset_default: Some("config file's feishu.app_id"),
    },
    EnvVarSpec {
        name: "SEBAS_FEISHU_APP_SECRET",
        what: "Feishu app secret",
        kind: EnvVarKind::SetUnset,
        unset_default: None,
    },
];

/// GET /api/env — 策划过的环境变量只读清单（split-env-vars-settings-section
/// 1.1，design D1–D3）。读 webui 进程自身环境（`std::env::var`），不依赖
/// core 通道——core 不可达时照常工作。遮蔽在服务端完成：`set_unset` 项
/// （凭据类）的值不进响应的任何字段，只以 `set` 布尔表达已设置与否；`plain`
/// 项未设置时 `value = null` 且 `what` 追加默认值说明。
///
/// 响应形态（由 env_endpoint_tests 钉死）：
/// `{"items":[{"name","what","kind":"plain"|"set_unset","value","set"}]}`——
/// `set` 对 plain 项恒等于 `value != null`（五字段统一形状，前端单一分支）。
pub async fn env_vars() -> Response {
    let items: Vec<serde_json::Value> = ENV_VAR_SPECS
        .iter()
        .map(|spec| {
            // 空串视同未设置：与各读取点的「空值忽略」语义一致
            // （router apply_env_overrides、admin AdminState::new）。
            let value = std::env::var(spec.name).ok().filter(|v| !v.is_empty());
            match spec.kind {
                EnvVarKind::Plain => {
                    let mut what = spec.what.to_string();
                    if value.is_none()
                        && let Some(default) = spec.unset_default
                    {
                        what.push_str(&format!("（未设置，默认 {default}）"));
                    }
                    json!({
                        "name": spec.name,
                        "what": what,
                        "kind": spec.kind.as_str(),
                        "value": value,
                        "set": value.is_some(),
                    })
                }
                EnvVarKind::SetUnset => json!({
                    "name": spec.name,
                    "what": spec.what,
                    "kind": spec.kind.as_str(),
                    "value": serde_json::Value::Null,
                    "set": value.is_some(),
                }),
            }
        })
        .collect();
    Json(json!({ "items": items })).into_response()
}

/// GET /api/agents — the agent catalog（workbench-agent-wire-fix 3.2；
/// add-agent-settings-and-session-titles 3.2 改 **union**）：agents 库全行
/// （config 种子行与 Settings 创建行同权，store 是唯一权威——同 id 的 config
/// 注册表条目被 store 行取代）+ config-only 条目（store 暂不可达时的降级
/// 面）+ 内置内核 `"native"` 一行（可用性来自执行体自身的凭据上报，与 ACP
/// 的 binary 探测语义不同源，如实区分）。每行探测 reachable/cause/version；
/// `driver` 是配置层概念，不在响应中出现。
pub async fn agent_kinds(State(state): State<WebUiState>) -> Response {
    let mut agents = state.agent_kinds.agent_kinds().await;
    // store union：同 id store 行赢（config 只是种子源）；store 行按 id
    // 字典序追加，保持确定性。core 不可达 / 快照带 error → 保留 config 面。
    // （fix-webui-qa-round2 2.4）store 行原始条目提升到 union 块外：catalog
    // 富化（launch 定义字段回填面）在 union 之外也要按 id 取行。
    let mut store_rows: Vec<serde_json::Value> = Vec::new();
    if let Some(snapshot) = state.backend.state_snapshot("agents").await
        && snapshot.get("error").is_none()
    {
        let rows = snapshot
            .get("agents")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        store_rows = rows.clone();
        let store_ids: std::collections::BTreeSet<String> = rows
            .iter()
            .filter_map(|r| r.get("id").and_then(serde_json::Value::as_str))
            .map(str::to_string)
            .collect();
        // 墓碑 id：config 种子 agent 被 UI 删除后行以墓碑留存——config 侧
        // 同 id 条目一并排除，否则删除在读取期被 union 并回（spec「删除后
        // 从 catalog 消失」）。
        let deleted_ids: std::collections::BTreeSet<String> = snapshot
            .get("deleted_ids")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        agents.retain(|a| !store_ids.contains(&a.id) && !deleted_ids.contains(&a.id));
        let mut sources: Vec<_> = rows
            .iter()
            .filter_map(crate::agent_kinds::source_from_store_item)
            .collect();
        sources.sort_by(|a, b| a.slug.cmp(&b.slug));
        for src in &sources {
            agents.push(crate::agent_kinds::discover_agent(src).await);
        }
    }
    let native = state
        .backend
        .execution_bodies()
        .await
        .and_then(|bodies| bodies.into_iter().find(|b| b.name == "native"));
    // （embed-pi-agent-runtime 5.2）`driver="pi"` 的行是进程内执行体：可达性
    // 与内置槽位同源（provider 注册表），不探测二进制。config 侧由 provider
    // 标记，store 侧看行上的 driver。
    let mut pi_ids: std::collections::BTreeSet<String> =
        state.agent_kinds.pi_agent_ids().await.into_iter().collect();
    for row in &store_rows {
        if row.get("driver").and_then(serde_json::Value::as_str) == Some("pi")
            && let Some(id) = row.get("id").and_then(serde_json::Value::as_str)
        {
            pi_ids.insert(id.to_string());
        }
    }
    if let Some(native) = &native {
        for agent in agents.iter_mut().filter(|a| pi_ids.contains(&a.id)) {
            agent.reachable = native.ok;
            agent.cause.clone_from(&native.cause);
        }
    }
    agents.push(crate::agent_kinds::AgentKindInfo {
        id: "native".into(),
        // （make-pi-the-builtin-agent D6）内置槽位 display 改 `PI`：槽位执行体
        // 已从自研内核改指 pi driver，display 如实反映。
        display: "PI".into(),
        reachable: native.as_ref().map(|n| n.ok).unwrap_or(false),
        cause: native.and_then(|n| n.cause),
        version: None,
        display_raw: None,
    });
    // （fix-webui-qa-round2 2.4，M-A4+D-A4）编辑表单的存量回填面：store 行
    // 的 launch 定义字段（args / work_dir / sessions_dir）与未兜底的原始
    // display 随 catalog 行透传（键缺省 = 未设置）。catalog 基形不带这些
    // 字段——探测面与配置面词表分离是既有合同，这里按 id 只对 store 行
    // **加键**，不改动其它消费面。
    // （fix-webui-qa-round14 4.8，D-4-4）`path_raw` 同批透传：编辑表单切
    // 「启动定义」到 claude 形态时，path 预填以存量值（非硬编码 `claude`）
    // ——agent-settings「编辑表单以存储值预填全部字段」明文。
    let enriched = enrich_agent_catalog_rows(agents, &store_rows);
    Json(json!({ "agents": enriched })).into_response()
}

/// catalog 探测行 × store 行快照的富化（纯函数，[`agent_kinds`] 的装配半边）：
/// 按 id 把 store 行的 launch 定义字段（driver/display/path/args/work_dir/
/// sessions_dir 的原始值）加到对应 catalog 行上——键缺省 = 未设置。内置
/// `native` 行与 config-only 行不在 store 快照里，原样透传。
pub(crate) fn enrich_agent_catalog_rows(
    agents: Vec<crate::agent_kinds::AgentKindInfo>,
    store_rows: &[serde_json::Value],
) -> Vec<serde_json::Value> {
    let launch_by_id: std::collections::BTreeMap<
        String,
        serde_json::Map<String, serde_json::Value>,
    > = store_rows
        .iter()
        .filter_map(|r| {
            r.get("id")
                .and_then(serde_json::Value::as_str)
                .map(|id| id.to_string())
        })
        .zip(store_rows.iter().filter_map(|r| r.as_object().cloned()))
        .collect();
    agents
        .into_iter()
        .map(|a| {
            let mut v = serde_json::to_value(&a).unwrap_or(serde_json::Value::Null);
            if let (Some(obj), Some(launch)) = (v.as_object_mut(), launch_by_id.get(&a.id)) {
                if let Some(d) = launch.get("driver") {
                    obj.insert("driver_raw".into(), d.clone());
                }
                if let Some(d) = launch.get("display") {
                    obj.insert("display_raw".into(), d.clone());
                }
                if let Some(p) = launch.get("path") {
                    obj.insert("path_raw".into(), p.clone());
                }
                if let Some(args) = launch.get("args") {
                    obj.insert("args".into(), args.clone());
                }
                if let Some(w) = launch.get("work_dir") {
                    obj.insert("work_dir".into(), w.clone());
                }
                if let Some(sd) = launch.get("sessions_dir") {
                    obj.insert("sessions_dir".into(), sd.clone());
                }
                // （add-claude-model-slots 3.1）模型档位映射原样回填（含
                // default）——前端编辑表单预填与 new-session 联动据此。
                if let Some(m) = launch.get("models") {
                    obj.insert("models".into(), m.clone());
                }
            }
            v
        })
        .collect()
}

// ---- Auth endpoints（webui 登录鉴权，见 `auth` 模块） ----

/// GET /api/auth/me — 探明鉴权状态。始终 200：
/// - `enabled`：服务端鉴权开关是否打开；
/// - `authenticated`：当前请求是否携带解析得出有效身份的会话（会话绑定
///   用户，用户被删/禁用时按未认证处理）；
/// - `needs_setup`：鉴权开启且用户库零用户——前端渲染首启设置页而非登录
///   页（spec「首启 root 引导」）；
/// - `username` / `role`：仅在已认证时给出（spec「me 返回身份与角色」）。
///
/// 前端据此决定渲染首启设置页、登录页还是工作台。
pub async fn auth_me(State(state): State<WebUiState>, headers: axum::http::HeaderMap) -> Response {
    if !state.auth.enabled() {
        return Json(json!({
            "enabled": false,
            "authenticated": false,
            "username": null,
            "needs_setup": false,
        }))
        .into_response();
    }
    let identity = match crate::server::extract_webui_session_cookie(&headers) {
        Some(sid) => state.auth.identity_for_session(&sid).await,
        None => None,
    };
    Json(json!({
        "enabled": true,
        "authenticated": identity.is_some(),
        "username": identity.as_ref().map(|i| i.username.clone()),
        "role": identity.as_ref().map(|i| i.role),
        "needs_setup": state.auth.needs_setup(),
    }))
    .into_response()
}

/// POST /api/auth/login — 仅 `{ username, password }`（add-webui-multiuser-
/// rbac D5：缺字段 → 400）。限速按来源 IP
/// （SessionStore），失败统一 401（不区分用户名错/密码错/账户禁用）。
#[derive(Deserialize)]
pub struct AuthLoginForm {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

pub async fn auth_login(
    State(state): State<WebUiState>,
    ConnectInfo(addr): ConnectInfo<std::net::SocketAddr>,
    Json(form): Json<AuthLoginForm>,
) -> Response {
    let (Some(username), Some(password)) = (form.username, form.password) else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "login requires {\"username\", \"password\"}.",
        );
    };
    let client_ip = addr.ip().to_string();
    match state.auth.login(&client_ip, &username, &password).await {
        Ok(session_id) => {
            let cookie = format!(
                "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=86400",
                crate::auth::SESSION_COOKIE_NAME,
                session_id
            );
            (
                StatusCode::OK,
                [(axum::http::header::SET_COOKIE, cookie)],
                Json(json!({ "status": "ok", "username": username })),
            )
                .into_response()
        }
        Err(crate::auth::LoginError::RateLimited) => api_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many login attempts. Try again later.",
        ),
        // Invalid / AccountDisabled 同文案（spec：禁用用户的登录与凭据错误
        // 同样 401，不向攻击者区分）。
        Err(_) => api_error(StatusCode::UNAUTHORIZED, "Invalid username or password."),
    }
}

/// POST /api/auth/logout — 结束当前会话并清 cookie。
pub async fn auth_logout(
    State(state): State<WebUiState>,
    headers: axum::http::HeaderMap,
) -> Response {
    if let Some(session_id) = crate::server::extract_webui_session_cookie(&headers) {
        state.auth.logout(&session_id).await;
    }
    let cookie = format!(
        "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
        crate::auth::SESSION_COOKIE_NAME
    );
    (
        StatusCode::OK,
        [(axum::http::header::SET_COOKIE, cookie)],
        Json(json!({ "status": "ok" })),
    )
        .into_response()
}

/// POST /api/auth/setup — 首启建 root（add-webui-multiuser-rbac 3.2，
/// design D4：零用户专属，spec「首启 root 引导」路径 1）。挂在鉴权豁免
/// 名单上（零用户时无会话可用），但与其它受保护 API 一样受非安全方法
/// 同源校验（server.rs auth_guard）。成功即建会话并下发 cookie——前端
/// 据此直接进入工作台。
///
/// 错误语义：非零用户 409；密码 < 8 位 400；鉴权开关关闭（设置页形态
/// 不存在，spec：开关关闭时完全放行且不触发引导）400；用户名非法 400；
/// 用户库不可用 503。
#[derive(Deserialize)]
pub struct AuthSetupForm {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

pub async fn auth_setup(
    State(state): State<WebUiState>,
    Json(form): Json<AuthSetupForm>,
) -> Response {
    let (Some(username), Some(password)) = (form.username, form.password) else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "setup requires {\"username\", \"password\"}.",
        );
    };
    let username = username.trim();
    match state.auth.setup_root(username, &password).await {
        Ok(session_id) => {
            let cookie = format!(
                "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=86400",
                crate::auth::SESSION_COOKIE_NAME,
                session_id
            );
            (
                StatusCode::OK,
                [(axum::http::header::SET_COOKIE, cookie)],
                Json(json!({ "status": "ok", "username": username, "role": "root" })),
            )
                .into_response()
        }
        Err(crate::auth::SetupError::AlreadySetup) => {
            api_error(StatusCode::CONFLICT, "用户库已有用户，无法再次初始化 root")
        }
        Err(crate::auth::SetupError::WeakPassword) => api_error(
            StatusCode::BAD_REQUEST,
            format!("密码过短：至少 {} 位", crate::auth::MIN_PASSWORD_LEN),
        ),
        Err(crate::auth::SetupError::Disabled) => api_error(
            StatusCode::BAD_REQUEST,
            "WebUI 鉴权已关闭（[service.webui] auth = false），无需首启设置",
        ),
        Err(crate::auth::SetupError::Unavailable) => api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "用户库不可用（auth.db 打开失败）",
        ),
        Err(crate::auth::SetupError::Store(StoreError::UsernameTaken)) => {
            api_error(StatusCode::CONFLICT, "用户名已存在（大小写不敏感）")
        }
        Err(crate::auth::SetupError::Store(StoreError::InvalidUsername)) => {
            api_error(StatusCode::BAD_REQUEST, "用户名不能为空")
        }
        Err(crate::auth::SetupError::Store(e)) => {
            api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        }
    }
}

// ---- 用户管理端点（add-webui-multiuser-rbac 3.2，design D6） ----
//
// 整个面仅限 root：users.manage 的角色执法在 server.rs 的 required_permission
// 中央表完成（非 root 已认证请求在中间件层 403，到不了 handler）。「不能删
// 自己」需要请求者身份，从 extensions 里的 Identity 读取（auth_guard 塞入；
// 鉴权关闭时缺席）。最后启用的 root 的删/禁/降级保护在 UserStore 内判定。

/// 用户库句柄缺失（鉴权关闭的 disabled 态 / auth.db 打开失败的降级态）的
/// 统一文案。开关关闭时路由门放行，但没有可操作的用户库——如实 503。
const USERS_STORE_UNAVAILABLE: &str = "用户库不可用（鉴权关闭或 auth.db 打开失败）";

/// 用户库语义错误 → HTTP：目标不存在 404；最后 root / 用户名非法 400；
/// 用户名撞车 409；其余（库损坏等）500。
fn store_error_response(e: StoreError) -> Response {
    let status = match &e {
        StoreError::NotFound => StatusCode::NOT_FOUND,
        StoreError::LastRoot | StoreError::InvalidUsername => StatusCode::BAD_REQUEST,
        StoreError::UsernameTaken => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    api_error(status, e.to_string())
}

/// GET /api/users — 用户列表（无哈希字段，[`crate::user_store::UserInfo`]
/// 形状）。
pub async fn users_list(State(state): State<WebUiState>) -> Response {
    let Some(store) = state.auth.user_store() else {
        return api_error(StatusCode::SERVICE_UNAVAILABLE, USERS_STORE_UNAVAILABLE);
    };
    match store.list() {
        Ok(users) => Json(json!({ "users": users })).into_response(),
        Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// POST /api/users 的请求体。角色词表 root/admin/member/viewer 必填
/// （spec「创建用户 SHALL 指定角色与初始密码」）。
#[derive(Deserialize)]
pub struct CreateUserForm {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
}

/// POST /api/users — 创建用户（201 + `{"user": …}`，无哈希字段）。
/// 用户名撞车 409（大小写不敏感）、角色词表外 400。
pub async fn users_create(
    State(state): State<WebUiState>,
    Json(form): Json<CreateUserForm>,
) -> Response {
    let Some(store) = state.auth.user_store() else {
        return api_error(StatusCode::SERVICE_UNAVAILABLE, USERS_STORE_UNAVAILABLE);
    };
    let (Some(username), Some(password)) = (form.username, form.password) else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "创建用户需要 {\"username\", \"password\", \"role\"} 字段",
        );
    };
    if password.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "密码不能为空");
    }
    let Some(role_word) = form
        .role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "role 必填（root/admin/member/viewer）",
        );
    };
    let role = match role_word.parse::<crate::rbac::Role>() {
        Ok(r) => r,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()),
    };
    match store.create(username.trim(), &password, role) {
        Ok(info) => (StatusCode::CREATED, Json(json!({ "user": info }))).into_response(),
        Err(e) => store_error_response(e),
    }
}

/// POST /api/users/{id}/password 的请求体。
#[derive(Deserialize)]
pub struct SetUserPasswordForm {
    #[serde(default)]
    pub password: Option<String>,
}

/// POST /api/users/{id}/password — 重置密码，并立即踢掉该用户全部会话
/// （spec「重置密码踢会话」：旧 cookie 立即失效，后续 API 401）。
pub async fn users_set_password(
    State(state): State<WebUiState>,
    Path(id): Path<i64>,
    Json(form): Json<SetUserPasswordForm>,
) -> Response {
    let Some(store) = state.auth.user_store() else {
        return api_error(StatusCode::SERVICE_UNAVAILABLE, USERS_STORE_UNAVAILABLE);
    };
    let Some(password) = form.password else {
        return api_error(StatusCode::BAD_REQUEST, "password 字段必填");
    };
    if password.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "密码不能为空");
    }
    if let Err(e) = store.set_password(id, &password) {
        return store_error_response(e);
    }
    state.auth.session_store.remove_all_for_user(id).await;
    (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response()
}

/// POST /api/users/{id}/role 的请求体。
#[derive(Deserialize)]
pub struct SetUserRoleForm {
    #[serde(default)]
    pub role: Option<String>,
}

/// POST /api/users/{id}/role — 修改角色。角色每请求实时解析（design D5），
/// 在线用户的下一个请求即按新角色执法，无需重新登录。降级最后一个启用的
/// root 在存储层被拒（400）。
/// （fix-webui-qa-findings OB2）root 对**自己**的降权 SHALL 被显式拒绝
/// （400）：自降权让「最后一个启用的 root」防护形同虚设（自己仍是启用
/// root，绕过存储层检查），是自锁入口。
pub async fn users_set_role(
    State(state): State<WebUiState>,
    identity: Option<Extension<Identity>>,
    Path(id): Path<i64>,
    Json(form): Json<SetUserRoleForm>,
) -> Response {
    let Some(store) = state.auth.user_store() else {
        return api_error(StatusCode::SERVICE_UNAVAILABLE, USERS_STORE_UNAVAILABLE);
    };
    if let Some(Extension(identity)) = identity
        && identity.user_id == id
    {
        return api_error(
            StatusCode::BAD_REQUEST,
            "不能修改自己的角色——root 对自己行的降权被拒绝（自锁防护）",
        );
    }
    let Some(role_word) = form
        .role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "role 字段必填（root/admin/member/viewer）",
        );
    };
    let role = match role_word.parse::<crate::rbac::Role>() {
        Ok(r) => r,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()),
    };
    if let Err(e) = store.set_role(id, role) {
        return store_error_response(e);
    }
    (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response()
}

/// POST /api/users/{id}/enabled 的请求体。
#[derive(Deserialize)]
pub struct SetUserEnabledForm {
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// POST /api/users/{id}/enabled — 启用/禁用。禁用立即踢掉该用户全部会话
/// （spec「禁用用户即刻失效」）；启用不影响会话。禁用最后一个启用的 root
/// 在存储层被拒（400）。
/// （fix-webui-qa-findings OB2）root 禁用**自己**同样被显式拒绝（400）——
/// 最后一个 root 自禁是自锁；多个 root 时自禁也易失手，服务端一律挡下
/// （自助改密路径不受影响）。
pub async fn users_set_enabled(
    State(state): State<WebUiState>,
    identity: Option<Extension<Identity>>,
    Path(id): Path<i64>,
    Json(form): Json<SetUserEnabledForm>,
) -> Response {
    let Some(store) = state.auth.user_store() else {
        return api_error(StatusCode::SERVICE_UNAVAILABLE, USERS_STORE_UNAVAILABLE);
    };
    if let Some(Extension(identity)) = identity
        && identity.user_id == id
    {
        return api_error(
            StatusCode::BAD_REQUEST,
            "不能禁用当前登录的用户自己（自锁防护）",
        );
    }
    let Some(enabled) = form.enabled else {
        return api_error(StatusCode::BAD_REQUEST, "enabled 字段必填（布尔）");
    };
    if let Err(e) = store.set_enabled(id, enabled) {
        return store_error_response(e);
    }
    if !enabled {
        state.auth.session_store.remove_all_for_user(id).await;
    }
    (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response()
}

/// DELETE /api/users/{id} — 删除用户并清除其全部会话。不能删除当前登录的
/// 自己（400，spec）；删除最后一个启用的 root 在存储层被拒（400）。
pub async fn users_delete(
    State(state): State<WebUiState>,
    identity: Option<Extension<Identity>>,
    Path(id): Path<i64>,
) -> Response {
    let Some(store) = state.auth.user_store() else {
        return api_error(StatusCode::SERVICE_UNAVAILABLE, USERS_STORE_UNAVAILABLE);
    };
    if let Some(Extension(identity)) = identity
        && identity.user_id == id
    {
        return api_error(StatusCode::BAD_REQUEST, "不能删除当前登录的用户自己");
    }
    if let Err(e) = store.delete(id) {
        return store_error_response(e);
    }
    state.auth.session_store.remove_all_for_user(id).await;
    (StatusCode::OK, Json(json!({ "status": "removed" }))).into_response()
}

// ---- Mutation endpoints ----

#[derive(Deserialize)]
pub struct CreateSessionRequest {
    /// Optional prompt for the new session. When omitted, the session is
    /// created as a 0-turn placeholder (no ACP child is spawned until the
    /// first message is sent). 端点级 0-turn 语义不变——但 GUI 创建后会自动
    /// 聚焦新会话，「聚焦即拉起」（workbench-live-conversation-flow 3.1）
    /// 会触发激活路径拉起子进程：经 GUI 走到 0-turn 会话上的操作者看到的是
    /// 「创建即有子进程（空转、无首轮）」，那是聚焦语义，不是本端点的。
    #[serde(default)]
    pub prompt: Option<String>,
    /// 必填：目标项目，按稳定 id（`proj-<12hex>`，workbench-agent-wire-fix
    /// D2）。**会话必须从属于项目**——省略/空值/未知 id 一律 400，不存在
    /// 「无项目会话」这条路径（rail 只渲染项目下的会话行，无项目会话没有任何
    /// 可见面）。原始目录路径由服务端从注册表解析，path 从不是 wire 标识。
    #[serde(default)]
    pub project_id: Option<String>,
    /// 必填：目标 agent id——`[acp.agents.*]` 配置键名（如 `claudecode`、
    /// `codex`）或保留值 `"native"`（内置内核）。旧 `backend` 字段与
    /// driver 名不再是合法 wire（会话创建后 agent 不可变，故创建时必须
    /// 显式选定）。
    pub agent: String,
    /// Optional model id for the new session (add-acp-model-selection D3):
    /// applied after the session is established, before the first prompt.
    /// Only agents that expose a `model` config option honor it; for others
    /// the field is a silent no-op (the session uses its default model and
    /// no model UI is shown).
    #[serde(default)]
    pub model: Option<String>,
    /// Optional permission mode for the new session
    /// （add-agent-mode-selection）：控制面词汇 `ask`/`edit`/`allow`/`auto`
    /// （与节点链路 SessionMode 一致）。缺省/None = agent 默认行为（wire 不
    /// 携带 mode）。未知词汇 400 拒绝，不静默降级。只有能执行它的执行体
    /// （本机 claude、远端节点）会生效；其它 agent 接受但不生效（非致命，
    /// 同 model 语义）。
    #[serde(default)]
    pub mode: Option<String>,
    /// （agent-task-center 6.1）该会话推进的 beads 任务 id（如 `bd-42`）。
    /// `None`/空串 = 非任务会话。WebUI 只透传给 core（任务有效性由任务面
    /// 裁决——创建会话不因 beads 不可达而失败）。
    #[serde(default)]
    pub task_id: Option<String>,
}

/// （add-agent-mode-selection）创建与切换共用的 mode 词汇表。单一出处：
/// 与 `sebas-node-link::SessionMode` 的词汇一致（节点链路的既有门控词汇，
/// wire 上沿用，不另造一套）。
pub const SESSION_MODES: [&str; 4] = ["ask", "edit", "allow", "auto"];

/// 校验控制面 mode 词汇；未知值返回 `None`（调用方 400 如实拒绝）。
pub fn valid_session_mode(mode: &str) -> bool {
    SESSION_MODES.contains(&mode.trim().to_ascii_lowercase().as_str())
}

#[derive(Deserialize)]
pub struct SetModelRequest {
    pub model_id: String,
}

/// （add-agent-mode-selection）`POST /api/sessions/{key}/mode` 的请求体。
#[derive(Deserialize)]
pub struct SetSessionModeRequest {
    pub mode: String,
}

#[derive(Deserialize)]
pub struct SendMessageRequest {
    pub message: String,
}

/// POST /api/sessions — create a session. Returns 201 with
/// the encoded key. When `prompt` is provided, the session is spawned
/// with that first message (ACP child starts immediately). When omitted,
/// a 0-turn placeholder session is created (no ACP child until the first
/// message).
pub async fn create_session(
    State(state): State<WebUiState>,
    Json(req): Json<CreateSessionRequest>,
) -> Response {
    // wire 词汇（workbench-agent-wire-fix D2）：agent 必填且只认 agent id
    // （配置键名 / "native"）；旧 `backend` 字段显式拒绝，帮助调用方迁移。
    if req.agent.is_empty() || req.agent.contains(':') {
        return api_error(
            StatusCode::BAD_REQUEST,
            "agent 字段必填，且必须是配置的 agent id 或 \"native\"",
        );
    }
    // project_id → 内部工作目录路径 + 所属执行节点（path/node 都不是 wire
    // 标识，解析发生在服务端）。**必填**：会话必须从属于项目，没有项目就
    // 没有归属、没有 rail 行、没有状态面——省略/空值/未知 id 一律 400，
    // 绝不静默落一个无项目会话。8.1：项目决定节点——选项目即选节点，本机
    // 项目带 `"local"`。
    let project_id = req
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "project_id 必填：会话必须从属于项目".to_string());
    let project_id = match project_id {
        Ok(id) => id,
        Err(msg) => return api_error(StatusCode::BAD_REQUEST, msg),
    };
    let (project_dir, node) = {
        // store 不可达 ≠ 「未知 project_id」：前者是 503 + cause，后者才是 400。
        let entries = match projects_or_unavailable(&state, "无法确认项目是否已注册").await
        {
            Ok(entries) => entries,
            Err(resp) => return resp,
        };
        let entry = entries
            .into_iter()
            .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(project_id));
        let Some(p) = entry else {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("未知 project_id: {project_id}"),
            );
        };
        let Some(dir) = p.get("path").and_then(|v| v.as_str()).map(str::to_string) else {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("未知 project_id: {project_id}"),
            );
        };
        let node = p
            .get("node_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(crate::projects::LOCAL_NODE_ID)
            .to_string();
        // add-workspace-root 2.3：携越界本机项目的 create 一律 400，先于
        // spawn/占位（不产生任何执行事实）。远端项目由那台节点自己的 root
        // 裁决，注册时已判。
        if node == crate::projects::LOCAL_NODE_ID
            && crate::fs::stored_path_in_workspace_root(&dir, &state.workspace_root) != Some(true)
        {
            return api_error(StatusCode::BAD_REQUEST, OUT_OF_WORKSPACE_MSG);
        }
        (dir, node)
    };
    // （add-agent-mode-selection）mode 词汇校验：未知值 400 如实拒绝，不
    // 静默降级（同"agent 必填"的 wire 严格性）。
    if let Some(mode) = &req.mode
        && !valid_session_mode(mode)
    {
        return api_error(
            StatusCode::BAD_REQUEST,
            format!(
                "mode 非法：{mode:?}（合法词汇 {}）",
                SESSION_MODES.join("/")
            ),
        );
    }
    let prompt = req.prompt.unwrap_or_default();
    // （agent-task-center 6.1）空串归 None：非任务会话不写空 task_id（空串
    // 会让「按任务查会话」查出伪关联）。
    let task_id = req
        .task_id
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    // 0-turn 占位（P2）：无 prompt 时只建行、不 spawn 子进程、不把空串当
    // prompt 发给 agent（opencode 收到 `session/prompt ""` 会挂起）。agent/
    // model/project 记在 mapping 上，首条消息到达时才 spawn。远端节点上的
    // 占位被如实拒绝（远端会话必须由首条真实输入建立）。
    let key = if prompt.trim().is_empty() {
        match state
            .backend
            .create_placeholder(
                Some(project_dir.clone()),
                &req.agent,
                req.model.clone(),
                req.mode.clone(),
                Some(node.clone()),
                task_id,
            )
            .await
        {
            Ok(k) => k,
            Err(rej) => return rejection_response(rej),
        }
    } else {
        match state
            .backend
            .spawn_with(
                prompt,
                Some(project_dir.clone()),
                &req.agent,
                req.model,
                req.mode,
                Some(node.clone()),
                task_id,
            )
            .await
        {
            Ok(k) => k,
            Err(rej) => return rejection_response(rej),
        }
    };
    state.backend.set_focus(Some(key.clone())).await;
    // 2.6：项目级默认 agent——该项目下最近一次创建会话所用的 agent，
    // 下次在该项目创建会话时 composer 预选它。
    // migrate-project-registry 5.1：状态库是唯一落点。这里的写入失败**不**
    // 回退文件、也不假装成功（旧实现落 `projects.json`）；它只是预选记忆，
    // 不影响本次已创建的会话，失败由项目面的 unavailable 如实呈现。
    let payload = json!({ "op": "set_default_agent", "id": project_id, "agent": req.agent });
    let _ = state.backend.state_mutate("projects", payload).await;
    let encoded = encode_session_key(&key);
    (StatusCode::CREATED, Json(json!({ "key": encoded }))).into_response()
}

/// POST /api/sessions/{key}/model — set the session's model mid-session
/// (add-acp-model-selection 2.3). The command is delivered to the session
/// driver；wire 层接受与否经事件流反馈（`ModelChanged` = 成功；非 terminal
/// `Error` = 模型被 agent 拒绝，UI 显示错误、模型不变）。
pub async fn set_session_model(
    State(state): State<WebUiState>,
    Path(key): Path<String>,
    Json(req): Json<SetModelRequest>,
) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    if let Err(rej) = state
        .backend
        .set_session_model(session_key, req.model_id)
        .await
    {
        return rejection_response(rej);
    }
    (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response()
}

/// POST /api/sessions/{key}/mode — 切换会话的权限模式
/// （add-agent-mode-selection）。命令送达 = 200；执行体接受与否经事件流
/// 反馈（`ModeChanged` = 成功、快照 effective 更新；非终态 `Error` = 拒绝，
/// UI 显示错误、mode 不变）。远端节点会话经核心通道走节点链路
/// `SessionOp::SetMode`。
pub async fn set_session_mode(
    State(state): State<WebUiState>,
    Path(key): Path<String>,
    Json(req): Json<SetSessionModeRequest>,
) -> Response {
    if !valid_session_mode(&req.mode) {
        return api_error(
            StatusCode::BAD_REQUEST,
            format!(
                "mode 非法：{:?}（合法词汇 {}）",
                req.mode,
                SESSION_MODES.join("/")
            ),
        );
    }
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    if let Err(rej) = state
        .backend
        .set_session_mode(session_key, req.mode.trim().to_ascii_lowercase())
        .await
    {
        return rejection_response(rej);
    }
    (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response()
}

/// POST /api/sessions/{key}/message — send a message into the session.
/// Returns 400 if the session is archived.
pub async fn send_message(
    State(state): State<WebUiState>,
    Path(key): Path<String>,
    Json(req): Json<SendMessageRequest>,
) -> Response {
    // Reject messages to archived sessions.
    if crate::archive::is_archived(&key) {
        return api_error(StatusCode::BAD_REQUEST, "Session is archived");
    }
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    // （review P3）空/纯空白消息拒绝在服务端：composer 客户端挡了空提交，
    // 但 API 直发会在 seed_card 修正后开一个无停滞时钟、无 prompt 条目的
    // 裸回合——这里补最后一刀。
    if req.message.trim().is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "Message must not be empty");
    }
    // add-workspace-root 2.3：越界本机项目的会话拒绝投递（不产生任何 turn）。
    if let Some(rej) = out_of_scope_session_rejection(&state, &session_key).await {
        return rej;
    }
    if let Err(rej) = state.backend.message(session_key, req.message).await {
        return rejection_response(rej);
    }
    (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response()
}

/// POST /api/sessions/{key}/activate — 聚焦即拉起（workbench-live-conversation-flow
/// 3.1）：无 prompt 拉起会话子进程（0-turn 占位 fresh、Dormant resume）。
/// 幂等：已活/在途返回 `already-running`。归档会话与越界项目的会话照常
/// 拒绝（拉起 = 打开，不在放行之列）；前端聚焦时 fire-and-forget 调用，
/// 失败不致命——占位保留，错误经事件流就地呈现。
pub async fn activate_session(
    State(state): State<WebUiState>,
    Path(key): Path<String>,
) -> Response {
    if crate::archive::is_archived(&key) {
        return api_error(StatusCode::BAD_REQUEST, "Session is archived");
    }
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    if let Some(rej) = out_of_scope_session_rejection(&state, &session_key).await {
        return rej;
    }
    let infos = state.backend.snapshot().await;
    if !infos
        .iter()
        .any(|i| i.channel == session_key.channel.as_str() && i.key == session_key.reference)
    {
        return api_error(StatusCode::NOT_FOUND, "Session not found");
    }
    match state.backend.activate(session_key).await {
        Ok(started) => (
            StatusCode::OK,
            Json(json!({
                "status": if started { "started" } else { "already-running" },
            })),
        )
            .into_response(),
        Err(rej) => rejection_response(rej),
    }
}

/// POST /api/sessions/{key}/cancel — interrupt the session's in-flight turn
/// over the core channel (workbench-interaction-polish 1.2，design D5)。
/// 会话与子进程存活（interrupt-and-heal）；排队提交不随取消丢弃。类型化
/// 拒绝：未知 key 404、空闲会话（无在飞 turn）409、core 不可达 503。
pub async fn cancel_session(State(state): State<WebUiState>, Path(key): Path<String>) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    match state.backend.cancel(session_key).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "status": "cancelled" }))).into_response(),
        Err(rej) => rejection_response(rej),
    }
}

/// GET /api/sessions/{key}/approvals — the session's currently parked
/// permission requests as a read model
/// （fix-webui-approval-restore-and-session-identity 1.2，design D1）。与推送
/// 通道独立：客户端打开/刷新会话时拉取它重建 Permission review 面板，与 WS
/// `permission.requested` 按 `request_id` 幂等合并。未知会话 404；无泊车 =
/// 空表。鉴权语义随既有会话读路由。
pub async fn session_approvals(
    State(state): State<WebUiState>,
    Path(key): Path<String>,
) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    match state.backend.pending_approvals(session_key).await {
        Ok(approvals) => Json(json!({ "approvals": approvals })).into_response(),
        Err(rej) => rejection_response(rej),
    }
}

/// POST /api/sessions/{key}/label — 设置/清空会话 label
/// （fix-webui-approval-restore-and-session-identity 5.1，design D6）。
/// `{"label": "新名"}` 设置；`{"label": null}` 或空串 = 清空（行命名回退
/// 首条 prompt 预览 / 短 id）。零轮占位同样可命名。未知会话 404。
#[derive(Deserialize)]
pub struct SetSessionLabelRequest {
    pub label: Option<String>,
}

pub async fn set_session_label(
    State(state): State<WebUiState>,
    Path(key): Path<String>,
    Json(req): Json<SetSessionLabelRequest>,
) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    // 空白 = 清空（wire 词汇单一出处，调用方不必区分 null 与空串）。
    let label = req
        .label
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty());
    match state.backend.set_session_label(session_key, label).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response(),
        Err(rej) => rejection_response(rej),
    }
}

/// POST /api/sessions/{key}/close — kill and remove a session. Returns 200
/// with the new focused session key (or null); 404 if the key mapped to
/// nothing.
pub async fn close_session(State(state): State<WebUiState>, Path(key): Path<String>) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };

    // workbench-turn-queue 5.2：close 响应携带随之丢弃的未执行提交条数
    // （discarded_pending），关闭带队列的会话不再静默丢队。
    let report = match state.backend.close(session_key).await {
        Ok(r) => r,
        Err(rej) => return rejection_response(rej),
    };
    let focused = state.backend.focused().await;
    (
        StatusCode::OK,
        Json(json!({
            "status": "closed",
            "active_session_key": focused.as_ref().map(encode_session_key),
            "discarded_pending": report.discarded_pending,
        })),
    )
        .into_response()
}

/// POST /api/sessions/{key}/switch — move the focused-session pointer.
/// Returns the client route target so the SPA can navigate; 404 for an
/// unknown key so the client does not navigate to a dead view.
///
/// axum's `Path` extractor percent-decodes the key; the redirect re-encodes
/// it so the client receives a usable URL segment, not one containing a raw
/// NUL byte.
pub async fn switch_session(State(state): State<WebUiState>, Path(key): Path<String>) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    // add-workspace-root 2.3：越界本机项目的会话拒绝切换聚焦（打不开的不
    // 成为焦点）；未知会话照旧走下方 404。
    if let Some(rej) = out_of_scope_session_rejection(&state, &session_key).await {
        return rej;
    }

    let infos = state.backend.snapshot().await;
    if !infos
        .iter()
        .any(|i| i.channel == session_key.channel.as_str() && i.key == session_key.reference)
    {
        return api_error(StatusCode::NOT_FOUND, "Session not found");
    }

    state.backend.set_focus(Some(session_key.clone())).await;
    let encoded = encode_session_key(&session_key);
    (
        StatusCode::OK,
        Json(json!({
            "status": "switched",
            "redirect": format!("/sessions/{}", encoded),
            "active_session_key": encoded,
        })),
    )
        .into_response()
}

/// POST /api/sessions/{key}/pending/{pending_id}/remove — 移除一个未开始的
/// 待生效提交（workbench-turn-queue 6.2，design D7）。成功返回操作后的全量
/// pending（客户端据此对账）；拒绝类型化（未知 id 404 / 已开始 409 / 越界
/// 400），绝不静默。
pub async fn pending_remove(
    State(state): State<WebUiState>,
    Path((key, pending_id)): Path<(String, u64)>,
) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    match state.backend.remove_pending(session_key, pending_id).await {
        Ok(pending) => Json(json!({ "status": "removed", "pending": pending })).into_response(),
        Err(rej) => rejection_response(rej),
    }
}

/// POST /api/sessions/{key}/pending/{pending_id}/move — 把一个未开始的提交
/// 重排到其处置组内 `to_index` 位置（workbench-turn-queue 6.2，design D7）。
/// 成功返回操作后的全量 pending；越优先/越界/已开始均为类型化 4xx。
#[derive(Deserialize)]
pub struct MovePendingRequest {
    pub to_index: usize,
}

pub async fn pending_move(
    State(state): State<WebUiState>,
    Path((key, pending_id)): Path<(String, u64)>,
    Json(req): Json<MovePendingRequest>,
) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    match state
        .backend
        .move_pending(session_key, pending_id, req.to_index)
        .await
    {
        Ok(pending) => Json(json!({ "status": "moved", "pending": pending })).into_response(),
        Err(rej) => rejection_response(rej),
    }
}

/// GET /api/fs/browse-dirs?path=...&root=... — list only subdirectories for
/// the directory tree picker. Root precedence: explicit `root` beats the
/// injected workspace root (add-workspace-root), and is honoured only inside
/// it; without a root the listing starts at the workspace root. Path
/// semantics (round-trip, bounds) live in `fs::safe_path`.
pub async fn browse_dirs(
    axum::extract::Query(params): axum::extract::Query<crate::fs::BrowseParams>,
    State(state): State<WebUiState>,
) -> Response {
    let path = params.path.as_deref().unwrap_or("");
    match crate::fs::browse_dirs(path, params.root.as_deref(), &state.workspace_root) {
        Ok(resp) => Json(resp).into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

/// POST /api/fs/mkdir 的请求体（add-webui-round7-gaps 3.1）：`path` 是父目录
/// （browse-dirs 的回显形态；空 = workspace root），`name` 是新子目录名
/// （单段，非路径）。
#[derive(Deserialize)]
pub struct MkdirRequest {
    #[serde(default)]
    pub path: String,
    pub name: String,
}

/// POST /api/fs/mkdir — 在 workspace root 边界内单层新建子目录
/// （add-webui-round7-gaps 3.1，webui/projects spec）。webui-local 写面，
/// 无 core 参与。边界校验与 browse-dirs 同一单点（`fs::safe_path`，不得
/// 旁路）；名称段拒绝空/`.`/`..`/路径分隔符；父必须已存在（拒绝 mkdir -p
/// 式批量创建）。所有拒绝均为类型化 400（中文原因），文件系统零副作用。
pub async fn mkdir(State(state): State<WebUiState>, Json(req): Json<MkdirRequest>) -> Response {
    match crate::fs::mkdir_in(&req.path, &req.name, &state.workspace_root) {
        Ok(resp) => (
            StatusCode::CREATED,
            Json(json!({ "path": resp.path, "name": resp.name, "created": true })),
        )
            .into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

// ---- Project API endpoints ----

/// add-workspace-root 2.3：会话面/携项目 create 的越界统一文案。不回显服务端
/// 解析后的路径（与注册、browse-dirs 同一防泄露姿态）。
const OUT_OF_WORKSPACE_MSG: &str = "项目目录超出允许范围: 不在 workspace root 内";

/// add-workspace-root 2.3 的集中判定：会话存在且绑定的**本机** project dir
/// 越出 workspace root（或 root 不可解析——fail-closed）时给出 typed 400。
/// 会话不存在、无项目绑定（inbox，不在任何目录里）与远端会话（project_dir 在
/// 那台机器上，主控 root 无从裁决——注册时已经过该节点自判 containment）一律
/// 放行。close / archive 等清理端点**不**调用本判定：围栏不锁垃圾。
async fn out_of_scope_session_rejection(
    state: &WebUiState,
    session_key: &sebas_channels::key::ChannelKey,
) -> Option<Response> {
    let infos = state.backend.snapshot().await;
    let info = infos
        .iter()
        .find(|i| i.channel == session_key.channel.as_str() && i.key == session_key.reference)?;
    if info.remote.is_some() {
        return None;
    }
    let dir = info.project_dir.as_deref()?;
    if crate::fs::stored_path_in_workspace_root(dir, &state.workspace_root) == Some(true) {
        return None;
    }
    Some(api_error(StatusCode::BAD_REQUEST, OUT_OF_WORKSPACE_MSG))
}

/// add-workspace-root 2.2：从项目列表滤掉越界的**本机**项目（远端项目不在
/// 主控 root 辖区内——注册时已经过节点自判 containment）。存储路径已 canonical
/// （注册时落库），不 re-canonicalize，与 canonical root 做逐分量前缀比较；
/// root 解析失败 → 本机项目全部隐藏 + warn（fail-closed）。越界项目仍可按 id
/// remove / branch 探测，这里只管**列表**这一张脸。
fn filter_out_of_scope_local_projects(
    projects: Vec<serde_json::Value>,
    workspace_root: &std::path::Path,
) -> Vec<serde_json::Value> {
    let is_local = |p: &serde_json::Value| {
        p.get("node_id")
            .and_then(|v| v.as_str())
            .unwrap_or(crate::projects::LOCAL_NODE_ID)
            == crate::projects::LOCAL_NODE_ID
    };
    // root 只解析一次；判定语义集中在 fs::stored_path_within_prefix。
    let Some(root_prefix) = crate::fs::workspace_root_prefix(workspace_root) else {
        tracing::warn!(
            root = %workspace_root.display(),
            "workspace root 无法解析：本机项目全部从列表隐藏（fail-closed）"
        );
        return projects.into_iter().filter(|p| !is_local(p)).collect();
    };
    projects
        .into_iter()
        .filter(|p| {
            !is_local(p)
                || p.get("path")
                    .and_then(|v| v.as_str())
                    .is_some_and(|path| crate::fs::stored_path_within_prefix(path, &root_prefix))
        })
        .collect()
}

/// 读项目列表，**严格区分**「store 不可达」（Err → 503 + cause）与「没有
/// 项目」（Ok(vec![])）。读改写的调用点（移除 / 重排 / 以 project_id 建会话）
/// 必须走这里：把不可达报成「未找到」会误导操作员去排查一个不存在的问题，
/// 而重排更危险——按空列表写回等于抹掉注册表。
#[allow(clippy::result_large_err)] // axum Response 是 handler 错误面的常态形状
async fn projects_or_unavailable(
    state: &WebUiState,
    what: &str,
) -> Result<Vec<serde_json::Value>, Response> {
    match state.backend.state_snapshot("projects").await {
        Some(v) => Ok(normalize_project_rows(v)),
        None => {
            tracing::warn!("projects 状态库不可达：项目面呈现 unavailable（不回退任何文件）");
            Err(projects_unavailable(what))
        }
    }
}

/// 规范化 wire 条目：`node_id` 缺省回填 `local`、空 `id` 按 `(节点, 路径)`
/// 重算（迁移前旧行的读取容错；新行的 id 在落库时就写好）。
///
/// **每一条读路径都必须过这里**（列表、单条反查、用于读改写的取数）：id 是
/// 移除 / 重排 / 项目级默认 agent 的寻址键，任何一条路径漏回填就会让界面拿到
/// 不带 id 的条目，而那些操作会静默落空。
fn normalize_project_entries(mut projects: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
    for p in projects.iter_mut() {
        let node = p
            .get("node_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(crate::projects::LOCAL_NODE_ID)
            .to_string();
        let path = p.get("path").and_then(|v| v.as_str()).map(str::to_string);
        let needs_id = p
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::is_empty)
            .unwrap_or(true);
        if let Some(obj) = p.as_object_mut() {
            obj.entry("node_id").or_insert_with(|| json!(node.clone()));
            if needs_id && let Some(path) = path.as_deref() {
                obj.insert(
                    "id".into(),
                    json!(crate::projects::project_id_for_on(&node, path)),
                );
            }
        }
    }
    projects
}

/// 规范化一份 `{"projects": [...]}` 快照（任务中心的项目解析走同一
/// 归一化，id 回填不漏任何读路径）。
pub(crate) fn normalize_project_rows(v: serde_json::Value) -> Vec<serde_json::Value> {
    normalize_project_entries(
        v.get("projects")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default(),
    )
}

/// 项目面的「store 不可达」降级应答（migrate-project-registry 5.1，
/// state-store「Unavailable store degrades honestly」）：显式 unavailable +
/// cause，绝不拿文件派生列表冒充现状。
fn projects_unavailable(cause: &str) -> Response {
    api_error(
        StatusCode::SERVICE_UNAVAILABLE,
        format!("core 状态库不可达，项目注册表不可用: {cause}"),
    )
}

/// GET /api/projects — list all registered projects（core 状态库唯一权威）。
/// add-workspace-root 2.2：越界的本机项目从列表隐藏（fail-closed：root 不可
/// 解析时本机项目全部隐藏 + warn）。
/// migrate-project-registry 5.1：store 不可达时呈现 unavailable + cause，
/// 不回退文件派生列表。
pub async fn projects_list(State(state): State<WebUiState>) -> Response {
    let snapshot = state.backend.state_snapshot("projects").await;
    let Some(v) = snapshot else {
        return projects_unavailable("项目列表读取失败");
    };
    let projects = v
        .get("projects")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    // 回填 node_id / id（旧行）——id 是界面的寻址键，列表里缺它就等于项目
    // 在 rail 上不能移除、不能重排。
    let projects = normalize_project_entries(projects);
    let projects = filter_out_of_scope_local_projects(projects, &state.workspace_root);
    Json(json!({ "projects": projects })).into_response()
}

/// POST /api/projects — register a new project directory（状态库优先）。
///
/// add-remote-execution-node 8.1：body 可带 `node_id`。缺省 = 本机节点（隐式
/// 注册，行为与既有注册完全一致）。带远端节点时，路径可用性由**那台节点**判定
/// （经 `SessionBackend::check_node_path` → `SessionOp::CheckPath`），主控绝不做
/// 本地 `stat`。
pub async fn projects_add(
    State(state): State<WebUiState>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let path = match body.get("path").and_then(|v| v.as_str()) {
        Some(p) => p,
        None => return api_error(StatusCode::BAD_REQUEST, "missing 'path' field"),
    };
    let node_id = body
        .get("node_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(crate::projects::LOCAL_NODE_ID);
    if node_id != crate::projects::LOCAL_NODE_ID {
        return projects_add_remote(&state, node_id, path).await;
    }
    // 本地校验：路径必须存在且是目录（canonicalize 后注册 canonical 路径）。
    // 范围判定先行于存在性判定（add-workspace-root）：workspace root 恒存在，
    // 越界与无法解析同罪（fail-closed），避免借 400 文案差异探测根外目录的
    // 存在性；错误信息不回显服务端解析后的路径（与 fs.rs 同一防泄露姿态）。
    let dir = std::path::Path::new(path);
    if !crate::fs::within_workspace_root(dir, &state.workspace_root) {
        return api_error(
            StatusCode::BAD_REQUEST,
            "路径超出允许范围: 不在 workspace root 内",
        );
    }
    // add-system-dir-denylist：containment 之后插入名单判定（spec：既有越界
    // 判定保持先行次序与文案）。判定内部两侧 canonicalize——`..` 段、别名与
    // symlink 都还原成真实路径再精确比对；候选不可解析不在此拒（交给下方
    // 既有存在性分支，保持文案）。400 点名**入参**，不回显服务端解析形。
    if crate::fs::is_system_dir(dir) {
        return api_error(
            StatusCode::BAD_REQUEST,
            format!("系统目录不可注册为项目: {path}"),
        );
    }
    if !dir.exists() {
        return api_error(StatusCode::BAD_REQUEST, format!("路径不存在: {path}"));
    }
    if !dir.is_dir() {
        return api_error(StatusCode::BAD_REQUEST, format!("路径不是目录: {path}"));
    }
    // canonicalize_plain：解析真实路径但还原 Windows verbatim 前缀——
    // `\\?\C:\…` 直接入库会经 API 泄漏进 UI，且与请求侧普通路径判等永假。
    let canonical = match crate::fs::canonicalize_plain(dir) {
        Ok(c) => c,
        Err(_) => return api_error(StatusCode::BAD_REQUEST, format!("无法解析路径: {path}")),
    };
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "unnamed".to_string());
    // 重复检查按 `(节点, 路径)`：同一路径在另一台机器上是另一个项目。
    let existing = state.backend.state_snapshot("projects").await;
    let Some(existing) = existing else {
        return projects_unavailable("无法确认项目是否已注册");
    };
    if existing
        .get("projects")
        .and_then(|v| v.as_array())
        .unwrap_or(&vec![])
        .iter()
        .any(|p| {
            p.get("path").and_then(|v| v.as_str()) == Some(canonical.as_str())
                && p.get("node_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(crate::projects::LOCAL_NODE_ID)
                    == crate::projects::LOCAL_NODE_ID
        })
    {
        return api_error(StatusCode::CONFLICT, format!("项目已注册: {path}"));
    }
    // 状态库是唯一落点（migrate-project-registry 5.1）：写入失败如实拒绝，
    // 不落任何本地文件替代。
    if let Err(e) = state
        .backend
        .state_mutate(
            "projects",
            json!({ "op": "add", "path": canonical.clone(), "name": name.clone() }),
        )
        .await
    {
        let cause = match state.backend.reachability().await {
            crate::session_backend::Reachability::Reachable => e,
            crate::session_backend::Reachability::StartupFailed { cause }
            | crate::session_backend::Reachability::AuthRejected { cause }
            | crate::session_backend::Reachability::Disconnected { cause } => cause,
        };
        return projects_unavailable(&cause);
    }
    // 返回新条目（从列表反查，保证与数据源一致；按 `(节点, 路径)` 命中本机那条）。
    // 反查同样过规范化：id 在落库时已写好，这里保证任何来源的条目都带 id，
    // 否则调用方拿到的 201 响应会缺 `id`，后续按 id 寻址全落空。
    let entry = state
        .backend
        .state_snapshot("projects")
        .await
        .map(normalize_project_rows)
        .unwrap_or_default()
        .into_iter()
        .find(|p| {
            p.get("path").and_then(|v| v.as_str()) == Some(canonical.as_str())
                && p.get("node_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(crate::projects::LOCAL_NODE_ID)
                    == crate::projects::LOCAL_NODE_ID
        })
        .unwrap_or_else(|| {
            let node = crate::projects::LOCAL_NODE_ID;
            json!({
                "id": crate::projects::project_id_for_on(node, &canonical),
                "path": canonical,
                "name": name,
                "node_id": node,
            })
        });
    (StatusCode::CREATED, Json(entry)).into_response()
}

/// 远端项目注册（add-remote-execution-node 8.1）。
///
/// 顺序是刻意的：先确认节点**在线且已知**（不然「校验失败」会被误读成「路径不
/// 对」），再请节点判定路径。节点判定不了（链路未接入 / 离线）时如实拒绝，绝不
/// 回退本地 `stat`——那会把「主控上恰好同名」伪装成「节点上存在」。
async fn projects_add_remote(state: &WebUiState, node_id: &str, path: &str) -> Response {
    let path = path.trim();
    if path.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "远端项目的路径不能为空");
    }
    // 未知节点：如实拒绝并点名（不把路径判定当作节点不存在的借口）。
    match state.backend.nodes().await {
        Ok(nodes) => match nodes.iter().find(|n| n.id == node_id) {
            Some(n) if n.status == "online" => {}
            Some(n) => {
                return api_error(
                    StatusCode::CONFLICT,
                    format!(
                        "执行节点 {node_id} 当前不可用（{}），无法在该节点上校验或注册项目",
                        n.status
                    ),
                );
            }
            None => {
                return api_error(StatusCode::BAD_REQUEST, format!("未知执行节点: {node_id}"));
            }
        },
        Err(cause) => {
            return api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::projects::node_check_unavailable(node_id, path, &cause),
            );
        }
    }
    // 路径可用性由节点判定（`SessionOp::CheckPath`）。2.4：应答的
    // `within_workspace` 随形透传（`false` = 节点自判越界 → 拒绝；字段缺省的
    // 老节点应答已在 `PathCheck` 反序列化为 `true` → 放行）。
    match state.backend.check_node_path(node_id, path).await {
        Ok(check) => {
            if let Err(msg) = crate::projects::validate_remote_path(
                node_id,
                path,
                crate::projects::NodePathCheck {
                    exists: check.exists,
                    is_dir: check.is_dir,
                    within_workspace: check.within_workspace,
                },
            ) {
                return api_error(StatusCode::BAD_REQUEST, msg);
            }
        }
        Err(cause) => {
            return api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::projects::node_check_unavailable(node_id, path, &cause),
            );
        }
    }
    // 重复检查按 `(节点, 路径)`。
    let existing = state.backend.state_snapshot("projects").await;
    let Some(existing) = existing else {
        return projects_unavailable("无法确认远端项目是否已注册");
    };
    if existing
        .get("projects")
        .and_then(|v| v.as_array())
        .unwrap_or(&vec![])
        .iter()
        .any(|p| {
            p.get("path").and_then(|v| v.as_str()) == Some(path)
                && p.get("node_id").and_then(|v| v.as_str()) == Some(node_id)
        })
    {
        return api_error(
            StatusCode::CONFLICT,
            format!("项目已注册: {node_id}:{path}"),
        );
    }
    // 远端条目与本地同库同路（migrate-project-registry 3.1：节点维度是持久
    // 列，add op 原生携带 node_id）——不再有「文件注册表是远端条目的家」。
    if let Err(e) = state
        .backend
        .state_mutate(
            "projects",
            json!({ "op": "add", "path": path, "name": remote_project_name(path), "node_id": node_id }),
        )
        .await
    {
        return projects_unavailable(&e);
    }
    // 返回新条目（从库反查，保证与数据源一致）。
    let entry = state
        .backend
        .state_snapshot("projects")
        .await
        .and_then(|v| v.get("projects").and_then(|p| p.as_array()).cloned())
        .unwrap_or_default()
        .into_iter()
        .find(|p| {
            p.get("path").and_then(|v| v.as_str()) == Some(path)
                && p.get("node_id").and_then(|v| v.as_str()) == Some(node_id)
        });
    match entry {
        Some(entry) => (StatusCode::CREATED, Json(entry)).into_response(),
        None => (
            StatusCode::CREATED,
            Json(json!({ "path": path, "node_id": node_id })),
        )
            .into_response(),
    }
}

/// 远端项目条目的名称派生（路径最后一段；与本地注册的 file_name 语义一致）。
fn remote_project_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "unnamed".to_string())
}

/// GET /api/nodes — 执行节点可用性（add-remote-execution-node 8.2）。
///
/// 本机节点**永远在列且在线**：它在回答这个请求，这就是它可达的证据。远端
/// 节点来自 core 的注册表（`NodeLinkOp::ListNodes`）——`remote_available` 明确
/// 区分「注册表可达但没节点」与「注册表不可得」，前端不许把后者说成前者。
pub async fn nodes(State(state): State<WebUiState>) -> Response {
    let mut nodes = vec![json!({
        "id": crate::projects::LOCAL_NODE_ID,
        "status": "online",
        "created_unix": 0,
        "local": true,
    })];
    let (remote_available, cause) = match state.backend.nodes().await {
        Ok(list) => {
            for n in list {
                if n.id == crate::projects::LOCAL_NODE_ID {
                    continue;
                }
                // add-domain-layer 4.1：共享 NodeView 只在 `local = true` 时上
                // wire（core 通道形状）；HTTP 行形状保持逐字节不变——远端行
                // 显式补回 `local: false`（旧 `NodeInfo` 的序列化形状）。
                let mut row = serde_json::to_value(&n).unwrap_or_default();
                if row.get("local").is_none() {
                    row["local"] = serde_json::Value::Bool(false);
                }
                nodes.push(row);
            }
            (true, serde_json::Value::Null)
        }
        Err(cause) => (false, json!(cause)),
    };
    Json(json!({
        "nodes": nodes,
        "remote_available": remote_available,
        "cause": cause,
    }))
    .into_response()
}

/// POST /api/projects/{id}/remove — unregister a project（状态库优先）。
/// 路径参数是稳定项目 id（workbench-agent-wire-fix 2.5）：先解析 id →
/// 内部 path（状态库以 path 为键），再走既有删除。
///
/// 8.1：远端条目只存在于文件注册表，且**绝不能按 path 删状态库**——同路径的
/// 本机项目会被顺手删掉（那正是 `(节点, 路径)` 要防的串味）。
///
/// rail-declutter-unread D5：项目下还有非归档会话时**拒绝移除**（typed
/// rejection，带会话数）——废除「存活会话迁移 Inbox」的承诺，操作员须先
/// 归档/关闭。
pub async fn projects_remove(State(state): State<WebUiState>, Path(id): Path<String>) -> Response {
    let id = match urlencoding::decode(&id) {
        Ok(d) => d.into_owned(),
        Err(_) => return api_error(StatusCode::BAD_REQUEST, "invalid id encoding"),
    };
    // store 不可达 ≠ 「project not found」：前者 503 + cause，后者 404。
    let entries = match projects_or_unavailable(&state, "无法确认项目是否已注册").await {
        Ok(entries) => entries,
        Err(resp) => return resp,
    };
    let Some(entry) = entries
        .into_iter()
        .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
    else {
        return api_error(StatusCode::NOT_FOUND, "project not found");
    };
    let node = entry
        .get("node_id")
        .and_then(|v| v.as_str())
        .unwrap_or(crate::projects::LOCAL_NODE_ID)
        .to_string();
    let Some(path) = entry
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::to_string)
    else {
        return api_error(StatusCode::NOT_FOUND, "project not found");
    };
    // rail-declutter-unread 1.3：非归档会话存在 → 拒绝（远端项目同样受此
    // 门禁约束——行投影的 project_id 就是 wire 标识，直接按行数）。会话数
    // 以当前后端快照为准（归档会话已离开快照，不计入）。
    let live_sessions = state
        .backend
        .snapshot()
        .await
        .iter()
        .filter(|info| {
            crate::projects::project_id_for_session(info).as_deref() == Some(id.as_str())
        })
        .count();
    let _ = &node;
    if live_sessions > 0 {
        return (
            StatusCode::CONFLICT,
            axum::Json(json!({
                "error": format!(
                    "项目下仍有 {live_sessions} 个未归档会话，请先归档或关闭它们再移除项目"
                ),
                "code": "project_has_live_sessions",
                "session_count": live_sessions,
            })),
        )
            .into_response();
    }
    // 本地与远端同库同路（migrate-project-registry 3.1）：按 path 删，库是
    // 唯一权威；不存在 → 404，库不可达 → unavailable，不落任何文件替代。
    match state
        .backend
        .state_mutate("projects", json!({ "op": "remove", "path": path }))
        .await
    {
        Ok(()) => Json(json!({ "status": "removed" })).into_response(),
        Err(e) => {
            if e.contains("不存在") {
                api_error(StatusCode::NOT_FOUND, "project not found")
            } else {
                projects_unavailable(&e)
            }
        }
    }
}

#[derive(Deserialize)]
pub struct ReorderRequest {
    /// Ordered list of stable project ids (workbench-agent-wire-fix 2.5);
    /// entries not listed are appended at the end (preserving their
    /// relative add-time order).
    pub ids: Vec<String>,
}

/// fix-webui-qa-round9 3.1（project-session-actions）：`POST
/// /api/projects/{id}/rename` 的载荷。名字在 handler 与 mutation 两处都做
/// trim 非空校验（本处以 400 呈现给弹窗内联报错）。
#[derive(Deserialize)]
pub struct ProjectRenameRequest {
    pub name: String,
}

/// POST /api/projects/{id}/rename — 项目重命名（rail 行菜单入口）。
///
/// 只更新注册表的 name 列（per-mutation 落库、重启保留）；路径/排序/节点
/// 归属/会话从属一概不动（spec「rename leaves sessions attributed」）。空名
/// /纯空白 → 400（弹窗内联报错、不关闭）；未知 id → 404；状态库不可达 →
/// 503 typed rejection（不拿「读不到」冒充「不存在」）。
pub async fn projects_rename(
    State(state): State<WebUiState>,
    Path(id): Path<String>,
    Json(req): Json<ProjectRenameRequest>,
) -> Response {
    let id = match urlencoding::decode(&id) {
        Ok(d) => d.into_owned(),
        Err(_) => return api_error(StatusCode::BAD_REQUEST, "invalid id encoding"),
    };
    let name = req.name.trim();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({
                "error": "项目名称不能为空",
                "code": "empty_name",
            })),
        )
            .into_response();
    }
    match state
        .backend
        .state_mutate(
            "projects",
            json!({ "op": "rename", "id": id, "name": name }),
        )
        .await
    {
        Ok(()) => Json(json!({ "status": "renamed", "id": id, "name": name })).into_response(),
        Err(e) => {
            if e.contains("不存在") {
                api_error(StatusCode::NOT_FOUND, "project not found")
            } else {
                projects_unavailable(&e)
            }
        }
    }
}

/// POST /api/projects/reorder — persist the user's rail ordering（状态库优先）。
pub async fn projects_reorder(
    State(state): State<WebUiState>,
    Json(req): Json<ReorderRequest>,
) -> Response {
    // 读当前列表 → 按新顺序重排（未知 id 落地为 add_time 顺序尾部）→ save。
    // store 不可达时拒绝：按空列表写回 = 抹掉注册表，绝不能拿「读不到」当
    // 「没有项目」。
    let mut projects = match projects_or_unavailable(&state, "无法读取项目列表以重排").await
    {
        Ok(projects) => projects,
        Err(resp) => return resp,
    };
    let mut by_id: std::collections::HashMap<String, serde_json::Value> = projects
        .drain(..)
        .map(|p| {
            let id = p
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            (id, p)
        })
        .collect();
    let mut next: Vec<serde_json::Value> = Vec::with_capacity(req.ids.len());
    let mut seen = std::collections::HashSet::new();
    for id in &req.ids {
        if seen.insert(id.clone())
            && let Some(entry) = by_id.remove(id)
        {
            next.push(entry);
        }
    }
    // 未提及的项目追加尾部（按 added_at 稳定）。
    let mut tail: Vec<(i64, serde_json::Value)> = by_id
        .into_values()
        .map(|v| {
            let t = v.get("added_at").and_then(|x| x.as_i64()).unwrap_or(0);
            (t, v)
        })
        .collect();
    tail.sort_by_key(|(t, _)| *t);
    next.extend(tail.into_iter().map(|(_, v)| v));
    // 重写 sort_order 为列表序号（状态库 save 语义），全部条目（本地+远端）
    // 一次 save——节点维度是持久列，远端条目不会落成幻影本机项目。
    for (i, entry) in next.iter_mut().enumerate() {
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("sort_order".into(), json!(i as i64));
        }
    }
    let result = state
        .backend
        .state_mutate(
            "projects",
            serde_json::json!({
                "op": "reorder",
                "projects": next,
            }),
        )
        .await;
    match result {
        Ok(()) => Json(json!({ "projects": next })).into_response(),
        Err(e) => projects_unavailable(&e),
    }
}

/// GET /api/projects/{id}/branch — current git branch (TTL-cached server-side)。
/// Git 探测是本地文件系统操作；backend 不可达时列表来自文件回退，语义一致。
/// 路径参数是稳定项目 id（workbench-agent-wire-fix 2.5）。
pub async fn projects_branch(State(state): State<WebUiState>, Path(id): Path<String>) -> Response {
    let id = match urlencoding::decode(&id) {
        Ok(d) => d.into_owned(),
        Err(_) => return api_error(StatusCode::BAD_REQUEST, "invalid id encoding"),
    };
    let snapshot = state.backend.state_snapshot("projects").await;
    let Some(snapshot) = snapshot else {
        // 注册表住在 core 侧：库不可达时查无此 id ≠ 项目不存在——如实 503，
        // 让前端把停机窗口的读降级为「不可达」，而不是针对具体项目裁决「not
        // found」（migrate-project-registry 5.1：也不回退文件派生列表）。
        return crate::routes::err_503_core_unreachable();
    };
    let projects = normalize_project_rows(snapshot);
    let entry = projects
        .iter()
        .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(id.as_str()));
    let Some(entry) = entry else {
        return api_error(StatusCode::NOT_FOUND, "project not found");
    };
    let Some(project_path) = entry
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::to_string)
    else {
        return api_error(StatusCode::NOT_FOUND, "project not found");
    };
    let node_id = entry
        .get("node_id")
        .and_then(|v| v.as_str())
        .unwrap_or(crate::projects::LOCAL_NODE_ID)
        .to_string();
    // 8.2：远端项目不做本地 git 探测（路径在那台机器上），其「可用」等于
    // 「节点在线」——对本地路径 stat 一次只会得到一个与本机无关的 false。
    if node_id != crate::projects::LOCAL_NODE_ID {
        let accessible = matches!(
            state.backend.nodes().await,
            Ok(nodes) if nodes.iter().any(|n| n.id == node_id && n.status == "online")
        );
        return Json(json!({
            "project_id": id,
            "branch": serde_json::Value::Null,
            "accessible": accessible,
            "node_id": node_id,
        }))
        .into_response();
    }
    // add-workspace-root 2.3：越界**本机**项目按不可达处理——`accessible:
    // false`、分支为空，不暴露存在性，也不在围栏外做 git 探测。
    let in_scope = crate::fs::stored_path_in_workspace_root(&project_path, &state.workspace_root)
        == Some(true);
    let accessible = in_scope && crate::projects::is_accessible(&project_path);
    // TTL 缓存：branch_at 距今 < 30s 用缓存。
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let branch_at = entry.get("branch_at").and_then(|v| v.as_i64()).unwrap_or(0);
    let cached_branch = entry
        .get("branch")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let branch = if !in_scope {
        None
    } else if branch_at != 0 && now.saturating_sub(branch_at) < 30 && cached_branch.is_some() {
        cached_branch
    } else {
        let fresh = crate::projects::probe_git_branch(std::path::Path::new(&project_path));
        // 简化：返回探测值，不强制写回（分支缓存不是共享真源）。
        fresh
    };
    Json(json!({
        "project_id": id,
        "branch": branch,
        "accessible": accessible,
    }))
    .into_response()
}

// ---- Archive API endpoints ----

/// GET /api/archive — list archived sessions. Runs cleanup before returning.
/// 成功的启动迁移经 `migration` 字段转达前端（toast 通知既有通道）。
pub async fn archive_list(State(_state): State<WebUiState>) -> Response {
    crate::archive::cleanup_expired();
    let entries = crate::archive::list();
    let mut data = json!({ "archived_sessions": entries });
    if let Some(notice) = crate::archive::take_migration_notice() {
        data["migration"] = json!(notice);
    }
    Json(data).into_response()
}

/// GET /api/archive/{key} — one archived session with its conversation
/// snapshot（polish-workbench-walkthrough-ux 2.1）：归档视图只读回看的
/// 数据源（close 已丢弃内存 transcript，快照在归档时刻落进条目）。
pub async fn archive_detail(State(_state): State<WebUiState>, Path(key): Path<String>) -> Response {
    crate::archive::cleanup_expired();
    match crate::archive::entry(&key) {
        Some(entry) => {
            // add-domain-layer 3.4：字段罗列收进唯一 From 转换（归档回看与
            // 会话详情同一投影，遗留类型归一策略同源）。
            let entries: Vec<ConversationEntryView> = entry
                .transcript
                .iter()
                .map(|e| ConversationEntryView::from(e).with_normalized_element_type())
                .collect();
            Json(json!({ "entry": entry, "entries": entries })).into_response()
        }
        None => api_error(StatusCode::NOT_FOUND, "Archived session not found"),
    }
}

/// POST /api/sessions/{key}/archive — archive a session.
/// Moves it from the active session list into the archive. The session is
/// closed (child killed if active) and set to read-only.
pub async fn archive_session(State(state): State<WebUiState>, Path(key): Path<String>) -> Response {
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };

    // Look up the session to get its project_dir and label.
    let infos = state.backend.snapshot().await;
    let info = match infos
        .iter()
        .find(|i| i.channel == session_key.channel.as_str() && i.key == session_key.reference)
    {
        Some(i) => i,
        None => return api_error(StatusCode::NOT_FOUND, "Session not found"),
    };

    let project_path = info.project_dir.clone().unwrap_or_default();
    // （fix-webui-qa-findings DD2）归档 label 与命名迁移位取**首条**消息
    // 预览（锚定不随最新消息漂移）；旧快照无锚定值时回退 user_prompt。
    let label = info
        .first_prompt_preview
        .clone()
        .filter(|p| !p.is_empty())
        .or_else(|| info.user_prompt.clone().filter(|p| !p.is_empty()))
        .unwrap_or_else(|| {
            info.session_id
                .clone()
                .unwrap_or_else(|| "unnamed".to_string())
        });

    // polish-workbench-walkthrough-ux 2.1：close 会丢弃内存 transcript，
    // 归档视图的只读回看要在 close 前把对话快照进归档条目。
    let transcript = state
        .backend
        .turns(session_key.clone(), 0)
        .await
        .unwrap_or_default();

    // Close the session first (kills child if active).
    if let Err(_rej) = state.backend.close(session_key).await {
        // If close fails (unknown, unavailable), we still proceed with the archive.
    }

    // （fix-webui-approval-restore-and-session-identity 3.1，design D3）
    // 归档条目携带会话身份——手里有完整 SessionInfo，四项一并落档。
    let identity = sebas_dispatch::SessionIdentity {
        agent_kind: info.agent_kind.clone(),
        desired_mode: Some(info.desired_mode.as_str().to_string()),
        current_model: info.current_model.clone(),
        available_models: info.available_models.clone(),
    };
    // （fix-webui-qa-defects-round4 3.1，design M1）命名来源一并落档：操作者
    // label 与首条 prompt 预览随快照迁移，恢复后行名与归档前一致。
    match crate::archive::archive_session(
        &key,
        &project_path,
        &label,
        info.session_id.clone(),
        identity,
        state.archive_retention_days,
        transcript,
        info.label.clone(),
        // （fix-webui-qa-findings DD2）迁移位同样锚定首条消息预览。
        info.first_prompt_preview
            .clone()
            .filter(|p| !p.is_empty())
            .or_else(|| info.user_prompt.clone().filter(|p| !p.is_empty())),
    ) {
        Ok(entry) => (
            StatusCode::OK,
            Json(json!({ "status": "archived", "entry": entry })),
        )
            .into_response(),
        Err(e) => api_error(StatusCode::BAD_REQUEST, e),
    }
}

/// POST /api/sessions/{key}/restore — restore an archived session to its
/// original project（fix-webui-qa-defects 2.2，design D1）：先经 backend 重建
/// 会话（Dormant 映射 + 转写回放），**成功后**才从归档删除条目——消费归档
/// 与重建会话是同一结果的两半，重建失败时归档原样保留并返回 5xx，数据
/// 不再有「归档删了、会话没回来」的丢失形态。
pub async fn restore_session(State(state): State<WebUiState>, Path(key): Path<String>) -> Response {
    // 先读条目（删除动作推迟到重建成功之后）；未知 key 照旧 404。
    let Some(entry) = crate::archive::entry(&key) else {
        return api_error(StatusCode::NOT_FOUND, "Archived session not found");
    };
    let session_key = match decode_session_key(&key) {
        Some(k) => k,
        None => return api_error(StatusCode::BAD_REQUEST, "Invalid session key"),
    };
    // 归档条目里空串项目路径归一为 None（无项目会话）。
    let project_dir = Some(entry.project_path.clone()).filter(|p| !p.is_empty());
    // （fix-webui-approval-restore-and-session-identity 3.2，design D3）身份
    // 四项随恢复链路带回引擎——旧条目（全空）维持现默认。
    let identity = entry.identity();
    if let Err(rej) = state
        .backend
        .restore_session(
            session_key,
            entry.session_id.clone(),
            project_dir,
            entry.transcript.clone(),
            identity,
            // （fix-webui-qa-defects-round4 3.1，design M1）命名来源随恢复
            // 迁回——旧档无字段时为 None，回退现状（短 id）。
            entry.operator_label.clone(),
            entry.prompt_preview.clone(),
        )
        .await
    {
        // 重建失败：归档条目原样保留（未消费），按 typed rejection 映射。
        return rejection_response(rej);
    }
    match crate::archive::restore_session(&key) {
        Some(entry) => (
            StatusCode::OK,
            Json(json!({ "status": "restored", "entry": entry })),
        )
            .into_response(),
        None => api_error(StatusCode::NOT_FOUND, "Archived session not found"),
    }
}

/// GET /ws — upgrade to a WebSocket speaking the WS RPC protocol
/// (add-ws-rpc-protocol): server pushes ride `Notification` frames (the
/// former bare tagged JSON), client `Request`s dispatch through the handler
/// registry below. Every connected client receives every event via its own
/// backend subscription; one client disconnecting never affects the others.
/// Unknown methods and malformed frames are forward-compatible additions
/// clients and the server must tolerate without dropping the connection.
pub async fn ws_handler(State(state): State<WebUiState>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| ws_connection(state, socket))
}

/// add-ws-rpc-protocol D3：客户端 Request 的 handler 注册表（method →
/// handler）。handler 一律短平快读（本期仅 ping 自证）；需要长耗时时应
/// spawn 后经 oneshot 回填——design 留缝不入码。
type RpcHandler = Arc<
    dyn Fn(
            WebUiState,
            serde_json::Value,
        ) -> BoxFuture<'static, Result<serde_json::Value, RpcFailure>>
        + Send
        + Sync,
>;

/// Handler 失败的语义化错误：`code` 是稳定机器串（error Response 的
/// wire 载荷），`message` 面向操作者。
struct RpcFailure {
    code: String,
    message: String,
}

/// Built-in method table. New methods register here; the first real
/// business consumer is the sister change `add-core-reachability-ws-push`.
fn rpc_handlers() -> HashMap<&'static str, RpcHandler> {
    let mut handlers: HashMap<&'static str, RpcHandler> = HashMap::new();
    // D6 ping 自证：无业务依赖，一次往返即证明 id 关联 / Response 回路 /
    // 超时与 unknown_method 之外的协议路径。
    let ping: RpcHandler = Arc::new(
        |_state: WebUiState,
         _params: serde_json::Value|
         -> BoxFuture<'static, Result<serde_json::Value, RpcFailure>> {
            Box::pin(async { Ok(serde_json::Value::String("pong".into())) })
        },
    );
    handlers.insert("ping", ping);
    // add-core-reachability-ws-push D3/D5：当前可达性快照——payload 与
    // /api/summary 的 reachability 段同形（reachability_payload）。客户端
    // 连接/重连后主动 get：初始态与断线窗口的收敛由同一请求覆盖，服务端
    // 无连接级状态。
    let reachability: RpcHandler = Arc::new(
        |state: WebUiState,
         _params: serde_json::Value|
         -> BoxFuture<'static, Result<serde_json::Value, RpcFailure>> {
            Box::pin(async move { Ok(reachability_payload(&state.backend.reachability().await)) })
        },
    );
    handlers.insert("core.reachability.get", reachability);
    handlers
}

/// （agent-task-center 4.2）任务事件 → WS 帧：`task_updated` 携带 journal
/// 记录原文（含完整 issue 快照），`task_resync` 只点名项目（让前端全量
/// 重取该项目的任务列表）。
fn task_event_to_frame(event: crate::task_events::TaskEvent) -> WebUiEvent {
    use crate::task_events::TaskEvent;
    match event {
        TaskEvent::Updated { project_id, record } => {
            let crate::beads_client::BeadsEventRecord {
                seq,
                op,
                issue_id,
                actor,
                issue,
                comment,
                ..
            } = *record;
            WebUiEvent::TaskUpdated {
                project_id,
                seq,
                op,
                issue_id,
                actor,
                issue: issue.map(Box::new),
                comment,
            }
        }
        TaskEvent::Resync { project_id } => WebUiEvent::TaskResync { project_id },
    }
}

/// （agent-task-center 4.2）`tasks.watch` / `tasks.unwatch`：连接级任务
/// 订阅。**不**进无状态 RPC 注册表——订阅是每条连接自己的转发任务集合，
/// 连接断开即随之退出。
///
/// 返回 `None` = 不是任务方法（交给通用 RPC 分发）。
async fn handle_task_watch(
    state: &WebUiState,
    codec: &dyn WsCodec,
    raw: &str,
    task_tx: &mpsc::Sender<crate::task_events::TaskEvent>,
    forwards: &mut HashMap<String, tokio::task::JoinHandle<()>>,
) -> Option<Frame> {
    let Ok(Frame::Request(request)) = codec.decode(raw) else {
        return None;
    };
    let is_watch = request.method == "tasks.watch";
    let is_unwatch = request.method == "tasks.unwatch";
    if !is_watch && !is_unwatch {
        return None;
    }
    let Some(project_id) = request
        .params
        .get("project_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
    else {
        return Some(Frame::Response(ResponseFrame::error(
            request.id,
            "invalid_params",
            "project_id 必填",
        )));
    };
    if is_unwatch {
        if let Some(handle) = forwards.remove(&project_id) {
            handle.abort();
        }
        return Some(Frame::Response(ResponseFrame::ok(
            request.id,
            json!({ "status": "stopped", "project_id": project_id }),
        )));
    }
    let project = match crate::task_routes::lookup_project(state, &project_id).await {
        Ok(project) => project,
        Err((status, message)) => {
            let code = if status == StatusCode::NOT_FOUND {
                "project_not_found"
            } else {
                "project_unavailable"
            };
            return Some(Frame::Response(ResponseFrame::error(
                request.id, code, message,
            )));
        }
    };
    // 订阅先于首次 HTTP 访问也要可用：惰性初始化在这里同一入口（幂等 +
    // 按项目缓存，P3-2）。
    if let Err(error) = state.tasks.ensure_ready(&project.id, &project.dir).await {
        return Some(Frame::Response(ResponseFrame::error(
            request.id,
            "beads_init_failed",
            error.to_string(),
        )));
    }
    let mut rx = state.tasks.subscribe(&project.id, &project.dir).await;
    let tx = task_tx.clone();
    let forward_project = project.id.clone();
    let handle = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if tx.send(event).await.is_err() {
                        break;
                    }
                }
                // 落后广播 = 丢了帧：发 resync 让前端全量重取，不断连。
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let resync = crate::task_events::TaskEvent::Resync {
                        project_id: forward_project.clone(),
                    };
                    if tx.send(resync).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    if let Some(previous) = forwards.insert(project.id.clone(), handle) {
        previous.abort();
    }
    Some(Frame::Response(ResponseFrame::ok(
        request.id,
        json!({ "status": "watching", "project_id": project.id }),
    )))
}

/// Parse one client text frame and produce the reply frame, if any
/// (add-ws-rpc-protocol D3). `Request`s dispatch through the handler
/// registry; unknown methods get an `unknown_method` error Response with
/// the request's id and the connection stays up. Malformed payloads and
/// frames that are not Requests (client-sent Responses / Notifications
/// carry no meaning) are ignored: no reply, connection untouched.
async fn handle_client_frame(
    state: &WebUiState,
    codec: &dyn WsCodec,
    handlers: &HashMap<&'static str, RpcHandler>,
    raw: &str,
) -> Option<Frame> {
    match codec.decode(raw) {
        Ok(Frame::Request(request)) => {
            let response = match handlers.get(request.method.as_str()) {
                Some(handler) => match handler(state.clone(), request.params).await {
                    Ok(result) => Frame::Response(ResponseFrame::ok(request.id, result)),
                    Err(failure) => Frame::Response(ResponseFrame::error(
                        request.id,
                        failure.code,
                        failure.message,
                    )),
                },
                None => Frame::Response(ResponseFrame::error(
                    request.id,
                    "unknown_method",
                    format!("no handler registered for method {:?}", request.method),
                )),
            };
            Some(response)
        }
        _ => None,
    }
}

/// （session-parallel-liveness-and-unread-polish 2.1，design D2）`SessionInfo`
/// → 相位帧载荷：`SessionStatus::derive` 把 (MappingState, phase) 翻成操作者
/// 词（含泊车投影），与 HTTP 行投影同一函数；键全部携带，无缺省、无
/// 「只在 true 时上 wire」的兼容保留。（round5 6.3）载荷扩展 `label`——
/// 操作者命名随帧下发，rail 据此把行名重取收窄到真实命名变化。
fn session_phase_frame(info: &SessionInfo) -> crate::events::SessionPhaseFrame {
    // （review 3c 补口）泊车维度本地/远端合并：本地会话读 `parked_approvals`
    // （StallRegistry 投影），远端会话读 remote 视图——二选一，不会同时有值。
    let parked = info
        .remote
        .as_ref()
        .map_or(info.parked_approvals, |r| r.parked_approvals);
    let derived =
        SessionStatus::derive(&info.status, info.phase.as_ref()).with_parked_approvals(parked);
    // （fix-webui-qa-findings DD2，fix-webui-qa-round6 2.1）行命名链的预览只
    // 认**首条消息锚定值**——first_prompt_preview（引擎在首条消息落转写时
    // 捕获并持久化）。user_prompt 回退已删除（crash/cancel 后它跟随最新回合
    // prompt，正是行名漂移的根源）；None = 尚无消息（占位会话）。
    let prompt_preview = info.first_prompt_preview.clone().filter(|p| !p.is_empty());
    crate::events::SessionPhaseFrame {
        status_slug: derived.slug().to_string(),
        turn_engaged: info.turn_engaged,
        msg_count: info.msg_count,
        pending: info.pending.clone(),
        label: info.label.clone(),
        prompt_preview,
        // （add-webui-round7-gaps 1.1）用量随帧下发：UsageUpdate 引擎即发
        // Updated，会话头的用量芯片不欠一次 HTTP 详情。None 不上 wire。
        usage: info.usage.clone(),
    }
}

/// Translate a backend session event into the WS frame vocabulary the SPA
/// keys off (`session.*`, dotted tags). `Resync` carries no frame: the
/// client's next fetch converges the view, and the frame contract has no
/// resync type.（2.1，D2）`Created` 与 `Updated` 同形——五键齐全的相位帧，
/// 旧 `status` 字段删除，每个 FSM flip 都以离散事件到达前端。
fn session_event_to_frame(ev: SessionEvent) -> Option<WebUiEvent> {
    match ev {
        SessionEvent::Created { session } => {
            let phase = session_phase_frame(&session);
            Some(WebUiEvent::SessionCreated {
                session_id: encode_channel_key(&session.channel, &session.key),
                phase,
            })
        }
        SessionEvent::Updated { session } => {
            let phase = session_phase_frame(&session);
            Some(WebUiEvent::SessionUpdated {
                session_id: encode_channel_key(&session.channel, &session.key),
                phase,
            })
        }
        SessionEvent::Removed { channel, key } => Some(WebUiEvent::SessionRemoved {
            session_id: encode_channel_key(&channel, &key),
        }),
        // workbench-turn-queue 5.2/7.3：会话终结时未执行的待生效提交——
        // 逐条标注转发给前端，供一次性「未执行」提示。
        SessionEvent::PendingDropped {
            channel,
            key,
            dropped,
        } => Some(WebUiEvent::SessionPendingDropped {
            session_id: encode_channel_key(&channel, &key),
            dropped: dropped
                .into_iter()
                .map(|d| crate::events::PendingSubmissionView {
                    id: d.id,
                    text: d.text,
                    disposition: d.disposition,
                    priority: d.priority,
                })
                .collect(),
        }),
        // fix-pending-queue-liveness 2.2：看门狗强制收尾的事实转发给前端，
        // 分级通知的低档（warn）就地呈现（点名会话与释放条数）。
        SessionEvent::TurnStalled {
            channel,
            key,
            released,
        } => Some(WebUiEvent::SessionTurnStalled {
            session_id: encode_channel_key(&channel, &key),
            released,
        }),
        // fix-webui-streaming-liveness 5.1（D6）：重新同步信号转发——core 通道
        // 重连（快照重取）或本连接订阅落后时，浏览器清游标全量重取，不再
        // 静默丢弃。
        SessionEvent::Resync => Some(WebUiEvent::SessionResync),
    }
}

/// 取下一条广播事件；接收端关闭后把支路停用并永久挂起（与 permission
/// 支路的 None 语义一致，避免忙等）。Lagged 上报给调用方裁决（D6）——turn
/// 流的增量有缺口，消费端必须发 `session.resync` 让浏览器快照重取；可达性
/// 是全量状态，落后无一致性代价，照旧静默跳过。连接都不断。
async fn recv_broadcast<T: Clone>(
    rx: &mut Option<tokio::sync::broadcast::Receiver<T>>,
) -> BroadcastRecv<T> {
    // 无外层 loop：每条路径要么 return 要么永久挂起，循环体永远到不了
    // 回边（clippy::never_loop，deny）。挂起语义必须保留——返回值会被
    // select 臂当作「无事发生」立即再轮询，退化成 100% CPU 忙等（首版
    // 实现的真实事故，测试抓出的）。
    match rx.as_mut() {
        None => loop {
            std::future::pending::<()>().await;
        },
        Some(r) => match r.recv().await {
            Ok(ev) => BroadcastRecv::Event(ev),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => BroadcastRecv::Lagged,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                *rx = None;
                BroadcastRecv::Closed
            }
        },
    }
}

/// [`recv_broadcast`] 的结果：事件、订阅落后（Lagged）或支路已关闭。
enum BroadcastRecv<T> {
    Event(T),
    /// 该客户端的订阅落后：错过的增量不可弥补，消费端应触发快照重取。
    Lagged,
    /// 支路已关闭（后端没有该流）：select 臂停用（永久挂起）。
    Closed,
}

/// Per-connection loop: forwards backend events as `Notification` frames,
/// answers the protocol keep-alive with server pings, and dispatches client
/// `Request` frames through the RPC handler registry until either side
/// hangs up (add-ws-rpc-protocol D3).
async fn ws_connection(state: WebUiState, socket: WebSocket) {
    let (mut sender, mut receiver) = socket.split();
    let mut events = state.backend.subscribe();
    // Review-card feed (gated tool calls). Backends without permission
    // interaction yield `None`; the select leg below then never fires.
    let mut permissions = state.backend.permission_requests();
    // 实时回合内容（workbench-live-conversation-flow 2.1）。默认后端给的是
    // 立即关闭的接收端——Closed 后停用支路（Option 置 None），不忙等。
    let mut turns = Some(state.backend.subscribe_turn_events());
    // add-core-reachability-ws-push D3：可达性翻转推送支路。无翻转源的后端
    // （in-process 等）给立即关闭的接收端——Closed 后停用，与 turns 同语义。
    let mut reach_updates = Some(state.backend.reachability_updates());
    // agent-task-center 4.2：任务事件支路。watch 的每个项目一条转发任务，
    // 统一汇进这条连接级 mpsc——select 只有一条固定腿，订阅集合可动态增删。
    let (task_tx, mut task_rx) = mpsc::channel::<crate::task_events::TaskEvent>(256);
    let mut task_forwards: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut ping = tokio::time::interval(WS_PING_INTERVAL);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ping.reset();
    // add-ws-rpc-protocol D2：JSON 是首个 codec 实现；封套编解码集中在这
    // 一条缝上，换格式不动帧语义与分发行为。
    let codec = JsonCodec;
    let handlers = rpc_handlers();

    loop {
        tokio::select! {
            _ = ping.tick() => {
                if sender.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            event = events.recv() => {
                match event {
                    Ok(event) => {
                        if let Some(frame) = session_event_to_frame(event) {
                            let text = codec.encode(&notification_frame(frame));
                            if sender.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    // A slow client lagged the broadcast: the missed session
                    // events are gone — tell the browser to resync (D6) and
                    // keep the connection up.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let text = codec.encode(&notification_frame(WebUiEvent::SessionResync));
                        if sender.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            notice = async {
                match permissions.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Ok(notice) = notice {
                    let frame = WebUiEvent::PermissionRequested {
                        request_id: notice.request_id,
                        session_id: notice.session_id,
                        tool_name: notice.tool_name,
                        args: notice.args,
                        reason: notice.reason,
                    };
                    let text = codec.encode(&notification_frame(frame));
                    if sender.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
            }
            turn = recv_broadcast(&mut turns) => {
                match turn {
                    BroadcastRecv::Event(event) => {
                        // seq = 本帧最后一条的 position：前端的去重锚。
                        let seq = event.entries.last().map(|e| e.position).unwrap_or(0);
                        let frame = WebUiEvent::TurnAppend {
                            session_id: encode_channel_key(&event.channel, &event.key),
                            entries: event.entries,
                            seq,
                        };
                        let text = codec.encode(&notification_frame(frame));
                        if sender.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    // fix-webui-streaming-liveness 5.1（D6）：turn 流落后 =
                    // 增量有缺口——发 `session.resync` 让浏览器清游标全量重取，
                    // 连接不断（旧实现静默 continue，缺口永不收敛）。
                    BroadcastRecv::Lagged => {
                        let text = codec.encode(&notification_frame(WebUiEvent::SessionResync));
                        if sender.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    BroadcastRecv::Closed => {}
                }
            }
            // add-core-reachability-ws-push D3/D5：真翻转才有的帧（后端
            // set_status 收口已去重），params 与 get 响应同形。落后静默跳过
            // ——可达性是全量状态，下一帧翻转即收敛，无一致性代价。
            flip = recv_broadcast(&mut reach_updates) => {
                if let BroadcastRecv::Event(reachability) = flip {
                    let text = codec.encode(&notification_frame(reachability_event(reachability)));
                    if sender.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
            }
            // agent-task-center 4.2：任务事件 → `task_updated` 通知帧。
            task_event = task_rx.recv() => {
                if let Some(event) = task_event {
                    let text = codec.encode(&notification_frame(task_event_to_frame(event)));
                    if sender.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
            }
            frame = receiver.next() => {
                match frame {
                    Some(Ok(msg)) => {
                        match msg {
                            Message::Close(_) => break,
                            Message::Text(text) => {
                                // agent-task-center 4.2：任务订阅是**连接级**
                                // 状态（动态增删的转发任务），先于无状态 RPC
                                // 注册表处理。
                                if let Some(reply) = handle_task_watch(
                                    &state,
                                    &codec,
                                    &text,
                                    &task_tx,
                                    &mut task_forwards,
                                )
                                .await
                                {
                                    let wire = codec.encode(&reply);
                                    if sender.send(Message::Text(wire.into())).await.is_err() {
                                        break;
                                    }
                                } else if let Some(reply) =
                                    // add-ws-rpc-protocol D3：客户端 Text 帧进入
                                    // RPC 分发；被忽略的帧不回写、不断连。
                                    handle_client_frame(&state, &codec, &handlers, &text).await
                                {
                                    let wire = codec.encode(&reply);
                                    if sender.send(Message::Text(wire.into())).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            // Binary and pong replies are drained and ignored.
                            _ => {}
                        }
                    }
                    _ => break,
                }
            }
        }
    }
}

/// POST /api/permissions/{request_id}/answer — deliver the operator's
/// decision for a gated tool call (the review card). `404` when no pending
/// request carries that id (already answered, timed out, or unknown — the
/// client may retry briefly).
#[derive(Deserialize)]
pub struct AnswerPermissionRequest {
    pub decision: crate::session_backend::PermissionDecision,
}

pub async fn answer_permission(
    State(state): State<WebUiState>,
    Path(request_id): Path<String>,
    Json(req): Json<AnswerPermissionRequest>,
) -> Response {
    let delivered = state
        .backend
        .answer_permission(&request_id, req.decision)
        .await;
    if delivered {
        Json(json!({ "status": "delivered" })).into_response()
    } else {
        api_error(
            StatusCode::NOT_FOUND,
            "no pending permission request with that id",
        )
    }
}

#[cfg(test)]
mod env_endpoint_tests {
    //! split-env-vars-settings-section 1.1 路由级测试：/api/env 的三分类展示
    //! 语义（design D2）、服务端遮蔽（敏感值不过 wire）、清单外变量不出现、
    //! 经既有鉴权。环境变量是进程全局状态：改环境的用例经 `ENV_LOCK` 串行，
    //! `EnvGuard` drop 时还原进入前的值，不污染同进程其他测试。

    use super::*;
    use crate::auth::AuthHandle;
    use crate::models::RouterInfo;
    use crate::server::build_router_with_auth;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use sebas_feishu::cards::CardConfig;
    use std::net::{IpAddr, SocketAddr};
    use std::sync::Arc;
    use tower::ServiceExt;

    /// 串行化所有写环境的用例（tokio Mutex：守卫必须跨 await 存活——请求
    /// 处理期间环境变量得保持在位；毒锁无需处理，async Mutex 无毒化概念）。
    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// 进程级环境变量的测试守卫：构造时写入目标值（None = 确保不在），drop
    /// 时还原进入前的值（宿主环境恰好带同名变量也不被测试破坏/依赖）。
    struct EnvGuard {
        name: &'static str,
        prev: Option<String>,
    }

    impl EnvGuard {
        fn set(name: &'static str, value: Option<&str>) -> Self {
            let prev = std::env::var(name).ok();
            match value {
                Some(v) => unsafe { std::env::set_var(name, v) },
                None => unsafe { std::env::remove_var(name) },
            }
            EnvGuard { name, prev }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => unsafe { std::env::set_var(self.name, v) },
                None => unsafe { std::env::remove_var(self.name) },
            }
        }
    }

    fn app() -> axum::Router {
        build_router_with_auth(
            Arc::new(FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
            None,
            Arc::new(crate::agent_kinds::ConfigAgentKindProvider::new(Vec::new())),
            30,
            Arc::new(AuthHandle::disabled()),
        )
    }

    async fn get_env(app: &axum::Router) -> (StatusCode, serde_json::Value) {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/env")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = serde_json::from_slice(&bytes)
            .unwrap_or_else(|e| panic!("non-JSON body from /api/env: {e}"));
        (status, v)
    }

    fn item<'a>(body: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("item {name} missing from: {body}"))
    }

    /// 统一五字段形状钉死（design D2 + 任务说明的形态自定项）：多出来的字段
    /// 若将来携带值，先过这道形状门。
    fn assert_shape(entry: &serde_json::Value) {
        let keys: Vec<&str> = entry
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["name", "what", "kind", "value", "set"], "{entry}");
    }

    #[tokio::test]
    async fn plain_set_item_exposes_actual_value() {
        let _lock = ENV_LOCK.lock().await;
        let _var = EnvGuard::set("SEBAS_ROUTER_CONFIG", Some("/tmp/sebas-test-router.toml"));
        let app = app();
        let (status, body) = get_env(&app).await;
        assert_eq!(status, StatusCode::OK);
        let entry = item(&body, "SEBAS_ROUTER_CONFIG");
        assert_shape(entry);
        assert_eq!(entry["kind"], "plain");
        assert_eq!(entry["value"], "/tmp/sebas-test-router.toml");
        assert_eq!(entry["set"], true);
        // 已设置时解释不带默认值标注。
        assert_eq!(entry["what"], "Router config file path");
    }

    #[tokio::test]
    async fn plain_unset_item_notes_default_and_empty_reads_unset() {
        let _lock = ENV_LOCK.lock().await;
        let _db = EnvGuard::set("SEBAS_STATE_DIR", None);
        let _log = EnvGuard::set("SEBAS_LOG_LEVEL", Some(""));
        let app = app();
        let (status, body) = get_env(&app).await;
        assert_eq!(status, StatusCode::OK);

        // 未设置 → value=null、set=false，解释携带默认值说明。
        let db = item(&body, "SEBAS_STATE_DIR");
        assert_shape(db);
        assert_eq!(db["kind"], "plain");
        assert_eq!(db["value"], serde_json::Value::Null);
        assert_eq!(db["set"], false);
        let what = db["what"].as_str().unwrap();
        assert!(what.contains("未设置"), "{what}");
        assert!(what.contains("~/.sebas"), "{what}");

        // 空串视同未设置（与各读取点的空值忽略语义一致）。
        let log = item(&body, "SEBAS_LOG_LEVEL");
        assert_eq!(log["value"], serde_json::Value::Null);
        assert_eq!(log["set"], false);
        assert!(log["what"].as_str().unwrap().contains("info"));
    }

    #[tokio::test]
    async fn set_unset_items_never_leak_values() {
        let _lock = ENV_LOCK.lock().await;
        let _password = EnvGuard::set("SEBAS_WEBUI_PASSWORD", Some("pw-super-secret-1234"));
        let _feishu = EnvGuard::set("SEBAS_FEISHU_APP_SECRET", Some("fl-secret-6789"));
        let _control = EnvGuard::set("SEBAS_CONTROL_SECRET", Some("ctrl-secret-abcd"));
        let app = app();
        let (status, body) = get_env(&app).await;
        assert_eq!(status, StatusCode::OK);

        for name in [
            "SEBAS_WEBUI_PASSWORD",
            "SEBAS_FEISHU_APP_SECRET",
            "SEBAS_CONTROL_SECRET",
        ] {
            let entry = item(&body, name);
            assert_shape(entry);
            assert_eq!(entry["kind"], "set_unset", "{name}");
            assert_eq!(entry["value"], serde_json::Value::Null, "{name}");
            assert_eq!(entry["set"], true, "{name}");
        }

        // 遮蔽钉死：整个响应体的任何字段都不含明文。
        let raw = serde_json::to_string(&body).unwrap();
        for literal in ["pw-super-secret-1234", "fl-secret-6789", "ctrl-secret-abcd"] {
            assert!(!raw.contains(literal), "response leaks secret: {raw}");
        }
    }

    #[tokio::test]
    async fn set_unset_unset_reports_set_false_without_value() {
        let _lock = ENV_LOCK.lock().await;
        let _password = EnvGuard::set("SEBAS_WEBUI_PASSWORD", None);
        let app = app();
        let (_, body) = get_env(&app).await;
        let entry = item(&body, "SEBAS_WEBUI_PASSWORD");
        assert_shape(entry);
        assert_eq!(entry["kind"], "set_unset");
        assert_eq!(entry["value"], serde_json::Value::Null);
        assert_eq!(entry["set"], false);
    }

    #[tokio::test]
    async fn catalog_is_fixed_and_excludes_internal_vars() {
        let _lock = ENV_LOCK.lock().await;
        // 内部管道变量即使存在于进程环境也整体不出现。
        let _ipc = EnvGuard::set("SEBAS_IPC", Some("1"));
        let _socket = EnvGuard::set("SEBAS_CORE_SOCKET", Some("/tmp/sebas-core.sock"));
        let app = app();
        let (_, body) = get_env(&app).await;
        let names: Vec<&str> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap())
            .collect();
        // 清单全量钉死（single-state-dir：SEBAS_STATE_DB 退休，
        // SEBAS_STATE_DIR 上位；retire-legacy-state-json 3.6：
        // SEBAS_ROUTER_PROVIDER_OVERLAY / SEBAS_STATE_FILE 也退休并从本清单
        // 删除；unify-sebas-home：SEBAS_HOME 单一 home 变量上位入表）：
        // 增删条目须显式过这里。
        assert_eq!(
            names,
            [
                "SEBAS_ROUTER_CONFIG",
                "SEBAS_ROUTER_LISTEN",
                "SEBAS_HOME",
                "SEBAS_STATE_DIR",
                "SEBAS_WEBUI_PASSWORD",
                "SEBAS_CONTROL_SECRET",
                "SEBAS_LOG_LEVEL",
                "SEBAS_HANG_TIMEOUT_SECS",
                "SEBAS_FEISHU_APP_ID",
                "SEBAS_FEISHU_APP_SECRET",
            ],
            "策划清单被改动：须同步核对 spec delta 与描述文案"
        );
    }

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    /// 跟随 server.rs auth_guard_tests 的模式：临时 auth.db 句柄（小迭代数
    /// 提速），先 setup root 再登录。
    #[tokio::test]
    async fn auth_enabled_rejects_anonymous_and_admits_session() {
        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(AuthHandle::open_with_iterations(
            dir.path().join("auth.db"),
            1000,
        ));
        auth.setup_root("alice", "password8").await.unwrap();
        let app = build_router_with_auth(
            Arc::new(FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
            None,
            Arc::new(crate::agent_kinds::ConfigAgentKindProvider::new(Vec::new())),
            30,
            auth,
        );

        // 鉴权开启 + 未登录 → 401（与其他 /api 一致，不在豁免名单里）。
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/env")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 登录换会话 cookie → 200（端点确实挂在鉴权之后，而非被豁免）。
        let login = Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header("content-type", "application/json")
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()))
            .body(Body::from(r#"{"username":"alice","password":"password8"}"#))
            .unwrap();
        let resp = app.clone().oneshot(login).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = resp
            .headers()
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string();
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/env")
                    .header("cookie", cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }
}

#[cfg(test)]
mod ws_resync_tests {
    //! fix-webui-streaming-liveness 5.1（D6）：WS 循环丢帧收敛的单元面——
    //! `recv_broadcast` 必须把 Lagged 上报为 `BroadcastRecv::Lagged`（由
    //! ws_connection 翻译成 `session.resync` 帧后继续连接），`SessionEvent::Resync`
    //! 必须映射为同名帧（core 通道重连的快照重取信号直通浏览器）。
    //! 帧序列化契约在 events.rs 钉死；慢消费者注入 Lagged 的 ws 集成路径
    //! 归 ws_test / e2e 套件（后续 review 阶段）。

    use super::*;

    /// 订阅落后：容量 1 的广播灌 2 条，接收端必须报告 Lagged（而不是静默
    /// continue 吞掉缺口）。
    #[tokio::test]
    async fn recv_broadcast_reports_lagged_instead_of_silently_dropping() {
        let (tx, rx) = tokio::sync::broadcast::channel::<u32>(1);
        let mut opt_rx = Some(rx);
        tx.send(1).unwrap();
        // 第一条正常送达。
        assert!(matches!(
            recv_broadcast(&mut opt_rx).await,
            BroadcastRecv::Event(1)
        ));
        // 接收端未取走前灌两条：容量 1，必然落后。
        tx.send(2).unwrap();
        tx.send(3).unwrap();
        assert!(
            matches!(recv_broadcast(&mut opt_rx).await, BroadcastRecv::Lagged),
            "a fallen-behind subscriber must be told to resync, not silently skipped"
        );
        // 落后之后仍能继续收新事件（连接不断的前提）。
        assert!(matches!(
            recv_broadcast(&mut opt_rx).await,
            BroadcastRecv::Event(3)
        ));
    }

    /// 支路关闭：报告 Closed（ws_connection 据此停用支路，不忙等）。
    #[tokio::test]
    async fn recv_broadcast_reports_closed_when_the_stream_ends() {
        let (tx, rx) = tokio::sync::broadcast::channel::<u32>(1);
        drop(tx);
        let mut opt_rx = Some(rx);
        assert!(matches!(
            recv_broadcast(&mut opt_rx).await,
            BroadcastRecv::Closed
        ));
    }

    /// 忙等回归（fix-webui-streaming-liveness 5.1）：停用的支路（None）必须
    /// 永久挂起，绝不立即返回——首版实现 `None => Closed` 与 select 臂的
    /// 「Closed => {}」组合成 100% CPU 忙等，整个连接循环（含 WS 握手）被
    /// 单线程 runtime 上的自旋饿死。
    #[tokio::test]
    async fn recv_broadcast_parks_forever_when_the_leg_is_deactivated() {
        let mut opt_rx: Option<tokio::sync::broadcast::Receiver<u32>> = None;
        let raced = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            recv_broadcast(&mut opt_rx),
        )
        .await;
        assert!(
            raced.is_err(),
            "a deactivated leg must park forever, not return Closed and spin the select loop"
        );
    }

    /// `SessionEvent::Resync`（core 通道重连后的快照重取信号）必须转发为
    /// `session.resync` WS 帧，不再是静默丢弃。
    #[test]
    fn session_resync_maps_to_the_resync_frame() {
        let frame =
            session_event_to_frame(SessionEvent::Resync).expect("Resync must produce a frame now");
        let wrapped = crate::events::notification_frame(frame);
        let crate::ws_rpc::Frame::Notification(notification) = wrapped else {
            panic!("resync must ride a Notification frame");
        };
        assert_eq!(notification.method, "session.resync");
    }
}

#[cfg(test)]
mod agent_catalog_enrichment_tests {
    //! fix-webui-qa-round14 4.8（D-4-4）：store 行 launch 定义的 catalog 富化
    //! ——`path_raw` 与既有 driver_raw/args/... 同批透传，编辑表单切「启动
    //! 定义」到 claude 形态时 path 预填以存量值。

    use super::*;

    fn kind(id: &str) -> crate::agent_kinds::AgentKindInfo {
        crate::agent_kinds::AgentKindInfo {
            id: id.into(),
            display: id.into(),
            reachable: true,
            cause: None,
            version: None,
            display_raw: None,
        }
    }

    #[test]
    fn store_path_is_passed_through_as_path_raw() {
        let agents = vec![kind("myclaude"), kind("native")];
        let store_rows = vec![serde_json::json!({
            "id": "myclaude",
            "driver": "claude",
            "path": "D:/tools/claude-custom.exe",
        })];
        let enriched = enrich_agent_catalog_rows(agents, &store_rows);
        let row = &enriched[0];
        assert_eq!(
            row.get("path_raw").and_then(|v| v.as_str()),
            Some("D:/tools/claude-custom.exe"),
            "存量启动 path 必须随 catalog 行下发"
        );
        assert_eq!(
            row.get("driver_raw").and_then(|v| v.as_str()),
            Some("claude")
        );
        // 不在 store 快照里的行（内置 native）原样透传，无加键。
        assert!(enriched[1].get("path_raw").is_none());
    }

    #[test]
    fn rows_without_an_explicit_path_carry_no_path_raw_key() {
        // store 行缺 path 键（claude 缺省语义归探测侧兜底）：不加键——前端
        // 以内置缺省 `claude` 预填，语义与 server 侧 source_from_store_item
        // 的回退一致。
        let agents = vec![kind("plain")];
        let store_rows = vec![serde_json::json!({ "id": "plain", "driver": "claude" })];
        let enriched = enrich_agent_catalog_rows(agents, &store_rows);
        assert!(enriched[0].get("path_raw").is_none());
        assert!(enriched[0].get("driver_raw").is_some());
    }

    /// （add-claude-model-slots 3.1）档位映射原样回填到 catalog 行——前端
    /// 编辑表单预填与 new-session 联动据此；未配置的行不产键。
    #[test]
    fn store_model_slot_mapping_is_passed_through() {
        let agents = vec![kind("myclaude"), kind("plain")];
        let store_rows = vec![
            serde_json::json!({
                "id": "myclaude",
                "driver": "claude",
                "models": {"opus": "opus[1m]", "sonnet": "sonnet", "default": "sonnet"},
            }),
            serde_json::json!({ "id": "plain", "driver": "claude" }),
        ];
        let enriched = enrich_agent_catalog_rows(agents, &store_rows);
        assert_eq!(
            enriched[0].get("models"),
            Some(&serde_json::json!({
                "opus": "opus[1m]", "sonnet": "sonnet", "default": "sonnet"
            })),
            "存量档位映射必须随 catalog 行下发"
        );
        assert!(enriched[1].get("models").is_none(), "未配置不产键");
    }
}

#[cfg(test)]
mod session_phase_frame_label_tests {
    //! fix-webui-qa-defects-round5 6.3：相位帧载荷扩展 `label` 的**映射**面
    //! ——`session_event_to_frame` 必须把 `SessionInfo.label` 原样带上
    //! Created/Updated 帧。rail（project-rail onWsEvent）据此把行名重取收窄
    //! 为「帧 label ≠ 行已知 label 才调度」：这条映射一断（恒 None），rail
    //! 的比对永远相等、label 变化再也不触发重取——静默失活且无报错。
    //! 序列化形状（label 键恒在、None = null）由 events.rs 的
    //! events_serialize_with_dotted_type_tag 钉死，这里只钉 SessionInfo → 帧
    //! 载荷的搬运；wire 端到端由 e2e label_write_reaches_clients_as_session_
    //! update_without_reload 断言。

    use super::*;
    use sebas_channels::ChannelKey;

    fn info(label: Option<String>) -> SessionInfo {
        let key = ChannelKey::new("web", "web-label-frame");
        SessionInfo {
            channel: key.channel.as_str().to_string(),
            key: key.reference.clone(),
            session_id: Some("s-label".into()),
            status: "active".into(),
            phase: None,
            user_prompt: None,
            last_active_unix: 0,
            project_dir: None,
            current_model: None,
            available_models: None,
            agent_kind: None,
            usage: None,
            backend: None,
            pending: Vec::new(),
            remote: None,
            desired_mode: sebas_dispatch::engine::ask_mode(),
            effective_mode: None,
            msg_count: 2,
            available_commands: Vec::new(),
            turn_engaged: false,
            spawn_failure_reason: None,
            parked_approvals: 0,
            label,
            first_prompt_preview: None,
            task_id: None,
        }
    }

    #[test]
    fn updated_frame_carries_the_session_label() {
        let ev = session_event_to_frame(SessionEvent::Updated {
            session: info(Some("操作者命名".into())),
        });
        match ev.expect("updated must produce a frame") {
            WebUiEvent::SessionUpdated { phase, .. } => {
                assert_eq!(phase.label, Some("操作者命名".into()))
            }
            other => panic!("expected SessionUpdated, got {other:?}"),
        }
    }

    #[test]
    fn updated_frame_maps_absent_label_to_none() {
        let ev = session_event_to_frame(SessionEvent::Updated {
            session: info(None),
        });
        match ev.expect("updated must produce a frame") {
            WebUiEvent::SessionUpdated { phase, .. } => assert_eq!(phase.label, None),
            other => panic!("expected SessionUpdated, got {other:?}"),
        }
    }

    #[test]
    fn created_frame_carries_the_session_label_too() {
        // created 与 updated 同形同源（session_phase_frame 单一出处）——rail
        // 对 created 保持「建行即重取」，帧上的 label 只是顺带如实下发。
        let ev = session_event_to_frame(SessionEvent::Created {
            session: info(Some("创建即命名".into())),
        });
        match ev.expect("created must produce a frame") {
            WebUiEvent::SessionCreated { phase, .. } => {
                assert_eq!(phase.label, Some("创建即命名".into()))
            }
            other => panic!("expected SessionCreated, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod approvals_label_route_tests {
    //! fix-webui-approval-restore-and-session-identity 1.2 / 5.1 的路由级单测：
    //! - GET /api/sessions/{key}/approvals：泊车中返回请求体、空时返回 `[]`、
    //!   未知会话 404（FakeBackend 注入读模型）；
    //! - POST /api/sessions/{key}/label：设置/清空直达 seam、未知会话 404。
    //!
    //! 鉴权关闭（AuthHandle::disabled）——语义归鉴权套件，这里只测路由面。

    use super::*;
    use crate::auth::AuthHandle;
    use crate::models::RouterInfo;
    use crate::server::build_router_with_auth;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use sebas_dispatch::PendingApproval;
    use sebas_feishu::cards::CardConfig;
    use std::net::{IpAddr, SocketAddr};
    use std::sync::Arc;
    use tower::ServiceExt;

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    fn app(backend: Arc<FakeBackend>) -> axum::Router {
        build_router_with_auth(
            backend,
            RouterInfo::default(),
            CardConfig::default(),
            None,
            Arc::new(crate::agent_kinds::ConfigAgentKindProvider::new(Vec::new())),
            30,
            Arc::new(AuthHandle::disabled()),
        )
    }

    async fn json_of(resp: axum::response::Response) -> serde_json::Value {
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    }

    async fn get(app: &axum::Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        (resp.status(), json_of(resp).await)
    }

    async fn post(app: &axum::Router, uri: &str, body: String) -> (StatusCode, serde_json::Value) {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .header("host", "127.0.0.1:12345")
                    .extension(ConnectInfo(test_addr()))
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        (resp.status(), json_of(resp).await)
    }

    /// 灌一个 FakeBackend 会话（1.2 / 5.1 的已知会话前提）。FakeBackend 的
    /// spawn 产出的键形是 `web\0web-fake-N`；这里直接用它的 seed 面。
    async fn seed_session(backend: &FakeBackend) -> String {
        use sebas_channels::ChannelKey;
        use sebas_dispatch::SessionInfo;
        let key = ChannelKey::new("web", "web-route-1");
        backend
            .set_sessions(vec![SessionInfo {
                channel: key.channel.as_str().to_string(),
                key: key.reference.clone(),
                session_id: Some("s-route".into()),
                status: "active".into(),
                phase: None,
                user_prompt: None,
                last_active_unix: 0,
                project_dir: None,
                current_model: None,
                available_models: None,
                agent_kind: None,
                usage: None,
                backend: None,
                pending: Vec::new(),
                remote: None,
                desired_mode: sebas_dispatch::engine::ask_mode(),
                effective_mode: None,
                msg_count: 0,
                available_commands: Vec::new(),
                turn_engaged: false,
                spawn_failure_reason: None,
                parked_approvals: 0,
                label: None,
                first_prompt_preview: None,
                task_id: None,
            }])
            .await;
        crate::routes::encode_session_key(&key)
    }

    /// 1.2 泊车中返回请求体（request_id / tool / args 原样）。
    #[tokio::test]
    async fn approvals_route_lists_parked_requests() {
        let backend = Arc::new(FakeBackend::new());
        let encoded = seed_session(backend.as_ref()).await;
        backend.set_pending_approvals(
            &encoded,
            vec![PendingApproval {
                request_id: "claude:tc-9".into(),
                tool_name: "Bash".into(),
                args: serde_json::json!({"command": "ls"}),
            }],
        );
        let (status, body) = get(
            &app(backend.clone()),
            &format!("/api/sessions/{encoded}/approvals"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let list = body["approvals"].as_array().expect("approvals array");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["request_id"], "claude:tc-9");
        assert_eq!(list[0]["tool_name"], "Bash");
        assert_eq!(list[0]["args"]["command"], "ls");
    }

    /// 1.2 无泊车 = 空表（200）。
    #[tokio::test]
    async fn approvals_route_returns_empty_list_when_nothing_is_parked() {
        let backend = Arc::new(FakeBackend::new());
        let encoded = seed_session(backend.as_ref()).await;
        backend.set_pending_approvals(&encoded, Vec::new());
        let (status, body) =
            get(&app(backend), &format!("/api/sessions/{encoded}/approvals")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["approvals"].as_array().map(Vec::len),
            Some(0),
            "no parked requests must read as an empty list"
        );
    }

    /// 1.2 未知会话 404。
    #[tokio::test]
    async fn approvals_route_rejects_unknown_session_with_404() {
        let backend = Arc::new(FakeBackend::new());
        let encoded = crate::routes::encode_session_key(&sebas_channels::ChannelKey::new(
            "web",
            "web-never-seeded",
        ));
        let (status, _body) =
            get(&app(backend), &format!("/api/sessions/{encoded}/approvals")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// 5.1 设置 label 直达 seam；清空（空串 = None）同样接受。
    #[tokio::test]
    async fn label_route_sets_and_clears() {
        let backend = Arc::new(FakeBackend::new());
        let encoded = seed_session(backend.as_ref()).await;

        let (status, _body) = post(
            &app(backend.clone()),
            &format!("/api/sessions/{encoded}/label"),
            r#"{"label": "重构计划"}"#.into(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            backend.last_label().unwrap().1,
            Some("重构计划".into()),
            "the label must reach the seam verbatim"
        );

        // 空白 = 清空。
        let (status, _body) = post(
            &app(backend.clone()),
            &format!("/api/sessions/{encoded}/label"),
            r#"{"label": "   "}"#.into(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(backend.last_label().unwrap().1, None);
    }

    /// 5.1 未知会话 404。
    #[tokio::test]
    async fn label_route_rejects_unknown_session() {
        let backend = Arc::new(FakeBackend::new());
        let encoded = crate::routes::encode_session_key(&sebas_channels::ChannelKey::new(
            "web",
            "web-never-seeded",
        ));
        let (status, _body) = post(
            &app(backend),
            &format!("/api/sessions/{encoded}/label"),
            r#"{"label": "x"}"#.into(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// （fix-webui-qa-defects-round5 3.2）被接受的 label 写入必须立即落进读
    /// 投影：rail 行名重取的唯一数据源是 `GET /api/sessions` 行的 `label`
    /// 字段（帧只负责触发重取），写入读回不一致 = 「所见非所存」。设置 →
    /// 行携带新 label；清空（null）→ 行字段回 None（wire 上 skip，读作
    /// null）。
    #[tokio::test]
    async fn label_route_write_projects_label_into_list_rows() {
        let backend = Arc::new(FakeBackend::new());
        let encoded = seed_session(backend.as_ref()).await;
        let row = |list: &serde_json::Value| {
            list["recent_sessions"]
                .as_array()
                .expect("rows")
                .iter()
                .find(|r| r["encoded_key"].as_str() == Some(encoded.as_str()))
                .unwrap_or_else(|| panic!("the session must be listed: {list}"))
                .clone()
        };

        let (status, _body) = post(
            &app(backend.clone()),
            &format!("/api/sessions/{encoded}/label"),
            r#"{"label": "发布清单会话"}"#.into(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, list) = get(&app(backend.clone()), "/api/sessions").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            row(&list)["label"],
            "发布清单会话",
            "the accepted label must be on the row right after the write: {list}"
        );

        // 清空：行投影回退（label 字段不上 wire，读作 null）。
        let (status, _body) = post(
            &app(backend.clone()),
            &format!("/api/sessions/{encoded}/label"),
            r#"{"label": null}"#.into(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, list) = get(&app(backend), "/api/sessions").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            row(&list)["label"].is_null(),
            "the cleared label must leave the row: {list}"
        );
    }

    // ── fix-webui-qa-defects-round5 1.2：pending 管理面的拒绝映射 ─────────
    // Unavailable（不承载队列的诚实失败）保持 503；PendingRejected 四类按
    // 原因透传：unknown 404 / already_started·priority_conflict 409 /
    // out_of_range 400。类型化拒绝不得被笼统「不可用」或 5xx 吞掉。

    /// 四类类型化拒绝在 remove 与 move 两条路由上原样透传。
    #[tokio::test]
    async fn pending_routes_pass_typed_rejections_through() {
        let cases = [
            (
                crate::session_backend::PendingReason::Unknown,
                StatusCode::NOT_FOUND,
            ),
            (
                crate::session_backend::PendingReason::AlreadyStarted,
                StatusCode::CONFLICT,
            ),
            (
                crate::session_backend::PendingReason::PriorityConflict,
                StatusCode::CONFLICT,
            ),
            (
                crate::session_backend::PendingReason::OutOfRange,
                StatusCode::BAD_REQUEST,
            ),
        ];
        for (reason, want) in cases {
            let backend = Arc::new(FakeBackend::new());
            let encoded = seed_session(backend.as_ref()).await;
            backend.set_pending_op_rejection(Some(reason));
            let (status, _body) = post(
                &app(backend.clone()),
                &format!("/api/sessions/{encoded}/pending/7/remove"),
                String::new(),
            )
            .await;
            assert_eq!(status, want, "remove must pass {reason:?} through");
            let (status, _body) = post(
                &app(backend),
                &format!("/api/sessions/{encoded}/pending/7/move"),
                r#"{"to_index": 0}"#.into(),
            )
            .await;
            assert_eq!(status, want, "move must pass {reason:?} through");
        }
    }

    /// 未注入类型化拒绝 = 后端不承载队列的诚实失败：Unavailable 保持 503，
    /// 文案如实呈现 cause（不再自称「核心不可达」）。
    #[tokio::test]
    async fn pending_routes_keep_unavailable_as_503_with_honest_cause() {
        let backend = Arc::new(FakeBackend::new());
        let encoded = seed_session(backend.as_ref()).await;
        for uri in [
            &format!("/api/sessions/{encoded}/pending/7/remove"),
            &format!("/api/sessions/{encoded}/pending/7/move"),
        ] {
            let (status, body) =
                post(&app(backend.clone()), uri, r#"{"to_index": 0}"#.into()).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{uri}");
            let message = body["error"].as_str().unwrap_or_default();
            assert!(message.contains("此后端不承载待执行队列"), "{message}");
            assert!(!message.contains("核心不可达"), "{message}");
        }
    }
}

#[cfg(test)]
mod about_build_info_tests {
    //! add-about-build-info 2.2 路由级单测：`/api/about` 的 BUILD 段数据面。
    //! - known 路径：装配点传入真 BuildInfo → 四字段原样透出（version 与
    //!   `sebas --version` 同源、build_time 分钟精度、git 两字段）；
    //! - unknown 路径：最小装配（`build_router` 薄包装）→ spec「构建信息
    //!   缺失时如实呈现 unknown」——字段在场且为 `"unknown"`，不缺字段。

    use super::*;
    use crate::auth::AuthHandle;
    use crate::models::RouterInfo;
    use crate::server::{BuildInfo, build_router};
    use crate::session_backend::FakeBackend;
    use crate::skills::UnwiredSkills;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use sebas_feishu::cards::CardConfig;
    use std::time::Instant;
    use tower::ServiceExt;

    /// 手工装配 WebUiState：公开 build_router* 包装不收 BuildInfo（恒
    /// unknown），真值路径只能在 handler 级直接驱动。
    fn state_with_build(build: BuildInfo) -> WebUiState {
        WebUiState {
            backend: Arc::new(FakeBackend::new()),
            router: RouterInfo::default(),
            started_at: Instant::now(),
            card_config: CardConfig::default(),
            agent_kinds: Arc::new(crate::agent_kinds::ConfigAgentKindProvider::new(Vec::new())),
            archive_retention_days: 30,
            auth: Arc::new(AuthHandle::disabled()),
            workspace_root: std::env::current_dir().unwrap_or_else(|_| ".".into()),
            skills: Arc::new(UnwiredSkills),
            build,
            tasks: Arc::new(crate::task_events::TaskEventHub::new()),
            task_center_enabled: true,
        }
    }

    async fn about_json(state: WebUiState) -> serde_json::Value {
        let resp = about(State(state)).await;
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).expect("about body must be JSON")
    }

    #[tokio::test]
    async fn about_reports_known_build_info_from_assembly() {
        let state = state_with_build(BuildInfo {
            version: "0.1.0".into(),
            build_time: "2026-09-29 08:30".into(),
            git_branch: "feat/about-build-info".into(),
            git_hash: "abc1234".into(),
        });
        let v = about_json(state).await;
        assert_eq!(v["version"], "0.1.0", "{v}");
        assert_eq!(v["build_time"], "2026-09-29 08:30", "{v}");
        assert_eq!(v["git_branch"], "feat/about-build-info", "{v}");
        assert_eq!(v["git_hash"], "abc1234", "{v}");
    }

    #[tokio::test]
    async fn about_reports_unknown_fields_when_build_info_missing() {
        // 走 build_router 薄包装路径（BuildInfo::unknown）：spec「构建信息
        // 缺失时如实呈现 unknown」——四个字段必须**在场**且为 unknown。
        let app = build_router(
            Arc::new(FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
        );
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/about")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for field in ["version", "build_time", "git_branch", "git_hash"] {
            assert_eq!(
                v[field], "unknown",
                "field {field} must surface unknown: {v}"
            );
        }
    }
}
