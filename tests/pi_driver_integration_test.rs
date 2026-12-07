//! pi driver 的会话级集成旅程（embed-pi-agent-runtime 6.1）。
//!
//! 走真实生产 seam —— `SessionManager` 注册 `EmbeddedPiDriver`、
//! `create_session`/`resume_session` 在 core 进程内建 pi 会话、`send` 下发
//! 命令、事件经 `event_rx` 流出。LLM 上游用 `sebas fake-provider`（models.json
//! 把 anthropic provider 的 `baseUrl` 指到假上游），无需 Node/pi 在场。
//!
//! 覆盖：建会话（pi 会话 id + 模型面）→ 回合流（tool loop / 终文本 / 唯一
//! Finished）→ 取消（abort → settled → 会话可复用）→ 切模型（成功
//! ModelChanged / 失败非终态带稳定标记）→ 恢复（按 pi 会话 id 定位 / 缺失
//! 诚实回落 fresh）→ 看门狗 SetMode 探针被容忍（非终态「不支持」、会话存活）
//! → 无权限系统（工具直跑，全程无 `PermissionRequest`）。
//!
//! 隔离约定：所有落点都在 `tempfile` 的临时目录里，`global_dir` 显式注入；
//! 绝不触碰 `~/.sebas` / `~/.pi`，也不读写操作员的进程 env。

use sebas_acp::claude::manager::{AgentEntry, SessionManager, SpawnOutcome};
use sebas_acp::{DriverCommand, DriverEvent};
use sebas_pi_embedded::{EmbeddedPiDriver, ProviderCredential};
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

const ANTHROPIC: &str = "anthropic";
const TEST_KEY: &str = "dummy";

// ---------------------------------------------------------------------------
// fixture：临时目录 + models.json 桥
// ---------------------------------------------------------------------------

struct Fixture {
    _root: tempfile::TempDir,
    global_dir: PathBuf,
    sessions_dir: PathBuf,
    work_dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp dir");
        let global_dir = root.path().join("pi-agent");
        let sessions_dir = root.path().join("sessions");
        let work_dir = root.path().join("work");
        for dir in [&global_dir, &sessions_dir, &work_dir] {
            std::fs::create_dir_all(dir).expect("mkdir fixture dir");
        }
        Self {
            _root: root,
            global_dir,
            sessions_dir,
            work_dir,
        }
    }

    /// 写 `models.json` 桥（生产形态：只含 provider 级 `baseUrl`，不写
    /// `apiKey`）。`base_url` 为 `None` 时写一个不可拨的占位端点（只建会话、
    /// 不发请求的用例用）。
    fn write_models(&self, base_url: Option<&str>) {
        let body = serde_json::json!({
            "providers": {
                ANTHROPIC: { "baseUrl": base_url.unwrap_or("http://127.0.0.1:1") }
            }
        });
        std::fs::write(
            self.global_dir.join("models.json"),
            serde_json::to_string_pretty(&body).expect("models.json"),
        )
        .expect("write models.json");
    }

    fn driver(&self) -> EmbeddedPiDriver {
        EmbeddedPiDriver::new(
            Some(self.sessions_dir.to_string_lossy().into_owned()),
            Some(self.work_dir.to_string_lossy().into_owned()),
        )
        .with_global_dir(self.global_dir.clone())
        .with_credentials(vec![ProviderCredential::new(ANTHROPIC, TEST_KEY)])
    }

    fn manager(&self) -> Arc<SessionManager> {
        let mut agents = HashMap::new();
        agents.insert(
            "pi".to_string(),
            AgentEntry {
                driver: Arc::new(self.driver()),
                startup_timeout: Duration::from_secs(60),
            },
        );
        Arc::new(SessionManager::new("pi".to_string(), agents))
    }
}

// ---------------------------------------------------------------------------
// fake-provider 子进程
// ---------------------------------------------------------------------------

struct FakeProvider {
    child: Child,
    addr: String,
    journal: PathBuf,
}

impl FakeProvider {
    fn start(root: &Path) -> Self {
        let bin = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("debug")
            .join("sebas");
        assert!(
            bin.exists(),
            "target/debug/sebas missing; run `cargo build` before these tests ({})",
            bin.display()
        );
        let journal = root.join("fake-provider-journal.jsonl");
        let mut child = Command::new(&bin)
            .args([
                "fake-provider",
                "--listen",
                "127.0.0.1:0",
                "--journal",
                journal.to_str().expect("journal path"),
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn fake-provider");
        let stdout = child.stdout.take().expect("fake-provider stdout");
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        reader.read_line(&mut line).expect("read ready line");
        let addr = line
            .trim()
            .strip_prefix("fake-provider listening addr=")
            .unwrap_or_else(|| panic!("unexpected ready line: {line:?}"))
            .to_string();
        Self {
            child,
            addr,
            journal,
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn journal_entries(&self) -> Vec<serde_json::Value> {
        let Ok(body) = std::fs::read_to_string(&self.journal) else {
            return Vec::new();
        };
        body.lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

impl Drop for FakeProvider {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------
// 会话把手：经 SessionManager 的生产 API
// ---------------------------------------------------------------------------

struct LiveSession {
    mgr: Arc<SessionManager>,
    sid: String,
    rx: Arc<Mutex<tokio::sync::mpsc::Receiver<DriverEvent>>>,
}

impl LiveSession {
    async fn open(mgr: Arc<SessionManager>, work_dir: &Path) -> Self {
        let sid = mgr
            .create_session(
                "pi",
                Vec::new(),
                Some(work_dir.to_string_lossy().into_owned()),
                Vec::new(),
                "hi".to_string(),
            )
            .await
            .expect("pi session spawns in-process");
        let rx = mgr.event_rx(&sid).await.expect("event rx present");
        Self { mgr, sid, rx }
    }

    async fn from_resume(
        mgr: Arc<SessionManager>,
        work_dir: &Path,
        routing_id: &str,
        pi_session_id: Option<String>,
    ) -> (Self, SpawnOutcome) {
        let outcome = mgr
            .resume_session(
                "pi",
                Vec::new(),
                Some(work_dir.to_string_lossy().into_owned()),
                Vec::new(),
                routing_id,
                pi_session_id,
            )
            .await
            .expect("resume spawns");
        let rx = mgr
            .event_rx(&outcome.session_id)
            .await
            .expect("event rx present");
        (
            Self {
                mgr,
                sid: outcome.session_id.clone(),
                rx,
            },
            outcome,
        )
    }

    async fn send(&self, command: DriverCommand) {
        self.mgr
            .send(&self.sid, command)
            .await
            .expect("command accepted");
    }

    async fn prompt(&self, text: &str) {
        self.send(DriverCommand::ContinueSession {
            session_id: self.sid.clone(),
            prompt: text.to_string(),
        })
        .await;
    }

    async fn recv(&self, timeout: Duration) -> DriverEvent {
        let mut rx = self.rx.lock().await;
        tokio::time::timeout(timeout, rx.recv())
            .await
            .expect("event within timeout")
            .expect("event channel open")
    }

    /// 收事件直到 `Finished` / 终态 `Error`（超时返回已收部分）。
    async fn collect_turn(&self, timeout: Duration) -> Vec<DriverEvent> {
        let mut events = Vec::new();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let Ok(Some(event)) = tokio::time::timeout(left, async {
                let mut rx = self.rx.lock().await;
                rx.recv().await
            })
            .await
            else {
                return events;
            };
            let terminal = matches!(event, DriverEvent::Error { terminal: true, .. });
            let finished = matches!(event, DriverEvent::Finished { .. });
            events.push(event);
            if terminal || finished {
                return events;
            }
        }
    }

    async fn kill(&self) {
        self.mgr.kill(&self.sid).await;
    }
}

fn joined_text(events: &[DriverEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            DriverEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

fn has_finished(events: &[DriverEvent]) -> bool {
    events
        .iter()
        .any(|event| matches!(event, DriverEvent::Finished { .. }))
}

// ---------------------------------------------------------------------------
// 旅程
// ---------------------------------------------------------------------------

/// 建会话：经生产 `create_session` 建出进程内 pi 会话；routing id 可用、
/// pi 会话 id 经握手面上报、模型面（当前 + 可选列表）来自 models.json。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_session_reports_pi_identity_and_model_surface() {
    let fixture = Fixture::new();
    fixture.write_models(None);
    let mgr = fixture.manager();
    let session = LiveSession::open(mgr.clone(), &fixture.work_dir).await;

    assert!(!session.sid.trim().is_empty(), "routing id must be non-empty");
    let pi_id = mgr
        .get_acp_session_id(&session.sid)
        .await
        .expect("pi session id reported on the handshake surface");
    assert!(!pi_id.trim().is_empty(), "pi session id must be non-empty");

    let info = mgr.get_model_info(&session.sid).await.expect("model surface");
    assert!(
        info.options.iter().any(|o| o.starts_with("anthropic/")),
        "models.json activates pi's built-in anthropic catalog: {:?}",
        info.options
    );
    assert!(
        info.current.starts_with("anthropic/"),
        "current model resolves to the injected credential provider: {}",
        info.current
    );

    session.kill().await;
}

/// 回合：一个 prompt 产出增量事件、工具环与唯一 `Finished`；fake 上游确实
/// 收到请求（journal 非空）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompt_turn_streams_events_and_settles_once() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()));
    let session = LiveSession::open(fixture.manager(), &fixture.work_dir).await;

    session.prompt("hello").await;
    let events = session.collect_turn(Duration::from_secs(90)).await;

    assert!(has_finished(&events), "turn must finish: {events:?}");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DriverEvent::Error { terminal: true, .. })),
        "turn must not end terminal: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::TextDelta { .. })),
        "streamed text expected: {events:?}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, DriverEvent::Finished { .. }))
            .count(),
        1,
        "exactly one Finished per settled turn: {events:?}"
    );
    assert!(
        joined_text(&events).contains(sebas_provider::fake_provider::FINAL_TEXT),
        "the tool loop converges on fake-provider's final text: {:?}",
        joined_text(&events)
    );
    assert!(
        !fake.journal_entries().is_empty(),
        "the fake upstream must receive the turn"
    );

    session.kill().await;
}

/// 无权限系统：工具调用照常执行并回传结果，全程没有 `PermissionRequest`
/// （spec「No permission gating」）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_turn_runs_without_permission_requests() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()));
    let session = LiveSession::open(fixture.manager(), &fixture.work_dir).await;

    session.prompt("inspect the workspace").await;
    let events = session.collect_turn(Duration::from_secs(90)).await;

    assert!(has_finished(&events), "tool turn must finish: {events:?}");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DriverEvent::PermissionRequest { .. })),
        "pi sessions must never emit permission requests: {events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e, DriverEvent::ToolStart { .. })),
        "the tool call reaches the event stream: {events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e, DriverEvent::ToolEnd { .. })),
        "the tool result streams back: {events:?}"
    );

    session.kill().await;
}

/// 取消：取消在飞回合仍以 `Finished` 收尾；会话随后可继续跑新回合
/// （spec「cancel settles the turn」）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_settles_the_turn_and_session_stays_reusable() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()));
    let session = LiveSession::open(fixture.manager(), &fixture.work_dir).await;

    session.prompt("hello").await;
    session
        .send(DriverCommand::Cancel {
            session_id: session.sid.clone(),
        })
        .await;
    let events = session.collect_turn(Duration::from_secs(90)).await;
    assert!(
        has_finished(&events),
        "cancel still settles the in-flight turn: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DriverEvent::Error { terminal: true, .. })),
        "cancel must not terminate the session: {events:?}"
    );

    session.prompt("again").await;
    let events = session.collect_turn(Duration::from_secs(90)).await;
    assert!(
        has_finished(&events),
        "the session remains reusable after cancel: {events:?}"
    );

    session.kill().await;
}

/// 切模型：已知模型成功 → `ModelChanged`；未知模型失败 → 非终态 `Error`
/// 且带 `MODEL_UNCHANGED_MARKER`（会话存活）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_switch_round_trips_and_rejects_unknown_ids() {
    let fixture = Fixture::new();
    fixture.write_models(None);
    let session = LiveSession::open(fixture.manager(), &fixture.work_dir).await;

    let info = session
        .mgr
        .get_model_info(&session.sid)
        .await
        .expect("model surface");
    let target = info
        .options
        .iter()
        .find(|option| **option != info.current)
        .cloned()
        .expect("at least two advertised models");

    session.mgr.set_model(&session.sid, &target).await.expect("send ok");
    match session.recv(Duration::from_secs(30)).await {
        DriverEvent::ModelChanged { model_id, .. } => assert_eq!(model_id, target),
        other => panic!("expected ModelChanged, got {other:?}"),
    }

    session
        .mgr
        .set_model(&session.sid, "does-not-exist")
        .await
        .expect("send ok");
    match session.recv(Duration::from_secs(30)).await {
        DriverEvent::Error {
            message, terminal, ..
        } => {
            assert!(!terminal, "unknown model must be non-terminal: {message}");
            assert!(
                message.contains(sebas_acp::MODEL_UNCHANGED_MARKER),
                "failure carries the stable marker: {message}"
            );
        }
        other => panic!("expected non-terminal marker error, got {other:?}"),
    }

    session.kill().await;
}

/// 恢复：先跑一回合把 pi 会话写成 jsonl，再以 pi 会话 id 重挂 → `resumed=true`
/// 且续接同一会话；目标缺失 → 诚实回落 fresh（新 routing id、`resumed=false`）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_locates_the_pi_session_or_falls_back_fresh() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()));
    let mgr = fixture.manager();

    let first = LiveSession::open(mgr.clone(), &fixture.work_dir).await;
    first.prompt("hello").await;
    let events = first.collect_turn(Duration::from_secs(90)).await;
    assert!(has_finished(&events), "first turn must finish: {events:?}");
    let pi_id = mgr
        .get_acp_session_id(&first.sid)
        .await
        .expect("fresh session has a pi id");
    first.kill().await;

    // 命中：routing id 保持请求值、resumed=true、pi 会话 id 不变。
    let (resumed, outcome) = LiveSession::from_resume(
        mgr.clone(),
        &fixture.work_dir,
        "route-old",
        Some(pi_id.clone()),
    )
    .await;
    assert!(outcome.resumed, "existing pi session must be resumed");
    assert_eq!(outcome.session_id, "route-old", "routing id preserved");
    assert_eq!(
        outcome.acp_session_id.as_deref(),
        Some(pi_id.as_str()),
        "resume keeps the pi session id"
    );
    resumed.prompt("again").await;
    let events = resumed.collect_turn(Duration::from_secs(90)).await;
    assert!(
        has_finished(&events),
        "the resumed conversation can continue: {events:?}"
    );
    resumed.kill().await;

    // 缺失：不伪装续接，换新 routing id 起 fresh 会话。
    let (fallback, outcome) = LiveSession::from_resume(
        mgr,
        &fixture.work_dir,
        "route-gone",
        Some("no-such-pi-session".to_string()),
    )
    .await;
    assert!(!outcome.resumed, "missing target must not claim resume");
    assert_ne!(
        outcome.session_id, "route-gone",
        "fresh fallback gets a new routing id"
    );
    assert!(
        outcome.acp_session_id.is_some(),
        "fresh fallback still creates a usable session"
    );
    fallback.kill().await;
}

/// 看门狗周期 `set_permission_mode` 探针在 pi 会话上被容忍：得到非终态
/// 「不支持」、会话存活（后续 prompt 照常跑回合）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_set_mode_probe_is_tolerated() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()));
    let session = LiveSession::open(fixture.manager(), &fixture.work_dir).await;

    session
        .send(DriverCommand::SetMode {
            session_id: session.sid.clone(),
            mode: "ask".to_string(),
        })
        .await;
    match session.recv(Duration::from_secs(30)).await {
        DriverEvent::Error {
            message, terminal, ..
        } => {
            assert!(!terminal, "unsupported mode must be non-terminal: {message}");
            assert!(message.contains("不支持"), "{message}");
        }
        other => panic!("expected unsupported-mode error, got {other:?}"),
    }

    session.prompt("still alive").await;
    let events = session.collect_turn(Duration::from_secs(90)).await;
    assert!(
        has_finished(&events),
        "the session still accepts prompts after the probe: {events:?}"
    );

    session.kill().await;
}
