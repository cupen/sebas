//! `EmbeddedPiDriver` 的单测（进程内 pi 会话）。
//!
//! 隔离约定（沙箱红线）：所有落点都在 `tempfile` 的临时目录里（
//! `std::env::temp_dir()` 下），`global_dir` 显式注入，绝不触碰
//! `~/.sebas` / `~/.pi`；需要 LLM 上游的用例起 `sebas fake-provider`。

use sebas_acp::agent_driver::{AgentDriver, DriverConfig, DriverHandle};
use sebas_acp::{DriverCommand, DriverEvent, AcpModelInfo};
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
        self.driver_with_key(credentials, TEST_KEY)
    }

    /// 同 [`Fixture::driver`]，但注入指定密钥真值——用于「密钥不落盘/env/
    /// argv」的字节扫描（与 `models.json` 里的占位值区分开）。
    fn driver_with_key(&self, credentials: &[&str], key: &str) -> EmbeddedPiDriver {
        EmbeddedPiDriver::new(
            Some(self.sessions_dir.to_string_lossy().into_owned()),
            Some(self.work_dir.to_string_lossy().into_owned()),
        )
        .with_global_dir(self.global_dir.clone())
        .with_credentials(
            credentials
                .iter()
                .map(|p| ProviderCredential::new(*p, key))
                .collect(),
        )
    }
}

struct Spawned {
    handle: DriverHandle,
    cmd_tx: mpsc::Sender<DriverCommand>,
    evt_rx: mpsc::Receiver<DriverEvent>,
    cancel_tx: Option<oneshot::Sender<()>>,
    run_task: Option<tokio::task::JoinHandle<()>>,
}

impl Spawned {
    async fn send(&self, command: DriverCommand) {
        self.cmd_tx.send(command).await.expect("command channel");
    }

    async fn cancel(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }

    async fn next_event(&mut self, timeout: Duration) -> Option<DriverEvent> {
        tokio::time::timeout(timeout, self.evt_rx.recv())
            .await
            .ok()
            .flatten()
    }

    /// 收事件直到 `Finished` / 终态 `Error` / 通道关闭（超时 panic）。
    async fn collect_turn(&mut self, timeout: Duration) -> Vec<DriverEvent> {
        let mut events = Vec::new();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let next = tokio::time::timeout(left, self.evt_rx.recv()).await;
            match next {
                Ok(Some(event)) => {
                    let terminal = matches!(event, DriverEvent::Error { terminal: true, .. });
                    let finished = matches!(event, DriverEvent::Finished { .. });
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
        .send(DriverCommand::CreateSession {
            session_id: "route-prompt".into(),
            prompt: "hello".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
        "turn must finish: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DriverEvent::Error { terminal: true, .. })),
        "turn must not end terminal"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::TextDelta { .. })),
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
        .send(DriverCommand::SetModel {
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
        DriverEvent::ModelChanged { model_id, .. } if model_id == &target
    );
    let rejected = matches!(
        &outcome,
        DriverEvent::Error { message, .. } if message.contains(sebas_acp::MODEL_UNCHANGED_MARKER)
    );
    assert!(
        changed ^ rejected,
        "exactly one outcome expected: {outcome:?}"
    );

    // 失败路径必须带稳定标记且非终态（会话仍可用）。
    spawned
        .send(DriverCommand::SetModel {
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
            DriverEvent::Error { message, terminal: false, .. } if message.contains(sebas_acp::MODEL_UNCHANGED_MARKER)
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
        .send(DriverCommand::SetMode {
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
            DriverEvent::Error { message, terminal: false, .. } if message.contains("不支持")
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
        .send(DriverCommand::CreateSession {
            session_id: "route-cancel".into(),
            prompt: "hello".into(),
        })
        .await;
    spawned
        .send(DriverCommand::Cancel {
            session_id: "route-cancel".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
        "cancel still settles the turn: {events:?}"
    );

    // 会话可复用：紧接着再跑一回合。
    spawned
        .send(DriverCommand::ContinueSession {
            session_id: "route-cancel".into(),
            prompt: "again".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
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
        .send(DriverCommand::CreateSession {
            session_id: "route-resume".into(),
            prompt: "hello".into(),
        })
        .await;
    let events = first.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. }))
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
        .send(DriverCommand::ContinueSession {
            session_id: "route-resume".into(),
            prompt: "again".into(),
        })
        .await;
    let events = resumed.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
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

/// 递归扫描目录下所有普通文件的内容是否含 `needle`。读取失败的文件跳过
/// （测试只关心 sebas 自己写下的文本工件）。
fn dir_contains(dir: &Path, needle: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bytes
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
            {
                return Some(path);
            }
        }
    }
    None
}

/// 进程内名为 `pi-session-*` 的线程（Linux comm 截断到 15 字节，按前缀匹配）。
fn session_thread_names(prefix: &str) -> Vec<String> {
    std::fs::read_dir("/proc/self/task")
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            std::fs::read_to_string(entry.path().join("comm"))
                .ok()
                .map(|name| name.trim().to_string())
        })
        .filter(|name| name.starts_with(prefix))
        .collect()
}

/// spec「No permission gating」：工具调用照常执行并回传结果，全程没有
/// `PermissionRequest`。fake 上游的内置规则在收到 tools 时回 tool_use，
/// 收到 tool_result 后回终文本（`read` 工具读不存在的路径也照样回
/// ToolEnd——本用例只断言事件面，不依赖工具成功）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_turn_runs_without_permission_request() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()), &[ANTHROPIC]);
    let mut spawned = spawn_session(
        &fixture.driver(&[ANTHROPIC]),
        &fixture.work_dir,
        "tool-noappr",
        false,
        None,
    )
    .await
    .expect("spawn");

    spawned
        .send(DriverCommand::CreateSession {
            session_id: "tool-noappr".into(),
            prompt: "please inspect the workspace".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
        "tool turn must finish: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DriverEvent::Error { terminal: true, .. })),
        "tool turn must not end terminal: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DriverEvent::PermissionRequest { .. })),
        "pi sessions must never emit permission requests: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::ToolStart { .. })),
        "a tool call should reach the event stream: {events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e, DriverEvent::ToolEnd { .. })),
        "the tool result should stream back: {events:?}"
    );

    spawned.cancel().await;
    assert!(spawned.wait_exit(Duration::from_secs(20)).await);
}

/// spec「dropping a session releases its runtime」：kill 后会话线程确实退出，
/// 不残留 `pi-session-<id>` 线程。线程名同时用于证明该会话用的是自有线程。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_a_session_releases_its_thread() {
    let fixture = Fixture::new();
    fixture.write_models(None, &[ANTHROPIC]);
    // comm 截断到 15 字节：「pi-session-」+ 4 字符正好占满。
    let routing_id = "dr0p";
    let thread_name = format!("pi-session-{routing_id}");
    let mut spawned = spawn_session(
        &fixture.driver(&[ANTHROPIC]),
        &fixture.work_dir,
        routing_id,
        false,
        None,
    )
    .await
    .expect("spawn");

    assert!(
        !session_thread_names(&thread_name).is_empty(),
        "the session should own a named thread while alive"
    );

    spawned.cancel().await;
    assert!(
        spawned.wait_exit(Duration::from_secs(20)).await,
        "run future must finish after kill"
    );

    // exit_tx 在线程真正返回前发出，给收尾留出短暂窗口。
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if session_thread_names(&thread_name).is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "session thread {thread_name} leaked after drop: {:?}",
            session_thread_names(&thread_name)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// spec「keys stay out of disk, env, and argv」：注入的密钥确实到达上游，
/// 但 sebas 写下的任何文件、进程 env 与本进程 argv 都不含它。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn injected_key_stays_out_of_disk_env_and_argv() {
    const SECRET: &str = "sk-embedded-integration-9f3c2b";
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    // models.json 里的 `apiKey` 保持 dummy 占位；真值只经内存凭据注入。
    fixture.write_models(Some(&fake.base_url()), &[ANTHROPIC]);
    let mut spawned = spawn_session(
        &fixture.driver_with_key(&[ANTHROPIC], SECRET),
        &fixture.work_dir,
        "key-secrecy",
        false,
        None,
    )
    .await
    .expect("spawn");

    spawned
        .send(DriverCommand::CreateSession {
            session_id: "key-secrecy".into(),
            prompt: "hello".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
        "turn must finish: {events:?}"
    );

    // 上游确实收到了注入的密钥（证明走了内存注入而非占位）。
    let headers = fake
        .journal_entries()
        .into_iter()
        .find_map(|entry| entry["headers"].as_object().cloned())
        .expect("journal records headers");
    assert!(
        headers
            .values()
            .filter_map(|value| value.as_str())
            .any(|value| value.contains(SECRET)),
        "fake upstream must receive the injected key: {headers:?}"
    );

    // 磁盘：sebas 的 pi-agent 目录、会话目录、工作目录都不含密钥真值。
    for dir in [
        &fixture.global_dir,
        &fixture.sessions_dir,
        &fixture.work_dir,
    ] {
        if let Some(hit) = dir_contains(dir, SECRET) {
            panic!("secret leaked to disk at {}", hit.display());
        }
    }
    assert!(
        !fixture.global_dir.join("auth.json").exists(),
        "pi auth.json must never be written"
    );

    // env：既不设占位变量，也不含密钥真值。
    for n in 0..3 {
        assert!(
            std::env::var(format!("SEBAS_PI_KEY_{n}")).is_err(),
            "SEBAS_PI_KEY_{n} must not be set"
        );
    }
    assert!(
        !std::env::vars().any(|(_, value)| value.contains(SECRET)),
        "the key must not appear in the process environment"
    );

    // argv：本进程命令行不含密钥（embedded 不 spawn pi 子进程）。
    let cmdline = std::fs::read("/proc/self/cmdline").unwrap_or_default();
    assert!(
        !cmdline
            .windows(SECRET.len())
            .any(|window| window == SECRET.as_bytes()),
        "the key must not appear in argv"
    );

    spawned.cancel().await;
    assert!(spawned.wait_exit(Duration::from_secs(20)).await);
}

/// spec「Per-session isolation」：两个会话并发跑各自回合；取消 A 只收尾 A，
/// B 照常完成且事后仍可复用。两会话的 pi 会话 id、路由 id 各自独立。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_sessions_are_isolated_and_cancel_is_per_session() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    fixture.write_models(Some(&fake.base_url()), &[ANTHROPIC]);
    let driver = fixture.driver(&[ANTHROPIC]);
    let mut a = spawn_session(&driver, &fixture.work_dir, "iso-a", false, None)
        .await
        .expect("spawn A");
    let mut b = spawn_session(&driver, &fixture.work_dir, "iso-b", false, None)
        .await
        .expect("spawn B");

    let a_pi = a.handle.acp_session_id.clone().expect("A pi id");
    let b_pi = b.handle.acp_session_id.clone().expect("B pi id");
    assert_ne!(a_pi, b_pi, "sessions must not share a pi session id");

    a.send(DriverCommand::CreateSession {
        session_id: "iso-a".into(),
        prompt: "one".into(),
    })
    .await;
    b.send(DriverCommand::CreateSession {
        session_id: "iso-b".into(),
        prompt: "two".into(),
    })
    .await;
    // 只取消 A；B 的在飞回合不受影响。
    a.send(DriverCommand::Cancel {
        session_id: "iso-a".into(),
    })
    .await;

    let a_events = a.collect_turn(Duration::from_secs(60)).await;
    let b_events = b.collect_turn(Duration::from_secs(60)).await;
    for (label, events) in [("A", &a_events), ("B", &b_events)] {
        assert!(
            events
                .iter()
                .any(|e| matches!(e, DriverEvent::Finished { .. })),
            "session {label} must settle its turn: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, DriverEvent::Error { terminal: true, .. })),
            "session {label} must stay alive: {events:?}"
        );
    }

    // A 收掉后 B 仍可继续跑新回合。
    a.cancel().await;
    assert!(a.wait_exit(Duration::from_secs(20)).await);
    b.send(DriverCommand::ContinueSession {
        session_id: "iso-b".into(),
        prompt: "three".into(),
    })
    .await;
    let b_events = b.collect_turn(Duration::from_secs(60)).await;
    assert!(
        b_events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
        "B must remain reusable after A is gone: {b_events:?}"
    );

    b.cancel().await;
    assert!(b.wait_exit(Duration::from_secs(20)).await);
}

/// spec「sebas SHALL NOT read `~/.pi` / `PI_CODING_AGENT_DIR`」：即使进程 env
/// 指向一个带 `README.md` 的外部 pi 包目录，pi 的 system prompt 文档发现也
/// 只能看 sebas 自己的 `<global>/packages`（不存在 → 不广告任何 pi 文档）。
///
/// env 只能在子进程里设（并行测试不 `set_var`）：父进程起 fake-provider，
/// 把测试二进制自己以标记 env + 外部包目录重跑一次；子进程跑完回合后读
/// journal 里的请求体（含 system prompt）做断言。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn package_dir_ignores_pi_coding_agent_dir() {
    if std::env::var("SEBAS_PI_PKG_PROBE_CHILD").is_ok() {
        package_dir_probe_child().await;
        return;
    }

    let fixture = Fixture::new();
    let foreign = fixture._root.path().join("foreign-pi-agent");
    std::fs::create_dir_all(foreign.join("docs")).unwrap();
    std::fs::write(foreign.join("README.md"), "FOREIGN_PACKAGE_SENTINEL").unwrap();
    let fake = FakeProvider::start(fixture._root.path());

    let exe = std::env::current_exe().expect("current test binary");
    let status = Command::new(exe)
        .args([
            "--exact",
            "package_dir_ignores_pi_coding_agent_dir",
            "--nocapture",
        ])
        .env("SEBAS_PI_PKG_PROBE_CHILD", "1")
        .env("SEBAS_PI_PKG_PROBE_ROOT", fixture._root.path())
        .env("SEBAS_PI_PKG_PROBE_BASE_URL", fake.base_url())
        .env("SEBAS_PI_PKG_PROBE_JOURNAL", &fake.journal)
        .env("PI_CODING_AGENT_DIR", &foreign)
        .status()
        .expect("spawn package-dir probe child");
    assert!(status.success(), "package-dir probe child failed: {status}");
}

async fn package_dir_probe_child() {
    let root = PathBuf::from(std::env::var("SEBAS_PI_PKG_PROBE_ROOT").expect("probe root"));
    let base_url = std::env::var("SEBAS_PI_PKG_PROBE_BASE_URL").expect("probe base url");
    let journal =
        PathBuf::from(std::env::var("SEBAS_PI_PKG_PROBE_JOURNAL").expect("probe journal"));
    let global_dir = root.join("probe-pi-agent");
    let sessions_dir = root.join("probe-sessions");
    let work_dir = root.join("probe-work");
    for dir in [&global_dir, &sessions_dir, &work_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(
        global_dir.join("models.json"),
        serde_json::json!({
            "providers": { "anthropic": { "baseUrl": base_url, "apiKey": TEST_KEY } }
        })
        .to_string(),
    )
    .unwrap();
    let driver = EmbeddedPiDriver::new(
        Some(sessions_dir.to_string_lossy().into_owned()),
        Some(work_dir.to_string_lossy().into_owned()),
    )
    .with_global_dir(global_dir)
    .with_credentials(vec![ProviderCredential::new(ANTHROPIC, TEST_KEY)]);

    let mut spawned = spawn_session(&driver, &work_dir, "route-pkg-dir", false, None)
        .await
        .expect("spawn with foreign PI_CODING_AGENT_DIR");
    spawned
        .send(DriverCommand::CreateSession {
            session_id: "route-pkg-dir".into(),
            prompt: "hello".into(),
        })
        .await;
    let events = spawned.collect_turn(Duration::from_secs(60)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
        "turn must finish: {events:?}"
    );
    spawned.cancel().await;
    assert!(spawned.wait_exit(Duration::from_secs(20)).await);

    let body = std::fs::read_to_string(&journal).expect("fake-provider journal");
    assert!(
        !body.contains("FOREIGN_PACKAGE_SENTINEL") && !body.contains("foreign-pi-agent"),
        "pi must not discover docs under the foreign PI_CODING_AGENT_DIR: {body}"
    );
    assert!(
        !body.contains("Pi documentation (read only"),
        "sebas package dir is empty, so no pi docs section should be advertised"
    );
}

/// spec「keys stay out of disk」/ D4：models.json 里的 `apiKey` 可能是桥写的
/// `${SEBAS_PI_KEY_n}` 占位（`models.rs` 不解析 `${}`）。没有对应内存凭据时
/// 必须明确失败，绝不能把占位串当 key 建会话发给上游。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_refuses_placeholder_models_json_key_without_memory_credential() {
    let fixture = Fixture::new();
    std::fs::write(
        fixture.global_dir.join("models.json"),
        serde_json::json!({
            "providers": {
                "anthropic": {
                    "baseUrl": "http://127.0.0.1:1",
                    "apiKey": "${SEBAS_PI_KEY_0}",
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let err = match spawn_session(
        &fixture.driver(&[]),
        &fixture.work_dir,
        "route-no-key",
        false,
        None,
    )
    .await
    {
        Ok(_) => panic!("spawn must refuse a placeholder apiKey with no in-memory credential"),
        Err(err) => err,
    };
    let message = format!("{err}");
    assert!(
        message.contains("no in-memory credentials"),
        "error should name the missing credential: {message}"
    );
    assert!(
        !message.contains("${"),
        "error must not echo the on-disk placeholder: {message}"
    );
}
