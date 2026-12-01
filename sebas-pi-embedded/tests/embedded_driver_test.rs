//! `EmbeddedPiDriver` 的单测（进程内 pi 会话）。
//!
//! 隔离约定（沙箱红线）：所有落点都在 `tempfile` 的临时目录里（
//! `std::env::temp_dir()` 下），`global_dir` 显式注入，绝不触碰
//! `~/.sebas` / `~/.pi`；需要 LLM 上游的用例起 `sebas fake-provider`。

use sebas_acp::agent_driver::{AgentDriver, DriverConfig, DriverHandle};
use sebas_acp::{AcpCommand, AcpEvent, AcpModelInfo};
use sebas_pi_embedded::{EmbeddedPiDriver, ProviderCredential};
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const ANTHROPIC: &str = "anthropic";
const TEST_KEY: &str = "dummy";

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
        std::fs::create_dir_all(&global_dir).unwrap();
        std::fs::create_dir_all(&sessions_dir).unwrap();
        std::fs::create_dir_all(&work_dir).unwrap();
        Self {
            _root: root,
            global_dir,
            sessions_dir,
            work_dir,
        }
    }

    /// 写 pi 的 `models.json` 桥：provider 级 `baseUrl`（无 `models` 列表时
    /// pi 保留内置模型目录）。`base_url` 为 `None` 时写一个不可拨的占位端
    /// 点（只建会话、不发请求的用例用）。
    fn write_models(&self, base_url: Option<&str>, providers: &[&str]) {
        let mut map = serde_json::Map::new();
        for provider in providers {
            map.insert(
                (*provider).to_string(),
                serde_json::json!({
                    "baseUrl": base_url.unwrap_or("http://127.0.0.1:1"),
                    "apiKey": TEST_KEY,
                }),
            );
        }
        let body = serde_json::json!({ "providers": map });
        std::fs::write(
            self.global_dir.join("models.json"),
            serde_json::to_string_pretty(&body).unwrap(),
        )
        .unwrap();
    }

    fn driver(&self, credentials: &[&str]) -> EmbeddedPiDriver {
        EmbeddedPiDriver::new(
            Some(self.sessions_dir.to_string_lossy().into_owned()),
            Some(self.work_dir.to_string_lossy().into_owned()),
        )
        .with_global_dir(self.global_dir.clone())
        .with_credentials(
            credentials
                .iter()
                .map(|p| ProviderCredential::new(*p, TEST_KEY))
                .collect(),
        )
    }
}

struct Spawned {
    handle: DriverHandle,
    cmd_tx: mpsc::Sender<AcpCommand>,
    evt_rx: mpsc::Receiver<AcpEvent>,
    cancel_tx: Option<oneshot::Sender<()>>,
    run_task: Option<tokio::task::JoinHandle<()>>,
}

impl Spawned {
    async fn send(&self, command: AcpCommand) {
        self.cmd_tx.send(command).await.expect("command channel");
    }

    async fn cancel(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }

    async fn next_event(&mut self, timeout: Duration) -> Option<AcpEvent> {
        tokio::time::timeout(timeout, self.evt_rx.recv())
            .await
            .ok()
            .flatten()
    }

    /// 收事件直到 `Finished` / 终态 `Error` / 通道关闭（超时 panic）。
    async fn collect_turn(&mut self, timeout: Duration) -> Vec<AcpEvent> {
        let mut events = Vec::new();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let next = tokio::time::timeout(left, self.evt_rx.recv()).await;
            match next {
                Ok(Some(event)) => {
                    let terminal = matches!(event, AcpEvent::Error { terminal: true, .. });
                    let finished = matches!(event, AcpEvent::Finished { .. });
                    events.push(event);
                    if terminal || finished {
                        return events;
                    }
                }
                Ok(None) | Err(_) => return events,
            }
        }
    }

    async fn wait_exit(&mut self, timeout: Duration) -> bool {
        match self.run_task.take() {
            Some(task) => tokio::time::timeout(timeout, task).await.is_ok(),
            None => true,
        }
    }
}

async fn spawn_session(
    driver: &EmbeddedPiDriver,
    work_dir: &Path,
    session_id: &str,
    resume: bool,
    load_session_id: Option<String>,
) -> Result<Spawned, sebas_acp::DriverError> {
    let (evt_tx, evt_rx) = mpsc::channel(256);
    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let terminal_sent = Arc::new(AtomicBool::new(false));
    let cfg = DriverConfig {
        kind_slug: "pi".into(),
        command: Vec::new(),
        work_dir: Some(work_dir.to_string_lossy().into_owned()),
        extra_env: Vec::new(),
        session_id: session_id.to_string(),
        load_session_id,
        resume,
        startup_timeout: Duration::from_secs(60),
        evt_tx,
        cmd_rx,
        cancel_rx,
        pending_perms: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        terminal_sent: Arc::clone(&terminal_sent),
    };
    let handle = driver.spawn(cfg).await?;
    let mut spawned = Spawned {
        handle,
        cmd_tx,
        evt_rx,
        cancel_tx: Some(cancel_tx),
        run_task: None,
    };
    let run = std::mem::replace(&mut spawned.handle.run, Box::pin(std::future::pending()));
    spawned.run_task = Some(tokio::spawn(run));
    Ok(spawned)
}

struct FakeProvider {
    child: Child,
    addr: String,
    journal: PathBuf,
}

impl FakeProvider {
    fn start(root: &Path) -> Self {
        let bin = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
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
                journal.to_str().unwrap(),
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

fn model_info_options(info: &AcpModelInfo) -> Vec<&str> {
    info.options.iter().map(String::as_str).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_creates_in_process_session_with_pi_id_and_thread_name() {
    let fixture = Fixture::new();
    fixture.write_models(None, &[ANTHROPIC]);
    let mut spawned = spawn_session(
        &fixture.driver(&[ANTHROPIC]),
        &fixture.work_dir,
        "route-1",
        false,
        None,
    )
    .await
    .expect("spawn embedded session");

    assert_eq!(spawned.handle.session_id, "route-1");
    assert!(!spawned.handle.resumed);
    let pi_id = spawned
        .handle
        .acp_session_id
        .clone()
        .expect("acp_session_id carries the pi session id");
    assert!(!pi_id.trim().is_empty());
    assert!(spawned.handle.model.is_some(), "model surface is populated");

    // 命名线程可观测（Linux 的 comm 截断到 15 字节，只断言前缀）。
    let mut observed = false;
    for _ in 0..50 {
        if std::fs::read_dir("/proc/self/task")
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                std::fs::read_to_string(entry.path().join("comm"))
                    .map(|name| name.trim_start().starts_with("pi-session-"))
                    .unwrap_or(false)
            })
        {
            observed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(observed, "session thread should be named pi-session-*");

    // drop 会话（kill）= 线程退出 + run future 收尾。
    spawned.cancel().await;
    assert!(
        spawned.wait_exit(Duration::from_secs(20)).await,
        "run future must finish after kill"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompt_runs_turn_with_fake_provider_and_keeps_secrets_in_memory() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()), &[ANTHROPIC]);
    let mut spawned = spawn_session(
        &fixture.driver(&[ANTHROPIC]),
        &fixture.work_dir,
        "route-prompt",
        false,
        None,
    )
    .await
    .expect("spawn");

    spawned
        .send(AcpCommand::CreateSession {
            session_id: "route-prompt".into(),
            prompt: "hello".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AcpEvent::Finished { .. })),
        "turn must finish: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AcpEvent::Error { terminal: true, .. })),
        "turn must not end terminal"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AcpEvent::TextDelta { .. })),
        "streamed text expected: {events:?}"
    );

    // 密钥：fake 上游收到注入 key；sebas pi-agent 目录没有 auth.json；
    // 进程 env 没有 SEBAS_PI_KEY_*。
    let entries = fake.journal_entries();
    assert!(!entries.is_empty(), "fake provider must receive the turn");
    let headers = entries
        .iter()
        .find_map(|entry| entry["headers"].as_object())
        .expect("journal records headers");
    assert!(
        headers
            .values()
            .filter_map(|value| value.as_str())
            .any(|value| value.contains(TEST_KEY)),
        "fake upstream must receive the injected key in some auth header: {headers:?}"
    );
    assert!(
        !fixture.global_dir.join("auth.json").exists(),
        "pi auth.json must never be written"
    );
    for n in 0..3 {
        assert!(
            std::env::var(format!("SEBAS_PI_KEY_{n}")).is_err(),
            "SEBAS_PI_KEY_{n} must not be set"
        );
    }

    spawned.cancel().await;
    assert!(spawned.wait_exit(Duration::from_secs(20)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_surface_lists_both_providers() {
    let fixture = Fixture::new();
    fixture.write_models(None, &[ANTHROPIC, "openai"]);
    let mut spawned = spawn_session(
        &fixture.driver(&[ANTHROPIC, "openai"]),
        &fixture.work_dir,
        "route-models",
        false,
        None,
    )
    .await
    .expect("spawn");

    let info = spawned.handle.model.clone().expect("model info");
    let options = model_info_options(&info);
    assert!(
        options.iter().any(|o| o.starts_with("anthropic/")),
        "anthropic models: {options:?}"
    );
    assert!(
        options.iter().any(|o| o.starts_with("openai/")),
        "openai models: {options:?}"
    );
    assert!(
        info.current.starts_with("anthropic/"),
        "current model should resolve to the first credential provider: {}",
        info.current
    );

    spawned.cancel().await;
    assert!(spawned.wait_exit(Duration::from_secs(20)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_model_success_and_failure_follow_the_marker_contract() {
    let fixture = Fixture::new();
    fixture.write_models(None, &[ANTHROPIC]);
    let mut spawned = spawn_session(
        &fixture.driver(&[ANTHROPIC]),
        &fixture.work_dir,
        "route-model-switch",
        false,
        None,
    )
    .await
    .expect("spawn");
    let info = spawned.handle.model.clone().expect("model info");
    let target = info
        .options
        .iter()
        .find(|option| option.as_str() != info.current)
        .cloned()
        .expect("at least two models");

    spawned
        .send(AcpCommand::SetModel {
            session_id: "route-model-switch".into(),
            model_id: target.clone(),
        })
        .await;
    let outcome = spawned
        .next_event(Duration::from_secs(30))
        .await
        .expect("set_model response");
    let changed = matches!(
        &outcome,
        AcpEvent::ModelChanged { model_id, .. } if model_id == &target
    );
    let rejected = matches!(
        &outcome,
        AcpEvent::Error { message, .. } if message.contains(sebas_acp::MODEL_UNCHANGED_MARKER)
    );
    assert!(
        changed ^ rejected,
        "exactly one outcome expected: {outcome:?}"
    );

    // 失败路径必须带稳定标记且非终态（会话仍可用）。
    spawned
        .send(AcpCommand::SetModel {
            session_id: "route-model-switch".into(),
            model_id: "does-not-exist".into(),
        })
        .await;
    let outcome = spawned
        .next_event(Duration::from_secs(30))
        .await
        .expect("set_model failure response");
    assert!(
        matches!(
            &outcome,
            AcpEvent::Error { message, terminal: false, .. } if message.contains(sebas_acp::MODEL_UNCHANGED_MARKER)
        ),
        "unknown model must be a non-terminal marker error: {outcome:?}"
    );

    spawned.cancel().await;
    assert!(spawned.wait_exit(Duration::from_secs(20)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_mode_is_reported_unsupported_without_ending_the_session() {
    let fixture = Fixture::new();
    fixture.write_models(None, &[ANTHROPIC]);
    let mut spawned = spawn_session(
        &fixture.driver(&[ANTHROPIC]),
        &fixture.work_dir,
        "route-mode",
        false,
        None,
    )
    .await
    .expect("spawn");
    spawned
        .send(AcpCommand::SetMode {
            session_id: "route-mode".into(),
            mode: "allow".into(),
        })
        .await;
    let outcome = spawned
        .next_event(Duration::from_secs(20))
        .await
        .expect("set_mode response");
    assert!(
        matches!(
            &outcome,
            AcpEvent::Error { message, terminal: false, .. } if message.contains("不支持")
        ),
        "mode change reports unsupported non-terminal: {outcome:?}"
    );
    spawned.cancel().await;
    assert!(spawned.wait_exit(Duration::from_secs(20)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_settles_the_turn_and_session_stays_reusable() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()), &[ANTHROPIC]);
    let mut spawned = spawn_session(
        &fixture.driver(&[ANTHROPIC]),
        &fixture.work_dir,
        "route-cancel",
        false,
        None,
    )
    .await
    .expect("spawn");

    spawned
        .send(AcpCommand::CreateSession {
            session_id: "route-cancel".into(),
            prompt: "hello".into(),
        })
        .await;
    spawned
        .send(AcpCommand::Cancel {
            session_id: "route-cancel".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AcpEvent::Finished { .. })),
        "cancel still settles the turn: {events:?}"
    );

    // 会话可复用：紧接着再跑一回合。
    spawned
        .send(AcpCommand::ContinueSession {
            session_id: "route-cancel".into(),
            prompt: "again".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AcpEvent::Finished { .. })),
        "session reusable after cancel: {events:?}"
    );

    spawned.cancel().await;
    assert!(spawned.wait_exit(Duration::from_secs(20)).await);
}

fn jsonl_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                out.push(path);
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_locates_the_previous_pi_session_or_falls_back_fresh() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()), &[ANTHROPIC]);
    let driver = fixture.driver(&[ANTHROPIC]);

    // 第一回合把 pi 会话写成 jsonl（落点在注入的 sessions_dir 下）。
    let mut first = spawn_session(&driver, &fixture.work_dir, "route-resume", false, None)
        .await
        .expect("spawn first");
    first
        .send(AcpCommand::CreateSession {
            session_id: "route-resume".into(),
            prompt: "hello".into(),
        })
        .await;
    let events = first.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AcpEvent::Finished { .. }))
    );
    let pi_id = first
        .handle
        .acp_session_id
        .clone()
        .expect("fresh session has a pi id");
    first.cancel().await;
    assert!(first.wait_exit(Duration::from_secs(20)).await);

    let files = jsonl_files(&fixture.sessions_dir);
    assert_eq!(
        files.len(),
        1,
        "one persisted session file expected: {files:?}"
    );
    let header_line = std::fs::read_to_string(&files[0]).expect("session file");
    let header: serde_json::Value =
        serde_json::from_str(header_line.lines().next().unwrap()).expect("header json");
    assert_eq!(header["type"], "session");
    assert_eq!(
        header["id"],
        pi_id.as_str(),
        "file header carries the pi id"
    );

    // 续接：按 header id 定位 → resumed=true，routing id 保持请求值。
    let mut resumed = spawn_session(
        &driver,
        &fixture.work_dir,
        "route-resume",
        true,
        Some(pi_id.clone()),
    )
    .await
    .expect("spawn resumed");
    assert!(resumed.handle.resumed, "existing session must be resumed");
    assert_eq!(resumed.handle.session_id, "route-resume");
    assert_eq!(
        resumed.handle.acp_session_id.as_deref(),
        Some(pi_id.as_str()),
        "resume keeps the pi session id"
    );
    resumed
        .send(AcpCommand::ContinueSession {
            session_id: "route-resume".into(),
            prompt: "again".into(),
        })
        .await;
    let events = resumed.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AcpEvent::Finished { .. })),
        "resumed session can continue: {events:?}"
    );
    resumed.cancel().await;
    assert!(resumed.wait_exit(Duration::from_secs(20)).await);

    // 找不到目标 → 诚实回落 fresh（新 routing id、resumed=false）。
    let mut fallback = spawn_session(
        &driver,
        &fixture.work_dir,
        "route-missing",
        true,
        Some("no-such-pi-session".into()),
    )
    .await
    .expect("spawn fallback");
    assert!(
        !fallback.handle.resumed,
        "missing target must not claim resume"
    );
    assert_ne!(
        fallback.handle.session_id, "route-missing",
        "fresh fallback gets a new routing id"
    );
    assert!(
        fallback.handle.acp_session_id.is_some(),
        "fresh fallback still creates a usable session"
    );
    fallback.cancel().await;
    assert!(fallback.wait_exit(Duration::from_secs(20)).await);

    // 损坏回落：header 可定位，但文件体解析失败 → 不伪造续接，回落 fresh。
    let corrupt_id = "corrupt00-1111";
    let corrupt_dir = fixture.sessions_dir.join("corrupt-project");
    std::fs::create_dir_all(&corrupt_dir).unwrap();
    let corrupt_path = corrupt_dir.join("2026-01-01T00-00-00.000Z_corrupt0.jsonl");
    let mut corrupt_header = header.clone();
    corrupt_header["id"] = serde_json::json!(corrupt_id);
    std::fs::write(
        &corrupt_path,
        format!("{corrupt_header}\n{{not a session entry\n"),
    )
    .unwrap();

    let mut broken = spawn_session(
        &driver,
        &fixture.work_dir,
        "route-corrupt",
        true,
        Some(corrupt_id.to_string()),
    )
    .await
    .expect("spawn corrupt fallback");
    assert!(
        !broken.handle.resumed,
        "corrupt session must fall back fresh, not claim resume"
    );
    assert_ne!(broken.handle.session_id, "route-corrupt");
    assert!(broken.handle.acp_session_id.is_some());
    broken.cancel().await;
    assert!(broken.wait_exit(Duration::from_secs(20)).await);
}
