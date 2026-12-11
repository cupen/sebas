//! Router BFF 集成测试（make-core-own-provider-data 3.1/3.2/3.3）：
//! provider 管理面由 core 状态库承载，BFF 处理器读写 `SessionBackend`
//! 的 state seam（retire-webui-router-surface 后 reload 代理已退役，
//! webui 不再直连 router 进程）。
//!
//! - 3.2：create → GET 立即读到新值（无重启）；update / delete / 默认选择
//!   走同一 seam。
//! - 3.3：core 不可达时 mutation 503、GET 不返回陈数据。
//! - 既有守卫不变：GET → 405；非 loopback origin → 403。

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sebas_dispatch::engine::DispatchHandle;
use sebas_dispatch::state::SessionMap;
use sebas_dispatch::state_store::PersistedState;
use sebas_dispatch::CardConfig;
use sebas_webui::build_router;
use sebas_webui::models::RouterInfo;
use std::sync::{Arc, Mutex, Once, OnceLock};
use tower::ServiceExt;

// ---- 进程级内存引擎（provider 真源；ENGINE 是全局 OnceLock，只能 init 一次）----

#[derive(Default)]
struct MemoryInner {
    state: Mutex<PersistedState>,
    agents: Mutex<Vec<sebas_models::agent::AgentRow>>,
}

struct MemoryEngine {
    inner: Arc<MemoryInner>,
}

fn memory_engine() -> Arc<MemoryInner> {
    static INNER: OnceLock<Arc<MemoryInner>> = OnceLock::new();
    static INIT: Once = Once::new();
    let inner = INNER.get_or_init(|| Arc::new(MemoryInner::default()));
    INIT.call_once(|| {
        sebas_dispatch::state_store::init_engine(Box::new(MemoryEngine {
            inner: inner.clone(),
        }));
    });
    inner.clone()
}

#[async_trait::async_trait]
impl sebas_dispatch::state_store::StateStoreEngine for MemoryEngine {
    async fn load_persisted_state(&self) -> PersistedState {
        self.inner.state.lock().unwrap().clone()
    }
    async fn save_persisted_state(&self, state: PersistedState) -> anyhow::Result<()> {
        *self.inner.state.lock().unwrap() = state;
        Ok(())
    }
    async fn load_settings(&self) -> Result<Option<serde_json::Value>, String> {
        Ok(None)
    }
    async fn save_settings(&self, _cfg: serde_json::Value) -> Result<(), String> {
        Ok(())
    }
    async fn load_projects(&self) -> Result<Vec<sebas_models::project::ProjectRow>, String> {
        Ok(Vec::new())
    }
    async fn save_projects(
        &self,
        _projects: Vec<sebas_models::project::ProjectRow>,
    ) -> Result<(), String> {
        Ok(())
    }
    async fn add_project(
        &self,
        _node_id: &str,
        _path: &str,
        _name: &str,
        _added_at: i64,
    ) -> Result<(), String> {
        Ok(())
    }
    async fn remove_project(&self, _path: &str) -> Result<bool, String> {
        Ok(true)
    }
    async fn set_project_default_agent(&self, _id: &str, _agent: &str) -> Result<(), String> {
        Ok(())
    }
    // fix-webui-qa-round9 3.1：测试替身不承载项目域——诚实拒绝。
    async fn rename_project(&self, _id: &str, _name: &str) -> Result<bool, String> {
        Err("rename: 测试替身不承载项目域".into())
    }

    async fn load_agents(&self) -> Result<Vec<sebas_models::agent::AgentRow>, String> {
        let mut agents = self.inner.agents.lock().unwrap().clone();
        agents.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(agents)
    }

    async fn put_agent(&self, row: sebas_models::agent::AgentRow) -> Result<(), String> {
        let mut agents = self.inner.agents.lock().unwrap();
        agents.retain(|r| r.id != row.id);
        agents.push(row);
        Ok(())
    }

    async fn delete_agent(&self, id: &str) -> Result<bool, String> {
        let mut agents = self.inner.agents.lock().unwrap();
        let before = agents.len();
        agents.retain(|r| r.id != id);
        Ok(agents.len() != before)
    }

    async fn clear_project_default_agent(&self, _agent: &str) -> Result<usize, String> {
        Ok(0)
    }
}

/// 带「core 状态库可达」后端的 app（InProcessBackend → 内存引擎）。
async fn app_with_core_store() -> (axum::Router, Arc<MemoryInner>) {
    let (router, _rx) = DispatchHandle::new(SessionMap::new());
    let backend: Arc<dyn sebas_webui::SessionBackend> =
        Arc::new(sebas_webui::session_backend::InProcessBackend::new(router));
    let app = build_router(backend, snapshot_router_info(), CardConfig::default());
    (app, memory_engine())
}

/// core 不可达形态：FakeBackend 默认 state_snapshot=None / state_mutate=Err
/// （真源离线；不得回退任何陈快照）。
async fn app_with_unreachable_core() -> axum::Router {
    let (router, _rx) = DispatchHandle::new(SessionMap::new());
    let backend: Arc<dyn sebas_webui::SessionBackend> = {
        let fake = sebas_webui::session_backend::FakeBackend::new();
        fake.set_reachable(false, "core session channel socket not found");
        Arc::new(fake)
    };
    let _ = router;
    build_router(backend, snapshot_router_info(), CardConfig::default())
}

fn snapshot_router_info() -> RouterInfo {
    RouterInfo {
        listen: Some("127.0.0.1:59999".into()), // 静态展示事实（retire 后 webui 不拨此地址）
        provider_count: 1,
        debug: false,
        has_auth: true,
        providers: vec![sebas_webui::models::ProviderInfo {
            name: "snapshot-provider".into(),
            base_url: Some("https://snapshot.example".into()),
        }],
    }
}

async fn body_string(body: Body) -> String {
    let bytes = body.collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn json_request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<String>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().header("host", "127.0.0.1:9797")
        .method(method)
        .uri(uri)
        .header("origin", "http://127.0.0.1:8080");
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let resp = app
        .clone()
        .oneshot(builder.body(Body::from(body.unwrap_or_default())).unwrap())
        .await
        .unwrap();
    (resp.status(), body_string(resp.into_body()).await)
}

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 内存引擎是进程级单例：触碰 store 的用例持锁串行 + 每次重置状态，
/// 避免并行用例互踩。
static STORE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn reset_store() -> tokio::sync::MutexGuard<'static, ()> {
    let g = STORE_LOCK.lock().await;
    *memory_engine().state.lock().unwrap() = PersistedState::default();
    memory_engine().agents.lock().unwrap().clear();
    g
}

#[tokio::test]
async fn api_router_endpoint_is_retired() {
    // retire-webui-router-surface：/api/router 退役（spec「Router-free API
    // surface」scenario「retired router surface is gone」）——spa_fallback 对
    // /api/* 前缀回文本 404；静态事实仅存于 /api/settings 的 router 段。
    let (app, _mem) = app_with_core_store().await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .uri("/api/router")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), 404, "/api/router 须退役为 404");
    let body = body_string(resp.into_body()).await;
    assert_eq!(body, "not found");

    // 旧 /router/api/* 命名空间同样退役：GET 走 fallback 404；POST 不落入
    // mutation 子 router（守卫的 405/403 不该再出现），也不落 RBAC 豁免分支。
    for (method, uri) in [
        ("GET", "/router/api/providers"),
        ("POST", "/router/api/providers"),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder().header("host", "127.0.0.1:9797")
                    .method(method)
                    .uri(uri)
                    .header("origin", "http://127.0.0.1:8080")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 404, "退役路径 {method} {uri} 须 404");
    }
}

/// 3.2 验收：创建 provider 后 GET **立即**读到新值（无重启）——读与写同一
/// core 状态库。
#[tokio::test]
async fn provider_create_is_immediately_visible_without_restart() {
    let _g = reset_store().await;
    let (app, _mem) = app_with_core_store().await;

    // 初始列表为空（store 是唯一事实来源，种子 provider 不出现）。
    let (status, body) = json_request(&app, "GET", "/api/providers", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["providers"].as_array().unwrap().len(), 0, "{body}");

    // 创建（base_url + key + models；写经 providers 域落 core 状态库）。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers",
        Some(
            r#"{"name":"alpha","base_url":"https://api.deepseek.com/anthropic","api_key":"sk-a","models":["ds-chat","ds-reasoner"]}"#
                .into(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // GET 立即读到新值（无重启）：行投影只有 base_url / models / 布尔。
    let (status, body) = json_request(&app, "GET", "/api/providers", None).await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let rows = v["providers"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{body}");
    assert_eq!(rows[0]["name"], "alpha");
    assert_eq!(rows[0]["base_url"], "https://api.deepseek.com/anthropic");
    assert_eq!(
        rows[0]["models"],
        serde_json::json!(["ds-chat", "ds-reasoner"]),
        "{body}"
    );
    assert_eq!(rows[0]["usable"], true, "{body}");
    assert_eq!(rows[0]["api_key_configured"], true, "明文 key → configured");
    assert!(!body.contains("sk-a"), "列表不得携带 key 材料: {body}");

    // lean-workbench-phase1 3.1：别名管理面退役——路由未注册，落 404。
    let (status, _) = json_request(&app, "GET", "/api/model-aliases", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// 3.2：重名 409；更新空 api_key 保留旧值；删除后消失；删除未知 404。
#[tokio::test]
async fn provider_mutation_semantics_preserved_over_core_store() {
    let _g = reset_store().await;
    let (app, mem) = app_with_core_store().await;

    let (status, _) = json_request(
        &app,
        "POST",
        "/api/providers",
        Some(
            r#"{"name":"alpha","base_url":"https://api.deepseek.com/anthropic","api_key":"sk-keep","models":["ds-chat"]}"#
                .into(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 重名 → 409。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers",
        Some(r#"{"name":"alpha","base_url":"https://x","models":["m"]}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // 更新空 api_key → 保留旧值。
    let (status, body) = json_request(
        &app,
        "PUT",
        "/api/providers/alpha",
        Some(
            r#"{"name":"alpha","base_url":"https://api.deepseek.com/anthropic","api_key":"","models":["ds-chat"]}"#
                .into(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let key = mem.state.lock().unwrap().providers["alpha"]["api_key"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(key, "sk-keep", "空 key 提交须保留旧值");

    // 非法条目 → 400（core 校验，typed rejection）：未知字段、已退休字段、
    // 真端点行缺 models。
    for payload in [
        r#"{"name":"alpha","bogus_field":1}"#,
        r#"{"name":"alpha","preset":"deepseek"}"#,
        r#"{"name":"alpha","base_url":"https://x"}"#,
    ] {
        let (status, body) =
            json_request(&app, "PUT", "/api/providers/alpha", Some(payload.into())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload} → {body}");
    }
    // 创建期同一把关：缺 base_url 直接拒收（库里不会有「存得进去却永远
    // 不可达」的行）。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers",
        Some(r#"{"name":"urlless","api_key":"sk-x","models":["m"]}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("base_url"), "{body}");

    // 删除 → 200 且列表回到空。
    let (status, _) = json_request(&app, "DELETE", "/api/providers/alpha", None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = json_request(&app, "GET", "/api/providers", None).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["providers"].as_array().unwrap().len(), 0, "{body}");

    // 删除未知 → 404。
    let (status, _) = json_request(&app, "DELETE", "/api/providers/ghost", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// preset 表已随契约收敛删除：`/api/provider-presets` 不再注册（404）。
#[tokio::test]
async fn provider_presets_route_is_retired() {
    let (app, _mem) = app_with_core_store().await;
    let (status, body) = json_request(&app, "GET", "/api/provider-presets", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// 3.3 验收：core 不可达时 mutation 返回 503，GET 不返回过期数据（503）。
#[tokio::test]
async fn unreachable_core_answers_503_without_stale_snapshot() {
    let app = app_with_unreachable_core().await;
    let _g = ENV_LOCK.lock().await;

    // GET：真源离线 → 503，绝不拿陈快照充数。
    let (status, body) = json_request(&app, "GET", "/api/providers", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    // POST mutation → 503。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers",
        Some(r#"{"name":"x","base_url":"https://x","models":["m"]}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    // DELETE mutation → 503。
    let (status, _) = json_request(&app, "DELETE", "/api/providers/x", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

/// probe 路由（add-fetch-models）：抓取由 core providers 域 op 承载——
/// 上游打向**本进程内的本地 mock**（绝不外联）。抓取 200 返回 id 列表、
/// 不改 store 任何字节、响应无密钥材料。
#[tokio::test]
async fn provider_probe_fetches_models_without_persisting() {
    let _g = reset_store().await;
    // 本地 mock /v1/models：记录整条请求，回固定 id 列表。
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let req = String::from_utf8_lossy(&buf).to_string();
            seen_clone.lock().unwrap().push(req);
            let body = r#"{"object":"list","data":[{"id":"bff-m1"},{"id":"bff-m2"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });

    let (app, mem) = app_with_core_store().await;
    let mock = format!("http://{addr}");

    // 普通编辑路径建一个自定义 provider（明文 key 只进 store）。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers",
        Some(
            serde_json::json!({
                "name": "mocko",
                "base_url": mock,
                "api_key": "sk-bff-secret-9",
                "models": ["seed-model"]
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let before = serde_json::to_string(&mem.state.lock().unwrap().clone()).unwrap();

    let (status, body) = json_request(&app, "POST", "/api/providers/mocko/probe", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["provider"], "mocko");
    assert_eq!(
        v["models"],
        serde_json::json!(["bff-m1", "bff-m2"]),
        "fetch returns the upstream ids: {body}"
    );
    // 密钥材料绝不出现在响应。
    assert!(
        !body.contains("sk-bff-secret-9"),
        "no key in response: {body}"
    );
    // 上游请求只有一个目标：GET {base_url}/v1/models，带 x-api-key。
    let last = seen.lock().unwrap().last().cloned().unwrap_or_default();
    assert!(
        last.starts_with("GET /v1/models"),
        "probe 打 {mock}/v1/models: {last}"
    );
    assert!(
        last.to_ascii_lowercase().contains("x-api-key: sk-bff-secret-9"),
        "upstream call authenticated: {last}"
    );
    // 抓取不落盘：store 快照逐字节一致（选择模型是后续普通编辑）。
    let after = serde_json::to_string(&mem.state.lock().unwrap().clone()).unwrap();
    assert_eq!(before, after, "fetch must persist nothing");
}

/// probe：未知 provider → 404（typed rejection naming the reason）。
#[tokio::test]
async fn provider_probe_unknown_provider_answers_404() {
    let _g = reset_store().await;
    let (app, _mem) = app_with_core_store().await;
    let (status, body) = json_request(&app, "POST", "/api/providers/ghost/probe", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(body.contains("不存在"), "{body}");
}

/// probe：无可用 base_url → 400，且不发起上游请求。写路径已拒收这种条目，
/// 只能由存量脏行（直接进库）触发。
#[tokio::test]
async fn provider_probe_without_base_url_answers_400() {
    let _g = reset_store().await;
    let (app, mem) = app_with_core_store().await;
    mem.state.lock().unwrap().providers.insert(
        "urlless".into(),
        serde_json::json!({"api_key": "sk-x", "models": ["m"]})
            .as_object()
            .cloned()
            .expect("provider item is a JSON object"),
    );

    let (status, body) = json_request(&app, "POST", "/api/providers/urlless/probe", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("base_url"), "{body}");
}

/// probe：core 不可达 → 诚实 503（不伪造成功、不回退）。
#[tokio::test]
async fn provider_probe_unreachable_core_answers_503() {
    let app = app_with_unreachable_core().await;
    let _g = ENV_LOCK.lock().await;
    let (status, body) = json_request(&app, "POST", "/api/providers/alpha/probe", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

/// 本地 mock 上游：记下整条请求，按固定状态行 + body 应答（绝不外联）。
fn spawn_models_mock(
    status_line: &'static str,
    body: &'static str,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            seen_clone
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf).to_string());
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}"), seen)
}

/// 草稿探测（probe-draft）：**未落库**行也能抓模型——打 `{base_url}/v1/models`、
/// 带 `x-api-key`，不写状态库（快照逐字节一致、不产生 provider 行）、响应无
/// 密钥材料。
#[tokio::test]
async fn provider_probe_draft_fetches_models_without_persisting() {
    let _g = reset_store().await;
    let (mock, seen) = spawn_models_mock(
        "200 OK",
        r#"{"object":"list","data":[{"id":"draft-m1"},{"id":"draft-m2"}]}"#,
    );
    let (app, mem) = app_with_core_store().await;
    let before = serde_json::to_string(&mem.state.lock().unwrap().clone()).unwrap();

    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers/probe-draft",
        Some(
            serde_json::json!({"base_url": mock, "api_key": "sk-draft-secret-9"}).to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["models"],
        serde_json::json!(["draft-m1", "draft-m2"]),
        "fetch returns the upstream ids: {body}"
    );
    assert!(
        !body.contains("sk-draft-secret-9"),
        "no key in response: {body}"
    );
    let last = seen.lock().unwrap().last().cloned().unwrap_or_default();
    assert!(
        last.starts_with("GET /v1/models"),
        "draft probe 打 {mock}/v1/models: {last}"
    );
    assert!(
        last.to_ascii_lowercase().contains("x-api-key: sk-draft-secret-9"),
        "upstream call authenticated: {last}"
    );
    let after = serde_json::to_string(&mem.state.lock().unwrap().clone()).unwrap();
    assert_eq!(before, after, "draft probe must persist nothing");

    let (status, body) = json_request(&app, "GET", "/api/providers", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["providers"].as_array().unwrap().len(),
        0,
        "草稿探测不得产生 provider 行: {body}"
    );
}

/// 草稿探测：上游失败 → 502 + 脱敏原因（无 key、无上游 body）。
#[tokio::test]
async fn provider_probe_draft_upstream_failure_answers_sanitized_502() {
    let _g = reset_store().await;
    let (mock, _seen) = spawn_models_mock(
        "500 Internal Server Error",
        r#"{"error":"sk-draft-secret-9 leaked upstream body"}"#,
    );
    let (app, _mem) = app_with_core_store().await;
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers/probe-draft",
        Some(
            serde_json::json!({"base_url": mock, "api_key": "sk-draft-secret-9"}).to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert!(body.contains("HTTP 500"), "{body}");
    assert!(!body.contains("sk-draft-secret-9"), "no key in error: {body}");
    assert!(
        !body.contains("leaked upstream body"),
        "no upstream body in error: {body}"
    );
}

/// 草稿探测：非法草稿 → 400（点名原因，不发上游请求）；`fake://` 短路回场景
/// 模型清单（零网络）。
#[tokio::test]
async fn provider_probe_draft_rejects_invalid_drafts_and_short_circuits_fake() {
    let _g = reset_store().await;
    let (app, _mem) = app_with_core_store().await;
    for (payload, needle) in [
        (r#"{}"#, "base_url"),
        (r#"{"base_url":"ftp://x"}"#, "base_url"),
        (r#"{"base_url":"https://x","protocol":"anthropic"}"#, "protocol"),
        (r#"{"base_url":"fake://","api_key":"sk-x"}"#, "api_key"),
        (r#"[{"base_url":"https://x"}]"#, "JSON 对象"),
    ] {
        let (status, body) = json_request(
            &app,
            "POST",
            "/api/providers/probe-draft",
            Some(payload.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}: {body}");
        assert!(body.contains(needle), "{payload}: {body}");
    }

    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers/probe-draft",
        Some(r#"{"base_url":"fake://"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["models"],
        serde_json::json!(sebas_provider::inprocess::scenario_model_ids()),
        "{body}"
    );
}

/// 模型事实（`model_facts`）随条目往返：创建即落库并出现在读面；PUT 缺省
/// `model_facts` = 保留旧事实（按新 models 剪枝）；显式 `{}` = 整体清空。
#[tokio::test]
async fn provider_model_facts_round_trip_and_merge() {
    let _g = reset_store().await;
    let (app, _mem) = app_with_core_store().await;

    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers",
        Some(
            serde_json::json!({
                "name": "factful",
                "base_url": "https://api.example",
                "api_key": "sk-facts-secret",
                "models": ["sonnet", "opus"],
                "model_facts": {
                    "sonnet": {"text": true, "vision": true, "context_window": 200000, "max_output_tokens": 64000}
                }
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (_, body) = json_request(&app, "GET", "/api/providers", None).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let row = &v["providers"][0];
    assert_eq!(row["models"], serde_json::json!(["sonnet", "opus"]));
    assert_eq!(row["model_facts"]["sonnet"]["vision"], serde_json::json!(true));
    assert_eq!(
        row["model_facts"]["sonnet"]["context_window"],
        serde_json::json!(200000)
    );
    assert_eq!(
        row["model_facts"]["sonnet"]["max_output_tokens"],
        serde_json::json!(64000)
    );
    assert!(!body.contains("sk-facts-secret"), "no key in list: {body}");

    // PUT 不带 model_facts → 保留（opus 被删，其事实本就为空）。
    let (status, body) = json_request(
        &app,
        "PUT",
        "/api/providers/factful",
        Some(
            serde_json::json!({"base_url": "https://api.example", "models": ["sonnet"]}).to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = json_request(&app, "GET", "/api/providers", None).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["providers"][0]["model_facts"]["sonnet"]["context_window"],
        serde_json::json!(200000),
        "缺省 model_facts 必须保留旧事实: {body}"
    );

    // 显式空表 → 清空。
    let (status, body) = json_request(
        &app,
        "PUT",
        "/api/providers/factful",
        Some(
            serde_json::json!({
                "base_url": "https://api.example",
                "models": ["sonnet"],
                "model_facts": {}
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = json_request(&app, "GET", "/api/providers", None).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["providers"][0]["model_facts"],
        serde_json::json!({}),
        "显式空表必须清空: {body}"
    );
}

/// 单模型检查（`POST /api/providers/{name}/check`）：打 `{base_url}/v1/messages`
/// 的一次最小回合，**同时判定凭据与模型名**；结论恒 200（诊断结果不是错误），
/// 分类按状态码；不落盘、响应无密钥材料与上游 body。
#[tokio::test]
async fn provider_check_answers_classified_result_without_persisting() {
    let _g = reset_store().await;
    let (ok_mock, seen) = spawn_models_mock("200 OK", r#"{"id":"msg_1"}"#);
    let (auth_mock, _seen) = spawn_models_mock("401 Unauthorized", r#"{"error":"sk-check-secret leaked"}"#);
    let (model_mock, _seen) = spawn_models_mock("404 Not Found", r#"{"error":"sk-check-secret leaked"}"#);
    let (app, mem) = app_with_core_store().await;

    for (name, base_url) in [
        ("okrow", &ok_mock),
        ("authrow", &auth_mock),
        ("modelrow", &model_mock),
    ] {
        let (status, body) = json_request(
            &app,
            "POST",
            "/api/providers",
            Some(
                serde_json::json!({
                    "name": name,
                    "base_url": base_url,
                    "api_key": "sk-check-secret",
                    "models": ["m1"]
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let before = serde_json::to_string(&mem.state.lock().unwrap().clone()).unwrap();

    for (name, ok, category, code) in [
        ("okrow", true, "ok", 200),
        ("authrow", false, "auth", 401),
        ("modelrow", false, "model", 404),
    ] {
        let (status, body) = json_request(
            &app,
            "POST",
            &format!("/api/providers/{name}/check"),
            Some(serde_json::json!({"model": "m1"}).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["ok"], serde_json::json!(ok), "{name}: {body}");
        assert_eq!(v["category"], category, "{name}: {body}");
        assert_eq!(v["status"], serde_json::json!(code), "{name}: {body}");
        assert_eq!(v["model"], "m1", "{name}: {body}");
        assert_eq!(v["provider"], name, "{name}: {body}");
        assert!(!body.contains("sk-check-secret"), "no key: {body}");
        assert!(!body.contains("leaked"), "no upstream body: {body}");
    }

    let last = seen.lock().unwrap().last().cloned().unwrap_or_default();
    assert!(
        last.starts_with("POST /v1/messages"),
        "检查打 {ok_mock}/v1/messages: {last}"
    );
    assert!(
        last.to_ascii_lowercase().contains("x-api-key: sk-check-secret"),
        "upstream call authenticated: {last}"
    );

    let after = serde_json::to_string(&mem.state.lock().unwrap().clone()).unwrap();
    assert_eq!(before, after, "检查不得落盘");

    // 未知 provider → 404；缺 model → 400。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers/ghost/check",
        Some(serde_json::json!({"model": "m1"}).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers/okrow/check",
        Some(serde_json::json!({"model": "  "}).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("model"), "{body}");
}

/// 草稿检查（`check-draft`）：**未落库**行也能验证「这组端点 + 密钥 + 模型名」
/// 能不能跑通——不写状态库、不产生 provider 行；非法草稿 400（点名原因）；
/// `fake://` 短路不拨号。
#[tokio::test]
async fn provider_check_draft_answers_classified_result_without_persisting() {
    let _g = reset_store().await;
    let (auth_mock, seen) = spawn_models_mock("401 Unauthorized", r#"{"error":"sk-draft-check leaked"}"#);
    let (app, mem) = app_with_core_store().await;
    let before = serde_json::to_string(&mem.state.lock().unwrap().clone()).unwrap();

    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers/check-draft",
        Some(
            serde_json::json!({
                "base_url": auth_mock,
                "api_key": "sk-draft-check",
                "model": "m1"
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "结论恒 200: {body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["ok"], serde_json::json!(false));
    assert_eq!(v["category"], "auth", "{body}");
    assert_eq!(v["model"], "m1");
    assert!(!body.contains("sk-draft-check"), "no key: {body}");
    assert!(!body.contains("leaked"), "no upstream body: {body}");
    let last = seen.lock().unwrap().last().cloned().unwrap_or_default();
    assert!(last.starts_with("POST /v1/messages"), "{last}");

    for (payload, needle) in [
        (r#"{}"#, "model"),
        (r#"{"base_url":"https://x"}"#, "model"),
        (r#"{"base_url":"ftp://x","model":"m"}"#, "base_url"),
        (r#"{"base_url":"https://x","model":"m","protocol":"anthropic"}"#, "protocol"),
        (r#"{"base_url":"fake://","model":"m","api_key":"sk-x"}"#, "api_key"),
        (r#"[{"base_url":"https://x","model":"m"}]"#, "JSON 对象"),
    ] {
        let (status, body) = json_request(
            &app,
            "POST",
            "/api/providers/check-draft",
            Some(payload.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}: {body}");
        assert!(body.contains(needle), "{payload}: {body}");
    }

    // fake:// 短路：零网络，结论如实标注。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers/check-draft",
        Some(r#"{"base_url":"fake://","model":"test/text"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["category"], "fake", "{body}");

    let after = serde_json::to_string(&mem.state.lock().unwrap().clone()).unwrap();
    assert_eq!(before, after, "草稿检查不得落盘");
    let (_, body) = json_request(&app, "GET", "/api/providers", None).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["providers"].as_array().unwrap().len(), 0, "{body}");
}

/// 既有守卫不变：mutation 子 router 的 POST-only（GET → 405）+ 非 loopback
/// origin → 403。
#[tokio::test]
async fn mutation_routes_guarded() {
    let (app, _mem) = app_with_core_store().await;
    for uri in [
        "/api/providers/alpha",
        "/api/agents/x",
        "/api/providers/probe-draft",
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().header("host", "127.0.0.1:9797").uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED, "GET {uri}");
    }
    // 别名面整体退役：不再是「方法不对」，而是未注册的 404。
    let resp = app
        .clone()
        .oneshot(Request::builder().header("host", "127.0.0.1:9797").uri("/api/model-aliases").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND, "GET /api/model-aliases");
    // 非 loopback origin → 403。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/providers")
                .header("origin", "http://evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    // 草稿探测同属 mutation 面：非 loopback origin 同样 403。
    let resp = app
        .clone()
        .oneshot(
            Request::builder().header("host", "127.0.0.1:9797")
                .method("POST")
                .uri("/api/providers/probe-draft")
                .header("origin", "http://evil.example")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"base_url":"fake://"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

/// workbench-conversation-view 4.1：`GET /api/provider-defaults` 预选数据。
/// 数据面沿 c4r 契约：router 的 /admin/defaults 已下线，defaults 真源在
/// core 状态库（providers 域快照的 default_selection 段）。未设置 → 双
/// null；core 不可达 → 503。
#[tokio::test]
async fn router_api_defaults_reads_core_store_and_degrades_honestly() {
    let _g = ENV_LOCK.lock().await;
    let _reset = reset_store().await;
    let (app, mem) = app_with_core_store().await;

    // 未设置：双 null（语义照旧）。
    let (status, body) = json_request(&app, "GET", "/api/provider-defaults", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(v["default_provider"].is_null(), "{v}");
    assert!(v["default_model"].is_null(), "{v}");

    // 设置 default_selection（写 providers 域快照同源）→ 正常读回。
    mem.state.lock().unwrap().default_selection = Some(
        sebas_dispatch::state_store::DefaultSelection::with_model("deepseek", "deepseek-chat"),
    );
    let (status, body) = json_request(&app, "GET", "/api/provider-defaults", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["default_provider"], "deepseek", "{v}");
    assert_eq!(v["default_model"], "deepseek-chat", "{v}");

    // 只设 provider（model 缺省）→ model 为 null，provider 照读。
    mem.state.lock().unwrap().default_selection = Some(
        sebas_dispatch::state_store::DefaultSelection::new("anthropic"),
    );
    let (status, body) = json_request(&app, "GET", "/api/provider-defaults", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["default_provider"], "anthropic", "{v}");
    assert!(v["default_model"].is_null(), "{v}");

    // core 不可达 → 503，绝不伪造默认值。
    let app = app_with_unreachable_core().await;
    let (status, body) = json_request(&app, "GET", "/api/provider-defaults", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

/// provider-defaults 写面：PUT 设默认（未知 provider 404；模型不在该行
/// 400），DELETE 清默认。
#[tokio::test]
async fn provider_defaults_write_routes() {
    let _g = ENV_LOCK.lock().await;
    let _reset = reset_store().await;
    let (app, _mem) = app_with_core_store().await;

    let (status, body) = json_request(
        &app,
        "POST",
        "/api/providers",
        Some(r#"{"name":"alpha","base_url":"https://a","models":["a-1","a-2"]}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 未知 provider → 404。
    let (status, body) = json_request(
        &app,
        "PUT",
        "/api/provider-defaults",
        Some(r#"{"provider":"ghost"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 模型不在该行 → 400，点名该行的可选模型。
    let (status, body) = json_request(
        &app,
        "PUT",
        "/api/provider-defaults",
        Some(r#"{"provider":"alpha","model":"nope"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("a-1"), "{body}");

    // 合法 → 200，GET 读回。
    let (status, body) = json_request(
        &app,
        "PUT",
        "/api/provider-defaults",
        Some(r#"{"provider":"alpha","model":"a-2"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = json_request(&app, "GET", "/api/provider-defaults", None).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["default_provider"], "alpha", "{v}");
    assert_eq!(v["default_model"], "a-2", "{v}");

    // DELETE 清默认。
    let (status, body) = json_request(&app, "DELETE", "/api/provider-defaults", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = json_request(&app, "GET", "/api/provider-defaults", None).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(v["default_provider"].is_null(), "{v}");
    assert!(v["default_model"].is_null(), "{v}");
}

// ---- add-agent-settings-and-session-titles 4.1/4.2：agent 管理面 ----

/// CRUD 往返：POST 创建 → GET /api/agents 立即可见（免重启）；PUT 部分更新
/// 合并不丢存量字段；DELETE 后消失；未知 id 404。
#[tokio::test]
async fn agents_crud_round_trips_through_the_store() {
    let _g = reset_store().await;
    let (app, mem) = app_with_core_store().await;

    // 创建（完整 launch 定义）。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/agents",
        Some(r#"{"id":"opencode","driver":"acp","path":"opencode","args":["acp"],"display":"OpenCode"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // catalog（driver-free）立即可见。
    let (status, body) = json_request(&app, "GET", "/api/agents", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let rows = v["agents"].as_array().unwrap();
    let oc = rows.iter().find(|r| r["id"] == "opencode").expect("created agent listed");
    assert_eq!(oc["display"], "OpenCode");
    assert!(oc.get("reachable").is_some());
    assert!(oc.get("driver").is_none(), "catalog 不得泄漏 driver: {oc}");

    // 同 id 重复创建 → 409。
    let (status, _) = json_request(
        &app,
        "POST",
        "/api/agents",
        Some(r#"{"id":"opencode","driver":"acp","path":"x"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // PUT 部分更新（只带 display）：合并语义保留存量 launch 字段。
    let (status, body) = json_request(
        &app,
        "PUT",
        "/api/agents/opencode",
        Some(r#"{"display":"Renamed"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    {
        let agents = mem.agents.lock().unwrap();
        let row = agents.iter().find(|r| r.id == "opencode").unwrap();
        assert_eq!(row.display.as_deref(), Some("Renamed"));
        assert_eq!(row.path.as_deref(), Some("opencode"), "未提交的字段保留");
        assert_eq!(row.args.as_deref(), Some(r#"["acp"]"#), "args 保留");
        assert_eq!(row.source, "ui");
    }

    // catalog display 即时更新（无重启）。
    let (_, body) = json_request(&app, "GET", "/api/agents", None).await;
    assert!(body.contains("Renamed"), "edit reflects live: {body}");

    // 未知 id 更新/删除 → 404。
    let (status, _) = json_request(&app, "PUT", "/api/agents/ghost", Some(r#"{"display":"x"}"#.into())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = json_request(&app, "DELETE", "/api/agents/ghost", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 删除 → catalog 消失。
    let (status, _) = json_request(&app, "DELETE", "/api/agents/opencode", None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = json_request(&app, "GET", "/api/agents", None).await;
    assert!(!body.contains("Renamed"), "deleted agent leaves the catalog: {body}");
}

/// 非法 payload 400：缺 driver / 非法 driver / 未知字段 / acp 缺 path；
/// sebas 保留 id 拒绝写（create/update/delete 全部拒绝）。
#[tokio::test]
async fn agents_mutations_reject_invalid_payloads_and_native() {
    let _g = reset_store().await;
    let (app, mem) = app_with_core_store().await;

    for payload in [
        r#"{"id":"g1","path":"x"}"#,                          // 缺 driver
        r#"{"id":"g2","driver":"gemini","path":"x"}"#,        // 非法 driver
        r#"{"id":"g3","driver":"acp","stale":1}"#,            // 未知字段
        r#"{"id":"g4","driver":"acp"}"#,                      // acp 缺 path
    ] {
        let (status, body) = json_request(&app, "POST", "/api/agents", Some(payload.into())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload} → {body}");
    }
    assert!(mem.agents.lock().unwrap().is_empty(), "拒绝不落行");

    // sebas：create / update / delete 一律拒绝（400）。
    let (status, body) = json_request(
        &app,
        "POST",
        "/api/agents",
        Some(r#"{"id":"sebas","driver":"acp","path":"x"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 先放一个普通行进去，再对 sebas 的 PUT/DELETE 断言（sebas 无行也可，
    // 拒绝在 handler 就发生）。
    let (status, _) = json_request(
        &app,
        "POST",
        "/api/agents",
        Some(r#"{"id":"opencode","driver":"acp","path":"opencode","args":["acp"]}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = json_request(
        &app,
        "PUT",
        "/api/agents/sebas",
        Some(r#"{"display":"hijack"}"#.into()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("sebas"), "拒绝点名 sebas: {body}");

    let (status, body) = json_request(&app, "DELETE", "/api/agents/sebas", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("sebas"), "拒绝点名 sebas: {body}");

    // 缺 id 字段的 create → 400。
    let (status, _) = json_request(&app, "POST", "/api/agents", Some(r#"{"driver":"acp","path":"x"}"#.into())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// core 不可达：agents 增删改一律 503（不回退陈快照、不伪装成功）。
/// catalog `GET /api/agents` 不在此列——它由 config + native 组成、不依赖
/// store（store 不可达时如实退化为 config-only 目录）。
#[tokio::test]
async fn agents_mutations_answer_503_without_core() {
    let app = app_with_unreachable_core().await;
    for (method, uri, body) in [
        ("POST", "/api/agents", Some(r#"{"id":"x","driver":"acp","path":"p"}"#.to_string())),
        ("PUT", "/api/agents/x", Some(r#"{"display":"y"}"#.to_string())),
        ("DELETE", "/api/agents/x", None),
    ] {
        let (status, _) = json_request(&app, method, uri, body).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{method} {uri}");
    }
}
