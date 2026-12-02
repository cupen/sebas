//! embed-pi-agent-runtime（7.2 GUI 联调返修，任务 1）进程级回归：**只建
//! provider、不设默认** → 内置 PI 槽位在不重启的情况下翻为可达，并能真实跑完
//! 一个回合。
//!
//! 证据链（spec `pi-embedded-runtime`「Availability reflects provider
//! configuration」/「availability recovers after configuration」）：
//! 1. 真实 `sebas core --webui`（临时 `SEBAS_HOME`/`HOME`，端口由 OS 分配，
//!    绝不用 9797）启动时注册表为空 → `GET /api/agents` 的 `native` 不可达；
//! 2. `POST /api/providers` 建一个 anthropic provider（key + endpoint 齐）
//!    ——**不设默认**（WebUI 本来就没有设置默认的入口）；
//! 3. 同一进程下一次 `GET /api/agents` → `native` 翻为 `reachable=true`
//!    （不重启）；
//! 4. `POST /api/sessions`（agent=native）→ `POST .../message`，回合收敛
//!    `status_slug = done`；上游收到内存注入的 key，桥文件只有 baseUrl。
//!
//! 隔离：所有落盘都在 `tempfile::tempdir()` 子目录；不读写 `~/.sebas` /
//! `~/.pi`；不真跑 npm；不碰 9797。

#![cfg(unix)]

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const SECRET: &str = "sk-pi-no-default-7d2f";
const PROVIDER: &str = "fake";

/// 子进程保活 + drop 即收尾（避免测试失败时留下 stray core/fake-provider）。
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("probe free port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// 起一个真 `sebas fake-provider`（随机端口），从 ready 行解析 base_url。
fn start_fake_provider(root: &Path) -> (Proc, String, PathBuf) {
    let journal = root.join("fake-provider-journal.jsonl");
    let mut child = Command::new(env!("CARGO_BIN_EXE_sebas"))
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
    let mut line = String::new();
    std::io::BufReader::new(stdout)
        .read_line(&mut line)
        .expect("read fake-provider ready line");
    let addr = line
        .trim()
        .strip_prefix("fake-provider listening addr=")
        .unwrap_or_else(|| panic!("unexpected fake-provider ready line: {line:?}"))
        .to_string();
    (Proc(child), format!("http://{addr}"), journal)
}

/// 起真 core（内嵌 webui）。config 刻意**不含** `[provider.*]` / `[router]`。
fn start_core(root: &Path) -> (Proc, String) {
    let home = root.join("home");
    std::fs::create_dir_all(&home).expect("mkdir home");
    let port = free_port();
    let config = root.join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[log]\nlevel = \"info\"\nfile = \"{}\"\n\n\
             [workspace]\nroot = \"{}\"\n\n\
             [service.webui]\nenabled = true\nhost = \"127.0.0.1\"\nport = {port}\n\
             auth = false\n\n\
             [acp.agents.pi]\ndriver = \"pi\"\n",
            root.join("core.log").display(),
            root.display(),
        ),
    )
    .expect("write core config");
    let log = std::fs::File::create(root.join("core-stdio.log")).expect("core stdio log");
    let log_err = log.try_clone().expect("clone core stdio log");
    let child = Command::new(env!("CARGO_BIN_EXE_sebas"))
        .args([
            "core",
            "--webui",
            "--webui-host",
            "127.0.0.1",
            "--webui-port",
            &port.to_string(),
            "-c",
            config.to_str().expect("config path"),
        ])
        .env_remove("SEBAS_STATE_DIR")
        .env_remove("SEBAS_SETTINGS_DB")
        .env_remove("SEBAS_PROJECTS_DB")
        .env_remove("SEBAS_WEBUI_AUTH_DB")
        .env_remove("SEBAS_CONTROL_SECRET")
        .env("SEBAS_HOME", &home)
        .env("HOME", &home)
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
        .expect("spawn sebas core");
    (Proc(child), format!("http://127.0.0.1:{port}"))
}

async fn get_json(cli: &reqwest::Client, url: &str) -> Option<serde_json::Value> {
    let resp = cli.get(url).send().await.ok()?;
    resp.json().await.ok()
}

async fn wait_for<T>(
    label: &str,
    timeout: Duration,
    mut probe: impl FnMut() -> std::pin::Pin<Box<dyn Future<Output = Option<T>> + Send>>,
) -> T {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(value) = probe().await {
            return value;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn native_row(catalog: &serde_json::Value) -> &serde_json::Value {
    catalog["agents"]
        .as_array()
        .unwrap_or_else(|| panic!("catalog JSON carries an agents array: {catalog}"))
        .iter()
        .find(|k| k["id"] == "native")
        .expect("native row present in the catalog")
}

/// （返修 1）只建 provider、不设默认 → native 不重启即翻可达，并跑完一个回合。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_becomes_reachable_without_a_default_selection() {
    let root = tempfile::tempdir().expect("tempdir");
    let (_fake, fake_base, journal) = start_fake_provider(root.path());
    let (core, base) = start_core(root.path());
    let cli = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client");

    // 启动完成（健康探测）。
    let health_url = format!("{base}/health");
    let health_cli = cli.clone();
    wait_for("core webui health", Duration::from_secs(40), move || {
        let cli = health_cli.clone();
        let url = health_url.clone();
        Box::pin(async move {
            cli.get(url)
                .send()
                .await
                .ok()
                .filter(|r| r.status().is_success())
                .map(|_| ())
        })
    })
    .await;

    // 空注册表：native 如实不可达。
    let agents_url = format!("{base}/api/agents");
    let initial = get_json(&cli, &agents_url).await.expect("catalog");
    assert_eq!(
        native_row(&initial)["reachable"],
        false,
        "empty registry must start unreachable: {initial}"
    );

    // 只建 provider（不设默认）。
    let resp = cli
        .post(format!("{base}/api/providers"))
        .json(&serde_json::json!({
            "name": PROVIDER,
            "base_url_anthropic": fake_base,
            "api_key": SECRET,
        }))
        .send()
        .await
        .expect("POST /api/providers");
    assert_eq!(resp.status(), 201, "provider create must succeed");

    // 同一进程下一次 catalog：native 翻可达（不重启、无需默认）。
    let agents_cli = cli.clone();
    let agents_for_poll = agents_url.clone();
    let catalog = wait_for(
        "native to become reachable after provider creation",
        Duration::from_secs(15),
        move || {
            let cli = agents_cli.clone();
            let url = agents_for_poll.clone();
            Box::pin(async move {
                let catalog = get_json(&cli, &url).await?;
                (native_row(&catalog)["reachable"] == true).then_some(catalog)
            })
        },
    )
    .await;
    assert!(
        native_row(&catalog).get("cause").is_none(),
        "reachable native row omits cause: {catalog}"
    );

    // 建项目 → 建 native 会话（首回合 prompt）→ 发消息 → 回合 Done。
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).expect("mkdir project");
    let resp = cli
        .post(format!("{base}/api/projects"))
        .json(&serde_json::json!({ "path": work.to_string_lossy() }))
        .send()
        .await
        .expect("POST /api/projects");
    assert_eq!(resp.status(), 201, "project create must succeed");
    let project: serde_json::Value = resp.json().await.expect("project body");
    let project_id = project["id"].as_str().expect("project id").to_string();

    let resp = cli
        .post(format!("{base}/api/sessions"))
        .json(&serde_json::json!({
            "project_id": project_id,
            "prompt": "hello",
            "agent": "native",
        }))
        .send()
        .await
        .expect("POST /api/sessions");
    assert_eq!(resp.status(), 201, "native session must spawn");
    let session: serde_json::Value = resp.json().await.expect("session body");
    let key = session["key"].as_str().expect("session key").to_string();
    assert!(
        key.starts_with("web") && !key.contains("agent-"),
        "the native slot runs under a web-form key: {key}"
    );

    let detail_url = format!("{base}/api/sessions/{key}");
    let detail_cli = cli.clone();
    let detail = wait_for("session turn to reach Done", Duration::from_secs(45), move || {
        let cli = detail_cli.clone();
        let url = detail_url.clone();
        Box::pin(async move {
            let v = get_json(&cli, &url).await?;
            (v["status_slug"].as_str() == Some("done")).then_some(v)
        })
    })
    .await;
    let joined: String = detail["entries"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|e| e["content"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    assert!(
        !joined.is_empty(),
        "the round must render assistant content: {detail}"
    );

    // 桥文件：baseUrl 来自注册表，字节不含密钥；pi auth.json 从未创建。
    let pi_agent = root.path().join("home").join("pi-agent");
    let bridge = std::fs::read_to_string(pi_agent.join("models.json")).expect("bridge written");
    assert!(
        bridge.contains(&fake_base),
        "bridge baseUrl must follow the registry: {bridge}"
    );
    assert!(!bridge.contains(SECRET), "secret must not reach the bridge: {bridge}");
    assert!(
        !pi_agent.join("auth.json").exists(),
        "pi auth.json must never be written"
    );

    // 上游收到的内存注入 key（x-api-key 或 Bearer）。
    let raw = std::fs::read_to_string(&journal).unwrap_or_default();
    let entries: Vec<serde_json::Value> = raw
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let headers = entries
        .iter()
        .find_map(|e| e["headers"].as_object())
        .expect("fake-provider journal records headers");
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
        .expect("the upstream request carries the injected credential");
    assert_eq!(received, SECRET, "upstream key must be the in-memory value");

    drop(core);
}
