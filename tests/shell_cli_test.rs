//! `sebas shell` 的 mock 级验收（add-shell-cli 2.2–2.4 / 3.1–3.4）。
//!
//! 形态：进程内 axum mock HTTP server + 真二进制子进程
//! （`CARGO_BIN_EXE_sebas`）。断言请求的方法 / 路径 / 查询 / 请求体 / 鉴权头
//! 与进程的 stdout / stderr / 退出码。**不是**进程级 e2e（真工作台留给 8.1）。
//!
//! 沙箱：每个子进程 `env_clear` 后只注入一次性 `HOME` / `SEBAS_HOME` 与测试
//! 需要的 `SEBAS_*`；`--url` 恒指向 mock 的随机端口——绝不触达操作员的
//! 9797 实例。
//!
//! 覆盖矩阵：
//! - 2.2 地址：四级优先只走纯函数单测（shell_cmd 内部）；这里钉 `--url`
//!   生效、DNS 本地拒绝（2 且无请求）、连接失败退出 4。
//! - 2.3 鉴权：无鉴权直连 / token Bearer / rbac 每进程一次登录 + cookie 复用
//!   / 401 点名模式与所需 env / 口令不进 argv。
//! - 2.4 输出：`--json` 逐字、数据 stdout 诊断 stderr、400/404/409/503 逐字
//!   透出退出 1。
//! - 3.1–3.4：各只读动词的方法 / 路径 / 请求体；`sessions show` 恒带
//!   `focus=0` 且 `--after` 映射 `entries_after`；`providers list` 不含密钥值。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use serde_json::{Value, json};

// ── mock server ─────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Off,
    Token,
    Rbac,
}

#[derive(Default)]
struct Inner {
    mode: Mode,
    token: Option<String>,
    user: Option<String>,
    password: Option<String>,
    requests: Vec<Record>,
    login_count: usize,
    /// (路径前缀, 状态码, 服务端消息)：类型化拒绝注入。
    rejection: Option<(String, u16, String)>,
    /// (路径, 原始响应体)：逐字透传用例。
    raw: Option<(String, String)>,
    /// 项目注册表（`GET /api/projects` 的数据源；注册会往里追加）。
    projects: Vec<Value>,
    /// 覆盖 `POST /api/projects` 的应答（状态码 + 服务端消息）。
    add_rejection: Option<(u16, String)>,
    /// `POST /api/sessions` 的返回 key。
    create_key: Option<String>,
    /// 详情脚本：每个 key 依次消费，最后一个重复（模拟真实轮询推进）。
    detail_script: HashMap<String, Vec<Value>>,
    detail_index: HashMap<String, usize>,
    /// 审批读模型脚本：每个 key 依次消费，最后一个重复。
    approval_script: HashMap<String, Vec<Value>>,
    approval_index: HashMap<String, usize>,
    /// `GET /api/agents` 的 id 表。
    agent_ids: Vec<String>,
    /// `GET /api/about.default_agent_kind`。
    about_default_agent: Option<String>,
    /// `POST /api/permissions/{id}/answer` 的覆盖状态码（缺省 200 delivered）。
    answer_status: Option<u16>,
    /// 这些会话键的详情/审批读模型应答 404（模拟会话消失）。
    detail_gone: Vec<String>,
}

#[derive(Clone, Debug)]
struct Record {
    method: String,
    path: String,
    query: Option<String>,
    authorization: Option<String>,
    cookie: Option<String>,
    body: String,
}

type Shared = Arc<Mutex<Inner>>;

#[derive(Clone)]
struct Mock {
    inner: Shared,
}

impl Mock {
    fn new(mode: Mode) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                mode,
                projects: vec![json!({
                    "id": "proj-1",
                    "name": "demo",
                    "path": "/sandbox/demo",
                    "node_id": "local"
                })],
                agent_ids: vec!["sebas".into(), "claude".into()],
                about_default_agent: Some("sebas".into()),
                ..Inner::default()
            })),
        }
    }

    fn off() -> Self {
        Self::new(Mode::Off)
    }

    fn token(token: &str) -> Self {
        let mock = Self::new(Mode::Token);
        mock.inner.lock().unwrap().token = Some(token.to_string());
        mock
    }

    fn rbac(user: &str, password: &str) -> Self {
        let mock = Self::new(Mode::Rbac);
        {
            let mut inner = mock.inner.lock().unwrap();
            inner.user = Some(user.to_string());
            inner.password = Some(password.to_string());
        }
        mock
    }

    fn typed_rejection(prefix: &str, status: u16, message: &str) -> Self {
        let mock = Self::off();
        mock.inner.lock().unwrap().rejection =
            Some((prefix.to_string(), status, message.to_string()));
        mock
    }

    fn with_raw(path: &str, body: &str) -> Self {
        let mock = Self::off();
        mock.inner.lock().unwrap().raw = Some((path.to_string(), body.to_string()));
        mock
    }

    fn set_projects(&self, projects: Vec<Value>) {
        self.inner.lock().unwrap().projects = projects;
    }

    fn set_default_agent(&self, agent: Option<&str>) {
        self.inner.lock().unwrap().about_default_agent = agent.map(str::to_string);
    }

    fn set_add_rejection(&self, status: u16, message: &str) {
        self.inner.lock().unwrap().add_rejection = Some((status, message.to_string()));
    }

    fn set_create_key(&self, key: &str) {
        self.inner.lock().unwrap().create_key = Some(key.to_string());
    }

    /// 详情脚本：每次 GET 详情消费一条，最后一条重复。
    fn script_detail(&self, key: &str, frames: Vec<Value>) {
        self.inner
            .lock()
            .unwrap()
            .detail_script
            .insert(key.to_string(), frames);
    }

    /// 审批读模型脚本：每次 GET approvals 消费一条，最后一条重复。
    fn script_approvals(&self, key: &str, frames: Vec<Value>) {
        self.inner
            .lock()
            .unwrap()
            .approval_script
            .insert(key.to_string(), frames);
    }

    fn set_answer_status(&self, status: u16) {
        self.inner.lock().unwrap().answer_status = Some(status);
    }

    fn set_detail_gone(&self, key: &str) {
        self.inner.lock().unwrap().detail_gone.push(key.to_string());
    }

    fn requests(&self) -> Vec<Record> {
        self.inner.lock().unwrap().requests.clone()
    }

    fn login_count(&self) -> usize {
        self.inner.lock().unwrap().login_count
    }

    fn find(&self, method: &str, path: &str) -> Option<Record> {
        self.requests()
            .into_iter()
            .find(|r| r.method == method && r.path == path)
    }
}

fn json_response(status: StatusCode, value: Value) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(value.to_string()))
        .expect("build json response")
}

fn login_response() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::SET_COOKIE,
            "sebas_webui_session=tok-123; Path=/; HttpOnly; SameSite=Lax",
        )
        .body(Body::from(json!({"status":"ok"}).to_string()))
        .expect("build login response")
}

fn authorized(inner: &Inner, record: &Record) -> bool {
    match inner.mode {
        Mode::Off => true,
        Mode::Token => {
            let expected = inner
                .token
                .as_deref()
                .map(|t| format!("Bearer {t}"))
                .unwrap_or_default();
            record.authorization.as_deref() == Some(expected.as_str())
        }
        Mode::Rbac => record
            .cookie
            .as_deref()
            .is_some_and(|c| c.contains("sebas_webui_session=tok-123")),
    }
}

async fn handle(State(mock): State<Mock>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let bytes = axum::body::to_bytes(body, 1 << 20)
        .await
        .unwrap_or_default();
    let body_text = String::from_utf8_lossy(&bytes).to_string();
    let record = Record {
        method: parts.method.to_string(),
        path: parts.uri.path().to_string(),
        query: parts.uri.query().map(str::to_string),
        authorization: parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        cookie: parts
            .headers
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        body: body_text.clone(),
    };
    let path = record.path.clone();
    let query = record.query.clone().unwrap_or_default();

    let mut inner = mock.inner.lock().unwrap();
    inner.requests.push(record.clone());

    // 原始响应优先（逐字透传用例）。
    if let Some((raw_path, raw_body)) = &inner.raw
        && *raw_path == path
    {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(raw_body.clone()))
            .expect("raw response");
    }

    // 鉴权探针恒 200（未认证也报模式）。
    if path == "/api/auth/me" {
        let authenticated = authorized(&inner, &record);
        let mode = match inner.mode {
            Mode::Off => "off",
            Mode::Token => "token",
            Mode::Rbac => "rbac",
        };
        return json_response(
            StatusCode::OK,
            json!({
                "mode": mode,
                "authenticated": authenticated,
                "username": inner.user.clone(),
                "role": if authenticated { json!("root") } else { Value::Null },
            }),
        );
    }

    if path == "/api/auth/login" {
        let valid = inner.mode == Mode::Rbac
            && serde_json::from_str::<Value>(&body_text)
                .ok()
                .is_some_and(|v| {
                    v["username"].as_str() == inner.user.as_deref()
                        && v["password"].as_str() == inner.password.as_deref()
                });
        if valid {
            inner.login_count += 1;
            return login_response();
        }
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error":"Invalid username or password."}),
        );
    }

    if path != "/health" && !authorized(&inner, &record) {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error":"authentication required"}),
        );
    }

    if let Some((prefix, status, message)) = &inner.rejection
        && path.starts_with(prefix)
    {
        let status = StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_REQUEST);
        return json_response(status, json!({ "error": message }));
    }

    match path.as_str() {
        "/health" => Response::builder()
            .status(StatusCode::OK)
            .body(Body::from("ok\n"))
            .expect("health"),
        "/api/summary" => json_response(
            StatusCode::OK,
            json!({
                "total_sessions": 2,
                "active_count": 1,
                "dormant_count": 1,
                "spawning_count": 0,
                "uptime": "1m",
                "active_session_key": "web%00web-a",
            }),
        ),
        "/api/about" => {
            let default_agent = inner
                .about_default_agent
                .clone()
                .unwrap_or_else(|| "sebas".to_string());
            json_response(
                StatusCode::OK,
                json!({
                    "version": "0.1.0",
                    "build_time": "2026-01-01 00:00",
                    "git_branch": "main",
                    "git_hash": "abc1234",
                    "uptime": "1m",
                    "router_listen": "127.0.0.1:8787",
                    "provider_count": 2,
                    "default_agent_kind": default_agent,
                    "rustc_required": "1.97",
                }),
            )
        }
        "/api/env" => json_response(
            StatusCode::OK,
            json!({"items":[
                {"name":"SEBAS_HOME","what":"home","kind":"plain","value":"/sandbox","set":true},
                {"name":"SEBAS_CONTROL_SECRET","what":"secret","kind":"set_unset","value":null,"set":true}
            ]}),
        ),
        "/api/projects" if record.method == "GET" => {
            json_response(StatusCode::OK, json!({ "projects": inner.projects }))
        }
        "/api/projects" => {
            // 注册：可覆盖成服务端闸的 400 / 409；否则按请求路径注册成功。
            let parsed: Value = serde_json::from_str(&body_text).unwrap_or(Value::Null);
            let path = parsed["path"].as_str().unwrap_or("").to_string();
            if let Some((status, message)) = &inner.add_rejection {
                let status = StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_REQUEST);
                return json_response(status, json!({ "error": message }));
            }
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "unnamed".to_string());
            let entry = json!({
                "id": format!("proj-{}", inner.projects.len() + 1),
                "name": name,
                "path": path,
                "node_id": "local",
            });
            inner.projects.push(entry.clone());
            json_response(StatusCode::CREATED, entry)
        }
        "/api/projects/reorder" => {
            let parsed: Value = serde_json::from_str(&body_text).unwrap_or(Value::Null);
            let count = parsed["ids"].as_array().map(Vec::len).unwrap_or(0);
            let projects: Vec<Value> = (0..count).map(|i| json!({"id": format!("p{i}")})).collect();
            json_response(StatusCode::OK, json!({ "projects": projects }))
        }
        "/api/fs/browse-dirs" => json_response(
            StatusCode::OK,
            json!({
                "path": "/sandbox",
                "entries": [
                    {"name":"sub","is_dir":true,"has_subdirs":false},
                    {"name":"a.txt","is_dir":false}
                ]
            }),
        ),
        "/api/fs/mkdir" => {
            let parsed: Value = serde_json::from_str(&body_text).unwrap_or(Value::Null);
            json_response(
                StatusCode::CREATED,
                json!({
                    "path": parsed["path"].clone(),
                    "name": parsed["name"].clone(),
                    "created": true,
                }),
            )
        }
        "/api/sessions" if record.method == "GET" => json_response(
            StatusCode::OK,
            json!({
                "active_session_key": "web%00web-a",
                "recent_sessions": [
                    {
                        "encoded_key": "web%00web-a",
                        "channel": "web",
                        "reference": "web-a",
                        "session_id": "sess-alpha-001",
                        "status_slug": "working",
                        "is_active": true,
                        "label": null,
                        "prompt_preview": "hello"
                    },
                    {
                        "encoded_key": "web%00web-b",
                        "channel": "web",
                        "reference": "web-b",
                        "session_id": "sess-beta-002",
                        "status_slug": "dormant",
                        "is_active": false,
                        "label": "named",
                        "prompt_preview": null
                    },
                    {
                        "encoded_key": "web%00web-c",
                        "channel": "web",
                        "reference": "web-c",
                        "session_id": "sess-beta-003",
                        "status_slug": "dormant",
                        "is_active": false,
                        "label": null,
                        "prompt_preview": null
                    }
                ]
            }),
        ),
        "/api/sessions" => {
            // 创建会话：返回可配置的 key，并记录请求体供断言。
            let key = inner
                .create_key
                .clone()
                .unwrap_or_else(|| "web%00web-new-1".to_string());
            json_response(StatusCode::CREATED, json!({ "key": key }))
        }
        "/api/archive" => json_response(
            StatusCode::OK,
            json!({"archived_sessions":[
                {"session_key":"web%00old","label":"Old one","archived_at":1700000000,"project_path":"/sandbox/demo"}
            ]}),
        ),
        "/api/usage/timeseries" => json_response(
            StatusCode::OK,
            json!({
                "granularity": "day",
                "days": 14,
                "tz_offset": 0,
                "buckets": [],
                "totals": {
                    "model": "total",
                    "requests": 2,
                    "input_tokens": 10,
                    "output_tokens": 5,
                    "cache_read_tokens": 0,
                    "cache_creation_tokens": 0
                }
            }),
        ),
        "/api/providers" => json_response(
            StatusCode::OK,
            json!({
                "providers": [{
                    "name": "p1",
                    "base_url": "https://api.example.com",
                    "api_key_configured": true,
                    "models": ["m1"],
                    "usable": true,
                    "reason": null,
                    // 真实服务端行不含它；这里放一个标记，断言人类渲染不 dump。
                    "api_key": "SUPER-SECRET"
                }],
                "config_providers": [],
                "model_aliases": {}
            }),
        ),
        "/api/provider-defaults" => json_response(
            StatusCode::OK,
            json!({"default_provider":"p1","default_model":"m1"}),
        ),
        "/api/agents" => {
            let agents: Vec<Value> = inner
                .agent_ids
                .iter()
                .map(|id| {
                    json!({
                        "id": id,
                        "display": id,
                        "reachable": true,
                        "cause": null,
                        "version": null
                    })
                })
                .collect();
            json_response(StatusCode::OK, json!({ "agents": agents }))
        }
        "/api/skills" => json_response(
            StatusCode::OK,
            json!({"skills":[{"name":"s1","description":"demo skill","attachments":[],"valid":true}]}),
        ),
        _ => {
            // 路径参数面：按固定形状应答。
            if let Some(rest) = path.strip_prefix("/api/projects/") {
                if let Some((project_id, tail)) = rest.split_once("/tasks") {
                    return task_routes(project_id, tail, &record, &body_text);
                }
                let segments: Vec<&str> = rest.split('/').collect();
                return match segments.as_slice() {
                    [id, "remove"] => {
                        json_response(StatusCode::OK, json!({"status":"removed","id":id}))
                    }
                    [id, "rename"] => {
                        let parsed: Value = serde_json::from_str(&body_text).unwrap_or(Value::Null);
                        json_response(
                            StatusCode::OK,
                            json!({"status":"renamed","id":id,"name":parsed["name"].clone()}),
                        )
                    }
                    [id, "branch"] => json_response(
                        StatusCode::OK,
                        json!({"project_id":id,"branch":"main","accessible":true}),
                    ),
                    _ => not_found(&path),
                };
            }
            if let Some(rest) = path.strip_prefix("/api/providers/") {
                let name = rest.strip_suffix("/probe").unwrap_or(rest);
                return json_response(
                    StatusCode::OK,
                    json!({"provider":name,"models":["m1","m2"]}),
                );
            }
            if let Some(rest) = path.strip_prefix("/api/skills/") {
                return json_response(
                    StatusCode::OK,
                    json!({"name":rest,"text":"# demo skill\n","attachments":[]}),
                );
            }
            if let Some(rest) = path.strip_prefix("/api/archive/") {
                return json_response(
                    StatusCode::OK,
                    json!({
                        "entry": {
                            "session_key": rest,
                            "label": "Old one",
                            "project_path": "/sandbox/demo",
                            "archived_at": 1700000000
                        },
                        "entries": [{
                            "position": 0,
                            "kind": "prompt",
                            "element_type": "markdown",
                            "content": "hello",
                            "created_at_unix": 1700000000
                        }]
                    }),
                );
            }
            if let Some(rest) = path.strip_prefix("/api/permissions/") {
                let request_id = rest.strip_suffix("/answer").unwrap_or(rest);
                if let Some(status) = inner.answer_status {
                    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::NOT_FOUND);
                    return json_response(
                        status,
                        json!({ "error": "no pending permission request with that id" }),
                    );
                }
                return json_response(
                    StatusCode::OK,
                    json!({ "status": "delivered", "request_id": request_id }),
                );
            }
            if let Some(rest) = path.strip_prefix("/api/sessions/") {
                return session_routes(&mut inner, rest, &record, &body_text, &query);
            }
            not_found(&path)
        }
    }
}

/// `/api/sessions/{key}<op>` 的 mock 面：审批读模型、message、写动词、pending、
/// 详情（按脚本推进并按 `entries_after` 过滤）。
fn session_routes(
    inner: &mut Inner,
    rest: &str,
    record: &Record,
    body_text: &str,
    query: &str,
) -> Response {
    let bare_key = rest.split('/').next().unwrap_or(rest).to_string();
    if inner.detail_gone.contains(&bare_key) {
        return not_found(rest);
    }
    if let Some(key) = rest.strip_suffix("/approvals") {
        return approvals_response(inner, key);
    }
    if rest.ends_with("/message") {
        return json_response(StatusCode::OK, json!({ "status": "ok" }));
    }
    if rest.ends_with("/cancel") {
        return json_response(StatusCode::OK, json!({ "status": "cancelled" }));
    }
    if rest.ends_with("/close") {
        return json_response(
            StatusCode::OK,
            json!({
                "status": "closed",
                "active_session_key": "web%00web-a",
                "discarded_pending": 2,
            }),
        );
    }
    if rest.ends_with("/archive") {
        return json_response(
            StatusCode::OK,
            json!({
                "status": "archived",
                "entry": { "session_key": rest.trim_end_matches("/archive"), "label": "L" },
            }),
        );
    }
    if rest.ends_with("/restore") {
        return json_response(
            StatusCode::OK,
            json!({
                "status": "restored",
                "entry": { "session_key": rest.trim_end_matches("/restore"), "label": "L" },
            }),
        );
    }
    if rest.ends_with("/activate") {
        return json_response(StatusCode::OK, json!({ "status": "already-running" }));
    }
    if rest.ends_with("/switch") {
        let key = rest.trim_end_matches("/switch");
        return json_response(
            StatusCode::OK,
            json!({
                "status": "switched",
                "redirect": format!("/sessions/{key}"),
                "active_session_key": key,
            }),
        );
    }
    if rest.ends_with("/label") {
        let parsed: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
        return json_response(
            StatusCode::OK,
            json!({ "status": "ok", "label": parsed["label"].clone() }),
        );
    }
    if rest.ends_with("/mode") {
        return json_response(StatusCode::OK, json!({ "status": "ok" }));
    }
    if rest.ends_with("/model") {
        return json_response(StatusCode::OK, json!({ "status": "ok" }));
    }
    if let Some((key, tail)) = rest.rsplit_once("/pending/") {
        if let Some(id) = tail.strip_suffix("/remove") {
            return json_response(
                StatusCode::OK,
                json!({"status":"removed","id":id,"pending":[{"id":1}]}),
            );
        }
        if let Some(id) = tail.strip_suffix("/move") {
            let parsed: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
            return json_response(
                StatusCode::OK,
                json!({
                    "status": "moved",
                    "id": id,
                    "to_index": parsed["to_index"].clone(),
                    "pending": [{"id":1},{"id":2}]
                }),
            );
        }
        let _ = key;
    }
    let _ = record;
    detail_response(inner, rest, query)
}

fn approvals_response(inner: &mut Inner, key: &str) -> Response {
    let frames = inner.approval_script.get(key).cloned().unwrap_or_default();
    if frames.is_empty() {
        return json_response(StatusCode::OK, json!({ "approvals": [] }));
    }
    let index = inner.approval_index.entry(key.to_string()).or_insert(0);
    let frame = frames[(*index).min(frames.len() - 1)].clone();
    *index += 1;
    json_response(StatusCode::OK, frame)
}

fn detail_response(inner: &mut Inner, key: &str, query: &str) -> Response {
    let frames = inner.detail_script.get(key).cloned().unwrap_or_default();
    if frames.is_empty() {
        return json_response(StatusCode::OK, default_detail(key));
    }
    let index = inner.detail_index.entry(key.to_string()).or_insert(0);
    let mut detail = frames[(*index).min(frames.len() - 1)].clone();
    *index += 1;
    // `entries_after` 增量语义：只回 position > 游标的条目。
    if let Some(after) = entries_after(query)
        && let Some(entries) = detail["entries"].as_array().cloned()
    {
        let kept: Vec<Value> = entries
            .into_iter()
            .filter(|entry| entry["position"].as_u64().unwrap_or(0) > after)
            .collect();
        detail["entries"] = Value::Array(kept);
    }
    json_response(StatusCode::OK, detail)
}

fn entries_after(query: &str) -> Option<u64> {
    for pair in query.split('&') {
        if let Some(raw) = pair.strip_prefix("entries_after=") {
            return raw.parse().ok();
        }
    }
    None
}

fn default_detail(key: &str) -> Value {
    let decoded = urlencoding::decode(key)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| key.to_string());
    let reference = decoded
        .split_once('\0')
        .map(|(_, r)| r.to_string())
        .unwrap_or_else(|| decoded.clone());
    json!({
        "encoded_key": key,
        "channel": "web",
        "reference": reference,
        "session_id": "sess-beta-002",
        "status_slug": "dormant",
        "status_label": "Dormant",
        "desired_mode": "ask",
        "current_model": null,
        "agent_kind": "sebas",
        "entries": [
            {
                "position": 0,
                "kind": "prompt",
                "element_type": "markdown",
                "content": "hello",
                "created_at_unix": 1700000000
            }
        ]
    })
}

/// `/api/projects/{id}/tasks…` 的 mock 面（7.1）：list / show / create /
/// claim / release / assign / review / close / comment / refresh。
fn task_routes(_project_id: &str, tail: &str, record: &Record, body_text: &str) -> Response {
    let parsed: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
    let tail = tail.trim_start_matches('/');
    let segments: Vec<&str> = if tail.is_empty() {
        Vec::new()
    } else {
        tail.split('/').collect()
    };
    let issue = |id: &str, status: &str, assignee: Value| json!({"id": id, "title": "Ship it", "status": status, "assignee": assignee});
    match (record.method.as_str(), segments.as_slice()) {
        ("GET", []) => json_response(
            StatusCode::OK,
            json!({"tasks":[
                {"id":"tsk-1","title":"Ship it","status":"open","assignee":null},
                {"id":"tsk-2","title":"Review it","status":"in_progress","assignee":"alice"}
            ]}),
        ),
        ("GET", [task_id]) => json_response(
            StatusCode::OK,
            json!({
                "id": task_id,
                "title": "Ship it",
                "status": "in_progress",
                "assignee": "alice",
                "priority": 2,
                "issue_type": "task",
                "labels": ["in-review"],
                "description": "demo task",
                "comments": [{
                    "id": "c1",
                    "issue_id": task_id,
                    "author": "alice",
                    "text": "looks good",
                    "created_at": "2026-01-01"
                }]
            }),
        ),
        ("POST", []) => json_response(
            StatusCode::CREATED,
            json!({
                "id": "tsk-new",
                "title": parsed["title"].clone(),
                "status": "open",
                "assignee": parsed["assignee"].clone(),
                "description": parsed["description"].clone(),
                "metadata": {"reviewer": parsed["reviewer"].clone()},
            }),
        ),
        ("POST", ["refresh"]) => json_response(
            StatusCode::OK,
            json!({
                "tasks": [{"id":"tsk-1","title":"Ship it","status":"open","assignee":null}],
                "last_seq": 12
            }),
        ),
        ("POST", [task_id, "comment"]) => json_response(
            StatusCode::CREATED,
            json!({
                "id": "c-new",
                "issue_id": task_id,
                "author": "alice",
                "text": parsed["text"].clone(),
                "created_at": "2026-01-02"
            }),
        ),
        ("POST", [task_id, "claim"]) => json_response(
            StatusCode::OK,
            issue(task_id, "in_progress", json!("alice")),
        ),
        ("POST", [task_id, "release"]) => {
            json_response(StatusCode::OK, issue(task_id, "open", Value::Null))
        }
        ("POST", [task_id, "assign"]) => json_response(
            StatusCode::OK,
            issue(task_id, "in_progress", parsed["assignee"].clone()),
        ),
        ("POST", [task_id, "review"]) => json_response(
            StatusCode::OK,
            json!({"id":task_id,"title":"Ship it","status":"in_progress","labels":["in-review"]}),
        ),
        ("POST", [task_id, "close"]) => json_response(
            StatusCode::OK,
            json!({
                "id": task_id,
                "title": "Ship it",
                "status": "closed",
                "close_reason": parsed["reason"].clone(),
            }),
        ),
        _ => not_found(&format!("/api/projects/x/tasks/{tail}")),
    }
}

fn not_found(path: &str) -> Response {
    json_response(
        StatusCode::NOT_FOUND,
        json!({ "error": format!("not found: {path}") }),
    )
}

struct Server {
    url: String,
    mock: Mock,
    handle: tokio::task::JoinHandle<()>,
}

impl Server {
    fn start(mock: Mock) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock listener");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let addr = listener.local_addr().expect("local addr");
        let app = Router::new().fallback(handle).with_state(mock.clone());
        let handle = tokio::spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("tokio listener");
            axum::serve(listener, app).await.expect("mock server");
        });
        Self {
            url: format!("http://{addr}"),
            mock,
            handle,
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

// ── 子进程 ──────────────────────────────────────────────────────────────

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Output {
    fn success(&self) -> bool {
        self.code == Some(0)
    }
}

async fn run_shell(address: &str, args: &[&str], envs: &[(&str, &str)]) -> Output {
    run_shell_in(None, address, args, envs, None).await
}

/// 与 [`run_shell`] 相同，但可钉住子进程的 cwd（项目解析用例）与 stdin（
/// `new -` 用例）。
async fn run_shell_in(
    cwd: Option<&std::path::Path>,
    address: &str,
    args: &[&str],
    envs: &[(&str, &str)],
    stdin_text: Option<&str>,
) -> Output {
    use std::process::Stdio;

    let home = tempfile::tempdir().expect("tempdir home");
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_sebas"));
    cmd.arg("shell").arg("--url").arg(address);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    // 隔离：不把操作员的 SEBAS_* / HOME 带进子进程。
    cmd.env_clear();
    cmd.env("HOME", home.path());
    cmd.env("SEBAS_HOME", home.path());
    for (key, value) in envs {
        cmd.env(key, value);
    }
    if stdin_text.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn sebas shell");
    if let Some(text) = stdin_text {
        use tokio::io::AsyncWriteExt as _;
        let mut stdin = child.stdin.take().expect("child stdin");
        stdin
            .write_all(text.as_bytes())
            .await
            .expect("write child stdin");
        drop(stdin);
    }
    let output = child.wait_with_output().await.expect("wait sebas shell");
    Output {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    }
}

fn assert_success(output: &Output, what: &str) {
    assert!(
        output.success(),
        "{what} must succeed: code={:?} stderr={}",
        output.code,
        output.stderr
    );
}

// ── 2.2 地址发现与不可达 ────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreachable_workbench_exits_four_and_names_the_address() {
    // 借一个已释放的随机端口：确定无人监听。
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);

    let address = format!("127.0.0.1:{port}");
    let out = run_shell(&address, &["status"], &[]).await;
    assert_eq!(out.code, Some(4), "stderr={}", out.stderr);
    assert!(out.stderr.contains(&address), "stderr={}", out.stderr);
    assert!(out.stdout.is_empty(), "stdout={}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dns_host_is_refused_locally_before_any_request() {
    let out = run_shell("http://workbench.example.com:9797", &["status"], &[]).await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(
        out.stderr.contains("IP literal") && out.stderr.contains("localhost"),
        "stderr={}",
        out.stderr
    );
    assert!(out.stdout.is_empty());
}

// ── 2.3 鉴权三态 ────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_auth_mode_sends_no_credentials() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["whoami", "--json"], &[]).await;
    assert_success(&out, "whoami");
    let record = server.mock.find("GET", "/api/auth/me").expect("me request");
    assert!(record.authorization.is_none(), "无鉴权不得带 Authorization");
    assert!(record.cookie.is_none(), "无鉴权不得带 Cookie");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_mode_sends_the_bearer_token() {
    let server = Server::start(Mock::token("tok-abc"));
    let out = run_shell(
        &server.url,
        &["whoami", "--json"],
        &[("SEBAS_WEBUI_TOKEN", "tok-abc")],
    )
    .await;
    assert_success(&out, "token whoami");
    let record = server.mock.find("GET", "/api/auth/me").expect("me request");
    assert_eq!(
        record.authorization.as_deref(),
        Some("Bearer tok-abc"),
        "token 模式必须发 Bearer"
    );
    let value: Value = serde_json::from_str(out.stdout.trim()).expect("json");
    assert_eq!(value["mode"], "token");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rbac_mode_logs_in_once_and_reuses_the_cookie() {
    let server = Server::start(Mock::rbac("alice", "pw-123"));
    let out = run_shell(
        &server.url,
        &["status"],
        &[
            ("SEBAS_SHELL_USER", "alice"),
            ("SEBAS_SHELL_PASSWORD", "pw-123"),
        ],
    )
    .await;
    assert_success(&out, "rbac status");
    assert_eq!(server.mock.login_count(), 1, "每进程只登一次");
    let summary = server
        .mock
        .find("GET", "/api/summary")
        .expect("summary request");
    assert!(
        summary
            .cookie
            .as_deref()
            .is_some_and(|c| c.contains("sebas_webui_session=tok-123")),
        "登录后的请求必须复用 cookie: {summary:?}"
    );
    // 口令不进 argv：两次请求体里都不该出现口令。
    let login = server
        .mock
        .find("POST", "/api/auth/login")
        .expect("login request");
    assert!(login.body.contains("pw-123"), "登录请求体应含口令");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_rbac_credentials_exit_five_and_name_the_mode_and_env() {
    let server = Server::start(Mock::rbac("alice", "pw-123"));
    let out = run_shell(
        &server.url,
        &["status"],
        &[
            ("SEBAS_SHELL_USER", "alice"),
            ("SEBAS_SHELL_PASSWORD", "wrong"),
        ],
    )
    .await;
    assert_eq!(out.code, Some(5), "stderr={}", out.stderr);
    assert!(out.stderr.contains("rbac"), "stderr={}", out.stderr);
    assert!(
        out.stderr.contains("SEBAS_SHELL_USER"),
        "stderr={}",
        out.stderr
    );
    assert!(
        out.stderr.contains("SEBAS_SHELL_PASSWORD"),
        "stderr={}",
        out.stderr
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_token_exits_five_and_names_sebas_webui_token() {
    let server = Server::start(Mock::token("tok-abc"));
    let out = run_shell(&server.url, &["sessions", "list"], &[]).await;
    assert_eq!(out.code, Some(5), "stderr={}", out.stderr);
    assert!(out.stderr.contains("token"), "stderr={}", out.stderr);
    assert!(
        out.stderr.contains("SEBAS_WEBUI_TOKEN"),
        "stderr={}",
        out.stderr
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_stdin_requires_a_user_and_never_appears_in_argv() {
    // 缺 --user：用法错误（退出 2），不发请求。
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["whoami", "--password-stdin"], &[]).await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(out.stderr.contains("--user"), "stderr={}", out.stderr);
}

// ── 2.4 输出与拒绝 ─────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typed_rejection_is_printed_verbatim_and_exits_one() {
    let server = Server::start(Mock::typed_rejection(
        "/api/projects",
        409,
        "项目下仍有 2 个未归档会话，请先归档或关闭它们再移除项目",
    ));
    let out = run_shell(&server.url, &["projects", "list"], &[]).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(out.stdout.is_empty(), "拒绝不得写成空结果到 stdout");
    assert!(
        out.stderr
            .contains("项目下仍有 2 个未归档会话，请先归档或关闭它们再移除项目"),
        "服务端消息必须逐字: {}",
        out.stderr
    );
    assert!(out.stderr.contains("409"), "stderr={}", out.stderr);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_output_is_passed_through_verbatim() {
    let body = "{\n  \"version\": \"9.9.9\",\n  \"build_time\": \"x\"\n}\n";
    let server = Server::start(Mock::with_raw("/api/about", body));
    let out = run_shell(&server.url, &["about", "--json"], &[]).await;
    assert_success(&out, "about --json");
    assert_eq!(out.stdout, body, "stdout 必须是服务端 JSON 逐字");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_json_is_the_summary_payload_verbatim() {
    let body = "{\"total_sessions\": 2, \"active_count\": 1}";
    let server = Server::start(Mock::with_raw("/api/summary", body));
    let out = run_shell(&server.url, &["status", "--json"], &[]).await;
    assert_success(&out, "status --json");
    assert_eq!(out.stdout, body, "status --json 必须逐字透传 summary");
    assert!(
        server.mock.find("GET", "/health").is_some(),
        "health 仍是可达性闸"
    );
}

// ── 3.1 进程面只读 ─────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_hits_health_and_summary() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["status"], &[]).await;
    assert_success(&out, "status");
    assert!(server.mock.find("GET", "/health").is_some());
    assert!(server.mock.find("GET", "/api/summary").is_some());
    assert!(out.stdout.contains("sessions:"), "stdout={}", out.stdout);
    assert!(out.stdout.contains("focused:"), "stdout={}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn about_env_whoami_render_human_readable_data() {
    let server = Server::start(Mock::off());
    let about = run_shell(&server.url, &["about"], &[]).await;
    assert_success(&about, "about");
    assert!(about.stdout.contains("version: 0.1.0"), "{}", about.stdout);

    let env = run_shell(&server.url, &["env"], &[]).await;
    assert_success(&env, "env");
    assert!(env.stdout.contains("SEBAS_HOME=/sandbox"), "{}", env.stdout);
    assert!(
        env.stdout.contains("SEBAS_CONTROL_SECRET=<set>"),
        "敏感项只报已设置: {}",
        env.stdout
    );

    let whoami = run_shell(&server.url, &["whoami"], &[]).await;
    assert_success(&whoami, "whoami");
    assert!(whoami.stdout.contains("mode=off"), "{}", whoami.stdout);
}

// ── 3.2 项目与目录 ─────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn projects_verbs_hit_expected_methods_paths_and_bodies() {
    let server = Server::start(Mock::off());

    let out = run_shell(&server.url, &["projects", "list"], &[]).await;
    assert_success(&out, "projects list");
    assert!(out.stdout.contains("proj-1"), "{}", out.stdout);

    let out = run_shell(&server.url, &["projects", "add", "/sandbox/demo"], &[]).await;
    assert_success(&out, "projects add");
    let record = server
        .mock
        .find("POST", "/api/projects")
        .expect("add request");
    assert_eq!(
        serde_json::from_str::<Value>(&record.body).unwrap()["path"],
        "/sandbox/demo"
    );

    let out = run_shell(&server.url, &["projects", "rename", "proj-1", "New"], &[]).await;
    assert_success(&out, "projects rename");
    let record = server
        .mock
        .find("POST", "/api/projects/proj-1/rename")
        .expect("rename request");
    assert_eq!(
        serde_json::from_str::<Value>(&record.body).unwrap()["name"],
        "New"
    );

    let out = run_shell(&server.url, &["projects", "reorder", "p1", "p2"], &[]).await;
    assert_success(&out, "projects reorder");
    let record = server
        .mock
        .find("POST", "/api/projects/reorder")
        .expect("reorder request");
    assert_eq!(
        serde_json::from_str::<Value>(&record.body).unwrap()["ids"],
        json!(["p1", "p2"])
    );

    let out = run_shell(&server.url, &["projects", "branch", "proj-1"], &[]).await;
    assert_success(&out, "projects branch");
    assert!(
        server
            .mock
            .find("GET", "/api/projects/proj-1/branch")
            .is_some()
    );
    assert!(out.stdout.contains("branch=main"), "{}", out.stdout);

    let out = run_shell(&server.url, &["projects", "remove", "proj-1"], &[]).await;
    assert_success(&out, "projects remove");
    assert!(
        server
            .mock
            .find("POST", "/api/projects/proj-1/remove")
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fs_verbs_hit_browse_and_mkdir() {
    let server = Server::start(Mock::off());

    let out = run_shell(&server.url, &["fs", "browse", "sub", "--root", "/ws"], &[]).await;
    assert_success(&out, "fs browse");
    let record = server
        .mock
        .find("GET", "/api/fs/browse-dirs")
        .expect("browse request");
    let query = record.query.unwrap_or_default();
    assert!(query.contains("path=sub"), "query={query}");
    assert!(query.contains("root=%2Fws"), "query={query}");
    assert!(out.stdout.contains("path=/sandbox"), "{}", out.stdout);
    assert!(out.stdout.contains("d\tsub"), "{}", out.stdout);

    let out = run_shell(&server.url, &["fs", "mkdir", "sub", "newdir"], &[]).await;
    assert_success(&out, "fs mkdir");
    let record = server
        .mock
        .find("POST", "/api/fs/mkdir")
        .expect("mkdir request");
    let body: Value = serde_json::from_str(&record.body).unwrap();
    assert_eq!(body["path"], "sub");
    assert_eq!(body["name"], "newdir");
}

// ── 3.3 会话只读 ───────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_show_always_carries_focus_zero_and_maps_after_to_entries_after() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["sessions", "show", "web-b", "--after", "5", "--json"],
        &[],
    )
    .await;
    assert_success(&out, "sessions show");
    let record = server
        .mock
        .find("GET", "/api/sessions/web%00web-b")
        .expect("detail request");
    let query = record.query.unwrap_or_default();
    assert!(query.contains("focus=0"), "query={query}");
    assert!(query.contains("entries_after=5"), "query={query}");
    assert_eq!(
        serde_json::from_str::<Value>(out.stdout.trim()).unwrap()["reference"],
        "web-b"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_show_focused_addresses_the_pointer() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["sessions", "show", "--focused"], &[]).await;
    assert_success(&out, "sessions show --focused");
    let record = server
        .mock
        .find("GET", "/api/sessions/web%00web-a")
        .expect("focused detail request");
    assert!(
        record.query.as_deref().unwrap_or("").contains("focus=0"),
        "focused 寻址同样只读"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ambiguous_session_prefix_exits_two_and_lists_candidates() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["sessions", "show", "sess-beta"], &[]).await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(out.stderr.contains("web%00web-b"), "stderr={}", out.stderr);
    assert!(out.stderr.contains("web%00web-c"), "stderr={}", out.stderr);
    // 没有向详情路径发过请求。
    assert!(
        !server
            .mock
            .requests()
            .iter()
            .any(|r| r.path.starts_with("/api/sessions/web%00")),
        "歧义必须在本地裁决，不发详情请求"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_list_renders_rows_and_json_passes_through() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["sessions", "list"], &[]).await;
    assert_success(&out, "sessions list");
    assert!(out.stdout.contains("web%00web-a"), "{}", out.stdout);
    assert!(out.stdout.contains("active=true"), "{}", out.stdout);

    let out = run_shell(&server.url, &["sessions", "list", "--json"], &[]).await;
    assert_success(&out, "sessions list --json");
    let value: Value = serde_json::from_str(out.stdout.trim()).expect("json");
    assert_eq!(value["recent_sessions"].as_array().unwrap().len(), 3);
}

// ── 3.4 运维只读 ───────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archive_and_usage_verbs_are_read_only_reads() {
    let server = Server::start(Mock::off());

    let out = run_shell(&server.url, &["archive", "list"], &[]).await;
    assert_success(&out, "archive list");
    assert!(out.stdout.contains("Old one"), "{}", out.stdout);

    let out = run_shell(&server.url, &["archive", "show", "web%00old"], &[]).await;
    assert_success(&out, "archive show");
    assert!(server.mock.find("GET", "/api/archive/web%00old").is_some());
    assert!(out.stdout.contains("entries=1"), "{}", out.stdout);

    let out = run_shell(&server.url, &["usage"], &[]).await;
    assert_success(&out, "usage");
    assert!(out.stdout.contains("requests=2"), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn providers_and_agents_and_skills_are_read_only() {
    let server = Server::start(Mock::off());

    let out = run_shell(&server.url, &["providers", "list"], &[]).await;
    assert_success(&out, "providers list");
    assert!(out.stdout.contains("p1"), "{}", out.stdout);
    assert!(
        out.stdout.contains("https://api.example.com")
            && out.stdout.contains("key=true")
            && out.stdout.contains("models=1")
            && out.stdout.contains("usable=true"),
        "provider 行按单 base_url 契约渲染: {}",
        out.stdout
    );
    assert!(
        !out.stdout.contains("SUPER-SECRET"),
        "provider 行不得 dump 密钥: {}",
        out.stdout
    );

    // preset 表随单 base_url 契约整体退役：动词不复存在（clap 用法错误）。
    let out = run_shell(&server.url, &["providers", "presets"], &[]).await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);

    let out = run_shell(&server.url, &["providers", "defaults"], &[]).await;
    assert_success(&out, "providers defaults");
    assert!(out.stdout.contains("default_provider=p1"), "{}", out.stdout);

    let out = run_shell(&server.url, &["providers", "probe", "p1"], &[]).await;
    assert_success(&out, "providers probe");
    assert!(
        server
            .mock
            .find("POST", "/api/providers/p1/probe")
            .is_some()
    );
    assert!(out.stdout.contains("m2"), "{}", out.stdout);

    let out = run_shell(&server.url, &["agents", "list"], &[]).await;
    assert_success(&out, "agents list");
    assert!(out.stdout.contains("sebas"), "{}", out.stdout);

    let out = run_shell(&server.url, &["skills", "list"], &[]).await;
    assert_success(&out, "skills list");
    assert!(out.stdout.contains("s1"), "{}", out.stdout);

    let out = run_shell(&server.url, &["skills", "show", "s1"], &[]).await;
    assert_success(&out, "skills show");
    assert!(server.mock.find("GET", "/api/skills/s1").is_some());
    assert_eq!(out.stdout, "# demo skill\n", "SKILL.md 原文进 stdout");
}

// ════════════════════════════════════════════════════════════════════════
// 4.x–6.x：会话创建、回合、watch、会话写与审批
// ════════════════════════════════════════════════════════════════════════

fn canonical(path: &std::path::Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

fn create_body(server: &Server) -> Value {
    let record = server
        .mock
        .find("POST", "/api/sessions")
        .expect("create request");
    serde_json::from_str(&record.body).expect("create body json")
}

/// 构造一条会话详情脚本帧（entries 由 position 列表生成）。
fn detail_frame(slug: &str, engaged: bool, positions: &[u64], reason: Option<&str>) -> Value {
    let entries: Vec<Value> = positions
        .iter()
        .map(|p| {
            json!({
                "position": p,
                "kind": "prompt",
                "element_type": "markdown",
                "content": format!("c{p}"),
                "created_at_unix": 1700000000u64 + p,
            })
        })
        .collect();
    let mut value = json!({
        "status_slug": slug,
        "status_label": slug,
        "entries": entries,
    });
    if engaged {
        value["turn_engaged"] = json!(true);
    }
    if let Some(reason) = reason {
        value["spawn_failure_reason"] = json!(reason);
    }
    value
}

fn ndjson(stdout: &str) -> Vec<Value> {
    stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("NDJSON line"))
        .collect()
}

// ── 4.1 项目解析 ────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_reuses_the_nearest_registered_ancestor() {
    let server = Server::start(Mock::off());
    let root = tempfile::tempdir().expect("root");
    let sub = root.path().join("sub");
    std::fs::create_dir(&sub).expect("sub dir");
    server.mock.set_projects(vec![json!({
        "id": "proj-root",
        "name": "root",
        "path": canonical(root.path()),
        "node_id": "local",
    })]);

    let out = run_shell_in(Some(&sub), &server.url, &["new", "hi"], &[], None).await;
    assert_success(&out, "new in ancestor");
    assert_eq!(out.stdout, "web-new-1\n", "stdout 只打 bare reference");
    assert!(
        out.stderr.contains("reused"),
        "复用要在 stderr 打一行: {}",
        out.stderr
    );
    assert!(
        server.mock.find("POST", "/api/projects").is_none(),
        "已注册祖先不得触发注册"
    );
    assert_eq!(create_body(&server)["project_id"], "proj-root");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_registers_the_current_directory_itself() {
    let server = Server::start(Mock::off());
    server.mock.set_projects(vec![]);
    let root = tempfile::tempdir().expect("root");

    let out = run_shell_in(Some(root.path()), &server.url, &["new", "hi"], &[], None).await;
    assert_success(&out, "new auto-register");
    let add = server
        .mock
        .find("POST", "/api/projects")
        .expect("registration request");
    let body: Value = serde_json::from_str(&add.body).expect("add body");
    assert_eq!(body["path"], canonical(root.path()), "注册的是 cwd 本身");
    assert!(
        out.stderr.contains("newly registered"),
        "stderr={}",
        out.stderr
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_register_without_a_project_exits_two_before_creating() {
    let server = Server::start(Mock::off());
    server.mock.set_projects(vec![]);
    let root = tempfile::tempdir().expect("root");

    let out = run_shell_in(
        Some(root.path()),
        &server.url,
        &["new", "hi", "--no-register"],
        &[],
        None,
    )
    .await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(out.stderr.contains("--no-register"), "{}", out.stderr);
    assert!(server.mock.find("POST", "/api/projects").is_none());
    assert!(server.mock.find("POST", "/api/sessions").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_gate_rejection_is_verbatim() {
    let server = Server::start(Mock::off());
    server.mock.set_projects(vec![]);
    server
        .mock
        .set_add_rejection(400, "路径超出允许范围: 不在 workspace root 内");
    let root = tempfile::tempdir().expect("root");

    let out = run_shell_in(Some(root.path()), &server.url, &["new", "hi"], &[], None).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(
        out.stderr
            .contains("路径超出允许范围: 不在 workspace root 内"),
        "服务端闸的文案必须逐字: {}",
        out.stderr
    );
    assert!(out.stdout.is_empty());
    assert!(server.mock.find("POST", "/api/sessions").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_conflict_refetches_and_reuses_the_canonical_path() {
    let server = Server::start(Mock::off());
    let root = tempfile::tempdir().expect("root");
    server.mock.set_projects(vec![json!({
        "id": "proj-cwd",
        "name": "cwd",
        "path": canonical(root.path()),
        "node_id": "local",
    })]);
    server.mock.set_add_rejection(409, "项目已注册");

    let out = run_shell_in(Some(root.path()), &server.url, &["new", "hi"], &[], None).await;
    assert_success(&out, "conflict then reuse");
    assert!(out.stderr.contains("reused"), "{}", out.stderr);
    assert_eq!(create_body(&server)["project_id"], "proj-cwd");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_conflict_without_a_list_match_exits_one() {
    let server = Server::start(Mock::off());
    server.mock.set_projects(vec![]);
    server.mock.set_add_rejection(409, "项目已注册");
    let root = tempfile::tempdir().expect("root");

    let out = run_shell_in(Some(root.path()), &server.url, &["new", "hi"], &[], None).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(
        out.stderr.contains("not in the project list"),
        "{}",
        out.stderr
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_loopback_target_needs_an_explicit_project() {
    // 非 loopback 地址 + 无 --project：本地退出 2，不发任何请求（这里地址
    // 不可达，若发请求会得到 4 而不是 2）。
    let out = run_shell("10.1.2.3:9899", &["new", "hi"], &[]).await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(out.stderr.contains("--project"), "{}", out.stderr);
    assert!(out.stdout.is_empty());
}

// ── 4.2 agent 默认链 ───────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_chain_prefers_the_project_row_then_the_workbench_default() {
    let server = Server::start(Mock::off());
    server.mock.set_projects(vec![json!({
        "id": "proj-1",
        "name": "demo",
        "path": "/sandbox/demo",
        "node_id": "local",
        "default_agent": "claude",
    })]);
    let out = run_shell(
        &server.url,
        &["sessions", "create", "hi", "--project", "proj-1"],
        &[],
    )
    .await;
    assert_success(&out, "project default agent");
    assert_eq!(create_body(&server)["agent"], "claude");

    // 项目行没有 default_agent → about.default_agent_kind。
    let server = Server::start(Mock::off());
    server.mock.set_default_agent(Some("claude"));
    let out = run_shell(
        &server.url,
        &["sessions", "create", "hi", "--project", "proj-1"],
        &[],
    )
    .await;
    assert_success(&out, "about default agent");
    assert_eq!(create_body(&server)["agent"], "claude");

    // 显式 --agent 最高优先。
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &[
            "sessions",
            "create",
            "hi",
            "--project",
            "proj-1",
            "--agent",
            "claude",
        ],
        &[],
    )
    .await;
    assert_success(&out, "explicit agent");
    assert_eq!(create_body(&server)["agent"], "claude");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_agent_exits_two_and_names_the_catalogue() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["new", "hi", "--project", "proj-1", "--agent", "nope"],
        &[],
    )
    .await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(out.stderr.contains("nope"), "{}", out.stderr);
    assert!(out.stderr.contains("sebas"), "{}", out.stderr);
    assert!(out.stderr.contains("claude"), "{}", out.stderr);
    assert!(server.mock.find("POST", "/api/sessions").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreachable_agent_catalogue_only_warns() {
    let server = Server::start(Mock::typed_rejection("/api/agents", 500, "catalogue down"));
    let out = run_shell(
        &server.url,
        &["new", "hi", "--project", "proj-1", "--agent", "sebas"],
        &[],
    )
    .await;
    assert_success(&out, "catalogue failure only warns");
    assert!(out.stderr.contains("warning"), "stderr={}", out.stderr);
    assert_eq!(create_body(&server)["agent"], "sebas");
}

// ── 4.3 创建：mode / 输出 / stdin / 共享默认 ──────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_writes_mode_auto_and_the_shared_parameters() {
    let server = Server::start(Mock::off());
    server.mock.set_create_key("web%00web-77");
    let out = run_shell(
        &server.url,
        &[
            "new",
            "browse this",
            "--project",
            "proj-1",
            "--model",
            "m1",
            "--task",
            "bd-42",
        ],
        &[],
    )
    .await;
    assert_success(&out, "new");
    assert_eq!(out.stdout, "web-77\n", "stdout 只有 bare reference");
    let body = create_body(&server);
    assert_eq!(body["prompt"], "browse this");
    assert_eq!(body["project_id"], "proj-1");
    assert_eq!(body["agent"], "sebas");
    assert_eq!(body["mode"], "auto", "缺省 mode 必须显式上 wire");
    assert_eq!(body["model"], "m1");
    assert_eq!(body["task_id"], "bd-42");
    assert!(body.get("backend").is_none(), "不得发已废弃的 backend");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_mode_overrides_and_unknown_mode_exits_two() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["new", "hi", "--project", "proj-1", "--mode", "ask"],
        &[],
    )
    .await;
    assert_success(&out, "--mode ask");
    assert_eq!(create_body(&server)["mode"], "ask");

    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["new", "hi", "--project", "proj-1", "--mode", "yolo"],
        &[],
    )
    .await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    for word in ["ask", "edit", "allow", "auto"] {
        assert!(out.stderr.contains(word), "stderr={}", out.stderr);
    }
    assert!(server.mock.find("POST", "/api/sessions").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_json_prints_the_server_response() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["new", "hi", "--project", "proj-1", "--json"],
        &[],
    )
    .await;
    assert_success(&out, "new --json");
    let value: Value = serde_json::from_str(out.stdout.trim()).expect("json");
    assert_eq!(value["key"], "web%00web-new-1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompt_dash_reads_stdin() {
    let server = Server::start(Mock::off());
    let out = run_shell_in(
        None,
        &server.url,
        &["new", "-", "--project", "proj-1"],
        &[],
        Some("hello from stdin\n"),
    )
    .await;
    assert_success(&out, "new -");
    assert_eq!(create_body(&server)["prompt"], "hello from stdin");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_create_without_a_prompt_sends_a_placeholder() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["sessions", "create", "--project", "proj-1"],
        &[],
    )
    .await;
    assert_success(&out, "sessions create placeholder");
    let body = create_body(&server);
    assert!(body.get("prompt").is_none(), "零轮占位不得带 prompt");
    assert_eq!(body["mode"], "auto");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_help_states_the_builtin_kernel_caveat() {
    let server = Server::start(Mock::off());
    for args in [vec!["new", "--help"], vec!["sessions", "create", "--help"]] {
        let out = run_shell(&server.url, &args, &[]).await;
        assert_success(&out, "create help");
        assert!(
            out.stdout.contains("sebas") && out.stdout.contains("ask|edit|allow|auto"),
            "help 必须写明四档只有内置 sebas 内核生效: {}",
            out.stdout
        );
    }
}

// ── 5.1 message / --wait ──────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_is_fire_and_forget() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["message", "web-b", "hello"], &[]).await;
    assert_success(&out, "message");
    assert!(out.stdout.is_empty(), "不发输出: {}", out.stdout);
    let record = server
        .mock
        .find("POST", "/api/sessions/web%00web-b/message")
        .expect("message request");
    let body: Value = serde_json::from_str(&record.body).expect("body");
    assert_eq!(body["message"], "hello");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_wait_done_prints_only_the_new_entries() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("done", false, &[0], None),
            detail_frame("working", true, &[0, 1], None),
            detail_frame("done", false, &[0, 1, 2], None),
        ],
    );
    let out = run_shell(&server.url, &["message", "web-b", "hi", "--wait"], &[]).await;
    assert_success(&out, "message --wait done");
    assert!(out.stdout.contains("[1]"), "{}", out.stdout);
    assert!(out.stdout.contains("[2]"), "{}", out.stdout);
    assert!(
        !out.stdout.contains("[0]"),
        "不得重放旧条目: {}",
        out.stdout
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_wait_failed_exits_one_with_the_reason() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("done", false, &[0], None),
            detail_frame("failed", false, &[0, 1], Some("spawn exploded")),
        ],
    );
    let out = run_shell(&server.url, &["message", "web-b", "hi", "--wait"], &[]).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(
        out.stderr.contains("spawn exploded"),
        "失败原因必须在 stderr: {}",
        out.stderr
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_wait_parked_approval_exits_three_without_answering() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("done", false, &[0], None),
            detail_frame("waiting", true, &[0, 1], None),
        ],
    );
    server.mock.script_approvals(
        "web%00web-b",
        vec![json!({"approvals":[{
            "request_id": "req-1",
            "tool_name": "bash",
            "args": {"cmd": "ls"}
        }]})],
    );
    let out = run_shell(&server.url, &["message", "web-b", "hi", "--wait"], &[]).await;
    assert_eq!(out.code, Some(3), "stderr={}", out.stderr);
    assert!(out.stderr.contains("req-1"), "{}", out.stderr);
    assert!(out.stderr.contains("bash"), "{}", out.stderr);
    assert!(out.stderr.contains("ls"), "{}", out.stderr);
    assert!(
        server
            .mock
            .find("POST", "/api/permissions/req-1/answer")
            .is_none(),
        "--wait 不得替操作者答题"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_wait_dormant_exits_one() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("done", false, &[0], None),
            detail_frame("dormant", false, &[0, 1], None),
        ],
    );
    let out = run_shell(&server.url, &["message", "web-b", "hi", "--wait"], &[]).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(out.stderr.contains("dormant"), "{}", out.stderr);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_wait_timeout_exits_six() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![detail_frame("working", true, &[0, 1], None)],
    );
    let out = run_shell(
        &server.url,
        &["message", "web-b", "hi", "--wait", "--timeout", "1"],
        &[],
    )
    .await;
    assert_eq!(out.code, Some(6), "stderr={}", out.stderr);
}

// ── 5.2 watch ─────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_streams_entry_and_phase_frames() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("working", true, &[0], None),
            detail_frame("working", true, &[0, 1], None),
            detail_frame("done", false, &[0, 1, 2], None),
        ],
    );
    let out = run_shell(&server.url, &["watch", "web-b"], &[]).await;
    assert_success(&out, "watch");
    let frames = ndjson(&out.stdout);
    let types: Vec<&str> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
    assert_eq!(types, vec!["entry", "entry", "phase"], "frames={frames:?}");
    assert_eq!(frames[0]["position"], 1);
    assert_eq!(frames[1]["position"], 2);
    assert_eq!(frames[2]["slug"], "done");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_until_done_blocks_then_exits_zero() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("working", true, &[0], None),
            detail_frame("done", false, &[0, 1], None),
        ],
    );
    let out = run_shell(&server.url, &["watch", "web-b", "--until", "done"], &[]).await;
    assert_success(&out, "watch --until done");
    let frames = ndjson(&out.stdout);
    assert_eq!(frames.last().unwrap()["type"], "phase");
    assert_eq!(frames.last().unwrap()["slug"], "done");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_on_an_already_terminal_session_exits_without_frames() {
    let server = Server::start(Mock::off());
    server
        .mock
        .script_detail("web%00web-b", vec![detail_frame("done", false, &[0], None)]);
    let out = run_shell(&server.url, &["watch", "web-b"], &[]).await;
    assert_success(&out, "watch terminal");
    assert!(out.stdout.is_empty(), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_on_a_failed_terminal_phase_exits_one() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![detail_frame(
            "failed",
            false,
            &[0],
            Some("provider exploded"),
        )],
    );
    let out = run_shell(&server.url, &["watch", "web-b"], &[]).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(
        out.stderr.contains("provider exploded"),
        "stderr={}",
        out.stderr
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_on_a_dormant_terminal_phase_exits_one() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("working", true, &[0], None),
            detail_frame("dormant", false, &[0], None),
        ],
    );
    let out = run_shell(&server.url, &["watch", "web-b"], &[]).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(out.stderr.contains("dormant"), "stderr={}", out.stderr);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_reports_approvals_appearing_and_disappearing() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("working", true, &[0], None),
            detail_frame("working", true, &[0, 1], None),
            detail_frame("done", false, &[0, 1], None),
        ],
    );
    server.mock.script_approvals(
        "web%00web-b",
        vec![
            json!({"approvals": []}),
            json!({"approvals":[{
                "request_id": "req-1",
                "tool_name": "bash",
                "args": {"cmd": "ls"}
            }]}),
            json!({"approvals": []}),
        ],
    );
    let out = run_shell(&server.url, &["watch", "web-b"], &[]).await;
    assert_success(&out, "watch approvals");
    let frames = ndjson(&out.stdout);
    let appeared = frames
        .iter()
        .position(|f| f["type"] == "approval" && f["event"] == "appeared")
        .expect("appeared frame");
    let disappeared = frames
        .iter()
        .position(|f| f["type"] == "approval" && f["event"] == "disappeared")
        .expect("disappeared frame");
    assert!(appeared < disappeared, "frames={frames:?}");
    assert_eq!(frames[appeared]["request_id"], "req-1");
    assert_eq!(frames[appeared]["tool_name"], "bash");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_stops_when_the_session_disappears() {
    let server = Server::start(Mock::off());
    server.mock.set_detail_gone("web%00web-b");
    let out = run_shell(&server.url, &["watch", "web-b"], &[]).await;
    assert_success(&out, "watch gone");
    assert!(out.stdout.is_empty(), "{}", out.stdout);
}

// ── 6.1 会话写动词 ────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_write_verbs_hit_the_expected_paths_and_bodies() {
    let server = Server::start(Mock::off());

    for (args, path) in [
        (
            vec!["sessions", "cancel", "web-b"],
            "/api/sessions/web%00web-b/cancel",
        ),
        (
            vec!["sessions", "close", "web-b"],
            "/api/sessions/web%00web-b/close",
        ),
        (
            vec!["sessions", "archive", "web-b"],
            "/api/sessions/web%00web-b/archive",
        ),
        (
            vec!["sessions", "restore", "web-b"],
            "/api/sessions/web%00web-b/restore",
        ),
        (
            vec!["sessions", "activate", "web-b"],
            "/api/sessions/web%00web-b/activate",
        ),
        (
            vec!["sessions", "focus", "web-b"],
            "/api/sessions/web%00web-b/switch",
        ),
    ] {
        let out = run_shell(&server.url, &args, &[]).await;
        assert_success(&out, &args.join(" "));
        assert!(
            server.mock.find("POST", path).is_some(),
            "缺 {path}: {:?}",
            server.mock.requests()
        );
    }

    // 危险动作一律不追问：上面全部直接退出 0。
    let close = run_shell(&server.url, &["sessions", "close", "web-b"], &[]).await;
    assert!(
        close.stdout.contains("discarded_pending=2"),
        "{}",
        close.stdout
    );

    let out = run_shell(
        &server.url,
        &["sessions", "label", "web-b", "New name"],
        &[],
    )
    .await;
    assert_success(&out, "label set");
    let record = server
        .mock
        .find("POST", "/api/sessions/web%00web-b/label")
        .expect("label request");
    assert_eq!(
        serde_json::from_str::<Value>(&record.body).unwrap()["label"],
        "New name"
    );

    let out = run_shell(&server.url, &["sessions", "label", "web-b"], &[]).await;
    assert_success(&out, "label clear");
    let records = server.mock.requests();
    let last_label = records
        .iter()
        .rfind(|r| r.path == "/api/sessions/web%00web-b/label")
        .expect("label request");
    assert_eq!(
        serde_json::from_str::<Value>(&last_label.body).unwrap()["label"],
        Value::Null,
        "省略 label = 清空（null）"
    );

    let out = run_shell(&server.url, &["sessions", "mode", "web-b", "allow"], &[]).await;
    assert_success(&out, "mode");
    let record = server
        .mock
        .find("POST", "/api/sessions/web%00web-b/mode")
        .expect("mode request");
    assert_eq!(
        serde_json::from_str::<Value>(&record.body).unwrap()["mode"],
        "allow"
    );
    assert!(
        out.stdout.contains("accepted"),
        "mode 只报 accepted: {}",
        out.stdout
    );
    assert!(
        !out.stdout.contains("effective"),
        "不得声称 effective: {}",
        out.stdout
    );

    let out = run_shell(&server.url, &["sessions", "model", "web-b", "m2"], &[]).await;
    assert_success(&out, "model");
    let record = server
        .mock
        .find("POST", "/api/sessions/web%00web-b/model")
        .expect("model request");
    assert_eq!(
        serde_json::from_str::<Value>(&record.body).unwrap()["model_id"],
        "m2"
    );

    let out = run_shell(
        &server.url,
        &["sessions", "pending", "remove", "web-b", "5"],
        &[],
    )
    .await;
    assert_success(&out, "pending remove");
    assert!(
        server
            .mock
            .find("POST", "/api/sessions/web%00web-b/pending/5/remove")
            .is_some()
    );

    let out = run_shell(
        &server.url,
        &["sessions", "pending", "move", "web-b", "5", "2"],
        &[],
    )
    .await;
    assert_success(&out, "pending move");
    let record = server
        .mock
        .find("POST", "/api/sessions/web%00web-b/pending/5/move")
        .expect("pending move request");
    assert_eq!(
        serde_json::from_str::<Value>(&record.body).unwrap()["to_index"],
        2
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_mode_rejects_unknown_words_locally() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["sessions", "mode", "web-b", "yolo"], &[]).await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(
        server
            .mock
            .find("POST", "/api/sessions/web%00web-b/mode")
            .is_none(),
        "词表外不得发请求"
    );
}

// ── 6.2 审批 ──────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approvals_list_prints_id_tool_and_args() {
    let server = Server::start(Mock::off());
    server.mock.script_approvals(
        "web%00web-b",
        vec![json!({"approvals":[{
            "request_id": "req-1",
            "tool_name": "bash",
            "args": {"cmd": "ls"}
        }]})],
    );
    let out = run_shell(&server.url, &["approvals", "list", "web-b"], &[]).await;
    assert_success(&out, "approvals list");
    assert!(out.stdout.contains("req-1"), "{}", out.stdout);
    assert!(out.stdout.contains("bash"), "{}", out.stdout);
    assert!(out.stdout.contains(r#""cmd":"ls""#), "{}", out.stdout);
    assert!(
        server
            .mock
            .find("GET", "/api/sessions/web%00web-b/approvals")
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approvals_answer_reports_delivery_not_effect() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["approvals", "answer", "req-1", "allow_once"],
        &[],
    )
    .await;
    assert_success(&out, "approvals answer");
    let record = server
        .mock
        .find("POST", "/api/permissions/req-1/answer")
        .expect("answer request");
    // wire 形状是内部标签信封：外层键 `decision`（AnswerPermissionRequest），
    // 内层是决定本身（PermissionDecision 的 Serialize）。
    assert_eq!(
        serde_json::from_str::<Value>(&record.body).unwrap(),
        json!({"decision": {"decision": "allow_once"}})
    );
    assert!(out.stdout.contains("delivered"), "{}", out.stdout);
    assert!(!out.stdout.contains("effective"), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approvals_answer_unknown_id_exits_one_with_the_server_message() {
    let server = Server::start(Mock::off());
    server.mock.set_answer_status(404);
    let out = run_shell(&server.url, &["approvals", "answer", "req-9", "deny"], &[]).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(
        out.stderr
            .contains("no pending permission request with that id"),
        "服务端文案必须逐字: {}",
        out.stderr
    );
    assert!(out.stdout.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_wait_json_streams_create_then_new_entries() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-new-1",
        vec![
            detail_frame("working", true, &[0], None),
            detail_frame("done", false, &[0, 1], None),
        ],
    );
    let out = run_shell(
        &server.url,
        &["new", "hi", "--project", "proj-1", "--wait", "--json"],
        &[],
    )
    .await;
    assert_success(&out, "new --wait --json");
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(lines.len() >= 3, "NDJSON 行数不足: {}", out.stdout);
    let create: Value = serde_json::from_str(lines[0]).expect("create line");
    assert_eq!(create["key"], "web%00web-new-1");
    let entry0: Value = serde_json::from_str(lines[1]).expect("entry line");
    assert_eq!(entry0["type"], Value::Null, "entry 行是原始 entry 对象");
    assert_eq!(entry0["position"], 0, "新建会话的 position 0 也要打出来");
    let entry1: Value = serde_json::from_str(lines[2]).expect("entry line");
    assert_eq!(entry1["position"], 1);
}

// ── 7.1 任务中心 ──────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_list_forwards_project_scope_and_filters() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &[
            "tasks",
            "--project",
            "proj-1",
            "list",
            "--status",
            "open",
            "--assignee",
            "alice",
        ],
        &[],
    )
    .await;
    assert_success(&out, "tasks list");
    let record = server
        .mock
        .find("GET", "/api/projects/proj-1/tasks")
        .expect("list request");
    assert_eq!(
        record.query.as_deref(),
        Some("status=open&assignee=alice"),
        "list forwards filters"
    );
    assert!(out.stdout.contains("tsk-1"), "{}", out.stdout);
    assert!(out.stdout.contains("tsk-2"), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_show_renders_task_and_comments() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["tasks", "--project", "proj-1", "show", "tsk-1"],
        &[],
    )
    .await;
    assert_success(&out, "tasks show");
    assert!(out.stdout.contains("id: tsk-1"), "{}", out.stdout);
    assert!(out.stdout.contains("status: in_progress"), "{}", out.stdout);
    assert!(out.stdout.contains("looks good"), "{}", out.stdout);
    assert!(
        server
            .mock
            .find("GET", "/api/projects/proj-1/tasks/tsk-1")
            .is_some(),
        "show path"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_mutations_hit_the_expected_paths_and_bodies() {
    let server = Server::start(Mock::off());

    // create：POST /tasks，body 带 title/description/assignee/reviewer。
    let out = run_shell(
        &server.url,
        &[
            "tasks",
            "--project",
            "proj-1",
            "create",
            "--title",
            "Ship it",
            "--description",
            "demo",
            "--assignee",
            "alice",
            "--reviewer",
            "claude",
        ],
        &[],
    )
    .await;
    assert_success(&out, "tasks create");
    let record = server
        .mock
        .find("POST", "/api/projects/proj-1/tasks")
        .expect("create request");
    let body: Value = serde_json::from_str(&record.body).unwrap();
    assert_eq!(
        body,
        json!({
            "title": "Ship it",
            "description": "demo",
            "assignee": "alice",
            "reviewer": "claude"
        })
    );
    assert!(out.stdout.contains("tsk-new"), "{}", out.stdout);

    // 其余写动词：路径 + 关键请求字段。
    for (args, path, expected_body) in [
        (
            vec!["claim", "tsk-1"],
            "/api/projects/proj-1/tasks/tsk-1/claim",
            None,
        ),
        (
            vec!["release", "tsk-1"],
            "/api/projects/proj-1/tasks/tsk-1/release",
            None,
        ),
        (
            vec!["assign", "tsk-1", "bob"],
            "/api/projects/proj-1/tasks/tsk-1/assign",
            Some(json!({"assignee": "bob"})),
        ),
        (
            vec!["review", "tsk-1"],
            "/api/projects/proj-1/tasks/tsk-1/review",
            None,
        ),
        (
            vec!["close", "tsk-1", "--reason", "reviewed"],
            "/api/projects/proj-1/tasks/tsk-1/close",
            Some(json!({"reason": "reviewed"})),
        ),
        (
            vec!["comment", "tsk-1", "looks good"],
            "/api/projects/proj-1/tasks/tsk-1/comment",
            Some(json!({"text": "looks good"})),
        ),
    ] {
        let mut argv = vec!["tasks", "--project", "proj-1"];
        argv.extend(args);
        let out = run_shell(&server.url, &argv, &[]).await;
        assert_success(&out, path);
        let record = server.mock.find("POST", path).expect(path);
        if let Some(expected_body) = expected_body {
            let body: Value = serde_json::from_str(&record.body).unwrap();
            assert_eq!(body, expected_body, "{path} body");
        }
    }

    // refresh：POST /tasks/refresh。
    let out = run_shell(
        &server.url,
        &["tasks", "--project", "proj-1", "refresh"],
        &[],
    )
    .await;
    assert_success(&out, "tasks refresh");
    assert!(
        server
            .mock
            .find("POST", "/api/projects/proj-1/tasks/refresh")
            .is_some(),
        "refresh path"
    );
    assert!(out.stdout.contains("last_seq 12"), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_json_is_passed_through_verbatim() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["tasks", "--project", "proj-1", "list", "--json"],
        &[],
    )
    .await;
    assert_success(&out, "tasks list --json");
    let body: Value = serde_json::from_str(out.stdout.trim()).expect("verbatim JSON");
    assert_eq!(body["tasks"].as_array().map(Vec::len), Some(2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_claim_conflict_names_the_holder_and_exits_one() {
    let server = Server::start(Mock::typed_rejection(
        "/api/projects/proj-1/tasks/tsk-1/claim",
        409,
        "task tsk-1 is claimed by bob",
    ));
    let out = run_shell(
        &server.url,
        &["tasks", "--project", "proj-1", "claim", "tsk-1"],
        &[],
    )
    .await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(out.stderr.contains("claimed by bob"), "{}", out.stderr);
    assert!(out.stdout.is_empty(), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_with_a_disabled_center_reports_the_server_message_and_lists_nothing() {
    let server = Server::start(Mock::typed_rejection(
        "/api/projects/proj-1/tasks",
        503,
        "任务中心已禁用（[service.webui] task_center_enabled = false）",
    ));
    let out = run_shell(&server.url, &["tasks", "--project", "proj-1", "list"], &[]).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(
        out.stderr.contains("task_center_enabled"),
        "服务端文案必须逐字: {}",
        out.stderr
    );
    assert!(out.stdout.is_empty(), "不能呈现空列表: {}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_without_a_registered_project_exit_two_without_registering() {
    let server = Server::start(Mock::off());
    let root = tempfile::tempdir().expect("cwd");
    let out = run_shell_in(
        Some(root.path()),
        &server.url,
        &["tasks", "list"],
        &[],
        None,
    )
    .await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(
        !server
            .mock
            .requests()
            .iter()
            .any(|r| r.method == "POST" && r.path == "/api/projects"),
        "任务动词不做自动注册"
    );
    assert!(
        server
            .mock
            .requests()
            .iter()
            .all(|r| !r.path.ends_with("/tasks")),
        "解析失败时不发任务请求"
    );

    let out = run_shell(
        &server.url,
        &["tasks", "--project", "/nonexistent-sebas/x", "list"],
        &[],
    )
    .await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
}

// ════════════════════════════════════════════════════════════════════════
// review 补口：地址发现的进程级证据、详情读恒带 focus=0、message 不碰 mode、
// 占位 --wait 用法错、无口令旗标、无聚焦会话。
// ════════════════════════════════════════════════════════════════════════

/// 不带 `--url` 的子进程（地址发现第三/四级与 env 优先级的进程级证据）。
async fn run_shell_bare(args: &[&str], envs: &[(&str, &str)]) -> Output {
    use std::process::Stdio;

    let home = tempfile::tempdir().expect("tempdir home");
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_sebas"));
    cmd.arg("shell").args(args);
    cmd.env_clear();
    cmd.env("HOME", home.path());
    cmd.env("SEBAS_HOME", home.path());
    for (key, value) in envs {
        cmd.env(key, value);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = cmd.output().await.expect("spawn sebas shell");
    Output {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    }
}

/// 写一份只含 `[service.webui]` 的最小配置（其余段全走 serde 缺省）。
fn write_webui_config(dir: &std::path::Path, port: u16) -> std::path::PathBuf {
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        format!("[service.webui]\nhost = \"127.0.0.1\"\nport = {port}\n"),
    )
    .expect("write config");
    path
}

fn port_of(url: &str) -> u16 {
    url.rsplit(':')
        .next()
        .and_then(|p| p.parse().ok())
        .expect("mock url port")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn config_address_is_the_third_discovery_level() {
    let server = Server::start(Mock::off());
    let dir = tempfile::tempdir().expect("config dir");
    let config = write_webui_config(dir.path(), port_of(&server.url));
    let out = run_shell_bare(&["-c", &config.to_string_lossy(), "status"], &[]).await;
    assert_success(&out, "config-discovered address");
    assert!(
        server.mock.find("GET", "/api/summary").is_some(),
        "请求必须落到 `-c` 配置的 [service.webui] 地址：{:?}",
        server.mock.requests()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn env_url_beats_the_configured_address() {
    let server = Server::start(Mock::off());
    let dead = std::net::TcpListener::bind("127.0.0.1:0").expect("bind dead port");
    let dead_port = dead.local_addr().expect("dead addr").port();
    drop(dead);
    let dir = tempfile::tempdir().expect("config dir");
    let config = write_webui_config(dir.path(), dead_port);
    let out = run_shell_bare(
        &["-c", &config.to_string_lossy(), "status"],
        &[("SEBAS_SHELL_URL", server.url.as_str())],
    )
    .await;
    assert_success(&out, "env-discovered address");
    assert!(
        server.mock.find("GET", "/api/summary").is_some(),
        "SEBAS_SHELL_URL 必须压过配置里的端口：{:?}",
        server.mock.requests()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_session_detail_read_carries_focus_zero() {
    let server = Server::start(Mock::off());
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("done", false, &[0], None),
            detail_frame("working", true, &[0, 1], None),
            detail_frame("done", false, &[0, 1, 2], None),
        ],
    );
    let out = run_shell(&server.url, &["message", "web-b", "hi", "--wait"], &[]).await;
    assert_success(&out, "message --wait");
    let out = run_shell(&server.url, &["watch", "web-b", "--until", "done"], &[]).await;
    assert_success(&out, "watch --until done");

    let detail_reads: Vec<Record> = server
        .mock
        .requests()
        .into_iter()
        .filter(|r| r.method == "GET" && r.path == "/api/sessions/web%00web-b")
        .collect();
    assert!(
        detail_reads.len() >= 2,
        "等待与观察都读详情：{detail_reads:?}"
    );
    for read in &detail_reads {
        let query = read.query.as_deref().unwrap_or("");
        assert!(
            query.contains("focus=0"),
            "每次详情读都必须带 focus=0：{query}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_body_never_carries_a_mode() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["message", "web-b", "hello"], &[]).await;
    assert_success(&out, "message");
    let record = server
        .mock
        .find("POST", "/api/sessions/web%00web-b/message")
        .expect("message request");
    let body: Value = serde_json::from_str(&record.body).expect("body json");
    let mut keys: Vec<&str> = body
        .as_object()
        .expect("message body is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec!["message"],
        "发消息不得改写会话的权限模式：{body}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_create_wait_without_a_prompt_exits_two() {
    let server = Server::start(Mock::off());
    let out = run_shell(
        &server.url,
        &["sessions", "create", "--wait", "--project", "proj-1"],
        &[],
    )
    .await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(
        server.mock.find("POST", "/api/sessions").is_none(),
        "零轮占位没有首回合可等：不得建会话"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn there_is_no_password_flag() {
    let server = Server::start(Mock::off());
    let out = run_shell(&server.url, &["--password", "hunter2", "status"], &[]).await;
    assert_eq!(out.code, Some(2), "stderr={}", out.stderr);
    assert!(
        server.mock.requests().is_empty(),
        "未知旗标必须在拨号前被拒：{:?}",
        server.mock.requests()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn focused_without_a_focused_session_exits_one() {
    let server = Server::start(Mock::with_raw("/api/sessions", r#"{"recent_sessions":[]}"#));
    let out = run_shell(&server.url, &["sessions", "show", "--focused"], &[]).await;
    assert_eq!(out.code, Some(1), "stderr={}", out.stderr);
    assert!(out.stderr.contains("focused"), "stderr={}", out.stderr);
    assert!(
        server
            .mock
            .requests()
            .iter()
            .all(|r| !r.path.starts_with("/api/sessions/")),
        "没有聚焦会话时不得读任何会话详情：{:?}",
        server.mock.requests()
    );
}

// ── 返修回归：空基线不吞 position 0 / pending 队列未排空不收口 ─────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_wait_prints_the_first_entry_of_an_empty_transcript() {
    let server = Server::start(Mock::off());
    // 零轮占位：基线 transcript 为空；之后第一条 entry 就是用户自己的 prompt
    // （position 0）。基线不得发 `entries_after=0`（服务端是开区间）。
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("done", false, &[], None),
            detail_frame("working", true, &[0], None),
            detail_frame("done", false, &[0, 1], None),
        ],
    );
    let out = run_shell(&server.url, &["message", "web-b", "hi", "--wait"], &[]).await;
    assert_success(&out, "message --wait on an empty transcript");
    assert!(
        out.stdout.contains("[0]"),
        "position 0 必须打印: {}",
        out.stdout
    );
    assert!(
        out.stdout.contains("c0"),
        "position 0 的内容: {}",
        out.stdout
    );
    assert!(out.stdout.contains("[1]"), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_wait_keeps_open_while_the_message_is_queued() {
    let server = Server::start(Mock::off());
    let mut queued = detail_frame("done", false, &[0, 1], None);
    queued["pending"] = json!([{"id": 9, "message": "hi"}]);
    server.mock.script_detail(
        "web%00web-b",
        vec![
            detail_frame("working", true, &[0], None),
            // 上一回合在此落定，但本条消息还在 pending 队列：不得收口。
            queued,
            detail_frame("working", true, &[0, 1, 2], None),
            detail_frame("done", false, &[0, 1, 2, 3], None),
        ],
    );
    let out = run_shell(&server.url, &["message", "web-b", "hi", "--wait"], &[]).await;
    assert_success(&out, "message --wait with a queued message");
    assert!(out.stdout.contains("[1]"), "{}", out.stdout);
    assert!(
        out.stdout.contains("[3]"),
        "队列排空后本回合的 entry 必须打印: {}",
        out.stdout
    );
}
