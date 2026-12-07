//! own-sebas-agent 5.3/5.5：claude 驱动退休后模型档位映射不再可达。
//! `/api/agents` 端点对 ACP 条目携带 `models` 一律 typed 400 拒绝且不落行。
//!
//! **单独成文件**（同 `agent_store_probe_test.rs` 的理由）：要装进程级全局
//! 状态引擎（`install_fresh`，串行锁），与「无引擎」前提的其它测试文件同进程
//! 并行会互相污染。

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sebas_dispatch::CardConfig;
use sebas_webui::agent_kinds::{AgentKindInfo, AgentKindProvider};
use sebas_webui::models::RouterInfo;
use sebas_webui::{WebUiOptions, build_router_with};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

struct EmptyProvider;

#[async_trait::async_trait]
impl AgentKindProvider for EmptyProvider {
    async fn agent_kinds(&self) -> Vec<AgentKindInfo> {
        Vec::new()
    }

    fn default_agent_kind(&self) -> String {
        "sebas".to_string()
    }
}

/// 平台无关的「确定存在且可执行」的绝对路径（catalog 探测会对它跑
/// `--version`；探测结果不影响本文件的断言，只要探测不报错即可）。
fn existing_executable() -> String {
    let p = if cfg!(windows) {
        std::env::current_exe().expect("test binary path")
    } else {
        std::path::PathBuf::from("/bin/sh")
    };
    p.to_string_lossy().replace('\\', "/")
}

/// 装全新内存引擎 + 真 InProcessBackend 的 app。返回的 guard 必须绑到测试
/// 局部变量（drop 即清空引擎）。
fn app_with_engine() -> (sebas_dispatch::test_engine::EngineGuard, axum::Router) {
    let guard = sebas_dispatch::test_engine::install_fresh();
    let (router, _rx) =
        sebas_dispatch::engine::DispatchHandle::new(sebas_dispatch::state::SessionMap::new());
    let backend: Arc<dyn sebas_webui::SessionBackend> =
        Arc::new(sebas_webui::session_backend::InProcessBackend::new(router));
    let app = build_router_with(
        backend,
        RouterInfo::default(),
        CardConfig::default(),
        WebUiOptions {
            agent_kinds: Arc::new(EmptyProvider),
            ..Default::default()
        },
    );
    (guard, app)
}

async fn request_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .header("host", "127.0.0.1:9797")
        .method(method)
        .uri(uri);
    let body = match body {
        Some(v) => {
            builder = builder.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn catalog_row<'a>(catalog: &'a Value, id: &str) -> &'a Value {
    catalog["agents"]
        .as_array()
        .unwrap_or_else(|| panic!("agents array missing: {catalog}"))
        .iter()
        .find(|a| a["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("agent '{id}' must be listed: {catalog}"))
}

/// ACP 条目携带结构化映射 → typed 400，错误点名「仅 claude 可携带」，不落行。
#[tokio::test]
async fn acp_create_with_model_slots_is_a_typed_rejection() {
    let (_engine, app) = app_with_engine();

    let (status, body) = request_json(
        &app,
        "POST",
        "/api/agents",
        Some(json!({
            "id": "oc",
            "driver": "acp",
            "path": existing_executable(),
            "args": ["acp"],
            "models": {"opus": "o", "default": "opus"},
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a retired mapping must be a business validation rejection: {body}"
    );
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("claude"),
        "the error must say only claude may carry models: {body}"
    );

    let (_status, catalog) = request_json(&app, "GET", "/api/agents", None).await;
    assert!(
        !catalog.to_string().contains("\"oc\""),
        "a rejected create must not leave a row: {catalog}"
    );
}

/// PUT 携带映射同样 typed 400，既有行不变。
#[tokio::test]
async fn acp_update_with_model_slots_is_a_typed_rejection() {
    let (_engine, app) = app_with_engine();

    let (status, body) = request_json(
        &app,
        "POST",
        "/api/agents",
        Some(json!({
            "id": "oc",
            "driver": "acp",
            "path": existing_executable(),
            "args": ["acp"],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = request_json(
        &app,
        "PUT",
        "/api/agents/oc",
        Some(json!({
            "display": "Hijacked",
            "models": {"opus": "o", "default": "opus"},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (_, catalog) = request_json(&app, "GET", "/api/agents", None).await;
    let row = catalog_row(&catalog, "oc");
    assert_ne!(row["display"], "Hijacked", "rejected update is not applied: {row}");
}
