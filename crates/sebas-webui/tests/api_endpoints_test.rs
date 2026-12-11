//! Integration tests for the JSON API surface (`/api/*`): summary, session
//! list/detail, settings/about, and the session mutations with the
//! unified `{ "error": ... }` envelope. Drives the router in-process via
//! axum's `oneshot` — no live listener required.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sebas_channels::ChannelKey;
use sebas_dispatch::engine::DispatchHandle;
use sebas_dispatch::state::{Mapping, SessionMap};
use sebas_dispatch::CardConfig;
use sebas_webui::models::RouterInfo;
use serde_json::Value;
use std::sync::Arc;
use tower::ServiceExt;

mod common;

fn key(id: &str) -> ChannelKey {
    ChannelKey::feishu(&format!("oc_{id}"), None)
}

fn encode(key: &ChannelKey) -> String {
    urlencoding::encode(&format!("{}\0{}", key.channel.as_str(), key.reference)).into_owned()
}

/// DispatchHandle preloaded with one Active (s1), one Dormant (s2), one
/// Spawning (s3) session, plus the axum app wired against the in-process
/// backend seam. The second element is the outbound receiver: keeping it
/// alive prevents `DispatchHandle::emit`'s closed-channel debug assertion
/// from firing when a test drives the create/message mutations.
async fn fixture() -> (
    DispatchHandle,
    tokio::sync::mpsc::Receiver<sebas_dispatch::engine::Out>,
    axum::Router,
) {
    let map = SessionMap::new();
    let k1 = key("a");
    let k2 = key("b");
    let k3 = key("c");
    map.insert(k1.clone(), Mapping::active("s1")).await.unwrap();
    map.insert(k2.clone(), Mapping::dormant("s2", 1))
        .await
        .unwrap();
    map.insert(k3.clone(), Mapping::spawning()).await.unwrap();

    let (router, rx) = DispatchHandle::new(map);
    let backend: Arc<dyn sebas_webui::SessionBackend> = Arc::new(
        sebas_webui::session_backend::InProcessBackend::new(router.clone()),
    );
    // add-workspace-root：本机项目注册必须落在 workspace root 内；本文件
    // 的临时项目都在系统临时目录下，故把根钉到那里（同 session_endpoints_test）。
    let app = sebas_webui::server::build_router_with(
        backend,
        RouterInfo::default(),
        CardConfig::default(),
        sebas_webui::WebUiOptions {
            // add-workspace-root：本机项目注册必须落在 workspace root 内；
            // 本文件的临时项目都在系统临时目录下，故把根钉到那里（同
            // session_endpoints_test）。其余项走最小部署缺省。
            workspace_root: std::env::temp_dir(),
            ..Default::default()
        },
    );
    (router, rx, app)
}

/// 项目隔离守卫（「会话必须从属于项目」：创建会话的用例都要先有一个已注册
/// 项目）：进程级串行 + 重置内存注册表。
///
/// `migrate-project-registry` 删除了 `projects.json` 文件后端、退休了
/// `SEBAS_PROJECTS_PATH`——隔离不再靠 env 重定向，而是 `common` 的内存引擎
/// 加一次 per-test 重置。
struct ProjectsGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

static PROJECTS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static PROJECTS_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn isolated_projects() -> ProjectsGuard {
    let lock = PROJECTS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    common::init();
    common::reset_projects();
    ProjectsGuard { _lock: lock }
}

/// 注册一个临时目录为项目并返回稳定 id。
async fn temp_project(app: &axum::Router) -> String {
    let n = PROJECTS_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sebas-api-project-{n}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (status, body) = request(
        app,
        "POST",
        "/api/projects",
        Some(serde_json::json!({ "path": dir.to_string_lossy() }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register project: {body}");
    body["id"].as_str().expect("project id").to_string()
}

async fn request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<String>,
) -> (StatusCode, Value) {
    let builder = Request::builder().header("host", "127.0.0.1:9797").method(method).uri(uri);
    let req = match body {
        Some(b) => builder
            .header("content-type", "application/json")
            .body(Body::from(b))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let v = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("non-JSON response from {uri} [{status}]: {text:?}: {e}"));
    (status, v)
}

async fn get_json(app: &axum::Router, uri: &str) -> (StatusCode, Value) {
    let resp = app
        .clone()
        .oneshot(Request::builder().header("host", "127.0.0.1:9797").uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let v: Value =
        serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("non-JSON body from {uri}: {e}"));
    (status, v)
}

#[tokio::test]
async fn summary_returns_counts_uptime_and_rows() {
    let (_router, _rx, app) = fixture().await;
    let (status, v) = get_json(&app, "/api/summary").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["active_count"], 1);
    assert_eq!(v["dormant_count"], 1);
    assert_eq!(v["spawning_count"], 1);
    assert_eq!(v["total_sessions"], 3);
    assert!(v["uptime"].as_str().is_some(), "uptime missing: {v}");
    let rows = v["recent_sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert!(row["encoded_key"].as_str().is_some());
        assert!(row["status_label"].as_str().is_some());
        assert!(row["status_slug"].as_str().is_some());
        assert!(row["status_glyph"].as_str().is_some());
        assert!(row["last_active"].as_str().is_some());
    }
    // No focus has been set yet.
    assert!(v["active_session_key"].is_null());
}

#[tokio::test]
async fn sessions_list_is_active_first_with_status_projection() {
    let (_router, _rx, app) = fixture().await;
    // Focus the active session first: the contract is focused-first, then
    // most-recent activity.
    let encoded_a = encode(&key("a"));
    let (status, _) = request(
        &app,
        "POST",
        &format!("/api/sessions/{encoded_a}/switch"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, v) = get_json(&app, "/api/sessions").await;
    assert_eq!(
        v["active_session_key"],
        encoded_a.as_str(),
        "focus must be set"
    );
    let rows = v["recent_sessions"].as_array().unwrap();
    let first = rows[0]["reference"].as_str().unwrap();
    assert_eq!(first, "oc_a", "focused session must sort first: {v}");
    assert_eq!(rows[0]["is_active"], true);
    // The others are not focused; recency puts the dormant fixture (ts=1)
    // after everything created "just now".
    let later: Vec<&str> = rows[1..]
        .iter()
        .map(|r| r["reference"].as_str().unwrap())
        .collect();
    assert!(later.contains(&"oc_b"), "dormant fixture missing: {v}");
    // Backend-owned status projection: slug in the known set, matching
    // label, and a distinct glyph (shape channel, not colour-only).
    let slugs: Vec<&str> = rows
        .iter()
        .map(|r| r["status_slug"].as_str().unwrap())
        .collect();
    for slug in &slugs {
        assert!(
            ["starting", "queued", "working", "done", "failed", "dormant"].contains(slug),
            "unknown status slug {slug}"
        );
    }
    assert_eq!(
        rows[0]["status_slug"], "queued",
        "active without phase reads Queued"
    );
    // Numeric recency order: the spawning fixture (just created) precedes
    // the dormant one (timestamp 1), regardless of rendered "…d ago" text.
    assert_eq!(rows[1]["status_slug"], "starting");
    assert_eq!(rows[2]["status_slug"], "dormant");
    assert_ne!(rows[0]["status_glyph"], rows[1]["status_glyph"]);
}
#[tokio::test]
async fn session_detail_returns_payload_and_sets_focus() {
    let (_router, _rx, app) = fixture().await;
    let encoded = encode(&key("a"));
    let (status, v) = get_json(&app, &format!("/api/sessions/{encoded}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["reference"], "oc_a");
    assert_eq!(v["session_id"], "s1");
    assert!(v["status_slug"].as_str().is_some());
    assert!(
        v["entries"].is_array(),
        "conversation entries must be a list: {v}"
    );
    // workbench-conversation-view 1.2：user_prompt / body 退役——旧字段出现
    // 即失败。
    assert!(
        v.get("body").is_none(),
        "retired body field must be gone: {v}"
    );
    assert!(
        v.get("user_prompt").is_none(),
        "retired user_prompt field must be gone: {v}"
    );
    assert!(v["last_active"].as_str().is_some());
    assert_eq!(v["encoded_key"], encoded.as_str());

    // The read focuses the session — a display pointer only.
    let (_, summary) = get_json(&app, "/api/summary").await;
    assert_eq!(summary["active_session_key"], encoded.as_str());
}

#[tokio::test]
async fn session_detail_rejects_invalid_and_unknown_keys() {
    let (_router, _rx, app) = fixture().await;
    // A key with no embedded NUL separator cannot decode.
    let (status, v) = get_json(&app, "/api/sessions/notakey").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(v["error"].as_str().is_some(), "error envelope missing: {v}");

    let encoded = encode(&key("zz"));
    let (status, v) = get_json(&app, &format!("/api/sessions/{encoded}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(v["error"].as_str().is_some());
}

#[tokio::test]
async fn router_about_expose_page_data() {
    let (_router, _rx, app) = fixture().await;

    // lean-workbench-phase1 3.1：/api/settings 与 /api/router 随登录/管理面
    // 一起退役——未注册路由落到 spa_fallback 的文本 404。
    for uri in ["/api/settings", "/api/router"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("host", "127.0.0.1:9797")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{uri}");
    }

    let (status, v) = get_json(&app, "/api/about").await;
    assert_eq!(status, StatusCode::OK);
    assert!(v["version"].as_str().is_some());
    assert!(v["uptime"].as_str().is_some());
    assert!(v["provider_count"].is_u64());
    // preselect-last-used-model 3.2 / own-sebas-agent 5.2：无 config 装配
    // （本 fixture）回落到内置 `sebas` 缺省，仍必须出现在载荷里。
    assert_eq!(v["default_agent_kind"], "sebas", "about payload: {v}");
}

#[tokio::test]
async fn create_session_returns_201_with_key() {
    let (_router, _rx, app) = fixture().await;
    // 「会话必须从属于项目」：project_id 必填，先注册一个项目。
    let _env = isolated_projects();
    let project_id = temp_project(&app).await;
    let (status, v) = request(
        &app,
        "POST",
        "/api/sessions",
        Some(format!(
            r#"{{"prompt": "hello", "agent": "claude", "project_id": "{project_id}"}}"#
        )),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {v}");
    let key = v["key"].as_str().expect("created key missing");
    // The key round-trips: it appears in the list.
    let (_, list) = get_json(&app, "/api/sessions").await;
    let keys: Vec<&str> = list["recent_sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["encoded_key"].as_str().unwrap())
        .collect();
    assert!(keys.contains(&key), "created session missing from list");
}

/// 「会话必须从属于项目」：没有项目就没有归属、没有 rail 行、没有状态面——
/// 省略 / 空串 / 未知 id 一律 typed 400，绝不静默落一个无项目会话。
#[tokio::test]
async fn create_session_without_a_project_is_rejected_400() {
    let (_router, _rx, app) = fixture().await;
    let _env = isolated_projects();

    for body in [
        r#"{"prompt": "hello", "agent": "claude"}"#.to_string(),
        r#"{"prompt": "hello", "agent": "claude", "project_id": null}"#.to_string(),
        r#"{"prompt": "hello", "agent": "claude", "project_id": "  "}"#.to_string(),
    ] {
        let (status, v) = request(&app, "POST", "/api/sessions", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body {body}: {v}");
        assert!(
            v["error"]
                .as_str()
                .unwrap_or_default()
                .contains("project_id"),
            "拒绝文案必须点名 project_id：{v}"
        );
    }

    // 未知 id 同样 400（不猜、不落孤儿）。
    let (status, v) = request(
        &app,
        "POST",
        "/api/sessions",
        Some(r#"{"prompt": "hello", "agent": "claude", "project_id": "proj-nope"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap_or_default()
            .contains("未知 project_id"),
        "未知 id 的拒绝文案：{v}"
    );

    // 同一闸门对 0-turn 占位同样生效（不带 prompt 的空占位也必须属于项目）。
    let (status, _) = request(
        &app,
        "POST",
        "/api/sessions",
        Some(r#"{"agent": "claude"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// own-sebas-agent 6b（spec「create session requires an explicit agent」）：
/// 缺 `agent`、空/纯空白/带 `:` 的 `agent`、以及任何携带旧 `backend` 键的
/// 请求（含显式 `null`，即使 `agent` 合法）一律 **400** 且点名 `agent` 字段，
/// 不落地任何会话——不是提取器的 422 数据错误，也不是静默忽略旧字段的 201。
#[tokio::test]
async fn create_session_requires_an_explicit_agent() {
    let (_router, _rx, app) = fixture().await;
    let _env = isolated_projects();
    let project_id = temp_project(&app).await;

    async fn session_count(app: &axum::Router) -> usize {
        let (_, list) = get_json(app, "/api/sessions").await;
        list["recent_sessions"].as_array().map_or(0, Vec::len)
    }
    let before = session_count(&app).await;

    let bodies = [
        // 完全缺省 `agent`：必须在 handler 里 400，而不是 serde 提取失败。
        format!(r#"{{"prompt": "hello", "project_id": "{project_id}"}}"#),
        format!(r#"{{"agent": "", "project_id": "{project_id}"}}"#),
        format!(r#"{{"agent": "   ", "project_id": "{project_id}"}}"#),
        format!(r#"{{"agent": "acp:claude", "project_id": "{project_id}"}}"#),
        // 旧 `backend` 键：任意取值都拒绝，即使 `agent` 同时合法。
        format!(r#"{{"agent": "claude", "backend": "acp", "project_id": "{project_id}"}}"#),
        format!(r#"{{"agent": "claude", "backend": "acp:claude", "project_id": "{project_id}"}}"#),
        format!(r#"{{"agent": "claude", "backend": null, "project_id": "{project_id}"}}"#),
        format!(r#"{{"agent": "sebas", "backend": "whatever", "project_id": "{project_id}"}}"#),
        // 旧 `backend` 且缺 `agent`：同一句拒绝，不落到提取器。
        format!(r#"{{"backend": "acp", "project_id": "{project_id}"}}"#),
    ];
    for body in bodies {
        let (status, v) = request(&app, "POST", "/api/sessions", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "body {body}: {v}");
        let error = v["error"].as_str().unwrap_or_default();
        assert!(
            error.contains("agent") && error.contains("必填"),
            "拒绝文案必须点名 agent 字段必填：body {body}: {v}"
        );
    }
    assert_eq!(
        session_count(&app).await,
        before,
        "被拒绝的 create 不得落地任何会话"
    );

    // 合法 wire（显式 agent id）照旧 201 并落地一条会话；无关的额外字段
    // 仍被忽略（不引入 deny_unknown_fields）。
    let (status, v) = request(
        &app,
        "POST",
        "/api/sessions",
        Some(format!(
            r#"{{"prompt": "hello", "agent": "claude", "project_id": "{project_id}", "harmless": 1}}"#
        )),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {v}");
    assert_eq!(session_count(&app).await, before + 1);
}

#[tokio::test]
async fn send_message_and_error_envelope() {
    let (_router, _rx, app) = fixture().await;
    let encoded = encode(&key("a"));
    let (status, v) = request(
        &app,
        "POST",
        &format!("/api/sessions/{encoded}/message"),
        Some(r#"{"message": "hi"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["status"], "ok");

    // Invalid key → 400 with the error envelope.
    let (status, v) = request(
        &app,
        "POST",
        "/api/sessions/notakey/message",
        Some(r#"{"message": "hi"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(v["error"].as_str().is_some());
}

#[tokio::test]
async fn close_session_semantics_over_json() {
    let (_router, _rx, app) = fixture().await;
    // Unknown key → 404, nothing mutated.
    let (status, v) = request(
        &app,
        "POST",
        &format!("/api/sessions/{}/close", encode(&key("zz"))),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(v["error"].as_str().is_some());

    // Dormant mapping drops without a kill.
    let (status, v) = request(
        &app,
        "POST",
        &format!("/api/sessions/{}/close", encode(&key("b"))),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["status"], "closed");

    let (_, list) = get_json(&app, "/api/sessions").await;
    let keys: Vec<&str> = list["recent_sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["reference"].as_str().unwrap())
        .collect();
    assert!(!keys.contains(&"oc_b"), "closed session still listed");
}

#[tokio::test]
async fn switch_session_returns_route_and_focuses() {
    let (_router, _rx, app) = fixture().await;
    let encoded = encode(&key("b"));
    let (status, v) = request(
        &app,
        "POST",
        &format!("/api/sessions/{encoded}/switch"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["redirect"], format!("/sessions/{encoded}"));

    let (_, summary) = get_json(&app, "/api/summary").await;
    assert_eq!(summary["active_session_key"], encoded.as_str());

    // Unknown key → 404 so the client never navigates to a dead view.
    let (status, v) = request(
        &app,
        "POST",
        &format!("/api/sessions/{}/switch", encode(&key("zz"))),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(v["error"].as_str().is_some());
}

#[tokio::test]
async fn mutations_reject_non_post_with_405() {
    let (_router, _rx, app) = fixture().await;
    // Note: GET /api/sessions is the *list* endpoint and stays 200; only the
    // mutation-only paths reject non-POST.
    for uri in [
        "/api/sessions/oc_a/close",
        "/api/sessions/oc_a/switch",
        "/api/sessions/oc_a/message",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder().header("host", "127.0.0.1:9797")
                    .method("GET")
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED, "GET {uri}");
    }
}

// （add-usage-statistics 3.1）`GET /api/usage/timeseries` 的路由级单测：
// 透传聚合载荷、router 不可达返回结构化 cause 且其余 API 不受影响、参数
// 逐字透传到 seam。（lean-workbench-phase1：不再有登录门。）
mod usage_timeseries_route {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use sebas_dispatch::CardConfig;
    use sebas_webui::build_router;
    use sebas_webui::models::RouterInfo;
    use sebas_webui::session_backend::{FakeBackend, UsageQueryError};
    use serde_json::Value;
    use std::sync::Arc;
    use tower::ServiceExt;

    fn app_with_backend() -> (axum::Router, Arc<FakeBackend>) {
        let backend = Arc::new(FakeBackend::new());
        let app = build_router(
            backend.clone(),
            RouterInfo::default(),
            CardConfig::default(),
        );
        (app, backend)
    }

    async fn get(app: &axum::Router, uri: &str) -> (StatusCode, Value) {
        let req = Request::builder().header("host", "127.0.0.1:9797")
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|e| panic!("non-JSON body from {uri} [{status}]: {e}"))
        };
        (status, v)
    }

    #[tokio::test]
    async fn aggregation_payload_is_passed_through_unchanged() {
        let (app, backend) = app_with_backend();
        let payload = serde_json::json!({
            "granularity": "day", "days": 3, "tz_offset": 480,
            "buckets": [
                {"bucket": "2026-09-29", "models": [
                    {"model": "claude-sonnet", "requests": 2, "input_tokens": 10,
                     "output_tokens": 50, "cache_read_tokens": 5, "cache_creation_tokens": 2}
                ]},
                {"bucket": "2026-09-28", "models": []},
                {"bucket": "2026-09-27", "models": []}
            ]
        });
        backend.set_usage_result(Ok(payload.clone()));

        let (status, body) = get(&app, "/api/usage/timeseries?granularity=day&days=3&tz_offset=480")
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, payload, "聚合载荷原样回传");

        // 参数透传到 seam（source 缺省 all；granularity/days/tz_offset 逐字）。
        assert_eq!(
            backend.last_usage_query(),
            Some(("all".into(), "day".into(), 3, 480)),
            "查询参数逐字透传到后端缝"
        );
    }

    #[tokio::test]
    async fn router_unreachable_returns_a_structured_cause_and_other_apis_are_unaffected() {
        let (app, backend) = app_with_backend();
        backend.set_usage_result(Err(UsageQueryError::RouterUnreachable {
            cause: "router_unreachable: connection refused".into(),
        }));

        let (status, body) = get(&app, "/api/usage/timeseries").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            body["cause"], "router_unreachable",
            "结构化 cause 点名不可达"
        );
        assert_eq!(body["code"], "router_unreachable");
        assert_eq!(body["error"], "router_unreachable: connection refused");

        // 其余 API 不受影响：summary 照常 200。
        let (status, summary) = get(&app, "/api/summary").await;
        assert_eq!(status, StatusCode::OK, "router 不可达不拖垮其余 API");
        assert!(summary.get("reachability").is_some(), "summary 结构完好");
    }

    #[tokio::test]
    async fn router_error_status_passes_through() {
        let (app, backend) = app_with_backend();
        backend.set_usage_result(Err(UsageQueryError::RouterError {
            status: 400,
            message: "invalid granularity \"week\"".into(),
        }));
        let (status, body) = get(&app, "/api/usage/timeseries?granularity=week")
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "router 的 400 原状态透传");
        assert_eq!(body["cause"], "router_error");
        assert!(body["error"].as_str().unwrap().contains("granularity"));
    }

    #[tokio::test]
    async fn absent_params_default_to_day_14_utc() {
        let (app, backend) = app_with_backend();
        backend.set_usage_result(Ok(serde_json::json!({"granularity": "day"})));
        let (status, _) = get(&app, "/api/usage/timeseries").await;
        assert_eq!(status, StatusCode::OK);
        // 缺省参数逐字等于 router 端点口径：all / day / 14 / UTC（0）。
        assert_eq!(
            backend.last_usage_query(),
            Some(("all".into(), "day".into(), 14, 0)),
            "无参调用按 all/day/14/0 缺省透传"
        );
    }

    #[tokio::test]
    async fn non_numeric_days_is_rejected_locally() {
        let (app, _backend) = app_with_backend();
        let (status, body) = get(&app, "/api/usage/timeseries?days=abc").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["cause"], "invalid_param");
    }

    // ---- add-local-usage-statistics 4.1：source 三口径 ----

    #[tokio::test]
    async fn source_param_passes_through_to_the_seam() {
        let (app, backend) = app_with_backend();
        backend.set_usage_result(Ok(serde_json::json!({"granularity": "day"})));
        for source in ["router", "local", "all"] {
            let (status, _) =
                get(&app, &format!("/api/usage/timeseries?source={source}")).await;
            assert_eq!(status, StatusCode::OK, "source={source}");
            // 每个词表取值都逐字进缝（词表内不落地改写、原样透传）。
            assert_eq!(
                backend.last_usage_query(),
                Some((source.into(), "day".into(), 14, 0)),
                "source={source} 逐字透传"
            );
        }
    }

    #[tokio::test]
    async fn unknown_source_is_rejected_locally_with_400() {
        let (app, backend) = app_with_backend();
        backend.set_usage_result(Ok(serde_json::json!({"granularity": "day"})));
        let (status, body) = get(&app, "/api/usage/timeseries?source=everything")
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "非法 source 本层 400");
        assert_eq!(body["cause"], "invalid_param");
        assert!(
            body["error"].as_str().unwrap().contains("source"),
            "400 点名非法 source: {body}"
        );
        // 拒绝发生在本层：后端缝没有被调用。
        assert_eq!(backend.last_usage_query(), None, "非法 source 不进缝");
    }

    /// `source=all` 且 router 不可达：core 合成的载荷带 `router_cause` 仍走
    /// `Ok` 半边 → 路由层 200 原样回传（局部警示的数据源，不是整页空态）。
    #[tokio::test]
    async fn source_all_with_router_cause_is_a_200_payload() {
        let (app, backend) = app_with_backend();
        let payload = serde_json::json!({
            "granularity": "day", "days": 3, "tz_offset": 0,
            "buckets": [
                {"bucket": "2026-10-09", "models": [
                    {"model": "m", "requests": 1, "input_tokens": 5,
                     "output_tokens": 2, "cache_read_tokens": 0, "cache_creation_tokens": 0}
                ]},
                {"bucket": "2026-10-10", "models": []},
                {"bucket": "2026-10-08", "models": []}
            ],
            "router_cause": "router_unreachable: connection refused"
        });
        backend.set_usage_result(Ok(payload.clone()));
        let (status, body) = get(&app, "/api/usage/timeseries?source=all").await;
        assert_eq!(status, StatusCode::OK, "all 降级态仍 200");
        assert_eq!(body, payload, "载荷原样回传（router_cause 在场）");
    }
}
// ─── restore-webui-auth 6.1：多用户 RBAC 的 HTTP 面集成钉子 ─────────────────
//
// 抬回历史 `multiuser_rbac`（基线 `268ec3b8` 的
// `sebas-webui/tests/api_endpoints_test.rs`），按落地 API 逐处对齐而非照抄：
//
// - 鉴权态是三态 `WebUiAuth::{Off, Rbac, Token}`，接线入口是
//   `server::build_router_with_auth`（历史的 `AuthHandle` 位置参数已不存在）；
// - `GET /api/auth/me` 恒 200、只报 `{mode, authenticated, username, role}`
//   ——**不恢复** `needs_setup` / `enabled`；
// - **没有** `POST /api/auth/setup` 与首启设置页（引导只有 CLI 与 env），故
//   历史的两条 setup 用例不抬回，改由「任何模式都 404」钉住。
//
// 带鉴权的 router + tempdir auth.db（小迭代数提速）；经 axum `oneshot` 进程内
// 驱动，无监听端口、不触真实 `~/.sebas`。
mod multiuser_rbac {
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{HeaderMap, Request, StatusCode};
    use http_body_util::BodyExt;
    use sebas_dispatch::CardConfig;
    use sebas_webui::auth::AuthHandle;
    use sebas_webui::models::RouterInfo;
    use sebas_webui::rbac::Role;
    use sebas_webui::server::{WebUiAuth, build_router_with_auth};
    use sebas_webui::token_auth::TokenAuth;
    use sebas_webui::user_store::StoreError;
    use serde_json::Value;
    use std::net::{IpAddr, SocketAddr};
    use std::sync::Arc;
    use tower::ServiceExt;

    const PASSWORD: &str = "password8";

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    fn app_with(auth: WebUiAuth) -> axum::Router {
        build_router_with_auth(
            Arc::new(sebas_webui::session_backend::FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
            sebas_webui::WebUiOptions::default(),
            auth,
        )
    }

    /// 零用户 rbac app。进程级启动闸会拒绝这种进程（D5），路由层仍可装配——
    /// 本模块只用它钉「零用户时没有任何 HTTP 建 root 入口」。
    fn fresh_app() -> (axum::Router, tempfile::TempDir, Arc<AuthHandle>) {
        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(AuthHandle::open_with_iterations(
            dir.path().join("auth.db"),
            1000,
        ));
        (app_with(WebUiAuth::Rbac(auth.clone())), dir, auth)
    }

    /// 四角色夹具：root alice + admin ada + member bob + viewer vic。
    fn rbac_app() -> (axum::Router, tempfile::TempDir, Arc<AuthHandle>) {
        let (app, dir, auth) = fresh_app();
        let store = auth.user_store().expect("用户库在场");
        store.setup_root("alice", PASSWORD).unwrap();
        store.create("ada", PASSWORD, Role::Admin).unwrap();
        store.create("bob", PASSWORD, Role::Member).unwrap();
        store.create("vic", PASSWORD, Role::Viewer).unwrap();
        (app, dir, auth)
    }

    /// rbac_app 的用户面 + 一条可寻址的 FakeBackend 会话（backend 句柄一并
    /// 交出，供断言焦点指针的副作用）。
    async fn rbac_app_with_session() -> (
        axum::Router,
        Arc<sebas_webui::session_backend::FakeBackend>,
        tempfile::TempDir,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(AuthHandle::open_with_iterations(
            dir.path().join("auth.db"),
            1000,
        ));
        let store = auth.user_store().expect("用户库在场");
        store.setup_root("alice", PASSWORD).unwrap();
        store.create("bob", PASSWORD, Role::Member).unwrap();
        store.create("vic", PASSWORD, Role::Viewer).unwrap();

        let backend = Arc::new(sebas_webui::session_backend::FakeBackend::new());
        // 会话形状用 JSON 构造：字段集随 `SessionInfo` 演进，serde 缺省只兜
        // 带 `#[serde(default)]` 的项，必填项在这里显式给全。
        let info: sebas_dispatch::SessionInfo = serde_json::from_value(serde_json::json!({
            "channel": "web",
            "key": "web-fake-1",
            "session_id": "s1",
            "status": "active",
            "phase": null,
            "user_prompt": null,
            "last_active_unix": 0,
            "project_dir": null
        }))
        .expect("SessionInfo 形状");
        backend.set_sessions(vec![info]).await;
        let app = build_router_with_auth(
            backend.clone(),
            RouterInfo::default(),
            CardConfig::default(),
            sebas_webui::WebUiOptions::default(),
            WebUiAuth::Rbac(auth),
        );
        (app, backend, dir)
    }

    /// 非 JSON 响应（如 spa_fallback 的文本 404）以字符串值承载：状态码仍是
    /// 这类断言的主语。
    async fn request_full(
        app: &axum::Router,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, Value, HeaderMap) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()));
        if let Some(c) = cookie {
            builder = builder.header("cookie", c);
        }
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let req = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()));
        (status, value, headers)
    }

    async fn request(
        app: &axum::Router,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, Value) {
        let (status, value, _) = request_full(app, method, uri, cookie, body).await;
        (status, value)
    }

    /// 走登录端点换会话 cookie（`sebas_webui_session=…`，取 Set-Cookie 首段）。
    async fn login_cookie(app: &axum::Router, username: &str, password: &str) -> String {
        let (status, v, headers) = request_full(
            app,
            "POST",
            "/api/auth/login",
            None,
            Some(format!(
                r#"{{"username":"{username}","password":"{password}"}}"#
            )),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "login {username}: {v}");
        headers
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .expect("login 必须下发 Set-Cookie")
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string()
    }

    // ── 登录形态与 `me` 契约（spec「会话绑定用户」+ D5/D13）──

    /// spec 场景「me 返回身份与角色」「注销与会话过期」：`me` 恒 200 且只报
    /// `{mode, authenticated, username, role}`；登录只认 `{username, password}`；
    /// 登出清 cookie 且同一 cookie 后续 401。
    #[tokio::test]
    async fn login_logout_and_me_report_mode_and_identity() {
        let (app, _dir, _auth) = rbac_app();

        // 未认证的 me：恒 200、报 rbac 模式、无身份字段。
        let (status, v) = request(&app, "GET", "/api/auth/me", None, None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(v["mode"], "rbac");
        assert_eq!(v["authenticated"], false);
        assert!(v["username"].is_null(), "{v}");
        assert!(v["role"].is_null(), "{v}");
        // D5/D13：首启引导字段不恢复。
        assert!(v.get("needs_setup").is_none(), "不恢复 needs_setup: {v}");
        assert!(v.get("enabled").is_none(), "不恢复 enabled: {v}");

        // 旧 `{"secret"}` 单字段形态 → 400（缺 username/password 字段）。
        let (status, v) = request(
            &app,
            "POST",
            "/api/auth/login",
            None,
            Some(r#"{"secret":"whatever"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");

        // 凭据错误 → 401。
        let (status, _) = request(
            &app,
            "POST",
            "/api/auth/login",
            None,
            Some(r#"{"username":"alice","password":"wrong"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // 成功登录：200 + 会话 cookie（HttpOnly / SameSite=Lax / Path=/ / 24h）。
        let (status, v, headers) = request_full(
            &app,
            "POST",
            "/api/auth/login",
            None,
            Some(format!(r#"{{"username":"alice","password":"{PASSWORD}"}}"#)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(v["status"], "ok");
        assert_eq!(v["username"], "alice");
        let raw = headers
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .expect("Set-Cookie")
            .to_string();
        assert!(raw.starts_with("sebas_webui_session="), "{raw}");
        assert!(
            raw.contains("HttpOnly")
                && raw.contains("SameSite=Lax")
                && raw.contains("Path=/")
                && raw.contains("Max-Age=86400"),
            "{raw}"
        );
        let cookie = raw.split(';').next().unwrap().trim().to_string();

        // 带 cookie：受保护面放行，me 报身份与角色。
        let (status, _) = request(&app, "GET", "/api/summary", Some(&cookie), None).await;
        assert_eq!(status, StatusCode::OK);
        let (status, v) = request(&app, "GET", "/api/auth/me", Some(&cookie), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["mode"], "rbac");
        assert_eq!(v["authenticated"], true);
        assert_eq!(v["username"], "alice");
        assert_eq!(v["role"], "root");

        // 登出：清 cookie（Max-Age=0），同一 cookie 后续 401。
        let (status, _, headers) =
            request_full(&app, "POST", "/api/auth/logout", Some(&cookie), None).await;
        assert_eq!(status, StatusCode::OK);
        let cleared = headers
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(cleared.contains("Max-Age=0"), "{cleared}");
        let (status, _) = request(&app, "GET", "/api/summary", Some(&cookie), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "注销后旧 cookie 必须失效");
    }

    /// spec 场景「无设置页与 setup 端点」：三态下 `POST /api/auth/setup` 一律
    /// 404 ——不存在创建 root 的 HTTP 入口（引导只有 `sebas auth add` 与
    /// `SEBAS_WEBUI_USER` / `SEBAS_WEBUI_PASSWORD`）。零用户 rbac 夹具正是
    /// 历史设置页的触发条件，这里钉它不再存在。
    #[tokio::test]
    async fn setup_endpoint_is_not_restored_in_any_mode() {
        let (rbac, _dir, _auth) = fresh_app();
        let off = app_with(WebUiAuth::Off);
        let token = app_with(WebUiAuth::Token(Arc::new(
            TokenAuth::new("s3cret").unwrap(),
        )));
        for (mode, app) in [("rbac", rbac), ("off", off), ("token", token)] {
            for (method, uri, body) in [
                ("POST", "/api/auth/setup", Some("{}".to_string())),
                ("GET", "/api/auth/setup", None),
            ] {
                let (status, v) = request(&app, method, uri, None, body).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{mode} {method} {uri}: {v}");
            }
        }
    }

    // ── 用户管理（spec「用户管理（root 专用）」）──

    /// spec 场景「非 root 被拒」「root 列表用户」：匿名 401；admin / member /
    /// viewer 的列表与建户一律 403（已认证仍拒）；root 200 且列表无盐/哈希。
    #[tokio::test]
    async fn users_surface_is_root_only() {
        let (app, _dir, _auth) = rbac_app();
        let alice = login_cookie(&app, "alice", PASSWORD).await;
        let ada = login_cookie(&app, "ada", PASSWORD).await;
        let bob = login_cookie(&app, "bob", PASSWORD).await;
        let vic = login_cookie(&app, "vic", PASSWORD).await;

        // 匿名 401（登录门先于角色执法）。
        let (status, _) = request(&app, "GET", "/api/users", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        for (who, cookie) in [("admin", &ada), ("member", &bob), ("viewer", &vic)] {
            let (status, _) = request(&app, "GET", "/api/users", Some(cookie), None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{who} 列表必须 403");
            let (status, _) = request(
                &app,
                "POST",
                "/api/users",
                Some(cookie),
                Some(r#"{"username":"x","password":"password8","role":"member"}"#.into()),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{who} 建户必须 403");
        }

        // root：列表 200，形状无哈希字段。
        let (status, v) = request(&app, "GET", "/api/users", Some(&alice), None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let users = v["users"].as_array().expect("users array");
        assert_eq!(users.len(), 4);
        let first = &users[0];
        for field in [
            "id",
            "username",
            "role",
            "enabled",
            "created_at_unix",
            "updated_at_unix",
        ] {
            assert!(first.get(field).is_some(), "缺字段 {field}: {first}");
        }
        let raw = serde_json::to_string(&v).unwrap();
        for leak in ["salt", "hash", "iterations"] {
            assert!(!raw.contains(leak), "列表泄漏 {leak}: {raw}");
        }
    }

    /// spec 场景「root 创建用户」「创建密码过短被拒」+「用户名大小写不敏感唯一」：
    /// 撞车 409、角色词表外 400、密码 < 8 → 400 且库不新增、成功 201 且立即可
    /// 登录（权限按 member 生效）。
    #[tokio::test]
    async fn root_creates_user_who_can_login_immediately() {
        let (app, _dir, auth) = rbac_app();
        let alice = login_cookie(&app, "alice", PASSWORD).await;
        let store = auth.user_store().unwrap();
        let before = store.count().unwrap();

        // 用户名撞车（大小写不敏感）→ 409。
        let (status, v) = request(
            &app,
            "POST",
            "/api/users",
            Some(&alice),
            Some(r#"{"username":"ALICE","password":"password8","role":"member"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{v}");

        // 角色词表外 → 400。
        let (status, _) = request(
            &app,
            "POST",
            "/api/users",
            Some(&alice),
            Some(r#"{"username":"carol","password":"password8","role":"boss"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // 初始密码 < 8 → 400，用户库不新增（不做静默降级）。
        let (status, v) = request(
            &app,
            "POST",
            "/api/users",
            Some(&alice),
            Some(r#"{"username":"shorty","password":"short","role":"member"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
        assert_eq!(store.count().unwrap(), before, "被拒的创建不得新增用户");
        assert!(store.get_by_username("shorty").unwrap().is_none());

        // 成功创建 member：201 + user 形状（无盐/哈希），立即能登录。
        let (status, v) = request(
            &app,
            "POST",
            "/api/users",
            Some(&alice),
            Some(r#"{"username":"carol","password":"password8","role":"member"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{v}");
        assert_eq!(v["user"]["username"], "carol");
        assert_eq!(v["user"]["role"], "member");
        assert_eq!(v["user"]["enabled"], true);
        assert!(
            v["user"].get("salt").is_none() && v["user"].get("hash").is_none(),
            "{v}"
        );

        let carol = login_cookie(&app, "carol", PASSWORD).await;
        let (status, _) = request(&app, "GET", "/api/summary", Some(&carol), None).await;
        assert_eq!(status, StatusCode::OK);
        // 权限按 member 生效：没有 users.manage。
        let (status, _) = request(&app, "GET", "/api/users", Some(&carol), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    /// spec 场景「重置密码踢会话」「禁用用户即刻失效」：改密 / 禁用都让既有
    /// cookie 立即 401；禁用后重新登录被拒（与凭据错误同 401）；被拒的短密码
    /// 改密不产生任何副作用；未知 id 404。
    #[tokio::test]
    async fn password_reset_and_disable_kick_sessions() {
        let (app, _dir, auth) = rbac_app();
        let alice = login_cookie(&app, "alice", PASSWORD).await;
        let bob = login_cookie(&app, "bob", PASSWORD).await;
        let bob_id = auth
            .user_store()
            .unwrap()
            .get_by_username("bob")
            .unwrap()
            .unwrap()
            .id;

        // 重置密码 → bob 既有会话立即 401；新密码可登录。
        let (status, v) = request(
            &app,
            "POST",
            &format!("/api/users/{bob_id}/password"),
            Some(&alice),
            Some(r#"{"password":"new-pass-99"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let (status, _) = request(&app, "GET", "/api/summary", Some(&bob), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "重置密码必须踢会话");
        let new_cookie = login_cookie(&app, "bob", "new-pass-99").await;
        let (status, _) = request(&app, "GET", "/api/summary", Some(&new_cookie), None).await;
        assert_eq!(status, StatusCode::OK);

        // 短密码重置同样 400，且不踢既有会话（拒绝不产生副作用）。
        let (status, v) = request(
            &app,
            "POST",
            &format!("/api/users/{bob_id}/password"),
            Some(&alice),
            Some(r#"{"password":"short"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
        let (status, _) = request(&app, "GET", "/api/summary", Some(&new_cookie), None).await;
        assert_eq!(status, StatusCode::OK, "被拒的改密不得踢会话");

        // 禁用 → 既有会话 401；重新登录被拒（与凭据错误同 401）。
        let (status, v) = request(
            &app,
            "POST",
            &format!("/api/users/{bob_id}/enabled"),
            Some(&alice),
            Some(r#"{"enabled":false}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let (status, _) = request(&app, "GET", "/api/summary", Some(&new_cookie), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "禁用必须踢会话");
        let (status, _) = request(
            &app,
            "POST",
            "/api/auth/login",
            None,
            Some(r#"{"username":"bob","password":"new-pass-99"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "被禁用用户的登录必须被拒");

        // 未知用户 → 404。
        let (status, _) = request(
            &app,
            "POST",
            "/api/users/424242/enabled",
            Some(&alice),
            Some(r#"{"enabled":false}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// spec 场景「角色调整即时生效」：member 的会话写放行到 handler；被降级为
    /// viewer 后同一 cookie 的下一个写 403（无需重新登录），读面仍放行；角色
    /// 词表外 400。
    #[tokio::test]
    async fn role_change_takes_effect_without_relogin() {
        let (app, _dir, auth) = rbac_app();
        let alice = login_cookie(&app, "alice", PASSWORD).await;
        let bob = login_cookie(&app, "bob", PASSWORD).await;
        let bob_id = auth
            .user_store()
            .unwrap()
            .get_by_username("bob")
            .unwrap()
            .unwrap()
            .id;

        // member 持有 sessions.write：会话写到达 handler（不被角色拦）。
        let (status, v) = request(
            &app,
            "POST",
            "/api/sessions",
            Some(&bob),
            Some(r#"{"agent":"sebas"}"#.into()),
        )
        .await;
        assert_ne!(status, StatusCode::FORBIDDEN, "member 会话写应放行: {v}");
        assert_ne!(status, StatusCode::UNAUTHORIZED, "{v}");

        // 降级 viewer：同一会话下一个写操作 403（无需重登）。
        let (status, v) = request(
            &app,
            "POST",
            &format!("/api/users/{bob_id}/role"),
            Some(&alice),
            Some(r#"{"role":"viewer"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let (status, v) = request(
            &app,
            "POST",
            "/api/sessions",
            Some(&bob),
            Some(r#"{"agent":"sebas"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "角色调整必须即时生效: {v}");
        // 读面仍放行（viewer 只读）。
        let (status, _) = request(&app, "GET", "/api/summary", Some(&bob), None).await;
        assert_eq!(status, StatusCode::OK);

        // 词表外角色 → 400。
        let (status, _) = request(
            &app,
            "POST",
            &format!("/api/users/{bob_id}/role"),
            Some(&alice),
            Some(r#"{"role":"boss"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    /// spec 场景「最后一个 root 受保护」「root 对自己行危险操作被拒」+ 删除用户
    /// 清会话：自指（降权 / 禁用 / 删除）一律 400 且 root 保持原状；删除普通
    /// 成员 200 且其既有 cookie 失效、重放登录被拒；未知 id 404。
    #[tokio::test]
    async fn last_root_and_self_are_protected() {
        let (app, _dir, auth) = rbac_app();
        let alice = login_cookie(&app, "alice", PASSWORD).await;
        let store = auth.user_store().unwrap();
        let alice_id = store.get_by_username("alice").unwrap().unwrap().id;
        let ada_id = store.get_by_username("ada").unwrap().unwrap().id;
        let bob_id = store.get_by_username("bob").unwrap().unwrap().id;
        let bob_cookie = login_cookie(&app, "bob", PASSWORD).await;

        // root 对自己：降权 / 禁用 / 删除一律 400。
        for (method, uri, body) in [
            (
                "POST",
                format!("/api/users/{alice_id}/role"),
                Some(r#"{"role":"member"}"#.to_string()),
            ),
            (
                "POST",
                format!("/api/users/{alice_id}/enabled"),
                Some(r#"{"enabled":false}"#.to_string()),
            ),
            ("DELETE", format!("/api/users/{alice_id}"), None),
        ] {
            let (status, v) = request(&app, method, &uri, Some(&alice), body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}: {v}");
        }
        let (_, v) = request(&app, "GET", "/api/auth/me", Some(&alice), None).await;
        assert_eq!(v["authenticated"], true, "自指拒绝不得动到当前会话: {v}");
        assert_eq!(v["role"], "root", "最后 root 必须保持原状: {v}");

        // 删除普通成员：200；其既有会话失效；重放登录被拒（用户没了）。
        let (status, v) = request(
            &app,
            "DELETE",
            &format!("/api/users/{bob_id}"),
            Some(&alice),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let (status, _) = request(&app, "GET", "/api/summary", Some(&bob_cookie), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "删号后旧会话必须失效");
        let (status, _) = request(
            &app,
            "POST",
            "/api/auth/login",
            None,
            Some(format!(r#"{{"username":"bob","password":"{PASSWORD}"}}"#)),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "已删用户登录必须拒绝");

        // ada（admin）不受最后-root 保护，可删；不存在的 id → 404。
        let (status, _) = request(
            &app,
            "DELETE",
            &format!("/api/users/{ada_id}"),
            Some(&alice),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = request(&app, "DELETE", "/api/users/424242", Some(&alice), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// spec 场景「最后一个 root 受保护」的可分辨对照：两个启用 root 时把其中一个
    /// 降级是**放行**的（证明上一条的自指 400 来自 last-root 规则，而不是
    /// 「root 一律动不得」）；只剩一个启用 root 时存储层对降级 / 禁用 / 删除
    /// 一律回 `LastRoot`。
    #[tokio::test]
    async fn last_root_rule_is_about_the_last_enabled_root_not_about_roots() {
        let (app, _dir, auth) = rbac_app();
        let store = auth.user_store().unwrap();
        let alice_id = store.get_by_username("alice").unwrap().unwrap().id;
        let second_root = store.create("r2", PASSWORD, Role::Root).unwrap().id;

        let alice = login_cookie(&app, "alice", PASSWORD).await;
        // 两个启用 root：把 r2 降级为 member 放行（HTTP 200）。
        let (status, v) = request(
            &app,
            "POST",
            &format!("/api/users/{second_root}/role"),
            Some(&alice),
            Some(r#"{"role":"member"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{v}");

        // 此刻 alice 是唯一启用的 root：存储层对降级 / 禁用 / 删除一律拒。
        assert!(matches!(
            store.set_role(alice_id, Role::Member),
            Err(StoreError::LastRoot)
        ));
        assert!(matches!(
            store.set_enabled(alice_id, false),
            Err(StoreError::LastRoot)
        ));
        assert!(matches!(store.delete(alice_id), Err(StoreError::LastRoot)));
    }

    /// spec 场景「viewer 只读」「viewer 只读视图可读转录」的服务端半边：viewer 的
    /// GET 转录读面不挂 sessions.write（纯只读视图可打开）；同一会话的 switch 写
    /// （sessions.write 档）403 且零副作用（焦点指针不动）；member 对照：同一
    /// switch 放行到 handler。
    #[tokio::test]
    async fn viewer_reads_the_transcript_but_switch_stays_write_gated() {
        use sebas_channels::ChannelKey;
        use sebas_webui::SessionBackend as _;
        let (app, backend, _dir) = rbac_app_with_session().await;
        let vic = login_cookie(&app, "vic", PASSWORD).await;
        let bob = login_cookie(&app, "bob", PASSWORD).await;

        let key = ChannelKey::new("web", "web-fake-1");
        let encoded = urlencoding::encode(&format!("{}\0{}", key.channel.as_str(), key.reference))
            .into_owned();

        // 写档对照先立：viewer 的会话创建（sessions.write）403。
        let (status, v) = request(
            &app,
            "POST",
            "/api/sessions",
            Some(&vic),
            Some(r#"{"agent":"sebas"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "viewer create must 403: {v}");

        // viewer switch：403（路由层执法，handler 不可达）且焦点指针零副作用——
        // 被拒的「打开」绝不落全局活跃焦点。
        let (status, v) = request(
            &app,
            "POST",
            &format!("/api/sessions/{encoded}/switch"),
            Some(&vic),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "viewer switch must 403: {v}");
        assert_eq!(
            backend.focused().await,
            None,
            "rejected switch must not move the focus pointer"
        );

        // viewer 的转录读面开放：GET detail 200（读不挂写权限词）。
        let (status, v) = request(
            &app,
            "GET",
            &format!("/api/sessions/{encoded}"),
            Some(&vic),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "viewer GET detail must be open: {v}"
        );

        // member 对照：同一 switch 写放行（handler 可达，焦点指针落位）。
        let (status, v) = request(
            &app,
            "POST",
            &format!("/api/sessions/{encoded}/switch"),
            Some(&bob),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "member switch must reach the handler: {v}"
        );
        assert_eq!(backend.focused().await, Some(key));
    }
}

// spec「Provider and alias mutations are role-gated」+「Provider role gating depends
// on the auth mode」：provider 增 / 改 / 删挂 settings.manage（root + admin）；
// member / viewer 只读（服务端 403，防线在路由层，store 不动）；列表读面对全部
// 登录角色保留；`POST /api/providers/{name}/probe` 是只读拨测，不按角色执法；
// `POST /api/providers/probe-draft` 由调用者自带端点与 key（任意端点拨号），
// 同挂 settings.manage；`auth` 未配置时变更面不设角色门。模型别名命名空间已
// 退休（D13），任何角色请求它都落到 404 而不是角色门。
mod provider_role_gate {
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{HeaderMap, Request, StatusCode};
    use http_body_util::BodyExt;
    use sebas_dispatch::CardConfig;
    use sebas_webui::auth::AuthHandle;
    use sebas_webui::models::RouterInfo;
    use sebas_webui::rbac::Role;
    use sebas_webui::server::{WebUiAuth, build_router_with_auth};
    use serde_json::Value;
    use std::net::{IpAddr, SocketAddr};
    use std::sync::Arc;
    use tower::ServiceExt;

    const PASSWORD: &str = "password8";

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    /// 带 providers 域接线的后端（mutation 放行到 seam——RBAC 在 auth_guard
    /// 层执法，业务成败与本模块无关）。probe 的抓取结果预置，钉「拨测被服务」
    /// 而不是「拨测恰好失败但不是 403」。
    fn provider_backend() -> Arc<sebas_webui::session_backend::FakeBackend> {
        let backend = Arc::new(sebas_webui::session_backend::FakeBackend::new());
        backend.set_state_domain(
            "providers",
            Some(serde_json::json!({
                "providers": {"anthropic": {
                    "base_url": "https://example.test",
                    "api_key": "sk-fixture",
                    "models": ["model-a"]
                }},
                "deleted": []
            })),
        );
        backend.set_state_mutate_ok(true);
        backend.set_fetch_models_result("anthropic", Ok(vec!["model-a".to_string()]));
        backend.set_check_model_result(
            "anthropic",
            "model-a",
            Ok(sebas_provider::probe::ModelCheck::from_code(200)),
        );
        backend
    }

    fn app_with(auth: WebUiAuth) -> axum::Router {
        build_router_with_auth(
            provider_backend(),
            RouterInfo::default(),
            CardConfig::default(),
            sebas_webui::WebUiOptions::default(),
            auth,
        )
    }

    /// 四角色夹具（root alice + admin ada + member bob + viewer vic）。
    fn rbac_app() -> (axum::Router, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(AuthHandle::open_with_iterations(
            dir.path().join("auth.db"),
            1000,
        ));
        let store = auth.user_store().expect("用户库在场");
        store.setup_root("alice", PASSWORD).unwrap();
        store.create("ada", PASSWORD, Role::Admin).unwrap();
        store.create("bob", PASSWORD, Role::Member).unwrap();
        store.create("vic", PASSWORD, Role::Viewer).unwrap();
        (app_with(WebUiAuth::Rbac(auth)), dir)
    }

    async fn request_full(
        app: &axum::Router,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, Value, HeaderMap) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()));
        if let Some(c) = cookie {
            builder = builder.header("cookie", c);
        }
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let req = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()));
        (status, value, headers)
    }

    async fn request(
        app: &axum::Router,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, Value) {
        let (status, value, _) = request_full(app, method, uri, cookie, body).await;
        (status, value)
    }

    async fn login(app: &axum::Router, username: &str, password: &str) -> String {
        let (status, v, headers) = request_full(
            app,
            "POST",
            "/api/auth/login",
            None,
            Some(format!(
                r#"{{"username":"{username}","password":"{password}"}}"#
            )),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "login {username}: {v}");
        headers
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .expect("Set-Cookie")
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string()
    }

    /// spec 场景「Member cannot mutate a provider」：member 的创建（含 key 材料）、
    /// 编辑、删除一律 403（防线在路由层，store 不动）；读面（列表 + defaults）保留。
    #[tokio::test]
    async fn member_cannot_mutate_providers_but_reads_stay_open() {
        let (app, _dir) = rbac_app();
        let member = login(&app, "bob", PASSWORD).await;

        let (status, v) = request(
            &app,
            "POST",
            "/api/providers",
            Some(&member),
            Some(r#"{"name":"evil","api_key":"sk-member-key"}"#.into()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "member 创建 provider 必须 403: {v}"
        );

        let (status, v) = request(
            &app,
            "PUT",
            "/api/providers/anthropic",
            Some(&member),
            Some(r#"{"api_key":"sk-swapped"}"#.into()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "member 编辑 provider 必须 403: {v}"
        );

        let (status, v) = request(
            &app,
            "DELETE",
            "/api/providers/anthropic",
            Some(&member),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "member 删除 provider 必须 403: {v}"
        );

        // 默认选择的写面同属 settings.manage（权限表 `/api/provider-defaults` 行）。
        for (method, body) in [
            (
                "PUT",
                Some(r#"{"provider":"anthropic","model":"model-a"}"#.to_string()),
            ),
            ("DELETE", None),
        ] {
            let (status, v) = request(&app, method, "/api/provider-defaults", Some(&member), body).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "member {method} /api/provider-defaults 必须 403: {v}"
            );
        }

        // 读面对 member 保留（spec「Read access … remains available」）。
        let (status, _) = request(&app, "GET", "/api/providers", Some(&member), None).await;
        assert_eq!(status, StatusCode::OK, "member 读 provider 列表放行");
        let (status, _) = request(&app, "GET", "/api/provider-defaults", Some(&member), None).await;
        assert_eq!(status, StatusCode::OK, "member 读 defaults 放行");
    }

    /// spec 场景「Viewer sees the provider list read-only」：viewer 读列表放行、
    /// 写 403。
    #[tokio::test]
    async fn viewer_sees_the_provider_list_read_only() {
        let (app, _dir) = rbac_app();
        let viewer = login(&app, "vic", PASSWORD).await;
        let (status, _) = request(&app, "GET", "/api/providers", Some(&viewer), None).await;
        assert_eq!(status, StatusCode::OK, "viewer 读 provider 列表放行");
        for (method, uri, body) in [
            (
                "POST",
                "/api/providers",
                Some(r#"{"name":"x"}"#.to_string()),
            ),
            (
                "PUT",
                "/api/providers/anthropic",
                Some(r#"{"api_key":"sk-x"}"#.to_string()),
            ),
            ("DELETE", "/api/providers/anthropic", None),
            (
                "PUT",
                "/api/provider-defaults",
                Some(r#"{"provider":"anthropic","model":"model-a"}"#.to_string()),
            ),
            ("DELETE", "/api/provider-defaults", None),
        ] {
            let (status, v) = request(&app, method, uri, Some(&viewer), body).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "viewer {method} {uri} 必须 403: {v}"
            );
        }
    }

    /// spec 场景「Admin retains full provider management」：admin 与 root 的
    /// 创建 / 编辑 / 删除都穿过角色执法并落到 handler（settings.manage 档）。
    #[tokio::test]
    async fn admin_and_root_retain_full_provider_management() {
        let (app, _dir) = rbac_app();
        let admin = login(&app, "ada", PASSWORD).await;
        let root = login(&app, "alice", PASSWORD).await;

        let (status, v) = request(
            &app,
            "POST",
            "/api/providers",
            Some(&admin),
            Some(r#"{"name":"deepseek","api_key":"sk-admin-key"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "admin 创建放行: {v}");
        let (status, v) = request(
            &app,
            "PUT",
            "/api/providers/anthropic",
            Some(&admin),
            Some(r#"{"api_key":"sk-rotated"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "admin 编辑放行: {v}");
        let (status, v) = request(
            &app,
            "DELETE",
            "/api/providers/anthropic",
            Some(&root),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "root 删除放行: {v}");

        let (status, v) = request(
            &app,
            "PUT",
            "/api/provider-defaults",
            Some(&admin),
            Some(r#"{"provider":"anthropic","model":"model-a"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "admin 设默认放行: {v}");
        assert_eq!(v["default_provider"], "anthropic", "{v}");
        assert_eq!(v["default_model"], "model-a", "{v}");
        let (status, v) = request(&app, "DELETE", "/api/provider-defaults", Some(&root), None).await;
        assert_eq!(status, StatusCode::OK, "root 清默认放行: {v}");
        assert!(v["default_provider"].is_null(), "{v}");
        assert!(v["default_model"].is_null(), "{v}");
    }

    /// spec 场景「Probe stays ungated」：`POST /api/providers/{name}/probe` 是只读
    /// 拨测，不属变更面——member / viewer 都被服务（200 + 模型列表），不吃 403；
    /// 匿名仍被登录门拦成 401（认证门与角色门是两件事）。
    #[tokio::test]
    async fn provider_probe_stays_open_to_every_authenticated_role() {
        let (app, _dir) = rbac_app();
        for (who, username) in [("member", "bob"), ("viewer", "vic")] {
            let cookie = login(&app, username, PASSWORD).await;
            let (status, v) = request(
                &app,
                "POST",
                "/api/providers/anthropic/probe",
                Some(&cookie),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{who} 的 probe 必须被服务: {v}");
            assert_eq!(v["models"], serde_json::json!(["model-a"]), "{v}");
        }

        let (status, _) = request(&app, "POST", "/api/providers/anthropic/probe", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名 probe 仍吃登录门");
    }

    /// spec 场景「Draft probe is not a free dial」：`POST /api/providers/probe-draft`
    /// 由调用者自带端点与 key，等于一次任意端点拨号——member / viewer 一律 403
    /// （handler 不可达，不发上游请求）；root 穿过角色门；匿名仍吃登录门。
    #[tokio::test]
    async fn provider_probe_draft_is_role_gated_unlike_the_stored_probe() {
        let (app, _dir) = rbac_app();
        for (who, username) in [("member", "bob"), ("viewer", "vic")] {
            let cookie = login(&app, username, PASSWORD).await;
            let (status, v) = request(
                &app,
                "POST",
                "/api/providers/probe-draft",
                Some(&cookie),
                Some(r#"{"base_url":"fake://"}"#.into()),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{who} 的草稿探测必须 403: {v}"
            );
        }

        // root 穿过角色门（fake:// 短路，零网络）。
        let root = login(&app, "alice", PASSWORD).await;
        let (status, v) = request(
            &app,
            "POST",
            "/api/providers/probe-draft",
            Some(&root),
            Some(r#"{"base_url":"fake://"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "root 的草稿探测必须被服务: {v}");
        assert!(
            v["models"].as_array().is_some_and(|models| !models.is_empty()),
            "{v}"
        );

        let (status, _) = request(
            &app,
            "POST",
            "/api/providers/probe-draft",
            None,
            Some(r#"{"base_url":"fake://"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名草稿探测仍吃登录门");
    }

    /// spec 场景「Check stays ungated」：`POST /api/providers/{name}/check` 与 probe
    /// 同为**库内**只读拨测——member / viewer 都被服务（200 + 分类结论），不吃
    /// 403；匿名仍被登录门拦成 401。
    #[tokio::test]
    async fn provider_check_stays_open_to_every_authenticated_role() {
        let (app, _dir) = rbac_app();
        for (who, username) in [("member", "bob"), ("viewer", "vic")] {
            let cookie = login(&app, username, PASSWORD).await;
            let (status, v) = request(
                &app,
                "POST",
                "/api/providers/anthropic/check",
                Some(&cookie),
                Some(r#"{"model":"model-a"}"#.into()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{who} 的检查必须被服务: {v}");
            assert_eq!(v["category"], "ok", "{v}");
        }

        let (status, _) = request(
            &app,
            "POST",
            "/api/providers/anthropic/check",
            None,
            Some(r#"{"model":"model-a"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名检查仍吃登录门");
    }

    /// spec 场景「Draft check is not a free dial」：`POST /api/providers/check-draft`
    /// 由调用者自带端点与 key，等于一次任意端点拨号——member / viewer 一律 403
    /// （handler 不可达，不发上游请求）；root 穿过角色门；匿名仍吃登录门。
    #[tokio::test]
    async fn provider_check_draft_is_role_gated_unlike_the_stored_check() {
        let (app, _dir) = rbac_app();
        for (who, username) in [("member", "bob"), ("viewer", "vic")] {
            let cookie = login(&app, username, PASSWORD).await;
            let (status, v) = request(
                &app,
                "POST",
                "/api/providers/check-draft",
                Some(&cookie),
                Some(r#"{"base_url":"fake://","model":"test/text"}"#.into()),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{who} 的草稿检查必须 403: {v}");
        }

        let root = login(&app, "alice", PASSWORD).await;
        let (status, v) = request(
            &app,
            "POST",
            "/api/providers/check-draft",
            Some(&root),
            Some(r#"{"base_url":"fake://","model":"test/text"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "root 的草稿检查必须被服务: {v}");
        assert_eq!(v["category"], "fake", "{v}");

        let (status, _) = request(
            &app,
            "POST",
            "/api/providers/check-draft",
            None,
            Some(r#"{"base_url":"fake://","model":"test/text"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名草稿检查仍吃登录门");
    }

    /// 认证门先于角色门：未登录的 provider 写是 401 而不是 403。
    #[tokio::test]
    async fn unauthenticated_provider_writes_stay_401() {
        let (app, _dir) = rbac_app();
        for (method, uri, body) in [
            (
                "POST",
                "/api/providers",
                Some(r#"{"name":"x"}"#.to_string()),
            ),
            (
                "PUT",
                "/api/providers/anthropic",
                Some(r#"{"api_key":"sk-x"}"#.to_string()),
            ),
            ("DELETE", "/api/providers/anthropic", None),
        ] {
            let (status, _) = request(&app, method, uri, None, body).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{method} {uri} 门禁之前认证门先行"
            );
        }
    }

    /// D13：模型别名命名空间已退休，不随角色门恢复——任何**已认证**角色（含
    /// root）请求 `/api/model-aliases*` 都是 404，而不是被角色门拦成 403；匿名
    /// 请求则先吃登录门（401），与「未注册路由落到 404」不冲突。
    #[tokio::test]
    async fn model_alias_surface_stays_retired_for_every_role() {
        let (app, _dir) = rbac_app();
        let root = login(&app, "alice", PASSWORD).await;
        let member = login(&app, "bob", PASSWORD).await;
        for (method, uri, body) in [
            ("GET", "/api/model-aliases", None),
            (
                "POST",
                "/api/model-aliases",
                Some(r#"{"alias":"fast","provider":"anthropic"}"#.to_string()),
            ),
            (
                "PUT",
                "/api/model-aliases/fast",
                Some(r#"{"alias":"fast","provider":"anthropic"}"#.to_string()),
            ),
            ("DELETE", "/api/model-aliases/fast", None),
        ] {
            for (who, cookie, want) in [
                ("root", Some(root.as_str()), StatusCode::NOT_FOUND),
                ("member", Some(member.as_str()), StatusCode::NOT_FOUND),
                ("anon", None, StatusCode::UNAUTHORIZED),
            ] {
                let (status, _) = request(&app, method, uri, cookie, body.clone()).await;
                assert_eq!(status, want, "{who} {method} {uri}");
            }
        }
    }

    /// spec 场景「No auth configured leaves mutations ungated」：`auth` 未配置时
    /// provider 变更面不设角色门——无会话的创建 / 编辑 / 删除照常成功（只受
    /// 请求来源护栏约束）。
    #[tokio::test]
    async fn no_auth_configured_leaves_mutations_ungated() {
        let app = app_with(WebUiAuth::Off);
        let (status, v) = request(
            &app,
            "POST",
            "/api/providers",
            None,
            Some(r#"{"name":"deepseek","api_key":"sk-anon-key"}"#.into()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "auth 未配置时创建不得被角色门拦: {v}"
        );
        let (status, v) = request(
            &app,
            "PUT",
            "/api/providers/anthropic",
            None,
            Some(r#"{"api_key":"sk-rotated"}"#.into()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "auth 未配置时编辑不得被角色门拦: {v}"
        );
        let (status, v) = request(&app, "DELETE", "/api/providers/anthropic", None, None).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "auth 未配置时删除不得被角色门拦: {v}"
        );
    }
}
