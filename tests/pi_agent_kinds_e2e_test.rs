//! embed-pi-agent-runtime R2 进程级验收：`sebas agent-kinds list` 对
//! `driver = "pi"` 的 agent 走**进程内执行体**口径——可用性由 provider 注册表
//! 决定，绝不探测 `path` 指向的任何二进制；`path` / `args` 仍能解析但被忽略
//! （不 spawn）。
//!
//! 走真实二进制（`CARGO_BIN_EXE_sebas`）+ 钉死的临时 `SEBAS_HOME`，验证的是
//! 装配点而不是单个函数。沙箱约束：全部落盘都在 `tempfile::tempdir()` 下，
//! 不读写操作员的 `~/.sebas` / `~/.pi`；PATH 上的真实 `pi`（若有）不参与判定。
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// 用 sebas 自己的 schema 注册表 + 持久化写入面，在临时 home 里造一个含
/// provider 的 settings.db（与 core 首启同结构）。连接一律经
/// `sebas_db::schema::open_and_sync`（不本地拼 pragma/SQL）。
fn seed_settings_db_with_provider(home: &Path) {
    use sebas_dispatch::state_store::{PersistedState, STATE_VERSION_V2};

    let db = home.join("settings.db");
    let (mut conn, _) =
        sebas_db::schema::open_and_sync(&db, sebas::sebas_state::repo::SETTINGS_TABLES)
            .expect("create settings.db from the settings table registry");

    let mut providers = std::collections::BTreeMap::new();
    providers.insert(
        "deepseek".to_string(),
        serde_json::json!({
            "base_url_anthropic": "https://api.deepseek.com/anthropic",
            "api_key": "sk-ds-cli",
        })
        .as_object()
        .cloned()
        .expect("provider item is a JSON object"),
    );
    let state = PersistedState {
        version: STATE_VERSION_V2,
        providers,
        mode: sebas_dispatch::provider_state::ProviderMode::Direct {
            provider: "deepseek".into(),
        },
        default_selection: Some(sebas_domain::provider::DefaultSelection::new("deepseek")),
        ..Default::default()
    };
    sebas::sebas_state::repo::save_persisted_state(&mut conn, &state).expect("seed provider state");
}

/// 跑一次真实 `sebas agent-kinds list --json`，返回解析后的数组。
fn run_agent_kinds(config: &Path, home: &Path) -> Vec<serde_json::Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_sebas"))
        .args(["agent-kinds", "list", "-c"])
        .arg(config)
        .arg("--json")
        .env_remove("SEBAS_STATE_DIR")
        .env_remove("SEBAS_SETTINGS_DB")
        .env("SEBAS_HOME", home)
        .output()
        .expect("run sebas agent-kinds");
    assert!(
        output.status.success(),
        "agent-kinds must succeed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("agent-kinds --json emits JSON")
}

/// 写一个 fake `pi`：被任何形式的 spawn 调用都会 `touch` marker。
/// pi 行若被二进制探测（`--version` / `auth check`），marker 必然出现。
fn write_fake_pi(dir: &Path, marker: &Path) -> std::path::PathBuf {
    let script = dir.join("fake-pi");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display()),
    )
    .expect("write fake pi");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fake pi");
    script
}

/// spec pi-embedded-runtime「Availability reflects provider configuration」+
/// 「pi agent configuration ignores launch keys」的进程级半边：
/// 零 provider 注册表 → `native` 口径下 pi 不可达、cause 只指向
/// Settings → Models（不含安装 / 二进制 / env 变量名）；`path` 指向的 fake
/// 二进制从未被调用（marker 不存在），但配置照常加载成功。
#[test]
fn agent_kinds_reports_pi_unavailable_without_probing_its_binary() {
    let sandbox = tempfile::tempdir().expect("tempdir");
    let home = sandbox.path().join("home");
    std::fs::create_dir_all(&home).expect("mkdir home");
    let marker = sandbox.path().join("pi-probed.marker");
    let fake_pi = write_fake_pi(sandbox.path(), &marker);
    let config = sandbox.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[acp.agents.pi]\ndriver = \"pi\"\npath = \"{}\"\nargs = [\"--provider\", \"anthropic\"]\n",
            fake_pi.display()
        ),
    )
    .expect("write config");

    let output = Command::new(env!("CARGO_BIN_EXE_sebas"))
        .args(["agent-kinds", "list", "-c"])
        .arg(&config)
        .arg("--json")
        .env_remove("SEBAS_STATE_DIR")
        .env_remove("SEBAS_SETTINGS_DB")
        .env("SEBAS_HOME", &home)
        .output()
        .expect("run sebas agent-kinds");

    assert!(
        output.status.success(),
        "agent-kinds must load a pi config regardless of path/args: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let kinds: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("agent-kinds --json emits JSON");
    let pi = kinds
        .as_array()
        .expect("agent-kinds JSON is an array")
        .iter()
        .find(|k| k["id"] == "pi")
        .expect("pi row present in the catalog");

    assert_eq!(
        pi["reachable"], false,
        "empty provider registry must report pi unreachable: {pi}"
    );
    assert!(
        pi["version"].is_null(),
        "no binary probe means no version: {pi}"
    );
    let cause = pi["cause"].as_str().unwrap_or_default();
    assert!(
        cause.contains("Settings → Models"),
        "cause names the remediation surface: {pi}"
    );
    assert!(!cause.contains("安装"), "cause must not mention install: {pi}");
    assert!(
        !cause.contains("pi 未安装"),
        "cause must not mention the pi binary: {pi}"
    );
    assert!(
        !cause.contains("SEBAS_"),
        "cause must not expose env identifiers: {pi}"
    );

    assert!(
        !marker.exists(),
        "pi row must never spawn a binary for probing: {}",
        marker.display()
    );
}

/// （3c-fix 缺陷 1）CLI 进程没有 state engine：`agent-kinds list` 必须只读
/// 打开 settings.db 取 provider 快照，与 core `/api/agents` 同口径。预置
/// direct provider（api_key 明文）后 → `pi reachable=true`、无 cause，
/// 且 `path` 指向的 fake 二进制仍从未被调用。
#[test]
fn agent_kinds_reports_pi_reachable_from_the_settings_registry() {
    let sandbox = tempfile::tempdir().expect("tempdir");
    let home = sandbox.path().join("home");
    std::fs::create_dir_all(&home).expect("mkdir home");
    seed_settings_db_with_provider(&home);

    let marker = sandbox.path().join("pi-probed.marker");
    let fake_pi = write_fake_pi(sandbox.path(), &marker);
    let config = sandbox.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[acp.agents.pi]\ndriver = \"pi\"\npath = \"{}\"\nargs = [\"--provider\", \"anthropic\"]\n",
            fake_pi.display()
        ),
    )
    .expect("write config");

    let kinds = run_agent_kinds(&config, &home);
    let pi = kinds
        .iter()
        .find(|k| k["id"] == "pi")
        .expect("pi row present in the catalog");

    assert_eq!(
        pi["reachable"], true,
        "provider in settings.db must make pi reachable from the CLI: {pi}"
    );
    assert!(
        pi.get("cause").is_none(),
        "reachable pi row omits cause: {pi}"
    );
    assert!(
        pi["version"].is_null(),
        "no binary probe means no version: {pi}"
    );
    assert!(
        !marker.exists(),
        "pi row must never spawn a binary for probing: {}",
        marker.display()
    );
}

/// （3c-fix 缺陷 2）配置在 `init_tracing` 之前解析：启动期必须在
/// subscriber 装好后补报「已忽略」。真实起一次工作台进程（临时 home +
/// 日志文件），断言日志点名被忽略的 `path` / `args`。
#[test]
fn core_startup_warns_ignored_pi_launch_keys() {
    let sandbox = tempfile::tempdir().expect("tempdir");
    let home = sandbox.path().join("home");
    std::fs::create_dir_all(&home).expect("mkdir home");
    let log_path = sandbox.path().join("core.log");
    let config = sandbox.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[log]\nlevel = \"info\"\nfile = \"{}\"\n\n\
             [acp.agents.pi]\ndriver = \"pi\"\npath = \"/absent/pi\"\nargs = [\"--provider\", \"anthropic\"]\n",
            log_path.display()
        ),
    )
    .expect("write config");

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("probe free port")
        .local_addr()
        .expect("local addr")
        .port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_sebas"))
        .arg("-c")
        .arg(&config)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .env_remove("SEBAS_STATE_DIR")
        .env_remove("SEBAS_SETTINGS_DB")
        .env("SEBAS_HOME", &home)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn sebas workbench");

    // core 常驻；轮询日志直到告警出现（或超时），随后立即收尾。
    let mut content = String::new();
    for _ in 0..200 {
        content = std::fs::read_to_string(&log_path).unwrap_or_default();
        if content.contains("已忽略") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();

    assert!(
        content.contains("已忽略"),
        "core startup log must record ignored pi launch keys: {content}"
    );
    assert!(
        content.contains("path") && content.contains("args"),
        "the warning must name every ignored key: {content}"
    );
    assert!(
        content.contains("embedded"),
        "the warning must state the embedded-pi semantics: {content}"
    );
}
