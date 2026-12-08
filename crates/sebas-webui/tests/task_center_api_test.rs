#![cfg(unix)]
// 串行化锁是文件级 env 隔离的意图（跨 await 持有正是目的），不是竞态。
#![allow(clippy::await_holding_lock)]
//! agent-task-center 接力 1：HTTP/WS 契约的确定性集成测试。
//!
//! 与 `task_center_integration_test.rs`（真实 `bd`、`#[ignore]`）互补：本文件
//! 用**假 `bd` 桩**（POSIX sh，canned 输出 + 调用日志）覆盖 spec 里必须逐条
//! 钉住的边界，且能在普通 `cargo test` 里确定性跑：
//!
//! - 「Claim is atomic」：409 点名当前持有者、同 actor 幂等 200、release 回队列；
//! - 「Assignee vocabulary」：未知 principal 400 且**不调** `bd`，agent kind 放行；
//! - 「Close is gated」：非 reviewer agent 403（`bd close` 未被调用）、reviewer
//!   agent 放行、人类恒放行；agent 身份 = config 种子 ∪ Settings store 行（P2-1）；
//! - 「Beads initialization is lazy」：首次访问才 `bd init`、已有 `.beads/`
//!   不重建、init 失败以 503 + stderr 原文内联呈现；**已确保项目不再 spawn**
//!   （P3-2）；
//! - 「Real-time board refresh」：多客户端订阅同一条泵（fan-out），单个客户端
//!   掉线不影响其余订阅者；
//! - 「Single-machine multi-agent scope」：refresh 把事件游标重基线到 journal
//!   head（不再重放陈旧事件）、journal 截断时用错误自带的 `head` 恢复（P2-2）、
//!   远端项目如实 400。

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// `SEBAS_BD_BIN` 是进程级环境变量：本文件的用例串行，避免桩路径互相踩。
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn env_guard() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

const SCRIPT: &str = r#"#!/bin/sh
DATA='__DATA__'
printf '%s\n' "$*" >> "$DATA/invocations.log"

# 全局 flag（-C/--actor 带值）先跳过，第一个其它词才是子命令。
sub=''
skip=''
for a in "$@"; do
  if [ -n "$skip" ]; then skip=''; continue; fi
  case "$a" in
    -C|--actor) skip=1 ;;
    --json|--no-color|--non-interactive) ;;
    *) sub="$a"; break ;;
  esac
done

emit() {
  [ -f "$DATA/$1" ] && cat "$DATA/$1"
  return 0
}

# 预置 `<sub>.err` 即让该子命令以非零退出（stderr 原文透传）。
fail_if_seeded() {
  if [ -f "$DATA/$1.err" ]; then cat "$DATA/$1.err" >&2; exit 1; fi
}

case "$sub" in
  init)
    fail_if_seeded init
    mkdir -p ./.beads
    exit 0
    ;;
  config) exit 0 ;;
  list) fail_if_seeded list; emit list.json; exit 0 ;;
  show) fail_if_seeded show; emit show.json; exit 0 ;;
  create) fail_if_seeded create; emit create.json; exit 0 ;;
  update)
    case "$*" in
      *--claim*) fail_if_seeded claim; emit claim.json ;;
      *--add-label*) fail_if_seeded review; emit review.json ;;
      *) echo "unexpected update: $*" >&2; exit 2 ;;
    esac
    exit 0
    ;;
  unclaim) fail_if_seeded unclaim; emit unclaim.json; exit 0 ;;
  assign) fail_if_seeded assign; emit assign.json; exit 0 ;;
  close) fail_if_seeded close; emit close.json; exit 0 ;;
  comment) fail_if_seeded comment; emit comment.json; exit 0 ;;
  events)
    fail_if_seeded events
    since=0
    prev=''
    for a in "$@"; do
      if [ "$prev" = '--since' ]; then since="$a"; fi
      prev="$a"
    done
    if [ -f "$DATA/events.ndjson" ]; then
      while IFS= read -r line; do
        [ -z "$line" ] && continue
        seq=$(printf '%s' "$line" | sed -n 's/.*"seq":\([0-9][0-9]*\).*/\1/p')
        if [ -n "$seq" ] && [ "$seq" -gt "$since" ]; then printf '%s\n' "$line"; fi
      done < "$DATA/events.ndjson"
    fi
    exit 0
    ;;
  *) echo "unknown command: $sub" >&2; exit 2 ;;
esac
"#;

/// 假 `bd`：脚本 + 数据目录（canned 输出 + 调用日志）。
struct FakeBd {
    root: tempfile::TempDir,
}

impl FakeBd {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let script = SCRIPT.replace("__DATA__", &data.display().to_string());
        write_script(&root.path().join("bd"), &script);
        Self { root }
    }

    fn bin(&self) -> PathBuf {
        self.root.path().join("bd")
    }

    fn data(&self) -> PathBuf {
        self.root.path().join("data")
    }

    /// 预置一次命令的 stdout（`name` 如 `list.json`）或失败 stderr
    /// （`name` 以 `.err` 结尾即让该子命令非零退出）。
    fn seed(&self, name: &str, content: &str) {
        std::fs::write(self.data().join(name), content).unwrap();
    }

    /// 预置 events journal（每行一条 NDJSON）。
    fn seed_events(&self, lines: &[String]) {
        let mut body = lines.join("\n");
        if !body.is_empty() {
            body.push('\n');
        }
        self.seed("events.ndjson", &body);
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.data().join("invocations.log")).unwrap_or_default()
    }

    fn invocation_count(&self, needle: &str) -> usize {
        self.log()
            .lines()
            .filter(|line| line.contains(needle))
            .count()
    }
}

fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

struct App {
    base: String,
    http: reqwest::Client,
    project_id: String,
    project_dir: PathBuf,
    _root: tempfile::TempDir,
}

/// 装配一个指向假 `bd` 的 WebUI（项目注册表用 `FakeBackend` 的内存域，
/// 不触进程级状态库）。
///
/// `store_agents` 模拟 Settings → Agents 里建的 agent kind（`agents` 域的
/// store 行，P2-1：config 种子之外的 agent 身份来源）。
async fn spawn_app_with(
    bd: &FakeBd,
    agent_kinds: &[&str],
    store_agents: &[&str],
    node_id: &str,
) -> App {
    // 必须在构造 WebUiState（`BeadsClient::new()` 读 env）之前落地。
    unsafe { std::env::set_var(sebas_webui::beads_client::BD_BIN_ENV, bd.bin()) };

    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("task-center-project");
    std::fs::create_dir_all(&project_dir).unwrap();

    let backend = Arc::new(sebas_webui::session_backend::FakeBackend::new());
    let project_id = backend.seed_project(node_id, project_dir.to_str().unwrap());
    if !store_agents.is_empty() {
        let rows: Vec<Value> = store_agents.iter().map(|id| json!({ "id": id })).collect();
        backend.set_state_domain("agents", Some(json!({ "agents": rows })));
    }
    let backend: Arc<dyn sebas_webui::SessionBackend> = backend;

    let kinds = Arc::new(sebas_webui::agent_kinds::ConfigAgentKindProvider::new(
        agent_kinds
            .iter()
            .map(|slug| sebas_webui::agent_kinds::AgentKindSource {
                slug: (*slug).to_string(),
                command: vec![(*slug).to_string()],
                display: None,
            })
            .collect(),
    ));

    let app = sebas_webui::build_router_with(
        backend,
        sebas_webui::models::RouterInfo::default(),
        sebas_dispatch::CardConfig::default(),
        sebas_webui::WebUiOptions {
            agent_kinds: kinds,
            workspace_root: root.path().to_path_buf(),
            ..Default::default()
        },
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    App {
        base: format!("http://{addr}"),
        http: reqwest::Client::new(),
        project_id,
        project_dir,
        _root: root,
    }
}

async fn spawn_app(bd: &FakeBd, agent_kinds: &[&str]) -> App {
    spawn_app_with(bd, agent_kinds, &[], sebas_webui::projects::LOCAL_NODE_ID).await
}

impl App {
    fn tasks_url(&self) -> String {
        format!("{}/api/projects/{}/tasks", self.base, self.project_id)
    }
}

async fn http_json(
    http: &reqwest::Client,
    method: reqwest::Method,
    url: String,
    body: Option<Value>,
) -> (reqwest::StatusCode, Value) {
    let mut request = http.request(method, url);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.expect("http request");
    let status = response.status();
    let value = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, value)
}

async fn next_frame(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("timed out waiting for a WebSocket frame")
            .expect("websocket stream ended")
            .expect("websocket error");
        if let Message::Text(text) = msg {
            return serde_json::from_str(&text).expect("frame must be JSON");
        }
    }
}

async fn watch(
    base: &str,
    project_id: &str,
    id: u64,
) -> impl SinkExt<Message>
+ StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
+ Unpin {
    let url = format!("{}/ws", base.replacen("http://", "ws://", 1))
        .into_client_request()
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async(url)
        .await
        .expect("ws connect");
    ws.send(Message::Text(
        json!({
            "id": id,
            "method": "tasks.watch",
            "params": { "project_id": project_id },
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    ws
}

fn event_line(seq: i64) -> String {
    json!({
        "seq": seq,
        "ts": format!("2026-11-24T12:00:0{seq}Z"),
        "op": "update",
        "issue_id": format!("tsk-{seq}"),
        "issue": {
            "id": format!("tsk-{seq}"),
            "title": format!("task {seq}"),
            "status": "open",
        },
    })
    .to_string()
}

fn issue(status: &str, assignee: Option<&str>, reviewer: Option<&str>) -> String {
    let mut value = json!({
        "id": "tsk-1",
        "title": "T",
        "status": status,
        "labels": ["in-review"],
    });
    if let Some(assignee) = assignee {
        value["assignee"] = json!(assignee);
    }
    if let Some(reviewer) = reviewer {
        value["metadata"] = json!({ "reviewer": reviewer });
    }
    format!("[{value}]")
}

fn app_bd_log(bd: &FakeBd) -> String {
    bd.log()
}

// ---------------------------------------------------------------------------
// Claim is atomic and delegated to beads
// ---------------------------------------------------------------------------

#[tokio::test]
async fn claim_race_returns_409_naming_the_current_holder() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "claim.err",
        "Error updating tsk-1: issue already claimed: already assigned to \"claude\" — coordinate\n",
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/claim", app.tasks_url()),
        None,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "already_claimed", "{body}");
    assert_eq!(body["holder"], "claude", "409 必须点名当前持有者: {body}");
}

#[tokio::test]
async fn claim_is_idempotent_for_the_same_actor() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "claim.json",
        r#"[{"id":"tsk-1","title":"T","status":"in_progress","assignee":"admin"}]"#,
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/claim", app.tasks_url()),
        None,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["status"], "in_progress", "{body}");
    assert_eq!(body["assignee"], "admin", "{body}");
    // lean-workbench-phase1：无登录 → 没有可信调用者，bd 不带 `--actor`。
    let log = app_bd_log(&bd);
    assert!(log.contains("update tsk-1 --claim"), "{log}");
    assert!(!log.contains("--actor"), "无身份阶段不得伪造 actor: {log}");
}

#[tokio::test]
async fn release_returns_the_task_to_the_public_queue() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "unclaim.json",
        r#"[{"id":"tsk-1","title":"T","status":"open"}]"#,
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/release", app.tasks_url()),
        None,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["status"], "open", "释放必须回到 open: {body}");
    assert!(
        app_bd_log(&bd).contains("unclaim tsk-1"),
        "{:?}",
        app_bd_log(&bd)
    );
}

/// P3-1：assign / unclaim 的撞车措辞（`held by "X"` / `is held by X;`）也是
/// 409 + 点名持有者，而不是掉进 500。
#[tokio::test]
async fn assign_and_release_conflicts_surface_as_409_naming_the_holder() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "assign.err",
        "cannot reassign tsk-1: held by \"claude\" (in_progress)\n",
    );
    bd.seed(
        "unclaim.err",
        "issue claimed by a different actor: tsk-1 is held by claude; reclaim or use --force\n",
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/assign", app.tasks_url()),
        Some(json!({ "assignee": "claude" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["holder"], "claude", "{body}");

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/release", app.tasks_url()),
        None,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["holder"], "claude", "{body}");
}

// ---------------------------------------------------------------------------
// Assignee vocabulary is validated at the WebUI boundary
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unknown_assignee_is_rejected_without_invoking_bd() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/assign", app.tasks_url()),
        Some(json!({ "assignee": "nobody" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|message| message.contains("nobody")),
        "400 必须点名未知 principal: {body}"
    );
    assert!(
        app_bd_log(&bd).is_empty(),
        "词表拒绝必须发生在调 bd 之前: {}",
        app_bd_log(&bd)
    );
}

#[tokio::test]
async fn configured_agent_kind_is_a_valid_assignee() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "assign.json",
        r#"{"id":"tsk-1","title":"T","status":"open","assignee":"claude"}"#,
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/assign", app.tasks_url()),
        Some(json!({ "assignee": "claude" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["assignee"], "claude", "{body}");
    assert!(
        app_bd_log(&bd).contains("assign tsk-1 claude"),
        "{:?}",
        app_bd_log(&bd)
    );
}

/// P2-1：词表与评审闸门共用 agent 身份集合——Settings store 里建的 agent
/// kind（不在 config 种子内）同样是合法 assignee。
#[tokio::test]
async fn store_agent_row_is_a_valid_assignee() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "assign.json",
        r#"{"id":"tsk-1","title":"T","status":"open","assignee":"codex"}"#,
    );
    let app = spawn_app_with(
        &bd,
        &["claude"],
        &["codex"],
        sebas_webui::projects::LOCAL_NODE_ID,
    )
    .await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/assign", app.tasks_url()),
        Some(json!({ "assignee": "codex" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["assignee"], "codex", "{body}");
}

// ---------------------------------------------------------------------------
// Built-in `sebas` is part of the principal vocabulary (own-sebas-agent 6b)
// ---------------------------------------------------------------------------

/// 内置 `sebas`（与 `/api/agents` 的常驻行同源）是合法 assignee：产品默认
/// agent 必须能认领任务，哪怕它既不在 config 种子也不在 store 行里。
#[tokio::test]
async fn builtin_sebas_is_a_valid_assignee() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "assign.json",
        r#"{"id":"tsk-1","title":"T","status":"open","assignee":"sebas"}"#,
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/assign", app.tasks_url()),
        Some(json!({ "assignee": "sebas" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["assignee"], "sebas", "{body}");
    assert!(
        app_bd_log(&bd).contains("assign tsk-1 sebas"),
        "{:?}",
        app_bd_log(&bd)
    );
}

/// 内置 `sebas` 同样是合法 reviewer（词表共用；reviewer 落 `--metadata`）。
#[tokio::test]
async fn builtin_sebas_is_a_valid_reviewer() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "create.json",
        r#"{"id":"tsk-1","title":"T","status":"open","metadata":{"reviewer":"sebas"}}"#,
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        app.tasks_url(),
        Some(json!({ "title": "T", "reviewer": "sebas" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CREATED, "{body}");
    assert_eq!(body["metadata"]["reviewer"], "sebas", "{body}");
    assert!(
        app_bd_log(&bd).contains(r#"{"reviewer":"sebas"}"#),
        "{:?}",
        app_bd_log(&bd)
    );
}

/// 词表外 principal 仍 400 且点名，`bd` 一次都不调（reviewer 面同样门控）。
#[tokio::test]
async fn unknown_reviewer_is_rejected_without_invoking_bd() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        app.tasks_url(),
        Some(json!({ "title": "T", "reviewer": "alice" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|message| message.contains("alice")),
        "400 必须点名未知 principal: {body}"
    );
    assert!(
        app_bd_log(&bd).is_empty(),
        "词表拒绝必须发生在调 bd 之前: {}",
        app_bd_log(&bd)
    );
}

// ---------------------------------------------------------------------------
// Close records the reason and succeeds
// ---------------------------------------------------------------------------

#[tokio::test]
async fn close_records_the_reason_and_succeeds() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "show.json",
        &issue("in_progress", Some("claude"), Some("claude")),
    );
    bd.seed(
        "close.json",
        r#"[{"id":"tsk-1","title":"T","status":"closed","close_reason":"cancelled"}]"#,
    );
    // lean-workbench-phase1：无登录 → 没有评审闸门，任何调用者按操作者放行。
    let app = spawn_app(&bd, &["claude", "codex"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/close", app.tasks_url()),
        Some(json!({ "reason": "cancelled" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["status"], "closed", "{body}");
    assert_eq!(body["close_reason"], "cancelled", "{body}");
}

// ---------------------------------------------------------------------------
// Beads repository initialization is lazy and automatic
// ---------------------------------------------------------------------------

/// P3-2：惰性初始化按项目**只跑一次**——后续端点访问不再 spawn
/// `bd init` / `bd config set`（每次请求都 spawn 是热路径上的无谓进程）。
#[tokio::test]
async fn first_visit_initializes_and_later_visits_reuse_the_cache() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed("list.json", "[]");
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(&app.http, reqwest::Method::GET, app.tasks_url(), None).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["tasks"], json!([]));
    assert!(
        app.project_dir.join(".beads").exists(),
        "首次访问必须初始化 .beads/"
    );
    assert_eq!(bd.invocation_count("init --prefix"), 1, "{}", bd.log());
    assert_eq!(
        bd.invocation_count("config set events-journal true"),
        1,
        "{}",
        bd.log()
    );

    for _ in 0..2 {
        let (status, _) = http_json(&app.http, reqwest::Method::GET, app.tasks_url(), None).await;
        assert_eq!(status, reqwest::StatusCode::OK);
    }
    assert_eq!(
        bd.invocation_count("init --prefix"),
        1,
        "后续访问不得重复 init: {}",
        bd.log()
    );
    assert_eq!(
        bd.invocation_count("config set events-journal true"),
        1,
        "已确保的项目不得每次访问都 spawn bd config（P3-2）: {}",
        bd.log()
    );
}

#[tokio::test]
async fn existing_beads_repository_is_preserved() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed("list.json", "[]");
    let app = spawn_app(&bd, &["claude"]).await;
    std::fs::create_dir_all(app.project_dir.join(".beads")).unwrap();

    let (status, _) = http_json(&app.http, reqwest::Method::GET, app.tasks_url(), None).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(
        bd.invocation_count("init --prefix"),
        0,
        "已有 .beads/ 时不得重建: {}",
        bd.log()
    );
    assert_eq!(
        bd.invocation_count("config set events-journal true"),
        1,
        "{}",
        bd.log()
    );
}

#[tokio::test]
async fn init_failure_surfaces_inline_as_503_with_stderr() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "init.err",
        "bd: cannot initialize repository: permission denied\n",
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let (status, body) = http_json(&app.http, reqwest::Method::GET, app.tasks_url(), None).await;
    assert_eq!(status, reqwest::StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "beads_init_failed", "{body}");
    assert!(
        body["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("permission denied")),
        "503 必须带 bd stderr 原文: {body}"
    );
    assert!(
        !app.project_dir.join(".beads").exists(),
        "init 失败不得留下半成品仓库"
    );
    assert_eq!(
        bd.invocation_count(" list"),
        0,
        "初始化失败不得继续列任务: {}",
        bd.log()
    );
}

// ---------------------------------------------------------------------------
// Real-time board refresh via WebSocket push
// ---------------------------------------------------------------------------

#[tokio::test]
async fn task_events_fan_out_to_every_subscribed_client() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed("list.json", "[]");
    let app = spawn_app(&bd, &["claude"]).await;

    let mut first = watch(&app.base, &app.project_id, 1).await;
    let ack = next_frame(&mut first).await;
    assert_eq!(ack["result"]["status"], "watching", "{ack}");
    let mut second = watch(&app.base, &app.project_id, 2).await;
    let ack = next_frame(&mut second).await;
    assert_eq!(ack["result"]["status"], "watching", "{ack}");

    bd.seed_events(&[event_line(1)]);
    for ws in [&mut first, &mut second] {
        let event = next_frame(ws).await;
        assert_eq!(event["method"], "task_updated", "{event}");
        assert_eq!(event["params"]["seq"], 1, "{event}");
        assert_eq!(event["params"]["issue"]["id"], "tsk-1", "{event}");
    }

    bd.seed_events(&[event_line(1), event_line(2)]);
    for ws in [&mut first, &mut second] {
        let event = next_frame(ws).await;
        assert_eq!(
            event["params"]["seq"], 2,
            "同一事件必须到达每个订阅者: {event}"
        );
    }

    // 一个客户端掉线不影响其余订阅者。
    drop(first);
    bd.seed_events(&[event_line(1), event_line(2), event_line(3)]);
    let event = next_frame(&mut second).await;
    assert_eq!(
        event["params"]["seq"], 3,
        "剩余订阅者必须继续收到增量: {event}"
    );
}

#[tokio::test]
async fn refresh_rebaselines_the_cursor_without_stale_replay() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "list.json",
        r#"[{"id":"tsk-1","title":"T","status":"open"}]"#,
    );
    bd.seed_events(&[event_line(1), event_line(2)]);
    let app = spawn_app(&bd, &["claude"]).await;

    let mut ws = watch(&app.base, &app.project_id, 1).await;
    let ack = next_frame(&mut ws).await;
    assert_eq!(ack["result"]["status"], "watching", "{ack}");
    assert_eq!(next_frame(&mut ws).await["params"]["seq"], 1);
    assert_eq!(next_frame(&mut ws).await["params"]["seq"], 2);

    // 模拟 `bd dolt pull`：journal 出现远端事件（seq 3）。
    bd.seed_events(&[event_line(1), event_line(2), event_line(3)]);
    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/refresh", app.tasks_url()),
        None,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["tasks"].as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(
        body["last_seq"], 3,
        "refresh 必须把游标钉到 journal head: {body}"
    );

    // 重基线之后只投递新事件：seq ≤ 3 不再重放。
    bd.seed_events(&[event_line(1), event_line(2), event_line(3), event_line(4)]);
    let event = next_frame(&mut ws).await;
    assert_eq!(
        event["params"]["seq"], 4,
        "重基线后不得重放陈旧事件: {event}"
    );
}

/// P2-2：journal 已截断时 `--since 0` 必失败；refresh 用错误自带的 `head`
/// 重新基线并**照常返回任务列表**（曾恒 409，恢复入口不可用）。
#[tokio::test]
async fn refresh_recovers_from_a_truncated_journal_using_head() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "list.json",
        r#"[{"id":"tsk-1","title":"T","status":"open"}]"#,
    );
    bd.seed_events(&[event_line(1), event_line(2), event_line(3)]);
    bd.seed(
        "events.err",
        r#"{"error":"events_journal_truncated","since":0,"floor":7,"head":20,"code":"events_journal_truncated"}
"#,
    );
    let app = spawn_app(&bd, &["claude"]).await;

    let mut ws = watch(&app.base, &app.project_id, 1).await;
    let ack = next_frame(&mut ws).await;
    assert_eq!(ack["result"]["status"], "watching", "{ack}");
    // 等泵先观察到截断（否则 refresh 与泵的基线顺序不可控）。
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        bd.invocation_count("events tail --since 0") >= 1,
        "泵必须已经轮询过: {}",
        bd.log()
    );

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/refresh", app.tasks_url()),
        None,
    )
    .await;
    assert_eq!(
        status,
        reqwest::StatusCode::OK,
        "journal 截断时 refresh 必须照常返回任务列表: {body}"
    );
    assert_eq!(body["tasks"].as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(
        body["last_seq"], 20,
        "恢复基线必须是 journal head（不是 floor）: {body}"
    );

    // 截断消失后只投递新事件：无论游标停在 head(20) 还是 floor-1(6)，
    // 陈旧的 1..3 都不得重放。
    std::fs::remove_file(bd.data().join("events.err")).unwrap();
    bd.seed_events(&[event_line(1), event_line(2), event_line(3), event_line(21)]);
    let event = next_frame(&mut ws).await;
    assert_eq!(
        event["params"]["seq"], 21,
        "恢复后必须从 head 继续、不重放: {event}"
    );
}

// ---------------------------------------------------------------------------
// Single-machine multi-agent scope (v1)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn remote_project_is_rejected_as_out_of_scope() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    let app = spawn_app_with(&bd, &["claude"], &[], "remote-node-1").await;

    let (status, body) = http_json(&app.http, reqwest::Method::GET, app.tasks_url(), None).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|message| message.contains("远程")),
        "远端项目必须如实说明 v1 单机范围: {body}"
    );
    assert!(
        app_bd_log(&bd).is_empty(),
        "远端项目不得在本机 spawn bd: {}",
        app_bd_log(&bd)
    );
}
// ---------------------------------------------------------------------------
// restore-webui-auth 6.2：任务中心的调用者身份与评审闸
//
// spec（`agent-task-center` delta）把看板重新锚在**调用者身份**上：
//
// - `auth = "rbac"`：workbench 解析调用 principal（浏览器调用者的会话用户）并
//   交给 beads 作为 `bd --actor <username>`；close 仅限人类与 issue `reviewer`
//   元数据点名的 agent kind，其他 agent 403 且 `bd close` 不得被调用；assignee /
//   reviewer 词表含**已注册用户名**。
// - `auth = "token"`：单一 token principal 视为 root（人类）——评审限制被绕过；
//   无用户库 → 词表只有 agent kind，评论作者回落 `BEADS_ACTOR`。
// - `auth` 未配置（键缺省 / `""`）：没有调用者身份 → close 路径**不做身份检查**、
//   不产生 403、`bd` 不带 `--actor`，与今天完全一致。
//
// 生产侧接线（`crates/sebas-webui/src/task_routes.rs`，按基线 `268ec3b8` 抬回
// `Caller` / 评审闸 / 用户名词表）：rbac 下 `bd` 拿到 `--actor <username>`、
// close 先 `bd show` 再裁决（agent 非 reviewer → 403 且 `bd close` 不被调用）、
// assignee / reviewer 词表并入已注册用户名。三态断言全部进默认门禁。
// ---------------------------------------------------------------------------

const RBAC_PASSWORD: &str = "password8";

/// rbac 用户库夹具：tempdir auth.db + root `alice` + 调用方给的额外用户。
/// 返回句柄与**必须存活**的目录守卫（`AuthHandle` 持有该库的连接）。
fn rbac_handle(
    users: &[(&str, sebas_webui::rbac::Role)],
) -> (Arc<sebas_webui::auth::AuthHandle>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let auth = Arc::new(sebas_webui::auth::AuthHandle::open_with_iterations(
        dir.path().join("auth.db"),
        1000,
    ));
    let store = auth.user_store().expect("用户库在场");
    store.setup_root("alice", RBAC_PASSWORD).unwrap();
    for (username, role) in users {
        store.create(username, RBAC_PASSWORD, *role).unwrap();
    }
    (auth, dir)
}

/// 带鉴权态的 app（`WebUiAuth` 三态）。与 [`spawn_app_with`] 的差别只在装配
/// 入口（`build_router_with_auth`）与 serve 形态——登录端点要 `ConnectInfo`。
async fn spawn_app_authed(
    bd: &FakeBd,
    agent_kinds: &[&str],
    store_agents: &[&str],
    auth: sebas_webui::server::WebUiAuth,
) -> App {
    // 必须在构造 WebUiState（`BeadsClient::new()` 读 env）之前落地。
    unsafe { std::env::set_var(sebas_webui::beads_client::BD_BIN_ENV, bd.bin()) };

    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("task-center-project");
    std::fs::create_dir_all(&project_dir).unwrap();

    let backend = Arc::new(sebas_webui::session_backend::FakeBackend::new());
    let project_id = backend.seed_project(
        sebas_webui::projects::LOCAL_NODE_ID,
        project_dir.to_str().unwrap(),
    );
    if !store_agents.is_empty() {
        let rows: Vec<Value> = store_agents.iter().map(|id| json!({ "id": id })).collect();
        backend.set_state_domain("agents", Some(json!({ "agents": rows })));
    }
    let backend: Arc<dyn sebas_webui::SessionBackend> = backend;

    let kinds = Arc::new(sebas_webui::agent_kinds::ConfigAgentKindProvider::new(
        agent_kinds
            .iter()
            .map(|slug| sebas_webui::agent_kinds::AgentKindSource {
                slug: (*slug).to_string(),
                command: vec![(*slug).to_string()],
                display: None,
            })
            .collect(),
    ));

    let app = sebas_webui::server::build_router_with_auth(
        backend,
        sebas_webui::models::RouterInfo::default(),
        sebas_dispatch::CardConfig::default(),
        sebas_webui::WebUiOptions {
            agent_kinds: kinds,
            workspace_root: root.path().to_path_buf(),
            ..Default::default()
        },
        auth,
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    App {
        base: format!("http://{addr}"),
        http: reqwest::Client::new(),
        project_id,
        project_dir,
        _root: root,
    }
}

/// rbac 形态的 app；第二个返回值是 auth.db 目录守卫（调用方必须持有）。
async fn spawn_rbac_app(
    bd: &FakeBd,
    agent_kinds: &[&str],
    store_agents: &[&str],
    users: &[(&str, sebas_webui::rbac::Role)],
) -> (App, tempfile::TempDir) {
    let (auth, dir) = rbac_handle(users);
    let app = spawn_app_authed(
        bd,
        agent_kinds,
        store_agents,
        sebas_webui::server::WebUiAuth::Rbac(auth),
    )
    .await;
    (app, dir)
}

/// 走登录端点换会话 cookie（`sebas_webui_session=…`，取 Set-Cookie 首段）。
async fn rbac_login(app: &App, username: &str) -> String {
    let response = app
        .http
        .post(format!("{}/api/auth/login", app.base))
        .json(&json!({ "username": username, "password": RBAC_PASSWORD }))
        .send()
        .await
        .expect("login request");
    assert_eq!(
        response.status(),
        reqwest::StatusCode::OK,
        "login as {username}"
    );
    response
        .headers()
        .get("set-cookie")
        .and_then(|value| value.to_str().ok())
        .expect("Set-Cookie")
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string()
}

/// 带 `Cookie` / `Authorization` 的 JSON 请求。
async fn http_json_authed(
    http: &reqwest::Client,
    method: reqwest::Method,
    url: String,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<Value>,
) -> (reqwest::StatusCode, Value) {
    let mut request = http.request(method, url);
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header("authorization", authorization);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.expect("http request");
    let status = response.status();
    let value = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, value)
}

// ── auth 未配置：无身份、无限制（默认门禁）──────────────────────────────

/// spec 场景「auth off performs no identity check」：`auth` 未配置时 close 路径
/// 不做身份检查——reviewer 元数据照常记录与展示，但**不执法**：任何调用者关闭
/// in-review 任务都 200，不产生 403，`bd` 也不带 `--actor`。
#[tokio::test]
async fn auth_off_close_performs_no_identity_check() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "show.json",
        &issue("in_progress", Some("claude"), Some("claude")),
    );
    bd.seed(
        "close.json",
        r#"[{"id":"tsk-1","title":"T","status":"closed","close_reason":"reviewed"}]"#,
    );
    let app = spawn_app(&bd, &["claude", "codex"]).await;

    let (status, body) = http_json(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/close", app.tasks_url()),
        Some(json!({ "reason": "reviewed" })),
    )
    .await;
    assert_eq!(
        status,
        reqwest::StatusCode::OK,
        "auth 未配置不得出现 403: {body}"
    );
    assert_eq!(body["status"], "closed", "{body}");
    let log = app_bd_log(&bd);
    assert!(log.contains("close tsk-1 --reason reviewed"), "{log}");
    assert!(
        !log.contains("--actor"),
        "auth 未配置时没有调用者身份，不得伪造 actor: {log}"
    );
}

// ── token 模式：单一 principal 视为 root（默认门禁）─────────────────────

/// spec「in `token` mode the single token principal is treated as root — a human
/// operator — so the reviewer restriction is bypassed」：token 模式下关闭照常
/// 进行（无 403），且无用户库 → `bd` 不带 `--actor`（作者回落 `BEADS_ACTOR`）；
/// 未带凭据的 close 先吃登录门 401。
#[tokio::test]
async fn token_mode_close_bypasses_the_reviewer_restriction() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "show.json",
        &issue("in_progress", Some("claude"), Some("claude")),
    );
    bd.seed(
        "close.json",
        r#"[{"id":"tsk-1","title":"T","status":"closed","close_reason":"reviewed"}]"#,
    );
    const TOKEN: &str = "s3cret-token-value";
    let token = Arc::new(sebas_webui::token_auth::TokenAuth::new(TOKEN).unwrap());
    let app = spawn_app_authed(
        &bd,
        &["claude", "codex"],
        &[],
        sebas_webui::server::WebUiAuth::Token(token),
    )
    .await;

    // 未带凭据：登录门 401（认证门先于任何业务裁决）。
    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/close", app.tasks_url()),
        None,
        None,
        Some(json!({ "reason": "reviewed" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::UNAUTHORIZED, "{body}");
    assert!(
        app_bd_log(&bd).is_empty(),
        "未认证的 close 不得触碰 bd: {}",
        app_bd_log(&bd)
    );

    // 带 Bearer：视为 root（人类）→ 评审限制被绕过，close 照常进行。
    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/close", app.tasks_url()),
        None,
        Some(&format!("Bearer {TOKEN}")),
        Some(json!({ "reason": "reviewed" })),
    )
    .await;
    assert_eq!(
        status,
        reqwest::StatusCode::OK,
        "token 模式不得出现 403: {body}"
    );
    assert_eq!(body["status"], "closed", "{body}");
    let log = app_bd_log(&bd);
    assert!(log.contains("close tsk-1 --reason reviewed"), "{log}");
    assert!(
        !log.contains("--actor"),
        "token 模式无用户库，不得下发 --actor: {log}"
    );
}

/// spec「in `token` mode … only agent kinds are accepted」：token 模式没有用户
/// 库，assignee / reviewer 词表只剩 agent kind——注册用户名形态的 principal
/// （此处 `alice`）仍被 400 拒绝并点名，且不调 `bd`。
#[tokio::test]
async fn token_mode_assignee_vocabulary_is_agent_kinds_only() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    const TOKEN: &str = "s3cret-token-value";
    let token = Arc::new(sebas_webui::token_auth::TokenAuth::new(TOKEN).unwrap());
    let app = spawn_app_authed(
        &bd,
        &["claude"],
        &[],
        sebas_webui::server::WebUiAuth::Token(token),
    )
    .await;
    let auth = format!("Bearer {TOKEN}");

    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/assign", app.tasks_url()),
        None,
        Some(&auth),
        Some(json!({ "assignee": "alice" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|message| message.contains("alice")),
        "400 必须点名未知 principal: {body}"
    );
    assert!(
        app_bd_log(&bd).is_empty(),
        "词表拒绝必须发生在调 bd 之前: {}",
        app_bd_log(&bd)
    );
}

// ── rbac 模式：调用者身份与评审闸 ────────────────────────────────────────

/// spec「the workbench resolves the calling principal … handed to beads as
/// `bd --actor <username>`」：rbac 下认领以会话用户为 bd actor。
#[tokio::test]
async fn rbac_claim_hands_the_session_user_to_bd_as_actor() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "claim.json",
        r#"[{"id":"tsk-1","title":"T","status":"in_progress","assignee":"alice"}]"#,
    );
    let (app, _auth_dir) = spawn_rbac_app(&bd, &["claude"], &[], &[]).await;
    let alice = rbac_login(&app, "alice").await;

    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/claim", app.tasks_url()),
        Some(&alice),
        None,
        None,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert!(
        app_bd_log(&bd).contains("--actor alice update tsk-1 --claim"),
        "认领必须以调用者为 bd actor: {}",
        app_bd_log(&bd)
    );
}

/// spec 场景「Registered username is a valid assignee」：rbac 下已注册 WebUI
/// 用户名是合法 assignee（词表 = 已注册用户名 ∪ agent kind）。
#[tokio::test]
async fn rbac_registered_username_is_a_valid_assignee() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "assign.json",
        r#"{"id":"tsk-1","title":"T","status":"open","assignee":"alice"}"#,
    );
    let (app, _auth_dir) = spawn_rbac_app(&bd, &["claude"], &[], &[]).await;
    let alice = rbac_login(&app, "alice").await;

    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/assign", app.tasks_url()),
        Some(&alice),
        None,
        Some(json!({ "assignee": "alice" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["assignee"], "alice", "{body}");
    assert!(
        app_bd_log(&bd).contains("assign tsk-1 alice"),
        "{}",
        app_bd_log(&bd)
    );
}

/// spec 场景「Non-reviewer agent is refused」：reviewer 元数据点名 `claude`，
/// `codex` 调用 close → 403 且 beads issue 不被修改（`bd close` 一次都不调）。
#[tokio::test]
async fn rbac_non_reviewer_agent_is_refused_and_bd_close_never_runs() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "show.json",
        &issue("in_progress", Some("claude"), Some("claude")),
    );
    bd.seed(
        "close.json",
        r#"[{"id":"tsk-1","title":"T","status":"closed","close_reason":"reviewed"}]"#,
    );
    let (app, _auth_dir) = spawn_rbac_app(
        &bd,
        &["claude", "codex"],
        &[],
        &[("codex", sebas_webui::rbac::Role::Member)],
    )
    .await;
    let codex = rbac_login(&app, "codex").await;

    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/close", app.tasks_url()),
        Some(&codex),
        None,
        Some(json!({ "reason": "reviewed" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::FORBIDDEN, "{body}");
    assert!(
        !app_bd_log(&bd).lines().any(|line| line.contains(" close ")),
        "403 必须发生在 bd close 之前: {}",
        app_bd_log(&bd)
    );
}

/// P2-1：只在 Settings store 里出现的 agent kind 同样走闸门——曾只查 config
/// 种子，store 行被当成人类、可关任意任务。
#[tokio::test]
async fn rbac_store_only_agent_kind_is_gated_like_a_configured_one() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "show.json",
        &issue("in_progress", Some("claude"), Some("claude")),
    );
    bd.seed(
        "close.json",
        r#"[{"id":"tsk-1","title":"T","status":"closed","close_reason":"reviewed"}]"#,
    );
    let (app, _auth_dir) = spawn_rbac_app(
        &bd,
        &["claude"],
        &["codex"],
        &[("codex", sebas_webui::rbac::Role::Member)],
    )
    .await;
    let codex = rbac_login(&app, "codex").await;

    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/close", app.tasks_url()),
        Some(&codex),
        None,
        Some(json!({ "reason": "reviewed" })),
    )
    .await;
    assert_eq!(
        status,
        reqwest::StatusCode::FORBIDDEN,
        "store 行 agent 不是 reviewer 时必须 403: {body}"
    );
    assert!(
        !app_bd_log(&bd).lines().any(|line| line.contains(" close ")),
        "403 必须发生在 bd close 之前: {}",
        app_bd_log(&bd)
    );
}

/// spec 场景「Reviewer agent may close」：reviewer 元数据点名的 agent 调用
/// close 放行，任务转 done。
#[tokio::test]
async fn rbac_reviewer_agent_may_close() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "show.json",
        &issue("in_progress", Some("claude"), Some("claude")),
    );
    bd.seed(
        "close.json",
        r#"[{"id":"tsk-1","title":"T","status":"closed","close_reason":"reviewed"}]"#,
    );
    let (app, _auth_dir) = spawn_rbac_app(
        &bd,
        &["claude", "codex"],
        &[],
        &[("claude", sebas_webui::rbac::Role::Member)],
    )
    .await;
    let claude = rbac_login(&app, "claude").await;

    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/close", app.tasks_url()),
        Some(&claude),
        None,
        Some(json!({ "reason": "reviewed" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["status"], "closed", "{body}");
    assert!(
        app_bd_log(&bd).contains("close tsk-1 --reason reviewed"),
        "{}",
        app_bd_log(&bd)
    );
}

/// spec 场景「Human always may close」：不在 agent 目录里的注册用户名 = 人类，
/// 绕过 reviewer 限制。
#[tokio::test]
async fn rbac_human_operator_always_may_close() {
    let _guard = env_guard();
    let bd = FakeBd::new();
    bd.seed(
        "show.json",
        &issue("in_progress", Some("claude"), Some("claude")),
    );
    bd.seed(
        "close.json",
        r#"[{"id":"tsk-1","title":"T","status":"closed","close_reason":"reviewed"}]"#,
    );
    let (app, _auth_dir) = spawn_rbac_app(&bd, &["claude", "codex"], &[], &[]).await;
    let alice = rbac_login(&app, "alice").await;

    let (status, body) = http_json_authed(
        &app.http,
        reqwest::Method::POST,
        format!("{}/tsk-1/close", app.tasks_url()),
        Some(&alice),
        None,
        Some(json!({ "reason": "reviewed" })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["status"], "closed", "{body}");
}
