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
