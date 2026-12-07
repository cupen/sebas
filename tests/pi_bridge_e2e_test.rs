//! pi 桥文件 + 内存凭据的端到端（embed-pi-agent-runtime 6.2）。
//!
//! 装配路径：sebas provider 注册表 → `pi_provider_bridge::write_bridge` 写
//! sebas 私有 `<pi-agent>/models.json`（**只含 provider 级 `baseUrl`**）→
//! 密钥真值随 `ProviderCredential` 内存注入 `EmbeddedPiDriver` → 会话回合。
//!
//! 断言面（spec `pi-embedded-runtime`「Credentials are injected in memory at
//! session creation」）：
//! - fake 上游 journal 的 `x-api-key` 等于注入的真值（证明确实走了内存凭据）；
//! - `<pi-agent>/auth.json` 不存在（pi 磁盘 auth 存储绝不被创建）；
//! - `models.json` 的 provider 块只有 `baseUrl`，文件字节不含密钥；
//! - 进程 env 无密钥真值、无 `SEBAS_PI_KEY_n`。
//!
//! 隔离约定：所有落点都在 `tempfile` 临时目录里；不设置任何进程 env（并行
//! 测试安全），绝不触碰 `~/.sebas` / `~/.pi`。

use sebas_acp::claude::manager::{AgentEntry, SessionManager};
use sebas_acp::{DriverCommand, DriverEvent};
use sebas_pi_embedded::{EmbeddedPiDriver, ProviderCredential};
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const SECRET: &str = "sk-pi-bridge-integration-7a2c";
const PROVIDER: &str = "bridgeprov";
const ANTHROPIC: &str = "anthropic";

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

struct Fixture {
    _root: tempfile::TempDir,
    pi_agent_dir: PathBuf,
    sessions_dir: PathBuf,
    work_dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp dir");
        let pi_agent_dir = root.path().join("pi-agent");
        let sessions_dir = root.path().join("sessions");
        let work_dir = root.path().join("work");
        for dir in [&pi_agent_dir, &sessions_dir, &work_dir] {
            std::fs::create_dir_all(dir).expect("mkdir fixture dir");
        }
        Self {
            _root: root,
            pi_agent_dir,
            sessions_dir,
            work_dir,
        }
    }

    /// 生产装配的同形：provider 注册表条目 → `write_bridge` + 内存凭据。
    fn write_bridge_and_credentials(
        &self,
        base_url: &str,
        secret: &str,
    ) -> (PathBuf, Vec<ProviderCredential>) {
        self.write_bridge_and_credentials_with_default(base_url, secret, Some(PROVIDER))
    }

    /// `default_provider = None` 形态：注册表里没有默认（WebUI 只建 provider、
    /// 不设默认的真实姿态），`bridge_entries` 按族取第一个。
    fn write_bridge_and_credentials_without_default(
        &self,
        base_url: &str,
        secret: &str,
    ) -> (PathBuf, Vec<ProviderCredential>) {
        self.write_bridge_and_credentials_with_default(base_url, secret, None)
    }

    fn write_bridge_and_credentials_with_default(
        &self,
        base_url: &str,
        secret: &str,
        default_provider: Option<&str>,
    ) -> (PathBuf, Vec<ProviderCredential>) {
        use sebas::pi_provider_bridge::{ProviderFamily, ResolvedProvider, bridge_entries, write_bridge};
        let providers = vec![ResolvedProvider {
            name: PROVIDER.to_string(),
            family: ProviderFamily::Anthropic,
            base_url: base_url.to_string(),
            api_key: secret.to_string(),
        }];
        let (entries, skipped) = bridge_entries(&providers, default_provider);
        assert!(skipped.is_empty(), "single provider: {skipped:?}");
        let path = write_bridge(&self.pi_agent_dir, &entries)
            .expect("write bridge")
            .expect("non-empty bridge lands on disk");
        let credentials = entries
            .into_iter()
            .map(|entry| ProviderCredential::new(entry.provider, entry.key_value))
            .collect();
        (path, credentials)
    }

    fn manager(&self, credentials: Vec<ProviderCredential>) -> Arc<SessionManager> {
        let driver = EmbeddedPiDriver::new(
            Some(self.sessions_dir.to_string_lossy().into_owned()),
            Some(self.work_dir.to_string_lossy().into_owned()),
        )
        .with_global_dir(self.pi_agent_dir.clone())
        .with_credentials(credentials);
        let mut agents = HashMap::new();
        agents.insert(
            "pi".to_string(),
            AgentEntry {
                driver: Arc::new(driver),
                startup_timeout: Duration::from_secs(60),
            },
        );
        Arc::new(SessionManager::new("pi".to_string(), agents))
    }
}

/// 递归扫描目录下普通文件内容是否含 `needle`。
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

async fn collect_turn(
    rx: &Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<DriverEvent>>>,
    timeout: Duration,
) -> Vec<DriverEvent> {
    let mut events = Vec::new();
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let received = tokio::time::timeout(left, async {
            let mut guard = rx.lock().await;
            guard.recv().await
        })
        .await;
        let Ok(Some(event)) = received else {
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

/// 桥 + 内存凭据 → 回合：上游收到注入 key；磁盘/env/argv 均无密钥。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bridge_feeds_the_upstream_with_the_in_memory_key_only() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    let (bridge_path, credentials) =
        fixture.write_bridge_and_credentials(&fake.base_url(), SECRET);
    assert_eq!(bridge_path, fixture.pi_agent_dir.join("models.json"));

    // 桥文件只含 provider 级 baseUrl，绝不含 apiKey / 密钥真值。
    let bridge: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&bridge_path).expect("read bridge"),
    )
    .expect("bridge json");
    assert_eq!(
        bridge["providers"][ANTHROPIC]["baseUrl"],
        fake.base_url(),
        "endpoint comes from the registry: {bridge}"
    );
    assert!(
        bridge["providers"][ANTHROPIC].get("apiKey").is_none(),
        "the bridge must not carry credentials: {bridge}"
    );
    let raw = std::fs::read_to_string(&bridge_path).expect("bridge raw");
    assert!(!raw.contains(SECRET), "secret must never reach the bridge: {raw}");

    let mgr = fixture.manager(credentials);
    let sid = mgr
        .create_session(
            "pi",
            Vec::new(),
            Some(fixture.work_dir.to_string_lossy().into_owned()),
            Vec::new(),
            "hi".to_string(),
        )
        .await
        .expect("pi session spawns");
    let rx = mgr.event_rx(&sid).await.expect("event rx");
    mgr.send(
        &sid,
        DriverCommand::ContinueSession {
            session_id: sid.clone(),
            prompt: "hello".to_string(),
        },
    )
    .await
    .expect("prompt accepted");
    let events = collect_turn(&rx, Duration::from_secs(90)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
        "turn must finish: {events:?}"
    );

    // fake 上游收到的 x-api-key 恰是注入的真值。
    let headers = fake
        .journal_entries()
        .into_iter()
        .find_map(|entry| entry["headers"].as_object().cloned())
        .expect("journal records headers");
    // fake 上游收到的认证头恰是注入的真值。pi 的 anthropic 传输对本凭据形态
    // 走 `Authorization: Bearer <key>`（实测；标准 API key 形态才是
    // `x-api-key`）——两者都接受，但值必须逐个字符等于注入的真值。
    let api_key = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("x-api-key"))
        .and_then(|(_, value)| value.as_str())
        .or_else(|| {
            headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .and_then(|(_, value)| value.as_str())
                .and_then(|value| value.strip_prefix("Bearer "))
        })
        .unwrap_or_else(|| {
            panic!("the request must carry the injected credential: {headers:?}")
        });
    assert_eq!(
        api_key, SECRET,
        "the upstream must receive the in-memory key, not a placeholder"
    );

    // 磁盘：pi auth.json 不存在，sebas 的目录里也没有密钥真值。
    assert!(
        !fixture.pi_agent_dir.join("auth.json").exists(),
        "pi auth.json must never be written"
    );
    for dir in [&fixture.pi_agent_dir, &fixture.sessions_dir] {
        if let Some(hit) = dir_contains(dir, SECRET) {
            panic!("secret leaked to disk at {}", hit.display());
        }
    }

    // env：无 SEBAS_PI_KEY_*，也无密钥真值。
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

    mgr.kill(&sid).await;
}

/// 空注册表：`write_bridge` 不落盘（并清掉旧桥），无内存凭据时建会话明确失败
/// ——绝不把占位串当 key 发上游。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_registry_writes_no_bridge_and_refuses_to_spawn() {
    use sebas::pi_provider_bridge::write_bridge;

    let fixture = Fixture::new();
    // 先落一个陈旧桥，验证空条目会清掉它。
    std::fs::write(
        fixture.pi_agent_dir.join("models.json"),
        r#"{"providers":{"anthropic":{"baseUrl":"http://127.0.0.1:1"}}}"#,
    )
    .expect("stale bridge");
    let written = write_bridge(&fixture.pi_agent_dir, &[]).expect("write empty");
    assert!(written.is_none(), "empty registry writes nothing");
    assert!(
        !fixture.pi_agent_dir.join("models.json").exists(),
        "the stale bridge must be removed"
    );

    let mgr = fixture.manager(Vec::new());
    let err = mgr
        .create_session(
            "pi",
            Vec::new(),
            Some(fixture.work_dir.to_string_lossy().into_owned()),
            Vec::new(),
            "hi".to_string(),
        )
        .await
        .expect_err("spawn must fail without any credential");
    let message = format!("{err:#}");
    assert!(
        message.contains("in-memory credential"),
        "the error names the missing credential: {message}"
    );
    assert!(
        !message.contains("${"),
        "the error must not echo a placeholder: {message}"
    );
}

/// （7.2 返修）**无默认 provider** 也能跑通回合：WebUI 只建 provider、不设
/// `default_selection` 时，桥仍按注册表第一个可解析项生成，凭据照常内存注入。
/// 这条旅程对齐生产 `pi_bridge_entries` 的「无默认 → 纯字典序取第一个」，
/// 覆盖旧用例预置默认所漏掉的首次使用者路径。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bridge_without_default_selection_still_runs_a_turn() {
    let fixture = Fixture::new();
    let fake = FakeProvider::start(fixture._root.path());
    let (bridge_path, credentials) =
        fixture.write_bridge_and_credentials_without_default(&fake.base_url(), SECRET);

    let bridge: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&bridge_path).expect("read bridge"),
    )
    .expect("bridge json");
    assert_eq!(
        bridge["providers"][ANTHROPIC]["baseUrl"],
        fake.base_url(),
        "no default → the registry's first resolvable provider still bridges: {bridge}"
    );
    assert_eq!(credentials.len(), 1, "one in-memory credential: {credentials:?}");

    let mgr = fixture.manager(credentials);
    let sid = mgr
        .create_session(
            "pi",
            Vec::new(),
            Some(fixture.work_dir.to_string_lossy().into_owned()),
            Vec::new(),
            "hi".to_string(),
        )
        .await
        .expect("pi session spawns without a default selection");
    let rx = mgr.event_rx(&sid).await.expect("event rx");
    mgr.send(
        &sid,
        DriverCommand::ContinueSession {
            session_id: sid.clone(),
            prompt: "hello".to_string(),
        },
    )
    .await
    .expect("prompt accepted");
    let events = collect_turn(&rx, Duration::from_secs(90)).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DriverEvent::Finished { .. })),
        "turn must finish even without a default provider: {events:?}"
    );

    let headers = fake
        .journal_entries()
        .into_iter()
        .find_map(|entry| entry["headers"].as_object().cloned())
        .expect("journal records headers");
    let received = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("x-api-key"))
        .and_then(|(_, value)| value.as_str())
        .or_else(|| {
            headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .and_then(|(_, value)| value.as_str())
                .and_then(|value| value.strip_prefix("Bearer "))
        })
        .expect("the request carries the injected credential");
    assert_eq!(received, SECRET, "upstream key must be the in-memory value");

    mgr.kill(&sid).await;
}
