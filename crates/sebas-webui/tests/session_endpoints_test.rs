//! HTTP integration tests for the session APIs: `POST /api/sessions/{key}/close`,
//! `POST /api/sessions/{key}/switch`, and the detail-read focus semantics.
//! Uses axum's `oneshot` to drive the router in-process — no live listener.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sebas_acp::claude::DriverEvent;
use sebas_channels::ChannelKey;
use sebas_dispatch::engine::DispatchHandle;
use sebas_dispatch::state::{Mapping, SessionMap};
use sebas_dispatch::CardConfig;
use sebas_webui::SessionBackend;
use sebas_webui::build_router;
use sebas_webui::models::RouterInfo;
use sebas_webui::projects;
use std::sync::Arc;
use tower::ServiceExt;

mod common;

fn key(id: &str) -> ChannelKey {
    ChannelKey::feishu(&format!("oc_{id}"), None)
}

/// 与 routes::encode_session_key 同形：`channel\0reference` 后 URL 编码。
fn encode(key: &ChannelKey) -> String {
    urlencoding::encode(&format!("{}\0{}", key.channel.as_str(), key.reference)).into_owned()
}

/// DispatchHandle preloaded with one Active (s1), one Dormant (s2), one
/// Spawning (s3) session, plus the axum app wired against the in-process
/// backend seam. The outbound receiver stays alive so `emit` never trips
/// its closed-channel debug assertion.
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
    // add-workspace-root：本机项目注册必须落在 workspace root 内。本文件的
    // 注册路径全部位于系统临时目录下，fixture 把根钉到那里——既有用例的
    // 路径全部界内，边界语义照常生效。
    let app = sebas_webui::build_router_with(
        backend,
        RouterInfo::default(),
        CardConfig::default(),
        sebas_webui::WebUiOptions {
            workspace_root: std::env::temp_dir(),
            ..Default::default()
        },
    );
    (router, rx, app)
}

async fn body_string(body: Body) -> String {
    let bytes = body.collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn switch_session_marks_active_and_returns_redirect() {
    let (router, _rx, app) = fixture().await;
    let k2 = key("b");
    let encoded = encode(&k2);

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/switch"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp.into_body()).await;
    assert!(
        body.contains("\"status\":\"switched\""),
        "unexpected switch response: {body}"
    );
    // The redirect is the client route target with the key still
    // percent-encoded (usable as a URL segment).
    assert!(
        body.contains(&format!("/sessions/{encoded}")),
        "switch response missing encoded redirect URL: {body}"
    );

    // The router now reports k2 as the focused session.
    assert_eq!(
        router.active_session_snapshot().await,
        Some(k2.clone()),
        "switch must update the router's active_session slot"
    );

    // And a subsequent /api/sessions list marks the row focused.
    let resp2 = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/sessions")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body2 = body_string(resp2.into_body()).await;
    assert!(
        body2.contains(r#""is_active":true"#),
        "focused session row should be marked after switch: {body2}"
    );
}

#[tokio::test]
async fn switch_unknown_session_returns_404() {
    let (_router, _rx, app) = fixture().await;
    let encoded = encode(&ChannelKey::feishu("oc_ghost", None));
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/switch"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::NOT_FOUND,
        "switching an unknown session must 404 (no silent success)"
    );
}

#[tokio::test]
async fn close_active_session_drops_mapping_and_returns_200() {
    let (router, _rx, app) = fixture().await;
    let k1 = key("a");
    let encoded = encode(&k1);
    let pre_map = router.session_snapshot().await;
    assert!(
        pre_map.iter().any(|(k, _)| k == &k1),
        "fixture sanity: k1 should be present before close"
    );

    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/close"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp.into_body()).await;
    assert!(
        body.contains("\"status\":\"closed\""),
        "unexpected close response: {body}"
    );

    let post_map = router.session_snapshot().await;
    assert!(
        !post_map.iter().any(|(k, _)| k == &k1),
        "close must remove the mapping from the session map"
    );
}

#[tokio::test]
async fn close_dormant_session_returns_200_without_child_kill() {
    let (router, _rx, app) = fixture().await;
    let k2 = key("b");
    let encoded = encode(&k2);

    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/close"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    assert!(
        router
            .session_snapshot()
            .await
            .iter()
            .all(|(k, _)| k != &k2),
        "dormant mapping must drop too"
    );
}

#[tokio::test]
async fn close_spawning_placeholder_returns_200_and_drops_it() {
    let (router, _rx, app) = fixture().await;
    let k3 = key("c");
    let encoded = encode(&k3);

    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/close"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        router
            .session_snapshot()
            .await
            .iter()
            .all(|(k, _)| k != &k3),
        "spawning placeholder must drop on close"
    );
}

#[tokio::test]
async fn close_unknown_session_returns_404() {
    let (_router, _rx, app) = fixture().await;
    let encoded = encode(&ChannelKey::feishu("oc_ghost", None));
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/close"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn close_malformed_key_returns_400() {
    let (_router, _rx, app) = fixture().await;
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/sessions/not-a-real-key/close")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    // Axum's Path extractor rejects the route entirely (no key segment
    // boundary) — anything other than 200 is acceptable; we just want the
    // server to refuse rather than panic. Most commonly this surfaces as
    // 404 (router doesn't match) or 400 (decode failure).
    assert!(
        resp.status() == StatusCode::NOT_FOUND || resp.status() == StatusCode::BAD_REQUEST,
        "malformed key must not crash the server; got {}",
        resp.status()
    );
}

// ---- workbench-interaction-polish 1.2: POST /api/sessions/{key}/cancel ----

/// Cancel on a live-but-idle session: 409 typed rejection (idle ≠ fabricated
/// success), and the session survives.
#[tokio::test]
async fn cancel_idle_session_returns_409_and_keeps_session() {
    let (router, _rx, app) = fixture().await;
    let k1 = key("a");
    let encoded = encode(&k1);
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/cancel"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = body_string(resp.into_body()).await;
    assert!(body.contains("空闲"), "idle wording expected: {body}");
    // The session is untouched by the rejected cancel.
    let snap = router.map.snapshot_all().await;
    assert_eq!(snap.len(), 3, "cancel must not remove anything: {snap:?}");
}

/// Cancel on an unknown session: 404 typed rejection.
#[tokio::test]
async fn cancel_unknown_session_returns_404() {
    let (_router, _rx, app) = fixture().await;
    let encoded = encode(&ChannelKey::feishu("oc_ghost", None));
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/cancel"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// Cancel on a working session (card FSM driven to WORKING): 200, mapping
/// intact — the interrupt rides the driver's existing cancel semantics.
#[tokio::test]
async fn cancel_working_session_returns_200() {
    let (router, mut rx, app) = fixture().await;
    let k1 = key("a");
    let encoded = encode(&k1);
    // First TextDelta drives the card FSM SEED → WORKING (lazy seed), the
    // same in-flight definition the turn queue uses.
    router
        .apply_event(
            "s1",
            &DriverEvent::TextDelta {
                session_id: "s1".into(),
                delta: "streaming".into(),
            },
        )
        .await;
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/cancel"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp.into_body()).await;
    assert!(body.contains("cancelled"), "{body}");
    // The Out::SendAcp Cancel instruction was emitted toward the driver.
    match rx.try_recv() {
        Ok(sebas_dispatch::engine::Out::SendAcp {
            cmd: sebas_acp::claude::session::DriverCommand::Cancel { session_id },
            ..
        }) => assert_eq!(session_id, "s1"),
        other => panic!("expected SendAcp Cancel, got {other:?}"),
    }
}

/// Cancel over a backend with the core down: honest 503, no success reported.
#[tokio::test]
async fn cancel_without_core_is_503() {
    let app = core_down_app();
    let encoded = encode(&ChannelKey::feishu("oc_any", None));
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/cancel"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = body_string(resp.into_body()).await;
    assert!(body.contains("socket absent"), "{body}");
}

#[tokio::test]
async fn close_focused_session_clears_active_pointer() {
    let (router, _rx, app) = fixture().await;
    let k1 = key("a");
    let encoded = encode(&k1);

    router.web_set_active(Some(k1.clone())).await;
    assert_eq!(router.active_session_snapshot().await, Some(k1.clone()));

    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{encoded}/close"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        router.active_session_snapshot().await,
        None,
        "closing the focused session must clear active_session"
    );
}

#[tokio::test]
async fn detail_read_marks_session_active() {
    let (router, _rx, app) = fixture().await;
    let k2 = key("b");
    let encoded = encode(&k2);
    assert_eq!(router.active_session_snapshot().await, None);

    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri(format!("/api/sessions/{encoded}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        router.active_session_snapshot().await,
        Some(k2),
        "reading the detail API must web_set_active"
    );
}

#[tokio::test]
async fn spa_fallback_serves_entry_for_client_routes() {
    let (_router, _rx, app) = fixture().await;
    // `/` and deep links return the SPA entry document (200, HTML).
    for path in ["/", "/settings", "/sessions", "/admin/status"] {
        let resp = app
            .clone()
            .oneshot(Request::builder().header("host", "127.0.0.1:9797").uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "GET {path} must serve SPA");
        let body = body_string(resp.into_body()).await;
        // The React app mounts into #react-root (index.html is the only shell).
        assert!(
            body.contains(r#"id="react-root""#),
            "SPA shell missing for {path}"
        );
    }
    // Unknown API path stays a JSON-ish 404, never the SPA document.
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/nonexistent")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// ---- Project API integration tests ----

/// Project API tests serialize on this lock: the core state store is a
/// process-global engine shared by every test in this binary, so per-test
/// isolation means "hold the lock, then reset the in-memory registry".
///
/// `migrate-project-registry` deleted the `projects.json` file backend and
/// retired `SEBAS_PROJECTS_PATH`; the old per-test env redirection is dead.
static PROJECTS_TEST_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));
static PROJECTS_TEST_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Serializes project API tests and resets the shared in-memory project
/// registry to empty, so each test observes exactly the projects it registers.
struct ProjectsGuard {
    _lock: tokio::sync::MutexGuard<'static, ()>,
}

/// Install the in-memory state store and clear its project registry; the
/// returned guard keeps the per-binary serialization lock for the test.
async fn isolated_projects() -> ProjectsGuard {
    let lock = PROJECTS_TEST_LOCK.lock().await;
    common::init();
    common::reset_projects();
    ProjectsGuard { _lock: lock }
}

/// Add 后从列表反查稳定项目 id（workbench-agent-wire-fix 2.5 测试助手）。
async fn project_id_after_add(app: &axum::Router, path: &str) -> String {
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"].as_str() == Some(path))
        .and_then(|p| p["id"].as_str())
        .unwrap_or_else(|| panic!("project id not found for {path}"))
        .to_string()
}

/// 建一个临时目录并注册为项目，返回其稳定 id。「会话必须从属于项目」：
/// 创建会话的用例先经这里拿目标项目（fixture 已把 workspace root 钉在系统
/// 临时目录，故注册必定界内）。
async fn temp_project_id(app: &axum::Router, tag: &str) -> String {
    let n = PROJECTS_TEST_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sebas-webui-{tag}-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path_str = dir.to_string_lossy().to_string();
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": &path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED, "register {path_str}");
    project_id_after_add(app, &path_str).await
}

#[tokio::test]
async fn projects_list_empty() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(body["projects"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn projects_add_and_list() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let dir = std::env::temp_dir().join("projects-test-add-list");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path_str = dir.to_string_lossy().to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED, "add must be 201");
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(
        body["name"],
        dir.file_name().unwrap().to_string_lossy().to_string()
    );

    // List includes it.
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

/// workbench-agent-wire-fix「Project-level default agent」（随 2026-09-11
/// 覆盖复核入账）：会话创建把所用 agent 记为该项目的 default_agent——
/// 跟随最近一次使用、项目间互不串、没用过的项目如实无记录。写路径经
/// create_session 的 state_mutate（migrate-project-registry 5.1：core 状态库
/// 是唯一落点，本 fixture 经 `common` 的内存引擎承载）；composer 的预选反应
/// 由前端 workbench-composer 单测覆盖。
#[tokio::test]
async fn project_default_agent_follows_last_use() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;

    let mk_dir = |name: &str| {
        let dir = std::env::temp_dir().join(format!("projects-test-default-agent-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let dir_a = mk_dir("a");
    let dir_b = mk_dir("b");
    for dir in [&dir_a, &dir_b] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder().header("host", "127.0.0.1:9797")
                    .method("POST")
                    .uri("/api/projects")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "path": dir.to_string_lossy() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED, "add {dir:?}");
    }
    let id_a = project_id_after_add(&app, &dir_a.to_string_lossy()).await;
    let id_b = project_id_after_add(&app, &dir_b.to_string_lossy()).await;

    async fn create_in(
        app: &axum::Router,
        project_id: &str,
        agent: &str,
    ) -> (StatusCode, serde_json::Value) {
        let resp = app
            .clone()
            .oneshot(
                Request::builder().header("host", "127.0.0.1:9797")
                    .method("POST")
                    .uri("/api/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "project_id": project_id, "agent": agent }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let body: serde_json::Value =
            serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
        (status, body)
    }
    async fn defaults_of(app: &axum::Router, id: &str) -> Option<String> {
        let resp = app
            .clone()
            .oneshot(
                Request::builder().header("host", "127.0.0.1:9797")
                    .uri("/api/projects")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: serde_json::Value =
            serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
        body["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"].as_str() == Some(id))
            .and_then(|p| p["default_agent"].as_str())
            .map(str::to_string)
    }

    // A 用 claude 建会话 → A 记住 claude；B 未用 → 如实无记录。
    let (status, body) = create_in(&app, &id_a, "claude").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(defaults_of(&app, &id_a).await.as_deref(), Some("claude"));
    assert_eq!(defaults_of(&app, &id_b).await, None);

    // 跟随最近一次使用：A 换 codex 后记忆被覆盖。
    let (status, body) = create_in(&app, &id_a, "codex").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(defaults_of(&app, &id_a).await.as_deref(), Some("codex"));

    // 项目间互不串：B 用 claude 不影响 A。
    let (status, body) = create_in(&app, &id_b, "claude").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(defaults_of(&app, &id_b).await.as_deref(), Some("claude"));
    assert_eq!(defaults_of(&app, &id_a).await.as_deref(), Some("codex"));

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[tokio::test]
async fn projects_add_nonexistent_rejected() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": "/bogus-path-xyz" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    // add-workspace-root：范围判定先行且 fail-closed——不存在的路径无法
    // canonicalize，与确定的越界同罪、同一文案（不再单独说「不存在」）。
    assert!(
        body["error"].as_str().unwrap().contains("超出允许范围"),
        "got: {:?}",
        body
    );
}

#[tokio::test]
async fn projects_add_file_rejected() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let f = std::env::temp_dir().join("projects-test-file.txt");
    std::fs::write(&f, "x").unwrap();
    let path_str = f.to_string_lossy().to_string();

    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let _ = std::fs::remove_file(&f);
}

#[tokio::test]
async fn projects_remove_project() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let dir = std::env::temp_dir().join("projects-test-remove");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path_str = dir.to_string_lossy().to_string();

    // Add first.
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    // Remove（workbench-agent-wire-fix 2.5：按稳定 id）。
    let listed: serde_json::Value = serde_json::from_str(
        &body_string(
            app.clone()
                .oneshot(
                    Request::builder().header("host", "127.0.0.1:9797")
                        .uri("/api/projects")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .into_body(),
        )
        .await,
    )
    .unwrap();
    let id = listed["projects"][0]["id"].as_str().expect("project id");
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/projects/{id}/remove"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(body["status"], "removed");

    // List is empty.
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(body["projects"].as_array().unwrap().len(), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn projects_remove_unknown_returns_404() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects/nonexistent/remove")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn projects_add_missing_path_field() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(r#"{}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn projects_reorder_persists_user_order() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let mut dirs = Vec::new();
    let mut paths = Vec::new();
    for n in ["ro-a", "ro-b", "ro-c"] {
        let d = std::env::temp_dir().join(format!("projects-test-{n}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        dirs.push(d.clone());
        paths.push(d.to_string_lossy().to_string());
        let resp = app
            .clone()
            .oneshot(
                Request::builder().header("host", "127.0.0.1:9797")
                    .method("POST")
                    .uri("/api/projects")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "path": paths.last().unwrap() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
    }

    // Reverse via the API（按稳定 id）。
    let listed_before: Vec<(String, String)> = {
        let resp = app
            .clone()
            .oneshot(
                Request::builder().header("host", "127.0.0.1:9797")
                    .uri("/api/projects")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: serde_json::Value =
            serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
        body["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["id"].as_str().unwrap().to_string(),
                    p["path"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    let by_path: std::collections::HashMap<String, String> = listed_before
        .iter()
        .map(|(id, path)| (path.clone(), id.clone()))
        .collect();
    let reversed: Vec<String> = paths.iter().rev().map(|p| by_path[p].clone()).collect();
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects/reorder")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "ids": reversed }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let listed: Vec<String> = body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(listed, reversed);

    // Persists: a subsequent GET yields the same order.
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let listed: Vec<String> = body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(listed, reversed);

    for d in dirs {
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[tokio::test]
async fn projects_branch_returns_null_for_non_git_dir() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let d = std::env::temp_dir().join("projects-test-branch-plain");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path_str = d.to_string_lossy().to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": &path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let id = project_id_after_add(&app, &path_str).await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri(format!("/api/projects/{id}/branch"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(body["accessible"], true);
    assert!(body["branch"].is_null(), "non-git must be null: {body}");

    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test]
async fn projects_branch_detects_git_head() {
    let _env = isolated_projects().await;
    let (_router, _rx, app) = fixture().await;
    let d = std::env::temp_dir().join("projects-test-branch-git");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join(".git")).unwrap();
    std::fs::write(
        d.join(".git/HEAD"),
        "ref: refs/heads/feature/branch-cache\n",
    )
    .unwrap();
    let path_str = d.to_string_lossy().to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": &path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let id = project_id_after_add(&app, &path_str).await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri(format!("/api/projects/{id}/branch"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(body["branch"], "feature/branch-cache");
    assert_eq!(body["accessible"], true);

    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test]
async fn projects_branch_unreachable_core_answers_503_not_404() {
    // 46e7e6f：core 不可达时查无此 id ≠ 项目不存在（注册表住在 core 侧），
    // 停机窗口的 branch 读如实 503，不得对具体项目裁决 404。
    // migrate-project-registry 5.1：不可达必须由**真的不可达**的后端驱动
    // （`core_down_app` 的 state_snapshot 返回 None）。进程内 fixture 的引擎
    // 已初始化、快照可读——那不是停机窗口，会如实 404。
    let app = core_down_app();
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects/never-registered/branch")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn detail_projection_carries_the_owning_project_id() {
    let (_router, _rx, app) = fixture().await;
    let _env = isolated_projects().await;

    // 注册项目并创建从属会话，然后读详情：detail 投影必须携带归属项目的
    // 稳定 id。SPA 深链/刷新直达 `/sessions/…` 的主区项目标题绑定（读
    // detail 才设服务端焦点、summary 焦点指针滞后）与焦点处立读锚都从
    // 这个字段解析归属——wire 漏键即前端深链窗口的「未选择项目」回归。
    let project_id = temp_project_id(&app, "detail-proj").await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/sessions")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "prompt": "hello",
                        "project_id": project_id,
                        "agent": "claude",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let v: serde_json::Value = serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let key_str = v["key"].as_str().expect("key string").to_string();

    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri(format!("/api/sessions/{key_str}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(
        v["project_id"].as_str(),
        Some(project_id.as_str()),
        "session detail must carry the owning project id"
    );
}

#[tokio::test]
async fn create_session_with_project_dir_binds_to_path() {
    let (router, _rx, app) = fixture().await;
    let _env = isolated_projects().await;

    // 注册项目（新 wire 用 project_id 引用，path 只在注册时出现一次）。
    let dir = std::env::temp_dir().join("sebas-webui-bind-proj");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path_str = dir.to_string_lossy().to_string();
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": &path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let project_id = project_id_after_add(&app, &path_str).await;

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/sessions")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "prompt": "hello",
                        "project_id": project_id,
                        "agent": "claude",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_string(resp.into_body()).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let key_str = v["key"].as_str().expect("key string").to_string();

    // The newly-spawned session's mapping records the project dir (resolved
    // server-side from the project id). Web-spawned
    // keys come from `ChannelKey::web_new()` (channel "web", reference
    // "web-{nanos}-{seq}") and live as a Spawning placeholder until the
    // dispatcher promotes them — so identify by a reference starting with
    // "web-" and a status of "spawning".
    let infos = router.session_info_snapshot().await;
    let new_info = infos
        .iter()
        .find(|i| i.channel == "web" && i.key.starts_with("web-") && i.status == "spawning".into())
        .expect("new web-spawned session info present");
    assert_eq!(
        new_info.project_dir.as_deref(),
        Some(path_str.as_str()),
        "project_id must resolve to the registered directory"
    );

    // The encoded key round-trips back to the same ChannelKey web_spawn
    // produced: channel "web" + a "web-*" reference.
    let raw = urlencoding::decode(&key_str).unwrap().into_owned();
    let (channel, reference) = raw
        .split_once('\0')
        .expect("encoded key carries the channel\\0reference separator");
    assert_eq!(channel, "web", "encoded key channel; got {raw:?}");
    assert!(
        reference.starts_with("web-"),
        "encoded key should decode to a web-* reference; got {raw:?}"
    );

    // The focus pointer moved to the new session.
    let focused = router.active_session_snapshot().await;
    let focused = focused.expect("focus moved to the new session");
    assert_eq!(focused.channel.as_str(), "web");
    assert!(
        focused.reference.starts_with("web-"),
        "focused reference should match the freshly-created web key; got {:?}",
        focused.reference
    );

    // Sanity: the new key the client received is exactly the focused key,
    // just encoded. Re-encode and compare.
    let reenc = encode(&focused);
    assert_eq!(reenc, key_str);
}

#[tokio::test]
async fn create_session_with_model_threads_spawn_and_mid_session_model_switch_works() {
    let (router, mut rx, app) = fixture().await;
    let _env = isolated_projects().await;
    let project_id = temp_project_id(&app, "model").await;

    // 1) create-with-model：POST 带 model → 201，且发出的 Out::WebSpawn 携带
    //    该 model（D3：会话建立后、首 prompt 前应用）。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/sessions")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                    "prompt": "hello",
                    "model": "pro-model",
                    "agent": "opencode",
                    "project_id": project_id,
                })
                .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let v: serde_json::Value = serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let key_str = v["key"].as_str().expect("key string").to_string();

    // web_spawn 经 Out::WebSpawn 出站：断言 model 已透传。
    let out = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .expect("WebSpawn out within timeout")
        .expect("out channel open");
    match out {
        sebas_dispatch::engine::Out::WebSpawn { model, prompt, .. } => {
            assert_eq!(prompt, "hello");
            assert_eq!(model.as_deref(), Some("pro-model"));
        }
        other => panic!("expected Out::WebSpawn carrying model, got {other:?}"),
    }

    // 2) 中程切换模型：POST /api/sessions/{key}/model → 经 Out::SendAcp
    //    送达 SetModel 命令。
    // 先把映射装成 Active（web_spawn 只建 placehholder；activate 需要真实 sid）。
    let decoded = decode_web_key(&key_str);
    router
        .activate(&decoded, "route-s1".into(), Some("acp-real-1".into()), None)
        .await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{key_str}/model"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"model_id":"gemini-2.5"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp.into_body()).await;
    assert!(body.contains("\"status\":\"ok\""), "unexpected: {body}");

    let out = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .expect("SendAcp out within timeout")
        .expect("out channel open");
    match out {
        sebas_dispatch::engine::Out::SendAcp {
            session_id,
            cmd: sebas_acp::DriverCommand::SetModel { model_id, .. },
        } => {
            assert_eq!(session_id, "route-s1");
            assert_eq!(model_id, "gemini-2.5");
        }
        other => panic!("expected Out::SendAcp SetModel, got {other:?}"),
    }
}

/// （add-agent-mode-selection）创建带 mode → `Out::WebSpawn` 透传；
/// 未知 mode 创建与切换都 400；中途切换经 `Out::SendAcp SetMode` 送达。
#[tokio::test]
async fn create_session_with_mode_threads_spawn_and_mid_session_mode_switch_works() {
    let (router, mut rx, app) = fixture().await;
    let _env = isolated_projects().await;
    let project_id = temp_project_id(&app, "mode").await;

    // 1) create-with-mode：POST 带 mode=allow → 201，Out::WebSpawn 携带该
    //    mode（desired 记入映射；argv 映射在 dispatch 侧）。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/sessions")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                    "prompt": "hello",
                    "agent": "opencode",
                    "mode": "allow",
                    "project_id": project_id,
                })
                .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let v: serde_json::Value = serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let key_str = v["key"].as_str().expect("key string").to_string();

    let out = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .expect("WebSpawn out within timeout")
        .expect("out channel open");
    match out {
        sebas_dispatch::engine::Out::WebSpawn { prompt, mode, .. } => {
            assert_eq!(prompt, "hello");
            assert_eq!(mode.as_deref(), Some("allow"));
        }
        other => panic!("expected Out::WebSpawn, got {other:?}"),
    }

    // 2) 中途切换：POST /api/sessions/{key}/mode {"mode":"edit"} → 200，且
    //    Out::SendAcp SetMode 送达（进程内后端路径）。
    // 先把映射装成 Active（web_spawn 只建 placeholder；activate 需要真实 sid）。
    let decoded = decode_web_key(&key_str);
    router
        .activate(&decoded, "route-s1".into(), Some("acp-real-1".into()), None)
        .await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{key_str}/mode"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"mode":"edit"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let out = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .expect("SendAcp out within timeout")
        .expect("out channel open");
    match out {
        sebas_dispatch::engine::Out::SendAcp {
            cmd: sebas_acp::DriverCommand::SetMode { mode, .. },
            ..
        } => {
            assert_eq!(mode, "edit");
        }
        other => panic!("expected Out::SendAcp SetMode, got {other:?}"),
    }
    let _ = router;

    // 3) 未知 mode：创建 400（词汇校验，不静默降级）。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/sessions")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                    "prompt": "x",
                    "agent": "opencode",
                    "mode": "plan",
                    "project_id": project_id,
                })
                .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // 4) 未知 mode：切换同样 400。
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/sessions/{key_str}/mode"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"mode":"plan"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

/// （session-parallel-liveness-and-unread-polish 3.2，design D5b）创建不带
/// mode：会话的 desired_mode 存储即控制面缺省词 ask——后续任何读取（列表/
/// 详情/composer 绑定）一律读回 "ask"，无 null、无空态（spec 场景
/// 「unset mode is stored and rendered as Ask」）。落词点在映射层
/// （`Mapping::spawning_with` 的 `unwrap_or_else(ask_mode)`）；spawn 请求
/// 维度（Out::WebSpawn.mode）保持 Option，None 不带 argv flag = CLI 默认，
/// 与 ask 语义等价（design D5b），这里不断言该实现维度。
#[tokio::test]
async fn create_session_without_mode_reads_back_the_ask_default() {
    let (_router, _rx, app) = fixture().await;
    let _env = isolated_projects().await;
    let project_id = temp_project_id(&app, "ask").await;

    // POST 不带 mode → 201。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/sessions")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::json!({
                    "prompt": "hello",
                    "agent": "opencode",
                    "project_id": project_id,
                })
                .to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let v: serde_json::Value = serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let key_str = v["key"].as_str().expect("key string").to_string();

    // 详情读回 "ask"。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("GET")
                .uri(format!("/api/sessions/{key_str}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let d: serde_json::Value = serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(
        d["desired_mode"], "ask",
        "detail must read back the ask default, got: {d}"
    );

    // 列表行同读数。
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("GET")
                .uri("/api/sessions")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let l: serde_json::Value = serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let row = l["recent_sessions"]
        .as_array()
        .expect("recent_sessions array")
        .iter()
        .find(|r| r["encoded_key"] == key_str)
        .expect("created session must be listed");
    assert_eq!(
        row["desired_mode"], "ask",
        "row must read back the ask default, got: {row}"
    );
}

// ---- Concurrency across projects (task 6.1) and remove-project semantics (task 6.2) ----

/// Decode an encoded web session key back to its `ChannelKey`. Encoded keys
/// carry the `channel\0reference` separator; web keys are channel "web" with
/// a "web-*" reference.
fn decode_web_key(encoded: &str) -> ChannelKey {
    let raw = urlencoding::decode(encoded).unwrap().into_owned();
    let (channel, reference) = raw
        .split_once('\0')
        .expect("encoded key carries the channel\\0reference separator");
    assert_eq!(channel, "web", "expected a web-* channel; got {channel:?}");
    assert!(
        reference.starts_with("web-"),
        "expected a web-* reference; got {reference:?}"
    );
    ChannelKey::new("web", reference.to_string())
}

/// Canonical absolute path of a temp project dir. The registry canonicalizes
/// on add/remove, so assertions must compare against the same form.
fn canonical_path_str(dir: &tempfile::TempDir) -> String {
    std::fs::canonicalize(dir.path())
        .expect("canonicalize temp dir")
        .to_string_lossy()
        .into_owned()
}

/// POST a JSON document; the content-type header feeds axum's Json extractor.
async fn post_json(
    app: &axum::Router,
    uri: &str,
    body: serde_json::Value,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

/// GET a JSON endpoint as (status, parsed body).
async fn get_json(app: &axum::Router, uri: &str) -> (StatusCode, serde_json::Value) {
    let resp = app
        .clone()
        .oneshot(Request::builder().header("host", "127.0.0.1:9797").uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    (status, body)
}

/// Spawn a session over HTTP bound to `project_dir`, promote its Spawning
/// placeholder to Active (standing in for the dispatcher's spawn ack), then
/// drive it: one user prompt turn through the composer endpoint plus one
/// agent content turn through the router's ACP event seam. Returns the
/// encoded key and the decoded key.
async fn spawn_and_drive_project_session(
    app: &axum::Router,
    router: &DispatchHandle,
    prompt: &str,
    project_dir: &str,
    acp_session_id: &str,
    content: &str,
) -> (String, ChannelKey) {
    // 新 wire（workbench-agent-wire-fix 2.5）：注册项目拿稳定 id，会话以
    // project_id 引用；服务端解析回 path 记入 mapping。
    let post = post_json(
        app,
        "/api/projects",
        serde_json::json!({ "path": project_dir }),
    )
    .await;
    assert!(
        post.status() == StatusCode::CREATED || post.status() == StatusCode::CONFLICT,
        "project register must be 201 (or 409 when the test pre-registered it)"
    );
    let resp = post_json(
        app,
        "/api/sessions",
        serde_json::json!({
            "prompt": prompt,
            "project_id": projects::project_id_for(project_dir),
            "agent": "claude",
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED, "spawn must return 201");
    let encoded: String = {
        let v: serde_json::Value =
            serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
        v["key"]
            .as_str()
            .expect("encoded key in spawn response")
            .to_string()
    };
    let key = decode_web_key(&encoded);

    router
        .activate(&key, acp_session_id.to_string(), None, None)
        .await;

    // The prompt lands in the transcript as a prompt-kind entry and now
    // travels the detail payload too (workbench-conversation-view 1.1:
    // the kind == "prompt" filter is gone).
    let resp = post_json(
        app,
        &format!("/api/sessions/{encoded}/message"),
        serde_json::json!({ "message": prompt }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK, "message must return 200");

    // The agent content turn is the block the detail view actually renders.
    router
        .apply_event(
            acp_session_id,
            &DriverEvent::TextDelta {
                session_id: acp_session_id.to_string(),
                delta: content.to_string(),
            },
        )
        .await;

    (encoded, key)
}

/// Assert the `after` detail carries the same stable state as `before`:
/// conversation entries byte-for-byte plus identity/status fields.
/// `last_active` is a wall-clock relative string, so it is deliberately
/// excluded; content immutability is covered by the turn-count comparison
/// at the call site.
fn assert_detail_untouched(before: &serde_json::Value, after: &serde_json::Value) {
    let entries_before = serde_json::to_string(&before["entries"]).unwrap();
    let entries_after = serde_json::to_string(&after["entries"]).unwrap();
    assert_eq!(
        entries_before, entries_after,
        "detail conversation entries must be byte-for-byte unchanged"
    );
    for field in [
        "channel",
        "reference",
        "session_id",
        "status",
        "status_slug",
        "encoded_key",
    ] {
        assert_eq!(
            before[field], after[field],
            "detail field {field:?} must be unchanged"
        );
    }
}

/// Task 6.1: sessions in different projects run simultaneously. Drive
/// project A, switch to B (spawning B moves the focus pointer), drive B,
/// then assert both rows are active under their own project_dir and A's
/// transcript, mapping and rendered detail are untouched.
#[tokio::test]
async fn concurrent_project_sessions_run_simultaneously_and_leave_a_untouched() {
    let _env = isolated_projects().await;
    let (router, _rx, app) = fixture().await;
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let path_a = canonical_path_str(&dir_a);
    let path_b = canonical_path_str(&dir_b);

    // Drive project A end-to-end.
    let (encoded_a, key_a) = spawn_and_drive_project_session(
        &app,
        &router,
        "work on A",
        &path_a,
        "acp-proj-a",
        "A-content-1",
    )
    .await;

    // Baseline of A before B exists: rendered detail, transcript, mapping.
    let (status, detail_before) = get_json(&app, &format!("/api/sessions/{encoded_a}")).await;
    assert_eq!(status, StatusCode::OK);
    // workbench-conversation-view 1.1：两侧条目同序透出——prompt 在前、
    // agent 输出在后。
    let entries = detail_before["entries"].as_array().expect("entries array");
    assert_eq!(
        entries.len(),
        2,
        "prompt + content entries: {detail_before}"
    );
    assert_eq!(entries[0]["kind"], "prompt");
    assert_eq!(entries[0]["content"], "work on A");
    assert_eq!(entries[1]["kind"], "content");
    assert_eq!(entries[1]["content"], "A-content-1");
    // 退役字段绝不回流（workbench-conversation-view 1.2）。
    assert!(detail_before.get("body").is_none());
    assert!(detail_before.get("user_prompt").is_none());
    let turns_before = router.session_turns(&key_a, 0).await.unwrap();
    assert_eq!(turns_before.len(), 2, "prompt + content in A's transcript");
    let info_before = router
        .session_info_snapshot()
        .await
        .into_iter()
        .find(|i| i.channel == key_a.channel.as_str() && i.key == key_a.reference)
        .expect("A mapping present");

    // Switch to project B and drive it.
    let (encoded_b, key_b) = spawn_and_drive_project_session(
        &app,
        &router,
        "work on B",
        &path_b,
        "acp-proj-b",
        "B-content-1",
    )
    .await;
    let focused = router
        .active_session_snapshot()
        .await
        .expect("focus pointer set");
    assert_eq!(
        focused, key_b,
        "spawning B must move the focus pointer to B"
    );

    // Both sessions list as active under their own project_dir. The row's
    // project_dir is the grouping key the workbench groups projects by.
    let (_, list) = get_json(&app, "/api/sessions").await;
    let rows = list["recent_sessions"].as_array().expect("session rows");
    let row_for = |encoded: &str| {
        rows.iter()
            .find(|r| r["encoded_key"] == encoded)
            .unwrap_or_else(|| panic!("session {encoded} missing from list: {list}"))
    };
    let row_a = row_for(&encoded_a);
    let row_b = row_for(&encoded_b);
    assert_eq!(row_a["status"], "active");
    assert_eq!(row_b["status"], "active");
    assert_eq!(
        row_a["project_id"].as_str(),
        Some(projects::project_id_for(&path_a).as_str())
    );
    assert_eq!(
        row_b["project_id"].as_str(),
        Some(projects::project_id_for(&path_b).as_str())
    );

    // A is untouched while B ran: same turns, same mapping (project_dir and
    // last_active_unix included), same rendered detail.
    let turns_after = router.session_turns(&key_a, 0).await.unwrap();
    assert_eq!(
        turns_before, turns_after,
        "A's transcript must not change while B is driven"
    );
    let info_after = router
        .session_info_snapshot()
        .await
        .into_iter()
        .find(|i| i.channel == key_a.channel.as_str() && i.key == key_a.reference)
        .expect("A mapping still present");
    assert_eq!(info_before, info_after, "A's mapping must be untouched");
    let (_, detail_after) = get_json(&app, &format!("/api/sessions/{encoded_a}")).await;
    assert_detail_untouched(&detail_before, &detail_after);
}

/// fix-webui-streaming-liveness 3.1：`GET /api/summary` 的聚焦会话 payload
/// 只带会话元信息、**不含** transcript（`entries` 键移除，D3 拆分）；正文
/// 一律走 detail 游标路径——同一会话的 detail 仍返回完整条目序列。
#[tokio::test]
async fn summary_focused_session_carries_metadata_without_transcript() {
    let _env = isolated_projects().await;
    let (router, _rx, app) = fixture().await;
    let dir = tempfile::tempdir().unwrap();
    let path = canonical_path_str(&dir);

    let (encoded, _key) = spawn_and_drive_project_session(
        &app,
        &router,
        "summary sync",
        &path,
        "acp-summary-sync",
        "S-content-1",
    )
    .await;

    let (_, detail) = get_json(&app, &format!("/api/sessions/{encoded}")).await;
    // 读 detail 已把焦点设到该会话（display pointer）。
    let (status, summary) = get_json(&app, "/api/summary").await;
    assert_eq!(status, StatusCode::OK);
    let focused = summary["active_session"]
        .as_object()
        .expect("focused payload");
    assert_eq!(
        focused["encoded_key"].as_str(),
        Some(encoded.as_str()),
        "summary must describe the focused session: {summary}"
    );
    assert!(
        focused.get("body").is_none() && focused.get("user_prompt").is_none(),
        "retired fields must not reappear on the summary payload"
    );
    assert!(
        focused.get("entries").is_none(),
        "summary must NOT embed the focused transcript (D3 split): {focused:?}"
    );
    // 元信息仍在（会话头/状态/待生效栈/段计数的数据源）。
    assert!(focused.get("status_slug").is_some());
    assert!(focused.get("pending").is_some());
    assert!(focused.get("msg_count").is_some());
    // summary 顶层形状不变（键仍在），整个响应保持 KB 级（不含条目即不再随
    // transcript 体积线性膨胀）。
    assert!(summary.get("active_session_key").is_some());
    assert!(summary.get("recent_sessions").is_some());
    assert!(
        summary.to_string().len() < 64 * 1024,
        "summary response must stay kilobyte-scale, got {} bytes",
        summary.to_string().len()
    );
    // 正文走 detail 路径：条目序列完整（prompt + content）。
    let detail_entries = detail["entries"].as_array().expect("detail entries");
    assert!(detail_entries.len() >= 2, "prompt + content present");
    assert_eq!(detail_entries[0]["kind"], "prompt");
    assert_eq!(detail_entries[0]["content"], "summary sync");
}

/// Task 6.2: removing a project leaves its sessions running and reachable.
/// The registry drops the entry, but the session keeps resolving with its
/// transcript intact, and the list still groups it under the origin path —
/// that is how the operator is told where the session moved.
#[tokio::test]
async fn removing_project_keeps_its_session_running_and_reachable() {
    let _env = isolated_projects().await;
    let (router, _rx, app) = fixture().await;
    let dir = tempfile::tempdir().unwrap();
    let path = canonical_path_str(&dir);

    // Register the project, then put a live, driven session inside it.
    let resp = post_json(&app, "/api/projects", serde_json::json!({ "path": &path })).await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let added: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(
        added["path"].as_str(),
        Some(path.as_str()),
        "registry stores the canonical path"
    );

    let (encoded, key) = spawn_and_drive_project_session(
        &app,
        &router,
        "project work",
        &path,
        "acp-proj-p",
        "P-content-1",
    )
    .await;
    let (_, detail_before) = get_json(&app, &format!("/api/sessions/{encoded}")).await;
    let turns_before = router.session_turns(&key, 0).await.unwrap();
    assert_eq!(
        turns_before.len(),
        2,
        "live session carries prompt + content"
    );

    // rail-declutter-unread D5（废除「迁移 Inbox 继续运行」）：项目下仍有
    // 非归档会话时移除被**拒绝**（typed rejection，带会话数），项目留在
    // 注册表里，会话原样存活——「存活会话留在原项目下」由阻止达成，而非
    // 移除后迁移。
    let project_id = projects::project_id_for(&path);
    let resp = post_json(
        &app,
        &format!("/api/projects/{project_id}/remove"),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let rejection: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(rejection["code"], "project_has_live_sessions");
    assert_eq!(
        rejection["session_count"].as_u64().filter(|&n| n >= 1),
        Some(1),
        "rejection names the live session count: {rejection}"
    );

    // The project stays registered.
    let (_, projects) = get_json(&app, "/api/projects").await;
    assert_eq!(
        projects["projects"].as_array().unwrap().len(),
        1,
        "blocked removal leaves the project registered"
    );

    // The session still resolves: same detail, same transcript.
    let (status, detail_after) = get_json(&app, &format!("/api/sessions/{encoded}")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "session must still resolve after the blocked removal"
    );
    assert_detail_untouched(&detail_before, &detail_after);
    let turns_after = router.session_turns(&key, 0).await.unwrap();
    assert_eq!(
        turns_before, turns_after,
        "transcript must survive the blocked removal"
    );

    // The list still shows the session under its project.
    let (_, list) = get_json(&app, "/api/sessions").await;
    let rows = list["recent_sessions"].as_array().unwrap();
    let row = rows
        .iter()
        .find(|r| r["encoded_key"] == encoded)
        .expect("session still listed after the blocked removal");
    assert_eq!(row["status"], "active");
    assert_eq!(
        row["project_id"].as_str(),
        Some(projects::project_id_for(&path).as_str())
    );

    // The board stays reachable (in-process backend) and still counts the
    // session: the three fixture sessions plus this one.
    let (_, summary) = get_json(&app, "/api/summary").await;
    assert_eq!(summary["reachability"]["ok"], true);
    assert_eq!(summary["total_sessions"], 4);
}

/// decouple-feishu-channel task 5.1: web 与 feishu 会话在中立 `ChannelKey`
/// 下平级——同一快照可见、同一列表渲染，互不串扰（无跨通道 key 冲突），
/// wire 上只有 `channel`/`reference`，没有飞书形状字段。
#[tokio::test]
async fn web_and_feishu_sessions_are_peers_in_one_snapshot() {
    let map = SessionMap::new();
    let web_key = ChannelKey::new("web", "web-1000");
    let feishu_key = ChannelKey::feishu("oc_peer", Some("om_t"));
    map.insert(web_key.clone(), Mapping::active("s-web"))
        .await
        .unwrap();
    map.insert(feishu_key.clone(), Mapping::spawning())
        .await
        .unwrap();

    let (router, _rx) = DispatchHandle::new(map);
    let backend: Arc<dyn sebas_webui::SessionBackend> = Arc::new(
        sebas_webui::session_backend::InProcessBackend::new(router.clone()),
    );
    let app = build_router(backend, RouterInfo::default(), CardConfig::default());

    let (status, list) = get_json(&app, "/api/sessions").await;
    assert_eq!(status, StatusCode::OK);
    let rows = list["recent_sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "both channels' sessions listed");

    let web_row = rows
        .iter()
        .find(|r| r["channel"] == "web")
        .expect("web session listed");
    let feishu_row = rows
        .iter()
        .find(|r| r["channel"] == "feishu")
        .expect("feishu session listed");
    assert_eq!(web_row["reference"], "web-1000");
    assert_eq!(feishu_row["reference"], "oc_peer\u{0}om_t");
    // Neutral wire shape: no feishu id fields leak onto the wire.
    assert!(web_row.get("chat_id").is_none());
    assert!(web_row.get("thread_id").is_none());

    // URL keys round-trip per channel without collision.
    assert_ne!(web_row["encoded_key"], feishu_row["encoded_key"]);

    // Focused snapshot includes both channels too.
    let (_, summary) = get_json(&app, "/api/summary").await;
    assert_eq!(summary["total_sessions"], 2);
}

// ---- harden-core-channel-deployment 4.2 / migrate-project-registry 5.1:
// ---- honest project-surface degradation (no file fallback, no degraded 201) ----

/// A SessionBackend whose state store always fails and whose reachability
/// reports a cause — simulates the detached webui with the core down.
struct CoreDownBackend;

#[async_trait::async_trait]
impl sebas_webui::session_backend::SessionBackend for CoreDownBackend {
    async fn snapshot(&self) -> Vec<sebas_dispatch::SessionInfo> {
        Vec::new()
    }
    async fn focused(&self) -> Option<ChannelKey> {
        None
    }
    async fn set_focus(&self, _key: Option<ChannelKey>) {}
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<sebas_dispatch::SessionEvent> {
        tokio::sync::broadcast::channel(1).0.subscribe()
    }
    async fn spawn(
        &self,
        _prompt: String,
        _project_dir: Option<String>,
    ) -> Result<ChannelKey, sebas_webui::session_backend::SessionRejection> {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "socket absent".into(),
            },
        )
    }
    async fn message(
        &self,
        _key: ChannelKey,
        _message: String,
    ) -> Result<(), sebas_webui::session_backend::SessionRejection> {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "socket absent".into(),
            },
        )
    }
    async fn close(
        &self,
        _key: ChannelKey,
    ) -> Result<
        sebas_webui::session_backend::CloseReport,
        sebas_webui::session_backend::SessionRejection,
    > {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "socket absent".into(),
            },
        )
    }
    // workbench-interaction-polish 1.2：cancel 走通道请求——core 不可达时
    // 真实 CoreChannelBackend 报 Unavailable，503 语义与 message/close 同源。
    async fn cancel(
        &self,
        _key: ChannelKey,
    ) -> Result<(), sebas_webui::session_backend::SessionRejection> {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "socket absent".into(),
            },
        )
    }
    async fn turns(
        &self,
        _key: ChannelKey,
        _from: u64,
    ) -> Result<Vec<sebas_dispatch::TurnEntry>, sebas_webui::session_backend::SessionRejection>
    {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "socket absent".into(),
            },
        )
    }
    async fn reachability(&self) -> sebas_webui::session_backend::Reachability {
        sebas_webui::session_backend::Reachability::Disconnected {
            cause: "socket absent".into(),
        }
    }
}

fn core_down_app() -> axum::Router {
    let backend: Arc<dyn sebas_webui::SessionBackend> = Arc::new(CoreDownBackend);
    projects_app(backend)
}

/// 注册面用例专用：workspace root 钉到系统临时目录（add-workspace-root：
/// 本机注册必须落在根内——本文件的注册路径全部位于临时目录下）。
fn projects_app(backend: Arc<dyn sebas_webui::SessionBackend>) -> axum::Router {
    sebas_webui::build_router_with(
        backend,
        RouterInfo::default(),
        CardConfig::default(),
        sebas_webui::WebUiOptions {
            workspace_root: std::env::temp_dir(),
            ..Default::default()
        },
    )
}

// ---- cover-core-channel-test-gaps A1.1: reachability kind discriminator ----

/// A SessionBackend reporting one fixed reachability value — drives the
/// `/api/summary` `reachability.kind` coverage across all three unreachable
/// variants (design D1: the frontend keys its banner wording off `kind`).
struct FixedReachabilityBackend(sebas_webui::session_backend::Reachability);

#[async_trait::async_trait]
impl sebas_webui::session_backend::SessionBackend for FixedReachabilityBackend {
    async fn snapshot(&self) -> Vec<sebas_dispatch::SessionInfo> {
        Vec::new()
    }
    async fn focused(&self) -> Option<ChannelKey> {
        None
    }
    async fn set_focus(&self, _key: Option<ChannelKey>) {}
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<sebas_dispatch::SessionEvent> {
        tokio::sync::broadcast::channel(1).0.subscribe()
    }
    async fn spawn(
        &self,
        _prompt: String,
        _project_dir: Option<String>,
    ) -> Result<ChannelKey, sebas_webui::session_backend::SessionRejection> {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "unreachable".into(),
            },
        )
    }
    async fn message(
        &self,
        _key: ChannelKey,
        _message: String,
    ) -> Result<(), sebas_webui::session_backend::SessionRejection> {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "unreachable".into(),
            },
        )
    }
    async fn close(
        &self,
        _key: ChannelKey,
    ) -> Result<
        sebas_webui::session_backend::CloseReport,
        sebas_webui::session_backend::SessionRejection,
    > {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "unreachable".into(),
            },
        )
    }
    async fn turns(
        &self,
        _key: ChannelKey,
        _from: u64,
    ) -> Result<Vec<sebas_dispatch::TurnEntry>, sebas_webui::session_backend::SessionRejection>
    {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "unreachable".into(),
            },
        )
    }
    async fn reachability(&self) -> sebas_webui::session_backend::Reachability {
        self.0.clone()
    }
}

/// A1.1 验收：`/api/summary.reachability` 对三类不可达输出各自 snake_case
/// `kind`（startup_failed | auth_rejected | disconnected）+ 原样 cause；
/// reachable 分支不带 kind。
#[tokio::test]
async fn summary_reachability_kind_covers_three_unreachable_variants() {
    use sebas_webui::session_backend::Reachability;
    let cases = [
        (
            Reachability::StartupFailed {
                cause: "core startup failed: bad config".into(),
            },
            "startup_failed",
        ),
        (
            Reachability::AuthRejected {
                cause: "core rejected channel handshake".into(),
            },
            "auth_rejected",
        ),
        (
            Reachability::Disconnected {
                cause: "connection dropped".into(),
            },
            "disconnected",
        ),
    ];
    for (reachability, kind) in cases {
        let backend: Arc<dyn sebas_webui::SessionBackend> =
            Arc::new(FixedReachabilityBackend(reachability));
        let app = build_router(backend, RouterInfo::default(), CardConfig::default());
        let (status, summary) = get_json(&app, "/api/summary").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(summary["reachability"]["ok"], false);
        assert_eq!(summary["reachability"]["kind"], kind, "summary: {summary}");
        assert!(
            summary["reachability"]["cause"].is_string(),
            "unreachable branches keep the verbatim cause: {summary}"
        );
    }

    // Reachable: ok=true without kind/cause (wire shape unchanged).
    let backend: Arc<dyn sebas_webui::SessionBackend> =
        Arc::new(FixedReachabilityBackend(Reachability::Reachable));
    let app = build_router(backend, RouterInfo::default(), CardConfig::default());
    let (_, summary) = get_json(&app, "/api/summary").await;
    assert_eq!(summary["reachability"]["ok"], true);
    assert!(summary["reachability"].get("kind").is_none());
}

/// A SessionBackend whose state store always succeeds — the "core healthy"
/// control for the degraded-marker contract.
struct StateStoreOkBackend;

#[async_trait::async_trait]
impl sebas_webui::session_backend::SessionBackend for StateStoreOkBackend {
    async fn snapshot(&self) -> Vec<sebas_dispatch::SessionInfo> {
        Vec::new()
    }
    async fn focused(&self) -> Option<ChannelKey> {
        None
    }
    async fn set_focus(&self, _key: Option<ChannelKey>) {}
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<sebas_dispatch::SessionEvent> {
        tokio::sync::broadcast::channel(1).0.subscribe()
    }
    async fn spawn(
        &self,
        _prompt: String,
        _project_dir: Option<String>,
    ) -> Result<ChannelKey, sebas_webui::session_backend::SessionRejection> {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "no sessions".into(),
            },
        )
    }
    async fn message(
        &self,
        _key: ChannelKey,
        _message: String,
    ) -> Result<(), sebas_webui::session_backend::SessionRejection> {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "no sessions".into(),
            },
        )
    }
    async fn close(
        &self,
        _key: ChannelKey,
    ) -> Result<
        sebas_webui::session_backend::CloseReport,
        sebas_webui::session_backend::SessionRejection,
    > {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "no sessions".into(),
            },
        )
    }
    async fn turns(
        &self,
        _key: ChannelKey,
        _from: u64,
    ) -> Result<Vec<sebas_dispatch::TurnEntry>, sebas_webui::session_backend::SessionRejection>
    {
        Err(
            sebas_webui::session_backend::SessionRejection::Unavailable {
                cause: "no sessions".into(),
            },
        )
    }
    async fn reachability(&self) -> sebas_webui::session_backend::Reachability {
        sebas_webui::session_backend::Reachability::Reachable
    }
    /// 状态库可用形态：与 `InProcessBackend` 同源，经全局引擎读写 projects
    /// 域（`common::init()` 装入的内存引擎），使「健康 store 的注册往返」
    /// 走真实路径而非桩。
    async fn state_snapshot(&self, domain: &str) -> Option<serde_json::Value> {
        let engine = sebas_dispatch::state_store::engine()?;
        match domain {
            "projects" => {
                let projects = engine.load_projects().await.ok()?;
                Some(serde_json::json!({ "projects": projects }))
            }
            _ => None,
        }
    }
    async fn state_mutate(&self, domain: &str, payload: serde_json::Value) -> Result<(), String> {
        let engine = sebas_dispatch::state_store::engine()
            .ok_or_else(|| "state store 未初始化".to_string())?;
        match domain {
            "projects" => sebas_dispatch::state_store::project_mutation(engine, &payload).await,
            other => Err(format!("unknown domain: {other}")),
        }
    }
}

/// 核心不可达时注册项目：**拒绝**（503 + 如实 cause），绝不 201 + `degraded`
/// 标记、绝不落文件替代（migrate-project-registry 5.1 删除了文件回退）。
///
/// 用 `FakeBackend` 摆出停机窗口的形状：projects 域读得到（空表）、写被拒、
/// 可达性报不可达——这样既断言「注册被拒且 cause 点名不可用」，又能读列表
/// 证明被拒的注册没有在任何地方留下项目。
#[tokio::test]
async fn projects_add_refused_when_core_unreachable() {
    let fake = sebas_webui::session_backend::FakeBackend::new();
    fake.set_state_domain("projects", Some(serde_json::json!({ "projects": [] })));
    fake.set_state_mutate_ok(false);
    fake.set_reachable(false, "socket absent");
    let backend: Arc<dyn sebas_webui::SessionBackend> = Arc::new(fake);
    let app = projects_app(backend);
    let dir = std::env::temp_dir().join("projects-test-refused-add");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path_str = dir.to_string_lossy().to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "store 不可达时注册必须被拒，绝不 201"
    );
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let error = body["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("状态库不可达"),
        "cause 必须点名项目面不可用: {body}"
    );
    assert!(
        error.contains("socket absent"),
        "cause 必须如实透传不可达原因: {body}"
    );
    assert!(
        body.get("degraded").is_none(),
        "旧 degraded 标记已按设计删除，不得回流: {body}"
    );

    // 被拒的注册没有留下任何项目（无文件回退）：列表仍为空。
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert!(
        body["projects"].as_array().unwrap().is_empty(),
        "被拒的注册不得出现在列表: {body}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// migrate-project-registry 5.1：**变更入口**同样诚实——移除与重排读不到状态
/// 库时报 503 + cause，绝不把「读不到」当成「项目不存在」（404）或「列表为
/// 空」。重排尤其危险：照空列表写回等于抹掉注册表。
#[tokio::test]
async fn projects_mutations_answer_503_when_store_unreachable() {
    let fake = std::sync::Arc::new(sebas_webui::session_backend::FakeBackend::new());
    // 域缺省 = state_snapshot 对该域返回 None（真源不可达），mutate 也被拒。
    fake.set_state_mutate_ok(false);
    let backend: Arc<dyn sebas_webui::SessionBackend> = fake.clone();
    let app = projects_app(backend);

    // 移除：503（不是 404「project not found」）。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects/proj-doesnotmatter/remove")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "store 不可达时移除必须 503，不得报 404"
    );
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("状态库不可达"),
        "cause 必须点名不可用: {body}"
    );

    // 重排：503，且**没有**把空表写回去（写通道也被拒）。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects/reorder")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "ids": ["proj-a"] }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "store 不可达时重排必须 503"
    );
    // 域仍不可读——没有被「读不到 → 空表 → save」的路子污染。
    assert!(
        sebas_webui::SessionBackend::state_snapshot(&*fake, "projects")
            .await
            .is_none(),
        "被拒的重排不得在不可达期间写入任何东西"
    );
}

/// migrate-project-registry 5.2：状态库恢复后，同一个 backend 的下一次请求
/// **重新读库**并清除 unavailable——降级态不粘滞、不缓存（没有「曾经不可达
/// 就一直不可达」的粘性，也没有拿旧的空列表冒充现状）。
#[tokio::test]
async fn projects_unavailable_clears_when_store_comes_back() {
    let fake = std::sync::Arc::new(sebas_webui::session_backend::FakeBackend::new());
    // 停机窗口：域读不到 → 503 + cause。
    fake.set_state_domain("projects", None);
    let backend: Arc<dyn sebas_webui::SessionBackend> = fake.clone();
    let app = projects_app(backend);

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("状态库不可达"),
        "unavailable 必须给出 cause: {body}"
    );

    // store 回来（库里有项目）：同一个 app 的下一次请求必须重新读库。
    fake.set_state_domain(
        "projects",
        Some(serde_json::json!({ "projects": [{
            "id": "proj-recovered0001",
            "path": "/tmp/recovered",
            "name": "recovered",
            "branch_at": 0,
            "added_at": 1,
            "sort_order": 0,
            "node_id": "local",
        }]})),
    );
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "恢复后必须重新读库并清除 unavailable"
    );
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);
    assert_eq!(body["projects"][0]["path"], "/tmp/recovered");
}

/// 核心正常（状态库可用）时注册项目：普通 201、无 degraded 标记，且注册
/// 真的落进状态库（列表可见）。
#[tokio::test]
async fn projects_add_status_store_path_has_no_degraded_marker() {
    let _env = isolated_projects().await;
    let backend: Arc<dyn sebas_webui::SessionBackend> = Arc::new(StateStoreOkBackend);
    let app = projects_app(backend);
    let dir = std::env::temp_dir().join("projects-test-no-degraded");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path_str = dir.to_string_lossy().to_string();

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert!(
        body.get("degraded").is_none(),
        "status-store path must not carry a degraded marker: {body}"
    );
    assert_eq!(body["path"].as_str(), Some(path_str.as_str()));

    // 健康路径的写入真的落库：列表读回同一条。
    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/projects")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(
        body["projects"].as_array().unwrap().len(),
        1,
        "健康 store 的注册必须落库: {body}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// ── workbench-turn-queue 5.1 / 6.1 / 6.2 ───────────────────────────────────

async fn tq_post_empty(app: &axum::Router, uri: &str) -> (StatusCode, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(uri.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    (status, body_string(resp.into_body()).await)
}

async fn tq_post_json(app: &axum::Router, uri: &str, json: &str) -> (StatusCode, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(uri.to_string())
                .header("content-type", "application/json")
                .body(Body::from(json.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    (status, body_string(resp.into_body()).await)
}

async fn tq_get(app: &axum::Router, uri: &str) -> (StatusCode, serde_json::Value) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri(uri.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let text = body_string(resp.into_body()).await;
    let v = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    (status, v)
}

/// 把 s1 推到 WORKING（seed → TextDelta），随后的 web 提交必然入队。
async fn make_working(router: &DispatchHandle) {
    router.seed_card("s1".into(), "run".into()).await;
    router
        .dispatch_acp_event(DriverEvent::TextDelta {
            session_id: "s1".into(),
            delta: "streaming...".into(),
        })
        .await;
}

/// 6.1：会话 payload（detail + summary 聚焦会话）按投递序携带 pending
///（id/文本/位置/处置/优先）。
#[tokio::test]
async fn session_payloads_carry_pending_submissions_in_delivery_order() {
    let (router, _rx, app) = fixture().await;
    let k4 = key("d");
    router.map.begin_spawn(k4.clone()).await.unwrap();
    let _ = router
        .map
        .route_text(k4.clone(), "staged one".into())
        .await
        .unwrap();
    let _ = router
        .map
        .route_text(k4.clone(), "staged two".into())
        .await
        .unwrap();
    let _ = router
        .map
        .enqueue_turn(
            &k4,
            sebas_dispatch::QueuedTurn::new("turn behind", None, true),
        )
        .await;

    // GET detail（同时聚焦）→ payload.pending 三条、投递序、字段齐全。
    let encoded = encode(&k4);
    let (status, detail) = tq_get(&app, &format!("/api/sessions/{encoded}")).await;
    assert_eq!(status, StatusCode::OK);
    let pending = detail["pending"].as_array().expect("pending array");
    assert_eq!(pending.len(), 3);
    assert_eq!(pending[0]["text"], "staged one");
    assert_eq!(pending[0]["disposition"], "staging");
    assert_eq!(pending[0]["position"], 0);
    assert!(pending[0]["id"].is_u64());
    assert_eq!(pending[2]["text"], "turn behind");
    assert_eq!(pending[2]["disposition"], "turn");
    assert_eq!(pending[2]["priority"], true);

    // summary 的聚焦会话同样携带（6.1）。
    let (_, summary) = tq_get(&app, "/api/summary").await;
    let active = summary["active_session"]
        .as_object()
        .expect("focused session");
    let pending = active["pending"].as_array().expect("pending array");
    assert_eq!(pending.len(), 3);
    assert_eq!(pending[1]["text"], "staged two");
}

/// fix-pending-queue-liveness 2.3：detail / 行载荷按引擎事实携带
/// `turn_engaged`（WORKING ∨ 泊车 ∨ spawn 窗口），且只在 `true` 时上 wire
/// ——键缺省 = 前端回退 `status_slug === 'working'` 判定（旧 core 组合）。
#[tokio::test]
async fn session_payloads_carry_turn_engaged_fact() {
    let (router, _rx, app) = fixture().await;

    // spawn 窗口（s3 = Spawning 占位）→ true；行载荷同样携带。
    let encoded_spawning = encode(&key("c"));
    let (status, detail) = tq_get(&app, &format!("/api/sessions/{encoded_spawning}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["turn_engaged"], true, "spawn window is engaged");
    let (_, list) = tq_get(&app, "/api/sessions").await;
    let rows = list["recent_sessions"].as_array().expect("rows");
    let spawning_row = rows
        .iter()
        .find(|r| r["status_slug"] == "starting")
        .expect("spawning row");
    assert_eq!(spawning_row["turn_engaged"], true);
    let dormant_row = rows
        .iter()
        .find(|r| r["status_slug"] == "dormant")
        .expect("dormant row");
    assert!(
        dormant_row.get("turn_engaged").is_none(),
        "false must be omitted so old-core clients keep their fallback semantics"
    );

    // WORKING 相位 → true；终态后不再占用、键不上 wire。
    router.seed_card("s1".into(), "run".into()).await;
    router
        .dispatch_acp_event(DriverEvent::TextDelta {
            session_id: "s1".into(),
            delta: "streaming".into(),
        })
        .await;
    let encoded_s1 = encode(&key("a"));
    let (_, detail) = tq_get(&app, &format!("/api/sessions/{encoded_s1}")).await;
    assert_eq!(detail["turn_engaged"], true, "WORKING is engaged");
    router
        .dispatch_acp_event(DriverEvent::Finished {
            session_id: "s1".into(),
        })
        .await;
    let (_, detail) = tq_get(&app, &format!("/api/sessions/{encoded_s1}")).await;
    assert!(
        detail.get("turn_engaged").is_none(),
        "a settled session must not claim turn engagement: {detail}"
    );
}

/// 6.2：pending remove / move 端点——成功 + 三类类型化 4xx。
#[tokio::test]
async fn pending_remove_and_move_endpoints() {
    let (router, _rx, app) = fixture().await;
    make_working(&router).await;
    let encoded = encode(&key("a"));

    // 忙中提交两条：进入待执行栈（不写 transcript、不发 SendAcp）。
    let (status, body) = tq_post_json(
        &app,
        &format!("/api/sessions/{encoded}/message"),
        r#"{"message":"queued one"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = tq_post_json(
        &app,
        &format!("/api/sessions/{encoded}/message"),
        r#"{"message":"queued two"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // 一条优先提交直接入队（/btw 词汇只在 feishu 路径解析，web 侧经 map 注入）。
    let prio_id = router
        .map
        .enqueue_turn(
            &key("a"),
            sebas_dispatch::QueuedTurn::new("btw entry", None, true),
        )
        .await;

    let (_, detail) = tq_get(&app, &format!("/api/sessions/{encoded}")).await;
    let pending = detail["pending"].as_array().expect("pending array");
    assert_eq!(pending.len(), 3, "prio first, then FIFO: {pending:?}");
    assert_eq!(pending[0]["text"], "btw entry");
    let first_id = pending[1]["id"].as_u64().unwrap();
    let second_id = pending[2]["id"].as_u64().unwrap();

    // move：普通提交在非优先段内重排（second → 第 0 位会被拒；先成功后移）。
    let (status, body) = tq_post_json(
        &app,
        &format!("/api/sessions/{encoded}/pending/{first_id}/move"),
        r#"{"to_index":2}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let moved: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(moved["pending"][2]["id"], first_id);

    // remove：成功并返回对账后的全量 pending。
    let (status, body) = tq_post_empty(
        &app,
        &format!("/api/sessions/{encoded}/pending/{second_id}/remove"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 未知 id → 404；越界 → 400；越优先 → 409；已开始 → 409。
    let (status, _) = tq_post_empty(
        &app,
        &format!("/api/sessions/{encoded}/pending/424242/remove"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = tq_post_json(
        &app,
        &format!("/api/sessions/{encoded}/pending/{prio_id}/move"),
        r#"{"to_index":99}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = tq_get(&app, &format!("/api/sessions/{encoded}")).await;
    assert_eq!(status, StatusCode::OK);
    let live_normal = body["pending"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["priority"] == false)
        .expect("a live normal submission")["id"]
        .as_u64()
        .unwrap();
    let (status, _) = tq_post_json(
        &app,
        &format!("/api/sessions/{encoded}/pending/{live_normal}/move"),
        r#"{"to_index":0}"#,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "越优先必须 409");
    // 已开始：pop 投递后管理操作 → 409 AlreadyStarted。
    let started = router.map.pop_next_turn(&key("a")).await.expect("pop");
    let (status, body) = tq_post_empty(
        &app,
        &format!("/api/sessions/{encoded}/pending/{}/remove", started.id),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, _) = tq_post_json(
        &app,
        &format!("/api/sessions/{encoded}/pending/{}/move", started.id),
        r#"{"to_index":0}"#,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// 5.1：staging 满 16 → 提交 409 且点名上限，已暂存条目不被顶掉。
#[tokio::test]
async fn message_overflow_is_a_visible_rejection() {
    let (router, _rx, app) = fixture().await;
    let k5 = key("e");
    router.map.begin_spawn(k5.clone()).await.unwrap();
    for i in 0..16 {
        let r = router
            .map
            .route_text(k5.clone(), format!("m{i}"))
            .await
            .unwrap();
        assert!(matches!(r, sebas_dispatch::state::TextRoute::Enqueued));
    }
    let encoded = encode(&k5);
    let (status, body) = tq_post_json(
        &app,
        &format!("/api/sessions/{encoded}/message"),
        r#"{"message":"over"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "第 17 条必须可见拒绝: {body}");
    assert!(body.contains("16"), "错误要点名上限: {body}");
    // 已暂存条目不被顶掉。
    let (_, detail) = tq_get(&app, &format!("/api/sessions/{encoded}")).await;
    assert_eq!(detail["pending"].as_array().unwrap().len(), 16);
}

/// 5.2：close 响应携带 discarded_pending（未执行提交不静默丢）。
#[tokio::test]
async fn close_response_names_discarded_pending_count() {
    let (router, _rx, app) = fixture().await;
    make_working(&router).await;
    let _ = router
        .map
        .enqueue_turn(
            &key("a"),
            sebas_dispatch::QueuedTurn::new("d1", None, false),
        )
        .await;
    let _ = router
        .map
        .enqueue_turn(
            &key("a"),
            sebas_dispatch::QueuedTurn::new("d2", None, false),
        )
        .await;
    let encoded = encode(&key("a"));
    let (status, body) = tq_post_empty(&app, &format!("/api/sessions/{encoded}/close")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["discarded_pending"], 2, "close 必须点名丢弃条数: {body}");
}

/// rail-declutter-unread 1.2：`GET /api/sessions` 行投影携带 `msg_count`
/// （可见回复段数，徽标数据源）。相邻 delta 合并成段：2 条 delta = 1。
#[tokio::test]
async fn sessions_list_rows_carry_msg_count() {
    let (router, _rx, app) = fixture().await;
    let _k1 = key("a");
    // prompt + 两条 markdown delta = 一段。
    router.seed_card("s1".into(), "hello".into()).await;
    router
        .apply_event(
            "s1",
            &DriverEvent::TextDelta {
                session_id: "s1".into(),
                delta: "first ".into(),
            },
        )
        .await;
    router
        .apply_event(
            "s1",
            &DriverEvent::TextDelta {
                session_id: "s1".into(),
                delta: "second".into(),
            },
        )
        .await;

    let resp = app
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/sessions")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    let row = body["recent_sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["reference"] == "oc_a")
        .expect("session row present")
        .clone();
    assert_eq!(
        row["msg_count"].as_u64(),
        Some(1),
        "two deltas of one reply merge into one segment: {row}"
    );
}

/// rail-declutter-unread 1.3：项目下有非归档会话时移除被拒绝（typed
/// rejection，带会话数）；会话关闭后放行。
#[tokio::test]
async fn projects_remove_blocked_while_live_sessions_exist() {
    let _env = isolated_projects().await;
    let (router, _rx, app) = fixture().await;
    let dir = std::env::temp_dir().join("projects-test-remove-blocked");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path_str = dir.to_string_lossy().to_string();

    // 注册项目。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({ "path": path_str }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let id = project_id_after_add(&app, &path_str).await;

    // 绑定一个存活会话到该项目。
    router
        .map
        .set_project_dir(&key("a"), Some(path_str.clone()))
        .await;

    // 有存活会话 → 409 + 会话数。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/projects/{id}/remove"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body: serde_json::Value =
        serde_json::from_str(&body_string(resp.into_body()).await).unwrap();
    assert_eq!(body["code"], "project_has_live_sessions");
    assert_eq!(body["session_count"], 1);
    assert!(body["error"].as_str().unwrap().contains("1"));

    // 项目仍在册（拒绝不产生副作用）。
    let listed: serde_json::Value = serde_json::from_str(
        &body_string(
            app.clone()
                .oneshot(
                    Request::builder().header("host", "127.0.0.1:9797")
                        .uri("/api/projects")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .into_body(),
        )
        .await,
    )
    .unwrap();
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);

    // 关闭会话（映射移除）→ 放行。
    let outcome = router.web_close_session(key("a")).await;
    assert!(matches!(
        outcome,
        sebas_dispatch::engine::CloseOutcome::Closed { .. }
    ));
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri(format!("/api/projects/{id}/remove"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let _ = std::fs::remove_dir_all(&dir);
}

// ── conversation-incremental-sync 1.1：entries_after 增量参数 ──────────────

/// 驱动一个带两条已知条目的会话（position 0 = prompt、1 = agent 内容），
/// 作为增量参数各用例的公共底座。
async fn driven_two_entry_session(
    app: &axum::Router,
    router: &DispatchHandle,
    tag: &str,
) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = canonical_path_str(&dir);
    let (encoded, _key) = spawn_and_drive_project_session(
        app,
        router,
        &format!("{tag} prompt"),
        &path,
        &format!("acp-inc-{tag}"),
        &format!("{tag}-content"),
    )
    .await;
    encoded
}

/// 无参 = 全量回归：entries 从 position 0 起完整下发，不因新增 query
/// 参数改变既有行为。
#[tokio::test]
async fn detail_without_entries_after_returns_full_sequence() {
    let _env = isolated_projects().await;
    let (router, _rx, app) = fixture().await;
    let encoded = driven_two_entry_session(&app, &router, "full").await;

    let (status, detail) = get_json(&app, &format!("/api/sessions/{encoded}")).await;
    assert_eq!(status, StatusCode::OK);
    let entries = detail["entries"].as_array().expect("entries array");
    assert_eq!(
        entries.len(),
        2,
        "prompt + content, full sequence: {detail}"
    );
    assert_eq!(entries[0]["position"], 0);
    assert_eq!(entries[0]["kind"], "prompt");
    assert_eq!(entries[0]["content"], "full prompt");
    assert_eq!(entries[1]["position"], 1);
    assert_eq!(entries[1]["kind"], "content");
    assert_eq!(entries[1]["content"], "full-content");
}

/// `entries_after=N` 只回 position > N 的条目，且其余 payload 字段
/// （status/agent_kind/msg_count 等）与全量完全一致——增量不打折。
#[tokio::test]
async fn detail_entries_after_returns_only_newer_entries_with_intact_fields() {
    let _env = isolated_projects().await;
    let (router, _rx, app) = fixture().await;
    let encoded = driven_two_entry_session(&app, &router, "inc").await;

    let (_, full) = get_json(&app, &format!("/api/sessions/{encoded}")).await;
    let (status, inc) = get_json(&app, &format!("/api/sessions/{encoded}?entries_after=0")).await;
    assert_eq!(status, StatusCode::OK);

    let entries = inc["entries"].as_array().expect("entries array");
    assert_eq!(
        entries.len(),
        1,
        "entries_after=0 keeps only position 1: {inc}"
    );
    assert_eq!(entries[0]["position"], 1);
    assert_eq!(entries[0]["kind"], "content");
    assert_eq!(entries[0]["content"], "inc-content");
    // position 0 的 prompt 条目必须被切掉。
    assert!(
        entries
            .iter()
            .all(|e| e["position"].as_u64().is_some_and(|p| p > 0)),
        "no entry at or below the cursor: {entries:?}"
    );

    // 其余字段照常：逐字段与全量 payload 对账。
    for field in [
        "channel",
        "reference",
        "session_id",
        "status",
        "status_label",
        "status_slug",
        "status_glyph",
        "msg_id",
        "encoded_key",
        "current_model",
        "available_models",
        "desired_mode",
        "effective_mode",
        "agent_kind",
        "project_id",
        "remote",
        "pending",
        "msg_count",
    ] {
        assert_eq!(
            full[field], inc[field],
            "field {field:?} must stay complete under entries_after"
        );
    }
    // 关键字段真实在场（不是两边同为 null 的空对空）。
    assert_eq!(inc["status"], "active");
    assert!(inc.get("agent_kind").is_some(), "agent_kind present");
    assert!(inc.get("msg_count").is_some(), "msg_count present");
    assert!(inc.get("last_active").is_some(), "last_active present");
}

/// `entries_after=abc` → 400 类型化拒绝（不静默当全量）。
#[tokio::test]
async fn detail_entries_after_non_numeric_is_400() {
    let _env = isolated_projects().await;
    let (router, _rx, app) = fixture().await;
    let encoded = driven_two_entry_session(&app, &router, "bad").await;

    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri(format!("/api/sessions/{encoded}?entries_after=abc"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "non-numeric entries_after must be a typed rejection"
    );
    let body = body_string(resp.into_body()).await;
    assert!(!body.is_empty(), "400 must carry an error message: {body}");
}

/// `entries_after` 超过最大 position → 200 + 空 entries 序列（其余字段
/// 照常，空序列不是失败 payload）。
#[tokio::test]
async fn detail_entries_after_beyond_max_position_returns_empty_entries() {
    let _env = isolated_projects().await;
    let (router, _rx, app) = fixture().await;
    let encoded = driven_two_entry_session(&app, &router, "past").await;

    let (status, detail) =
        get_json(&app, &format!("/api/sessions/{encoded}?entries_after=99")).await;
    assert_eq!(status, StatusCode::OK);
    let entries = detail["entries"].as_array().expect("entries array");
    assert!(
        entries.is_empty(),
        "cursor beyond the max position yields an empty sequence: {detail}"
    );
    // 其余字段照常，客户端据此仍能渲染会话外壳（identity 字段原样往返）。
    assert_eq!(detail["status"], "active");
    assert_eq!(detail["encoded_key"].as_str(), Some(encoded.as_str()));
    assert!(detail.get("msg_count").is_some());
}

// ---- agent-task-center 6.1: task_id round-trip on creation ----

/// `task_id` 随创建进入映射，并经 `/api/sessions/{key}` 的 detail 如实往返
/// （`None` = 非任务会话，不上 wire）。
#[tokio::test]
async fn create_session_carries_task_id_into_detail() {
    let (router, _rx, app) = fixture().await;
    let backend = sebas_webui::session_backend::InProcessBackend::new(router.clone());
    let spawned = backend
        .spawn_with("hi".into(), None, "claude", None, None, None, Some("bd-42".into()))
        .await
        .expect("spawn");
    assert_eq!(router.map.get(&spawned).await.unwrap().task_id.as_deref(), Some("bd-42"));

    // /api/sessions 行同样带 task_id（LinkedSessionList 的数据源）。
    let rows = sebas_webui::models::SessionRow::from(&{
        let infos = backend.snapshot().await;
        infos
            .into_iter()
            .find(|i| i.key == spawned.reference)
            .expect("spawned session in snapshot")
    });
    assert_eq!(rows.task_id.as_deref(), Some("bd-42"));

    let (status, detail) = get_json(&app, &format!("/api/sessions/{}", encode(&spawned))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["task_id"], "bd-42", "detail 必须回传 task_id: {detail}");

    // 非任务会话：detail 的 task_id 为 null（不伪造关联）。
    let (_, plain) = get_json(&app, &format!("/api/sessions/{}", encode(&key("a")))).await;
    assert!(plain["task_id"].is_null(), "非任务会话 task_id 为 null: {plain}");
}
