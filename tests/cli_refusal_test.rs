//! 已移出二期的子命令拒绝桩（lean-workbench-phase1 2.2 / cli-service 增量
//! 「Subcommand tree」/ single-process-workbench「Removed subcommands are
//! rejected with a pointer」）。
//!
//! 进程级（真二进制）：clap 解析 + 处理函数 + 退出码一起断言——这是唯一
//! 能同时验证「尾随参数被吞掉、不落到 unknown-argument」与「打印指引后
//! 非零退出」的地方。

/// 16 个已移出二期的子命令名（逐字对应规格清单）。
const REMOVED: [&str; 16] = [
    "run",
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
    "auth",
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
        .args(["run", "--foo", "bar"])
        .output()
        .expect("spawn sebas run --foo bar");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr={stderr}");
    assert!(stderr.contains("sebas run"), "stderr={stderr}");
    assert!(stderr.contains("unavailable"), "stderr={stderr}");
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
