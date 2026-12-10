//! 已移出二期的子命令拒绝桩（lean-workbench-phase1 2.2 / cli-service 增量
//! 「Subcommand tree」/ single-process-workbench「Removed subcommands are
//! rejected with a pointer」）。
//!
//! 进程级（真二进制）：clap 解析 + 处理函数 + 退出码一起断言——这是唯一
//! 能同时验证「尾随参数被吞掉、不落到 unknown-argument」与「打印指引后
//! 非零退出」的地方。
//!
//! restore-webui-auth 4.2：`auth` 已从拒绝桩清单移除并回到真实子命令
//! （`sebas webui` 仍是桩）；新增根旗标 `--allow-non-loopback-bind` 只做
//! 解析面断言（绑定闸本身的进程级判定归 3.6）。`run` 已恢复为启动工作台的
//! 真实子命令——桩清单相应缩到 14 个。

/// 14 个已移出二期的子命令名（逐字对应规格清单；`auth` 与 `run` 已是真实
/// 子命令）。
const REMOVED: [&str; 14] = [
    "ctl",
    "control",
    "status",
    "services",
    "update",
    "service",
    "core",
    "webui",
    "router",
    "im",
    "node-link",
    "feishu",
    "record",
    "replay",
];

fn sebas() -> std::process::Command {
    std::process::Command::new(env!("CARGO_BIN_EXE_sebas"))
}

#[test]
fn removed_subcommands_exit_nonzero_and_point_at_bare_sebas() {
    for name in REMOVED {
        let out = sebas().arg(name).output().expect("spawn sebas");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "`sebas {name}` must exit non-zero; stderr={stderr}"
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "`sebas {name}` must exit 1 (plain refusal, not clap's 2); stderr={stderr}"
        );
        assert!(
            stderr.contains(&format!("sebas {name}")),
            "pointer must name the subcommand `{name}`: {stderr}"
        );
        assert!(
            stderr.contains("unavailable"),
            "pointer must say the subcommand is unavailable: {stderr}"
        );
        assert!(
            stderr.contains("no arguments"),
            "pointer must point at `sebas` with no arguments: {stderr}"
        );
    }
}

#[test]
fn removed_subcommand_with_trailing_args_still_points() {
    // clap 对未知参数本会报 unknown-argument（退出码 2）；拒绝桩必须吞掉
    // 尾随参数（含 `--flag` 形态），仍走指引行 + 退出码 1。
    let out = sebas()
        .args(["ctl", "--foo", "bar"])
        .output()
        .expect("spawn sebas ctl --foo bar");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr={stderr}");
    assert!(stderr.contains("sebas ctl"), "stderr={stderr}");
    assert!(stderr.contains("unavailable"), "stderr={stderr}");
}

/// `run` 是真实子命令（与无子命令等价启动工作台），不再是拒绝桩。
/// 沙箱：`SEBAS_HOME` / `HOME` 钉进一次性目录；只走「配置解析即拒」路径
/// （`[service.webui] enabled`），不绑定任何端口、不触达真实 `~/.sebas`。
#[test]
fn run_is_a_real_subcommand_not_a_refused_stub() {
    let home = tempfile::tempdir().expect("tempdir");
    let config = home.path().join("config.toml");
    std::fs::write(&config, "[service.webui]\nenabled = true\n").expect("write rejected config");

    // 解析面：`sebas run --help` 出真实子命令面（拒绝桩 `disable_help_flag` 不会出）。
    let out = sebas()
        .args(["run", "--help"])
        .output()
        .expect("spawn sebas run --help");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "`sebas run --help` must succeed");
    for flag in ["--config", "--host", "--port", "--allow-non-loopback-bind"] {
        assert!(stdout.contains(flag), "help must name `{flag}`: {stdout}");
    }

    // 处理面：`run -c <解析即拒的配置>` 走进工作台装配 → stderr 一行原因 +
    // 退出码 1（不是拒绝桩的指引行，也不是 clap 的 2）。
    let out = sebas()
        .env("SEBAS_HOME", home.path())
        .env("HOME", home.path())
        .args(["run", "-c"])
        .arg(&config)
        .output()
        .expect("spawn sebas run -c <config>");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr={stderr}");
    assert!(
        stderr.contains("enabled"),
        "workbench assembly must report the rejected key: {stderr}"
    );
    assert!(
        !stderr.contains("unavailable"),
        "`sebas run` must not print the refusal pointer: {stderr}"
    );

    // 未知旗标（旧 watchdog 形态 `--router` / `--debug`）按 clap 参数错误拒绝。
    for flag in ["--router", "--debug"] {
        let out = sebas()
            .args(["run", flag])
            .output()
            .expect("spawn sebas run with retired flag");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "`sebas run {flag}` must fail: stderr={stderr}"
        );
        assert!(
            !stderr.contains("unavailable"),
            "must be a clap error, not the refusal pointer: {stderr}"
        );
    }
}

#[test]
fn webui_stays_a_refused_stub() {
    // restore-webui-auth 4.2：独立 `webui` 进程仍是二期移出物（单进程工作台
    // 恒开 webui），`auth` 恢复不影响它。
    let out = sebas()
        .args(["webui", "--port", "1234"])
        .output()
        .expect("spawn sebas webui");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr={stderr}");
    assert!(stderr.contains("sebas webui"), "stderr={stderr}");
    assert!(stderr.contains("unavailable"), "stderr={stderr}");
}

/// `auth` 不再是拒绝桩：真实子命令面可出（restore-webui-auth 4.2）。
/// 沙箱：`SEBAS_WEBUI_AUTH_DB` / `SEBAS_HOME` / `HOME` 全部钉进一次性目录，
/// 绝不触达操作员真实 `~/.sebas/auth.db`。
#[test]
fn auth_is_a_real_subcommand_not_a_refused_stub() {
    let home = tempfile::tempdir().expect("tempdir");
    let db = home.path().join("auth.db");

    let out = sebas()
        .env("SEBAS_WEBUI_AUTH_DB", &db)
        .env("SEBAS_HOME", home.path())
        .env("HOME", home.path())
        .args(["auth", "list"])
        .output()
        .expect("spawn sebas auth list");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "`sebas auth list` must succeed (no longer a refused stub): stderr={stderr}"
    );
    assert!(
        !stderr.contains("unavailable"),
        "`sebas auth` must not print the refusal pointer: {stderr}"
    );

    // `sebas auth --help` 出真实子命令面（拒绝桩 `disable_help_flag` 不会出）。
    let out = sebas()
        .args(["auth", "--help"])
        .output()
        .expect("spawn sebas auth --help");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "`sebas auth --help` must succeed");
    for verb in ["add", "passwd", "list"] {
        assert!(stdout.contains(verb), "help must list `{verb}`: {stdout}");
    }

    // 拒绝桩不解析参数；真实子命令解析未知动词 = clap 参数错误（非零）。
    let out = sebas()
        .env("SEBAS_WEBUI_AUTH_DB", &db)
        .env("SEBAS_HOME", home.path())
        .env("HOME", home.path())
        .args(["auth", "bogus"])
        .output()
        .expect("spawn sebas auth bogus");
    assert!(!out.status.success(), "`sebas auth bogus` must fail");
}

/// `--allow-non-loopback-bind` 在根上可解析（restore-webui-auth 4.2/D6）：
/// 只验解析面——不带子命令的裸跑会起工作台，故用 `--help` 与 `auth list`
/// 两种安全形态。
#[test]
fn allow_non_loopback_bind_flag_parses() {
    let out = sebas()
        .args(["--allow-non-loopback-bind", "--help"])
        .output()
        .expect("spawn sebas --allow-non-loopback-bind --help");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "`sebas --allow-non-loopback-bind --help` must succeed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("--allow-non-loopback-bind"),
        "help must name the flag: {stdout}"
    );

    // 旗标与子命令共存，且不把进程带进工作台装配。
    let home = tempfile::tempdir().expect("tempdir");
    let db = home.path().join("auth.db");
    let out = sebas()
        .env("SEBAS_WEBUI_AUTH_DB", &db)
        .env("SEBAS_HOME", home.path())
        .env("HOME", home.path())
        .args(["--allow-non-loopback-bind", "auth", "list"])
        .output()
        .expect("spawn sebas --allow-non-loopback-bind auth list");
    assert!(
        out.status.success(),
        "`sebas --allow-non-loopback-bind auth list` must succeed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn retained_agent_kinds_list_still_works() {
    // 保留子命令仍可用（spec「Retained subcommands still work」）。
    // 沙箱：SEBAS_HOME / HOME 都钉进一次性目录，绝不触达操作员真实
    // ~/.sebas 或 ~/.agents/skills。
    let home = tempfile::tempdir().expect("tempdir");
    let config = home.path().join("config.toml");
    std::fs::write(&config, "").expect("write empty config");

    let out = sebas()
        .env("SEBAS_HOME", home.path())
        .env("HOME", home.path())
        .args(["agent-kinds", "list", "-c"])
        .arg(&config)
        .output()
        .expect("spawn sebas agent-kinds list");
    assert!(
        out.status.success(),
        "`sebas agent-kinds list` must succeed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `shell` 是保留子命令（add-shell-cli 2.1 / cli-service「Subcommand tree」）：
/// 它有自己的动词面、**不是**拒绝桩。断言全部走不触网的形态（`--help` 与
/// clap 用法错误）——绝不在这里拨 9797 的操作员实例。
#[test]
fn shell_is_a_retained_subcommand_not_a_refused_stub() {
    // `shell --help` 出真实动词组（拒绝桩 `disable_help_flag` 不会出）。
    let out = sebas()
        .args(["shell", "--help"])
        .output()
        .expect("spawn sebas shell --help");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "`sebas shell --help` must succeed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    for verb in ["status", "sessions", "projects", "providers"] {
        assert!(stdout.contains(verb), "help must list `{verb}`: {stdout}");
    }
    assert!(
        !stdout.contains("unavailable"),
        "`shell` 不得打印拒绝桩指引: {stdout}"
    );

    // 组缺子命令 = clap 用法错误（退出 2），不是拒绝桩的退出 1。
    let out = sebas()
        .args(["shell", "sessions"])
        .output()
        .expect("spawn sebas shell sessions");
    assert_eq!(
        out.status.code(),
        Some(2),
        "`shell sessions` must be a usage error; stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 未覆盖的面是 unknown subcommand（退出 2），不发请求。
    let out = sebas()
        .args(["shell", "users", "list"])
        .output()
        .expect("spawn sebas shell users list");
    assert_eq!(
        out.status.code(),
        Some(2),
        "`shell users list` must be unknown; stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// 退休桩清单不因 `shell` 的加入而移位（`shell` 是保留子命令，不在桩清单）。
#[test]
fn shell_addition_leaves_the_retired_stub_list_intact() {
    assert!(
        !REMOVED.contains(&"shell"),
        "shell 是保留子命令，不得混入退休桩清单"
    );
    // 顶层 `status` 仍是桩（本组自己的 `shell status` 不复活它）。
    let out = sebas().arg("status").output().expect("spawn sebas status");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr={stderr}");
    assert!(stderr.contains("sebas status"), "{stderr}");
    assert!(stderr.contains("unavailable"), "{stderr}");
}
