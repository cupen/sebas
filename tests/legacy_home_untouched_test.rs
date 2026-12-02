//! lean-workbench-phase1 4.6：旧 home 的机械「不动」断言。
//!
//! 单进程工作台取代 core/router/node 三进程后，旧 home 里遗留的
//! `usage.db` / `auth.db` / `services.json` / `nodes.json` / `core.secret` /
//! `run/*.sock` 全部属于二期能力，本阶段**不得读写、不得重建、不得清理**：
//! 操作者从旧版本升级到单进程后，这些文件必须原样保留，才谈得上回退。
//!
//! 本测试因此搭一个预置了全套遗留文件的 home，跑一次完整旅程
//! （启动 → `/health` → 注册项目 → SIGTERM），然后逐字节比对：
//!
//! - 每个预置文件字节不变（socket 没有「字节」，改为 inode/类型不变）；
//! - `run/` 下没有新增条目（旧 socket 也不被删除/替换）；
//! - 没有出现新的 `services.json` / `nodes.json` / `core.secret`。
//!
//! 非 unix 平台（socket / SIGTERM 语义不同）整文件跳过。

#![cfg(unix)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixListener;

/// 预置文件清单（相对 home）。`run/core.sock` 单独处理（socket 不是普通文件）。
const LEGACY_FILES: &[&str] = &[
    "usage.db",
    "auth.db",
    "services.json",
    "nodes.json",
    "core.secret",
];

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

fn write_valid_sqlite(path: &Path, ddl: &str) {
    let conn =
        rusqlite::Connection::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    conn.execute_batch(ddl)
        .unwrap_or_else(|e| panic!("init {}: {e}", path.display()));
}

fn fs_string(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn snapshot(home: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    LEGACY_FILES
        .iter()
        .map(|rel| {
            let p = home.join(rel);
            let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
            (p, bytes)
        })
        .collect()
}

async fn wait_health(
    client: &reqwest::Client,
    url: &str,
    child: &mut Child,
    deadline: Duration,
) -> Result<(), String> {
    let start = Instant::now();
    while start.elapsed() < deadline {
        if let Some(status) = child.try_wait().expect("poll child") {
            return Err(format!("sebas exited early: {status}"));
        }
        if let Ok(resp) = client.get(format!("{url}/health")).send().await
            && resp.status().is_success()
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!(
        "workbench did not become healthy within {deadline:?}"
    ))
}

fn send_sigterm(pid: u32) {
    let status = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .expect("spawn kill(1)");
    assert!(status.success(), "kill -TERM {pid} failed: {status}");
}

fn wait_exit(child: &mut Child, deadline: Duration) -> std::process::ExitStatus {
    let start = Instant::now();
    while start.elapsed() < deadline {
        if let Some(status) = child.try_wait().expect("poll child") {
            return status;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    panic!("sebas did not exit within {deadline:?} after SIGTERM");
}

#[tokio::test]
async fn legacy_home_files_survive_a_session_round_trip() {
    let home = tempfile::tempdir().expect("sandbox home");
    let home_path = home.path();
    std::fs::create_dir_all(home_path.join("run")).unwrap();
    std::fs::create_dir_all(home_path.join("project")).unwrap();

    // 预置遗留工件：两个合法 SQLite 库 + 三个二期状态文件。
    write_valid_sqlite(
        &home_path.join("usage.db"),
        "CREATE TABLE usage_records (id INTEGER PRIMARY KEY, model TEXT NOT NULL);
         INSERT INTO usage_records (model) VALUES ('legacy-model');",
    );
    write_valid_sqlite(
        &home_path.join("auth.db"),
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
         INSERT INTO users (name) VALUES ('legacy-user');",
    );
    std::fs::write(
        home_path.join("services.json"),
        br#"{"core":{"pid":4242,"listen":"/old/core.sock"}}"#,
    )
    .unwrap();
    std::fs::write(home_path.join("nodes.json"), b"[]").unwrap();
    std::fs::write(home_path.join("core.secret"), b"legacy-shared-secret\n").unwrap();

    // 旧 core socket：真的 bind 一个 listener，保证升级后的进程既不摘掉也不
    // 替换它；listener 活到断言之后。
    let core_sock = home_path.join("run/core.sock");
    let _old_core = UnixListener::bind(&core_sock).expect("bind legacy core.sock");
    let sock_inode_before = std::fs::metadata(&core_sock).unwrap().ino();

    let port = free_port();
    let fake_claude = env!("CARGO_BIN_EXE_fake-claude");
    let config = format!(
        r#"[acp.agents.claude]
driver = "claude"
path = "{fake_claude}"
sessions_dir = "{home}/claude-sessions"
work_dir = "{home}/work"

[workspace]
root = "{home}"

[skills]
dir = "{home}/agents-skills"

[service.webui]
enabled = true
host = "127.0.0.1"
port = {port}

[provider.anthropic]
api_key = "sk-legacy-home-dummy"
"#,
        home = fs_string(home_path)
    );
    let config_path = home_path.join("config.toml");
    std::fs::write(&config_path, &config).unwrap();

    let before = snapshot(home_path);

    // 启动单进程工作台。HOME/SEBAS_HOME 都钉进沙箱，绝不碰真实 ~/.sebas。
    let log = home_path.join("sebas.log");
    let log_file = std::fs::File::create(&log).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_sebas"))
        .args(["-c", &fs_string(&config_path)])
        .env("SEBAS_HOME", fs_string(home_path))
        .env("HOME", fs_string(home_path))
        .env("SEBAS_LOG_LEVEL", "warn")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log_file))
        .spawn()
        .expect("spawn sebas workbench");

    let url = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .expect("http client");
    let result = wait_health(&client, &url, &mut child, Duration::from_secs(30)).await;
    if let Err(e) = result {
        let _ = child.kill();
        let mut stderr = String::new();
        let _ = std::fs::File::open(&log).and_then(|mut f| f.read_to_string(&mut stderr));
        panic!("{e}\n--- sebas stderr ---\n{stderr}");
    }

    // 会话往返：注册一个项目（经过真实 HTTP/DB 路径，足以触发一切启动期
    // 文件行为）。
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let project_dir = home_path.join("project");
    let canonical = std::fs::canonicalize(&project_dir).expect("canonicalize project dir");
    let resp = client
        .post(format!("{url}/api/projects"))
        .json(&serde_json::json!({ "path": fs_string(&canonical) }))
        .send()
        .await
        .expect("register project");
    assert!(
        resp.status().is_success(),
        "register project failed: {}",
        resp.status()
    );

    // 优雅退出。
    send_sigterm(child.id());
    let status = wait_exit(&mut child, Duration::from_secs(15));
    assert!(status.success(), "SIGTERM exit must be clean: {status}");

    // 1) 每个预置文件逐字节不变。
    for ((path, expected), (_, actual)) in before.iter().zip(snapshot(home_path)) {
        assert_eq!(
            expected,
            &actual,
            "legacy file must be byte-identical: {}",
            path.display()
        );
    }

    // 2) 旧 socket 还在原 inode 上（未被替换/清理），且 `run/` 没有新条目。
    let meta = std::fs::metadata(&core_sock).expect("legacy core.sock must still exist");
    assert!(
        meta.file_type().is_socket(),
        "legacy core.sock must remain a socket"
    );
    assert_eq!(
        meta.ino(),
        sock_inode_before,
        "legacy core.sock must not be replaced"
    );
    let mut run_entries: Vec<String> = std::fs::read_dir(home_path.join("run"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    run_entries.sort();
    assert_eq!(
        run_entries,
        vec!["core.sock".to_string()],
        "nothing new may appear under run/"
    );

    // 3) 二期状态文件没有被重建。
    for name in ["services.json", "nodes.json", "core.secret"] {
        assert!(
            home_path.join(name).exists(),
            "{name} must still exist (untouched, not recreated)"
        );
    }
}
