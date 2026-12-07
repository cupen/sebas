use sebas::config::Config;

#[test]
fn minimal_config_loads_with_defaults() {
    let toml = r#"
[card]
theme_color = "blue"
"#;
    let cfg = Config::parse(toml).expect("parse");
    // defaults filled
    assert_eq!(cfg.acp.idle_kill_for("claude"), 172800);
    assert_eq!(cfg.dispatch.max_concurrent_sessions, 32);
    // fix-pending-queue-liveness 1.2：看门狗阈值默认 600s。
    assert_eq!(cfg.dispatch.turn_stall_timeout, 600);
    assert_eq!(cfg.log.level, "info");
    assert!(cfg.log.file.is_none());
}

/// fix-pending-queue-liveness 1.2：`[dispatch] turn_stall_timeout` 显式配置
/// 生效；`0` = 关闭看门狗（合法值，不是校验错误）。
#[test]
fn turn_stall_timeout_overrides_and_zero_disables() {
    let toml = r#"
[dispatch]
turn_stall_timeout = 90
"#;
    let cfg = Config::parse(toml).expect("parse");
    assert_eq!(cfg.dispatch.turn_stall_timeout, 90);

    let toml = r#"
[dispatch]
turn_stall_timeout = 0
"#;
    let cfg = Config::parse(toml).expect("0 must parse (guard disabled)");
    assert_eq!(cfg.dispatch.turn_stall_timeout, 0, "0 = watchdog off");
}

#[test]
fn overrides_apply() {
    let toml = r#"
[acp.agents.claude]
driver = "acp"
command = ["/bin/cat"]
idle_kill_secs = 60

[log]
level = "debug"
"#;
    let cfg = Config::parse(toml).expect("parse");
    assert_eq!(cfg.acp.idle_kill_for("claude"), 60);
    assert_eq!(cfg.log.level, "debug");
}

#[test]
fn legacy_claude_block_fails_parse() {
    let toml = r#"
[acp.claude]
path = "/bin/cat"
idle_kill_secs = 60
"#;
    let err = Config::parse(toml)
        .expect_err("legacy [acp.claude] must be rejected at parse time")
        .to_string();
    assert!(
        err.contains("acp.claude") || err.contains("unknown field"),
        "error names the legacy block: {err}"
    );
}

#[test]
fn configured_acp_agent_does_not_displace_builtin_default() {
    let toml = r#"
[acp.agents.gemini]
driver = "acp"
command = ["gemini", "--acp"]
"#;
    let cfg = Config::parse(toml).unwrap();
    assert_eq!(cfg.acp.default, None);
    assert_eq!(cfg.acp.default_kind(), "sebas");
    assert_eq!(
        cfg.acp.command_for("gemini"),
        Some(vec!["gemini".to_string(), "--acp".to_string()])
    );
}

#[test]
fn unknown_driver_tag_errors() {
    let toml = r#"
[acp.agents.foo]
driver = "foobar"
command = ["foo"]
"#;
    assert!(Config::parse(toml).is_err());
}

#[test]
fn tilde_expansion_in_default_paths() {
    let cfg = Config::parse("").unwrap();
    // unify-sebas-home 4.1：media download_dir 缺省 = `<SEBAS_HOME>/cache/
    // downloads`——`SEBAS_HOME` 经同源 expand_tilde 解析，HOME 钉住时落点
    // 仍以其为前缀（该断言保留作为「缺省已展开为绝对路径」的回归）。
    // SEBAS_HOME 是正名（优先于 HOME）：外层 env 设了它时前缀跟着变。
    let base = std::env::var("SEBAS_HOME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| std::env::var("HOME").ok())
        .unwrap_or_default();
    assert!(
        !base.is_empty(),
        "test needs SEBAS_HOME or HOME to assert the default prefix"
    );
    assert!(
        cfg.media.download_dir.starts_with(&base),
        "{}",
        cfg.media.download_dir
    );
}

/// persist-session-map 3.3：`[dispatch] state_file` 键已退休（不留过渡期，
/// design D5）——残留该键的配置以**未知键**解析错误拒绝（deny_unknown_fields，
/// 比「能解析但不生效」的假键诚实）；错误信息点名键名。
#[test]
fn retired_dispatch_state_file_key_is_rejected() {
    let toml = r#"
[dispatch]
state_file = "/tmp/leftover/sessions.json"
"#;
    let err = Config::parse(toml).unwrap_err().to_string();
    assert!(
        err.contains("state_file"),
        "unknown-key error must name the retired key: {err}"
    );
}

/// env 覆盖测试放在独立的集成测试文件（tests/config_env_test.rs）里——
/// 每个集成测试文件是独立进程，避免 set_var 与本文件的并行断言竞争。

#[test]
fn validate_runtime_accepts_reachable_binary_and_writable_dirs() {
    let dir = std::env::temp_dir().join(format!("sebas-vr-{}", std::process::id()));
    // Windows 路径含反斜杠，嵌入 TOML 字符串必须转义。
    let dir_toml = dir.display().to_string().replace('\\', "\\\\");
    let bin = if cfg!(windows) { "cmd.exe" } else { "/bin/cat" };
    let toml = format!(
        r#"
[acp.agents.claude]
driver = "acp"
command = ["{bin}"]

[media]
download_dir = "{}/dl"

[log]
file = "{}/logs/sebas.log"
"#,
        dir_toml, dir_toml
    );
    let cfg = Config::parse(&toml).unwrap();
    cfg.validate_runtime().expect("runtime checks pass");
    assert!(dir.join("dl").is_dir(), "download dir created");
    assert!(dir.join("logs").is_dir(), "log parent created");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_runtime_rejects_missing_binary() {
    let toml = r#"
[acp]
default = "gemini"

[acp.agents.gemini]
driver = "acp"
command = ["definitely-not-a-real-binary-sebas-test", "--acp"]
"#;
    let cfg = Config::parse(toml).unwrap();
    let err = cfg.validate_runtime().unwrap_err().to_string();
    assert!(
        err.contains("definitely-not-a-real-binary-sebas-test"),
        "error names the binary: {err}"
    );
}

/// 仓库自带的 config.toml.example 仍带退休段（`[feishu]` 等）：作为真实
/// 工件兜底，钉住「旧配置可加载」。
#[test]
fn shipped_config_example_parses_with_retired_sections() {
    let example =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config/config.toml.example");
    let raw = std::fs::read_to_string(&example).expect("config.toml.example 应随仓库存在");
    Config::parse(&raw).expect("仓库自带示例配置必须可解析（退休段被容忍）");
}

#[test]
fn validate_runtime_rejects_unwritable_dir() {
    let dir = std::env::temp_dir().join(format!("sebas-vr-ro-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A regular FILE where a directory should be: create_dir_all must fail.
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let blocker_toml = blocker.display().to_string().replace('\\', "\\\\");
    let toml = format!(
        r#"
[media]
download_dir = "{}/sub"
"#,
        blocker_toml
    );
    let cfg = Config::parse(&toml).unwrap();
    assert!(cfg.validate_runtime().is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
