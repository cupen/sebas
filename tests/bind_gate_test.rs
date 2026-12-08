//! 非 loopback 绑定闸的判定面（restore-webui-auth 3.6 / D6）。
//!
//! 进程级判定（拒绝启动 / 放行 / 绑定后复核）在 `tests/auth_startup_gates_test.rs`；
//! 这里钉的是判定函数的七档地址分类与放行真值表——纯函数、零进程、零端口。

use sebas::run::{bind_allowed, host_is_loopback};

/// 放行的七档地址：IP 字面量且 loopback（`127.0.0.0/8`、`::1`），或 `localhost`
/// （大小写不敏感，含方括号形态与首尾空白）。
#[test]
fn loopback_addresses_are_classified_as_loopback() {
    for host in [
        "127.0.0.1",
        "127.0.0.2",
        "127.255.255.254",
        "::1",
        "[::1]",
        "localhost",
        "LOCALHOST",
        "LocalHost",
        "  127.0.0.1  ",
    ] {
        assert!(host_is_loopback(host), "{host:?} 必须判为 loopback");
    }
}

/// 其余一律按非 loopback 走闸：通配地址、公网/私网 IP、域名、空串。
#[test]
fn non_loopback_addresses_are_not_classified_as_loopback() {
    for host in [
        "0.0.0.0",
        "::",
        "[::]",
        "192.168.1.10",
        "10.0.0.7",
        "203.0.113.9",
        "example.com",
        "localhost.localdomain",
        "",
    ] {
        assert!(!host_is_loopback(host), "{host:?} 必须判为非 loopback");
    }
}

/// 放行真值表：loopback 恒放行；非 loopback 需要「鉴权已配置」或「显式放行」。
#[test]
fn bind_allowed_truth_table() {
    // loopback：与鉴权/放行无关。
    assert!(bind_allowed(true, false, false));
    assert!(bind_allowed(true, true, false));
    assert!(bind_allowed(true, false, true));

    // 非 loopback + 鉴权已配置 → 放行（操作者的明确选择）。
    assert!(bind_allowed(false, true, false));
    // 非 loopback + 显式放行 → 放行。
    assert!(bind_allowed(false, false, true));
    assert!(bind_allowed(false, true, true));
    // 非 loopback + 两者皆无 → 拒绝。
    assert!(!bind_allowed(false, false, false));
}

/// 模式串 → 三态（restore-webui-auth D2）：缺省/`""` = off，`rbac` / `token`；
/// 未知词拒绝（不静默降级为 off）。
#[test]
fn auth_mode_parsing_is_tri_state_and_rejects_unknown_words() {
    use sebas::run::AuthMode;

    assert_eq!(AuthMode::parse(None).unwrap(), AuthMode::Off);
    assert_eq!(AuthMode::parse(Some("")).unwrap(), AuthMode::Off);
    assert_eq!(AuthMode::parse(Some("  ")).unwrap(), AuthMode::Off);
    assert_eq!(AuthMode::parse(Some("rbac")).unwrap(), AuthMode::Rbac);
    assert_eq!(AuthMode::parse(Some("token")).unwrap(), AuthMode::Token);

    for bad in ["basic", "RBAC", "true", "false", "on"] {
        let err = AuthMode::parse(Some(bad)).expect_err("未知模式词必须拒绝");
        let msg = err.to_string();
        assert!(msg.contains("auth"), "错误必须点名 auth 键：{msg}");
        assert!(
            msg.contains("rbac") && msg.contains("token"),
            "错误必须点名合法词汇：{msg}"
        );
    }

    assert!(!AuthMode::Off.is_configured());
    assert!(AuthMode::Rbac.is_configured());
    assert!(AuthMode::Token.is_configured());
}
