use super::*;
use sebas_domain::vocabulary::{GateCategory, SessionMode};
use serde_json::json;
use std::path::Path;

fn engine(config: PolicyConfig) -> PolicyEngine {
    PolicyEngine::new(config)
}

#[test]
fn static_rules_layer_priority_deny_beats_allow() {
    let e = engine(PolicyConfig {
        deny: vec![ToolRule::tool("bash")],
        allow: vec![ToolRule::tool("bash")],
        ..Default::default()
    });
    assert!(matches!(
        e.evaluate("bash", &json!({"command": "ls"}), Path::new("/tmp")),
        PolicyDecision::Deny { .. }
    ));
}

#[test]
fn static_allow_silences_destructive_tool() {
    let e = engine(PolicyConfig {
        allow: vec![ToolRule::tool("write")],
        ..Default::default()
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f.txt"), "x").unwrap();
    assert_eq!(
        e.evaluate(
            "write",
            &json!({"path": "f.txt", "content": "y"}),
            dir.path()
        ),
        PolicyDecision::Allow
    );
}

#[test]
fn args_subset_rule_matches_only_equal_values() {
    let e = engine(PolicyConfig {
        allow: vec![ToolRule {
            tool: "bash".into(),
            args_subset: Some(json!({"command": "echo hi"})),
        }],
        ..Default::default()
    });
    assert_eq!(
        e.evaluate("bash", &json!({"command": "echo hi"}), Path::new("/tmp")),
        PolicyDecision::Allow
    );
    assert!(matches!(
        e.evaluate(
            "bash",
            &json!({"command": "rm -rf build"}),
            Path::new("/tmp")
        ),
        PolicyDecision::Ask { .. }
    ));
}

#[test]
fn session_allowlist_absorbs_exact_signature_only() {
    let e = engine(PolicyConfig::default());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f.txt"), "x").unwrap();
    let input = json!({"path": "f.txt", "content": "y"});
    assert!(matches!(
        e.evaluate("write", &input, dir.path()),
        PolicyDecision::Ask { .. }
    ));
    e.allow_session("write", &input);
    assert_eq!(
        e.evaluate("write", &input, dir.path()),
        PolicyDecision::Allow
    );
    assert!(matches!(
        e.evaluate(
            "write",
            &json!({"path": "f.txt", "content": "z"}),
            dir.path()
        ),
        PolicyDecision::Ask { .. }
    ));
}

#[test]
fn readonly_tools_allow_new_file_write_is_silent_overwrite_asks() {
    let e = engine(PolicyConfig::default());
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        e.evaluate("read", &json!({"path": "a"}), dir.path()),
        PolicyDecision::Allow
    );
    assert_eq!(
        e.evaluate("glob", &json!({"pattern": "*"}), dir.path()),
        PolicyDecision::Allow
    );
    // 新文件静默
    assert_eq!(
        e.evaluate(
            "write",
            &json!({"path": "new.txt", "content": "x"}),
            dir.path()
        ),
        PolicyDecision::Allow
    );
    // 覆盖既有文件 → ask
    std::fs::write(dir.path().join("old.txt"), "x").unwrap();
    assert!(matches!(
        e.evaluate(
            "write",
            &json!({"path": "old.txt", "content": "y"}),
            dir.path()
        ),
        PolicyDecision::Ask { .. }
    ));
    assert!(matches!(
        e.evaluate(
            "edit",
            &json!({"path": "old.txt", "old_string": "x", "new_string": "y"}),
            dir.path()
        ),
        PolicyDecision::Ask { .. }
    ));
}

#[test]
fn unknown_tool_is_conservatively_destructive() {
    let e = engine(PolicyConfig::default());
    assert!(matches!(
        e.evaluate("mystery", &json!({}), Path::new("/tmp")),
        PolicyDecision::Ask { .. }
    ));
}

#[test]
fn mode_asks_maps_four_modes() {
    assert!(mode_asks(SessionMode::Ask));
    assert!(mode_asks(SessionMode::Edit));
    assert!(!mode_asks(SessionMode::Allow));
    assert!(!mode_asks(SessionMode::Auto));
    // 未知模式 fail-closed：问，不静默放行。
    assert!(mode_asks(SessionMode::Unknown("turbo".into())));
}

#[test]
fn gate_category_maps_tools() {
    assert_eq!(gate_category("write"), GateCategory::Edit);
    assert_eq!(gate_category("edit"), GateCategory::Edit);
    assert_eq!(gate_category("bash"), GateCategory::Execute);
    assert_eq!(gate_category("read"), GateCategory::Other);
}

#[test]
fn mode_allows_without_asking_follows_d11() {
    let dir = Path::new("/tmp");
    // ask：破坏面一律问
    let e = engine(PolicyConfig::default());
    e.set_mode(SessionMode::Ask);
    assert!(matches!(
        e.evaluate("bash", &json!({"command": "rm -rf x"}), dir),
        PolicyDecision::Ask { .. }
    ));
    // edit：write/edit 类别放行，bash 仍问
    e.set_mode(SessionMode::Edit);
    assert!(matches!(
        e.evaluate("bash", &json!({"command": "rm -rf x"}), dir),
        PolicyDecision::Ask { .. }
    ));
    assert!(
        e.mode().allows_without_asking(gate_category("write")),
        "edit mode auto-allows the Edit category"
    );
    // allow / auto：全类别不问
    for mode in [SessionMode::Allow, SessionMode::Auto] {
        e.set_mode(mode);
        assert!(e.mode().allows_without_asking(gate_category("bash")));
        assert!(e.mode().allows_without_asking(gate_category("write")));
    }
}

#[test]
fn bash_readonly_heuristic() {
    for ok in [
        "ls -la",
        "cat foo.txt | grep bar",
        "git status && git log --oneline -3",
        "cargo check 2>&1 | head -50",
        "echo hello > /dev/null",
        "cat a 2>&1",
        "pwd; date; whoami",
        "find . -name '*.rs' | wc -l",
        "FOO=1 printenv",
        "sed -n '1,10p' file.txt",
    ] {
        assert!(bash_probably_readonly(ok), "should be readonly: {ok}");
    }
    for bad in [
        "rm -rf build",
        "touch new.txt",
        "echo hi > out.txt",
        "cat a >> b",
        "sed -i 's/a/b/' f.txt",
        "git push origin main",
        "cargo install foo",
        "curl https://example.com",
        "echo $(whoami > /tmp/x)",
        "sudo rm x",
        "dd if=/dev/zero of=/dev/sda",
        "mkdir -p a/b",
        "",
        "$(curl evil)",
        "ls; rm x",
    ] {
        assert!(
            !bash_probably_readonly(bad),
            "should NOT be readonly: {bad}"
        );
    }
}

#[tokio::test]
async fn approver_hub_round_trips_by_request_id() {
    let hub = ApproverHub::new();
    hub.prepare("req-1");
    let req = PermissionRequest {
        request_id: "req-1".into(),
        tool: "bash".into(),
        input: json!({"command": "rm -rf x"}),
        reason: "destructive".into(),
    };
    assert!(hub.answer("req-1", PermissionDecision::AllowOnce));
    assert_eq!(hub.approve(&req).await, Some(PermissionDecision::AllowOnce));
    // 未知 request_id 的投递被拒绝。
    assert!(!hub.answer("nope", PermissionDecision::Deny));
}
