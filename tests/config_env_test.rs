//! env 覆盖链与退休键告警：env > TOML > 默认。
//!
//! edition 2024 起 `std::env::set_var` 是 unsafe 的，而本仓库禁止 unsafe，
//! 因此 env 覆盖用「子进程」验证：父测试以设定好的环境变量重跑测试二进制，
//! 子进程里的探针测试只读不写。进程隔离同时保证与其他 config 测试的并行
//! 断言互不污染。

use std::process::Command;

use sebas::config::Config;

const CHILD: &str = "SEBAS_CONFIG_ENV_PROBE_CHILD";
const EXPECT: &str = "SEBAS_CONFIG_ENV_PROBE_EXPECT";
const RETIRED_KEYS_MARKER: &str = "配置段/键（本阶段忽略";

fn spawn_probe(test_name: &str, envs: &[(&str, &str)]) -> std::process::Output {
    let exe = std::env::current_exe().expect("test binary path");
    let mut cmd = Command::new(exe);
    cmd.args(["--exact", test_name, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn config probe")
}

fn assert_probe_ok(out: &std::process::Output) {
    assert!(
        out.status.success(),
        "probe failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// env 覆盖 TOML；空值不抹掉已配置的项（`SEBAS_X=` 忽略）。
#[test]
fn env_overrides_toml_in_isolated_process() {
    if std::env::var_os(CHILD).is_some() {
        return; // 子进程只跑探针，不递归 spawn
    }
    let out = spawn_probe(
        "env_probe_child",
        &[("SEBAS_LOG_LEVEL", "trace"), (EXPECT, "trace")],
    );
    assert_probe_ok(&out);
    let out = spawn_probe(
        "env_probe_child",
        &[("SEBAS_LOG_LEVEL", ""), (EXPECT, "debug")],
    );
    assert_probe_ok(&out);
}

#[test]
fn env_probe_child() {
    let Ok(expected) = std::env::var(EXPECT) else {
        return; // 父进程直接跳过（只有子进程断言）
    };
    let cfg = Config::parse("[log]\nlevel = \"debug\"\n").expect("parse");
    assert_eq!(cfg.log.level, expected, "env > TOML；空 env 值不覆盖");
}

/// 退休段照常解析，且「写了但没人读」只打**一条**警告点名全部键。
/// `[service.webui] auth` 已随 restore-webui-auth 回到现行模式串键（布尔值
/// 解析即拒），因此不在退休清单里。
#[test]
fn retired_config_tolerated_and_warned_once() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let out = spawn_probe("retired_keys_probe_child", &[]);
    assert_probe_ok(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let hits = stderr.matches(RETIRED_KEYS_MARKER).count();
    assert_eq!(hits, 1, "退休键警告必须恰好一条：\n{stderr}");
}

#[test]
fn retired_keys_probe_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let raw = r#"
[router]
listen = "127.0.0.1:8787"

[watchdog]
max_spawn_failures = 3

[feishu]
enabled = false

[node_link]
enabled = true

[service.core]
channel_path = "/tmp/core.sock"
secret_file = "/tmp/core.secret"

[service.router]
enabled = true

[log]
level = "debug"
"#;
    let cfg = Config::parse(raw).expect("含退休段的旧配置必须照常解析");
    assert_eq!(cfg.log.level, "debug", "保留键照常生效");
}
