//! Scripted-scenario integration tests for the programmable `fake-acp-agent`
//! mock (openspec/changes/own-sebas-agent, task 6.1).
//!
//! These drive the generic ACP driver (`AcpDriver`) through `SessionManager`
//! against the mock, asserting the `DriverEvent` vocabulary and the mock's
//! JSONL journal for every scenario / trigger word / flag the test suites used
//! to get from the legacy `fake-claude-cli` stub:
//!
//! - `perm` (allow + deny), `parallel` (two in-flight requests, all three
//!   decision combinations)
//! - `drip` (`--delta-gap-ms` chunk count/order), `--slow-ms` dwell
//! - `--scenario empty`, `--scenario thinking`, `refuse`, `crash`
//! - `unreachable` / `--delay-init-ms`
//! - `--advertise-commands`
//! - `session/cancel` (in-flight prompt → Cancelled → session stays usable)
//!
//! Every test is deterministic: the mock is scripted per argv, and waits are
//! driven by events, not fixed sleeps (except the two intentional timing
//! windows below, which assert lower bounds).

use sebas_acp::manager::SessionManager;
use sebas_acp::session::{Decision, DriverCommand, DriverEvent};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn fake_acp() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/debug/fake-acp-agent")
}

/// A manager whose sole registered agent is the generic ACP driver bound to
/// the mock binary with a comfortable startup timeout.
fn acp_manager(startup_timeout: Duration) -> SessionManager {
    let mut agents = std::collections::HashMap::new();
    agents.insert(
        "acp".to_string(),
        sebas_acp::manager::AgentEntry {
            driver: Arc::new(sebas_acp::AcpDriver),
            startup_timeout,
        },
    );
    SessionManager::new("acp".to_string(), agents)
}

/// The mock binary path plus the given extra argv.
fn mock_args(extra: &[&str]) -> Vec<String> {
    let mut args = vec![fake_acp().to_string_lossy().into_owned()];
    args.extend(extra.iter().map(|s| (*s).to_string()));
    args
}

async fn spawn(mgr: &SessionManager, extra: &[&str]) -> String {
    mgr.create_session("acp", mock_args(extra), None, vec![], String::new())
        .await
        .expect("fresh spawn must succeed")
}

/// Send one prompt on an already-established session.
async fn prompt(mgr: &SessionManager, sid: &str, text: &str) {
    mgr.send(
        sid,
        DriverCommand::ContinueSession {
            session_id: sid.to_string(),
            prompt: text.to_string(),
        },
    )
    .await
    .expect("send prompt");
}

async fn reply(mgr: &SessionManager, sid: &str, request_id: &str, decision: Decision) {
    mgr.send(
        sid,
        DriverCommand::PermissionReply {
            session_id: sid.to_string(),
            request_id: request_id.to_string(),
            decision,
        },
    )
    .await
    .expect("permission reply");
}

async fn next_event(mgr: &SessionManager, sid: &str) -> DriverEvent {
    tokio::time::timeout(Duration::from_secs(5), mgr.next_event(sid))
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for an event on {sid}"))
        .unwrap_or_else(|| panic!("event stream closed for {sid}"))
}

fn is_done(evt: &DriverEvent) -> bool {
    matches!(
        evt,
        DriverEvent::Finished { .. } | DriverEvent::Error { terminal: true, .. }
    )
}

/// Drain events until the turn boundary (`Finished` or a terminal `Error`).
async fn collect_until_done(
    mgr: &SessionManager,
    sid: &str,
    mut events: Vec<DriverEvent>,
) -> Vec<DriverEvent> {
    loop {
        let evt = next_event(mgr, sid).await;
        let done = is_done(&evt);
        events.push(evt);
        if done {
            return events;
        }
    }
}

/// Park on the next `PermissionRequest`, returning `(request_id, tool_name,
/// args)`. Events before it are discarded (tests assert the tool result path
/// instead).
async fn wait_permission(mgr: &SessionManager, sid: &str) -> (String, String, serde_json::Value) {
    loop {
        if let DriverEvent::PermissionRequest {
            request_id,
            tool_name,
            args,
            ..
        } = next_event(mgr, sid).await
        {
            return (request_id, tool_name, args);
        }
    }
}

fn text_of(events: &[DriverEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            DriverEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

fn tool_end_results(events: &[DriverEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            DriverEvent::ToolEnd {
                tool_name, result, ..
            } => Some((tool_name.clone(), result.clone())),
            _ => None,
        })
        .collect()
}

fn journal_lines(path: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("journal line must be JSON"))
        .collect()
}

fn journal_methods<'a>(lines: &'a [serde_json::Value], method: &str) -> Vec<&'a serde_json::Value> {
    lines
        .iter()
        .filter(|v| v["method"].as_str() == Some(method))
        .collect()
}

// ---------------------------------------------------------------------------
// perm: one tool call + one permission request (allow → success, deny → error)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn perm_allow_reports_perm_done() {
    let journal_dir = tempfile::tempdir().expect("tempdir for journal");
    let journal = journal_dir.path().join("journal.jsonl");
    let journal_str = journal.to_string_lossy().into_owned();
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--journal", &journal_str]).await;

    prompt(&mgr, &sid, "perm").await;
    let (request_id, tool_name, args) = wait_permission(&mgr, &sid).await;
    assert_eq!(
        request_id, "acp:tc-1",
        "request id is kind-slug + raw tool-call id"
    );
    assert_eq!(tool_name, "Bash");
    assert_eq!(args, serde_json::json!({"command": "rm -rf /"}));

    reply(&mgr, &sid, &request_id, Decision::AllowOnce).await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    assert_eq!(
        tool_end_results(&events),
        vec![("Bash".to_string(), "perm done".to_string())],
        "allow → successful tool result"
    );
    assert!(
        text_of(&events).contains("perm turn finished"),
        "post-loop text must arrive: {events:?}"
    );
    assert!(
        matches!(events.last(), Some(DriverEvent::Finished { .. })),
        "turn ends with Finished: {events:?}"
    );

    let lines = journal_lines(&journal);
    let reqs = journal_methods(&lines, "session/request_permission");
    assert_eq!(
        reqs.len(),
        1,
        "one permission request journaled:\n{lines:#?}"
    );
    assert_eq!(reqs[0]["request_id"].as_str(), Some("tc-1"));
    assert_eq!(reqs[0]["tool_name"].as_str(), Some("Bash"));
    assert_eq!(reqs[0]["args"]["command"].as_str(), Some("rm -rf /"));
    let decisions = journal_methods(&lines, "permission_decision");
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0]["decision"].as_str(), Some("allow"));
    assert_eq!(decisions[0]["option_id"].as_str(), Some("allow"));
    let results = journal_methods(&lines, "tool_result");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["status"].as_str(), Some("completed"));
    assert_eq!(results[0]["text"].as_str(), Some("perm done"));

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn perm_deny_reports_denied_by_fake() {
    let journal_dir = tempfile::tempdir().expect("tempdir for journal");
    let journal = journal_dir.path().join("journal.jsonl");
    let journal_str = journal.to_string_lossy().into_owned();
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--journal", &journal_str]).await;

    prompt(&mgr, &sid, "perm").await;
    let (request_id, _, _) = wait_permission(&mgr, &sid).await;
    reply(&mgr, &sid, &request_id, Decision::Deny).await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    assert_eq!(
        tool_end_results(&events),
        vec![("Bash".to_string(), "denied by fake".to_string())],
        "deny → failed tool result"
    );
    assert!(text_of(&events).contains("perm turn finished"));
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    let lines = journal_lines(&journal);
    let decisions = journal_methods(&lines, "permission_decision");
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0]["decision"].as_str(), Some("deny"));
    assert_eq!(decisions[0]["option_id"].as_str(), Some("deny"));
    let results = journal_methods(&lines, "tool_result");
    assert_eq!(results[0]["status"].as_str(), Some("failed"));
    assert_eq!(results[0]["text"].as_str(), Some("denied by fake"));

    mgr.kill(&sid).await;
}

/// ACP defines `tool_call_id` as unique within the session: a second `perm`
/// turn must park under a fresh request id, or the driver keys both turns'
/// requests the same and the second approval is never decidable.
#[tokio::test]
async fn second_perm_turn_parks_under_a_fresh_request_id() {
    let journal_dir = tempfile::tempdir().expect("tempdir for journal");
    let journal = journal_dir.path().join("journal.jsonl");
    let journal_str = journal.to_string_lossy().into_owned();
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--journal", &journal_str]).await;

    prompt(&mgr, &sid, "perm").await;
    let (first_id, _, _) = wait_permission(&mgr, &sid).await;
    reply(&mgr, &sid, &first_id, Decision::AllowOnce).await;
    collect_until_done(&mgr, &sid, vec![]).await;

    prompt(&mgr, &sid, "perm").await;
    let (second_id, _, _) = wait_permission(&mgr, &sid).await;
    assert_ne!(
        second_id, first_id,
        "the second turn must not reuse the first turn's request id"
    );
    reply(&mgr, &sid, &second_id, Decision::AllowOnce).await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert_eq!(
        tool_end_results(&events),
        vec![("Bash".to_string(), "perm done".to_string())],
        "the second turn is decided on its own request"
    );

    let lines = journal_lines(&journal);
    let reqs = journal_methods(&lines, "session/request_permission");
    assert_eq!(reqs.len(), 2, "both turns journaled a request:\n{lines:#?}");
    assert_ne!(reqs[0]["request_id"], reqs[1]["request_id"]);

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// parallel: two tool calls + two permission requests pending at once
// ---------------------------------------------------------------------------

/// Drive a `parallel` turn: wait for BOTH permission requests (proving they are
/// concurrently in flight), answer each per `decide`, and return the events.
async fn run_parallel_turn(
    mgr: &SessionManager,
    sid: &str,
    prompt_text: &str,
    decide: impl Fn(&str) -> Decision,
) -> (Vec<DriverEvent>, Vec<(String, String)>) {
    prompt(mgr, sid, prompt_text).await;
    let (rid_a, name_a, args_a) = wait_permission(mgr, sid).await;
    let (rid_b, name_b, args_b) = wait_permission(mgr, sid).await;

    // Both requests are on the wire before either is answered.
    assert_ne!(rid_a, rid_b, "two distinct request ids");
    let mut names = vec![name_a.clone(), name_b.clone()];
    names.sort();
    assert_eq!(names, vec!["Bash".to_string(), "Read".to_string()]);
    let args_by_name: std::collections::HashMap<_, _> =
        [(name_a.clone(), args_a), (name_b.clone(), args_b)]
            .into_iter()
            .collect();
    assert_eq!(
        args_by_name["Bash"],
        serde_json::json!({"command": "echo first"})
    );
    assert_eq!(
        args_by_name["Read"],
        serde_json::json!({"file_path": "/tmp/fake-parallel.txt"})
    );

    reply(mgr, sid, &rid_a, decide(&name_a)).await;
    reply(mgr, sid, &rid_b, decide(&name_b)).await;
    let events = collect_until_done(mgr, sid, vec![]).await;
    let results = tool_end_results(&events);
    (events, results)
}

#[tokio::test]
async fn parallel_both_pending_allow_allow() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    let (events, results) =
        run_parallel_turn(&mgr, &sid, "parallel", |_| Decision::AllowOnce).await;
    assert_eq!(
        results,
        vec![
            ("Bash".to_string(), "Bash ok".to_string()),
            ("Read".to_string(), "Read ok".to_string()),
        ]
    );
    assert!(text_of(&events).contains("parallel tools finished"));
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn parallel_per_request_decisions_allow_deny() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    let (events, results) = run_parallel_turn(&mgr, &sid, "parallel", |name| {
        if name == "Bash" {
            Decision::AllowOnce
        } else {
            Decision::Deny
        }
    })
    .await;
    assert_eq!(
        results,
        vec![
            ("Bash".to_string(), "Bash ok".to_string()),
            ("Read".to_string(), "denied by fake".to_string()),
        ],
        "each tool follows its own decision"
    );
    assert!(text_of(&events).contains("parallel tools finished"));
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn parallel_deny_deny() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    let (events, results) = run_parallel_turn(&mgr, &sid, "parallel", |_| Decision::Deny).await;
    assert_eq!(
        results,
        vec![
            ("Bash".to_string(), "denied by fake".to_string()),
            ("Read".to_string(), "denied by fake".to_string()),
        ]
    );
    assert!(text_of(&events).contains("parallel tools finished"));
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// drip: one agent_message_chunk per segment, `--delta-gap-ms` apart
// ---------------------------------------------------------------------------

#[tokio::test]
async fn drip_emits_three_ordered_chunks() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--delta-gap-ms", "80"]).await;

    prompt(&mgr, &sid, "drip").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    let deltas: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            DriverEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas,
        vec!["drip0 ", "drip1 ", "drip2 "],
        "three chunks in order, each its own frame"
    );
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// --slow-ms: content frames land first, then the turn dwells before EndTurn
// ---------------------------------------------------------------------------

#[tokio::test]
async fn slow_ms_dwells_after_content_before_finishing() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--slow-ms", "300"]).await;

    let started = Instant::now();
    prompt(&mgr, &sid, "hi").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    let elapsed = started.elapsed();

    assert!(
        text_of(&events).contains("echo:"),
        "content frame precedes the dwell: {events:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(250),
        "turn must dwell ~--slow-ms before finishing (elapsed {elapsed:?})"
    );
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// reply-shape scenarios: empty / thinking / refuse
// ---------------------------------------------------------------------------

#[tokio::test]
async fn empty_scenario_emits_no_content_and_finishes() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--scenario", "empty"]).await;

    prompt(&mgr, &sid, "hi").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    assert!(
        !events.iter().any(|e| matches!(
            e,
            DriverEvent::TextDelta { .. } | DriverEvent::ThinkingDelta { .. }
        )),
        "empty turn carries zero content blocks: {events:?}"
    );
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn thinking_scenario_alternates_thought_and_text() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--scenario", "thinking"]).await;

    prompt(&mgr, &sid, "hi").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    let seq: Vec<(&str, &str)> = events
        .iter()
        .filter_map(|e| match e {
            DriverEvent::ThinkingDelta { delta, .. } => Some(("thought", delta.as_str())),
            DriverEvent::TextDelta { delta, .. } => Some(("text", delta.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        seq,
        vec![
            ("thought", "hmm"),
            ("text", "thought out loud"),
            ("thought", "hmm again"),
            ("text", "and the answer"),
        ]
    );
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn refuse_answers_with_refusal_stop_reason() {
    let journal_dir = tempfile::tempdir().expect("tempdir for journal");
    let journal = journal_dir.path().join("journal.jsonl");
    let journal_str = journal.to_string_lossy().into_owned();
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--journal", &journal_str]).await;

    prompt(&mgr, &sid, "refuse").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    // `StopReason::Refusal` is an Ok response: the driver reports a clean turn
    // boundary (Finished), not an error, and carries no content.
    assert!(
        matches!(events.last(), Some(DriverEvent::Finished { .. })),
        "refusal is a clean turn boundary: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DriverEvent::TextDelta { .. } | DriverEvent::Error { .. })),
        "refusal emits no content and no error: {events:?}"
    );

    let lines = journal_lines(&journal);
    let prompts = journal_methods(&lines, "session/prompt");
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["prompt"].as_str(), Some("refuse"));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// crash: content frame then child dies mid-turn → one terminal Error
// ---------------------------------------------------------------------------

#[tokio::test]
async fn crash_surfaces_terminal_error_after_last_frame() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    prompt(&mgr, &sid, "crash").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    assert!(
        text_of(&events).contains("boom"),
        "the frame emitted before the crash must be visible: {events:?}"
    );
    assert!(
        matches!(
            events.last(),
            Some(DriverEvent::Error { terminal: true, .. })
        ),
        "a mid-turn child exit is a terminal error: {events:?}"
    );

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// reachability: `unreachable` fails to spawn; `--delay-init-ms` slows the
// handshake but still succeeds
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unreachable_agent_fails_to_spawn() {
    let mgr = acp_manager(Duration::from_secs(5));
    let err = mgr
        .create_session(
            "acp",
            mock_args(&["--scenario", "unreachable"]),
            None,
            vec![],
            String::new(),
        )
        .await
        .expect_err("an agent that exits before initialize must not yield a session");
    assert!(
        !err.to_string().is_empty(),
        "spawn failure must be surfaced: {err}"
    );
}

#[tokio::test]
async fn delay_init_ms_slows_but_still_completes_handshake() {
    let mgr = acp_manager(Duration::from_secs(10));
    let started = Instant::now();
    let sid = spawn(&mgr, &["--delay-init-ms", "250"]).await;
    assert!(
        started.elapsed() >= Duration::from_millis(200),
        "initialize must not answer before --delay-init-ms (elapsed {:?})",
        started.elapsed()
    );
    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// --advertise-commands: shorthand for `--commands "goal,compact"`
// ---------------------------------------------------------------------------

#[tokio::test]
async fn advertise_commands_shorthand_publishes_command_table() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--advertise-commands"]).await;

    let evt = next_event(&mgr, &sid).await;
    match evt {
        DriverEvent::AvailableCommands { commands, .. } => {
            let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(names, vec!["goal", "compact"]);
        }
        other => panic!("expected AvailableCommands after session/new, got {other:?}"),
    }

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// session/cancel: an in-flight prompt stops, answers Cancelled, and the
// session still accepts a following prompt
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cancel_stops_in_flight_turn_and_keeps_session_usable() {
    let journal_dir = tempfile::tempdir().expect("tempdir for journal");
    let journal = journal_dir.path().join("journal.jsonl");
    let journal_str = journal.to_string_lossy().into_owned();
    let mgr = acp_manager(Duration::from_secs(10));
    // A long dwell makes "still running" unambiguous: without a working
    // cancel the turn would take the full 2s to finish.
    let sid = spawn(&mgr, &["--slow-ms", "2000", "--journal", &journal_str]).await;

    // First prompt: emits the echo chunk, then dwells.
    let started = Instant::now();
    prompt(&mgr, &sid, "hi").await;
    let mut saw_text = false;
    while !saw_text {
        if let DriverEvent::TextDelta { delta, .. } = next_event(&mgr, &sid).await {
            saw_text = delta.contains("echo:");
        }
    }

    // Cancel the in-flight turn.
    mgr.send(
        &sid,
        DriverCommand::Cancel {
            session_id: sid.clone(),
        },
    )
    .await
    .expect("send cancel");

    // The cancelled prompt is answered with `StopReason::Cancelled` → a
    // Finished boundary, well before the 2s dwell would elapse.
    let mut finished = false;
    for _ in 0..20 {
        if matches!(next_event(&mgr, &sid).await, DriverEvent::Finished { .. }) {
            finished = true;
            break;
        }
    }
    assert!(finished, "cancel must finish the in-flight turn");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "cancel must not wait out --slow-ms (elapsed {:?})",
        started.elapsed()
    );

    // The mock journaled the cancel notification.
    let lines = journal_lines(&journal);
    let cancels = journal_methods(&lines, "session/cancel");
    assert_eq!(cancels.len(), 1, "cancel is journaled:\n{lines:#?}");

    // The session is still usable: a following prompt completes normally.
    prompt(&mgr, &sid, "refuse").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert!(
        matches!(events.last(), Some(DriverEvent::Finished { .. })),
        "a prompt after cancel must run to completion: {events:?}"
    );

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// token matching: contains-style phrasings fire the trigger, look-alikes do not
// ---------------------------------------------------------------------------

#[tokio::test]
async fn token_matching_parallel_please_fires_parallel() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    // `parallel please` contains the `parallel` token → the parallel script.
    let (events, results) =
        run_parallel_turn(&mgr, &sid, "parallel please", |_| Decision::AllowOnce).await;
    assert_eq!(
        results,
        vec![
            ("Bash".to_string(), "Bash ok".to_string()),
            ("Read".to_string(), "Read ok".to_string()),
        ]
    );
    assert!(text_of(&events).contains("parallel tools finished"));

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn token_matching_negative_phrasings_fall_through_to_the_default() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    // `check permissions` / `permanent` / `streaming` contain no trigger token
    // (a substring or prefix must not fire) → the default echo reply.
    for phrase in ["check permissions", "permanent", "streaming"] {
        prompt(&mgr, &sid, phrase).await;
        let events = collect_until_done(&mgr, &sid, vec![]).await;
        assert!(
            text_of(&events).contains("echo:"),
            "{phrase:?} must fall through to the default reply: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, DriverEvent::PermissionRequest { .. })),
            "{phrase:?} must not fire the perm script: {events:?}"
        );
        assert!(
            !text_of(&events).contains("chunk0 "),
            "{phrase:?} must not fire the stream script: {events:?}"
        );
    }

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn token_matching_crash_mid_turn_fires_crash() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    // fake-claude's `text.contains("crash")` → token `crash` in `crash mid-turn`.
    prompt(&mgr, &sid, "crash mid-turn").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert!(text_of(&events).contains("boom"));
    assert!(matches!(
        events.last(),
        Some(DriverEvent::Error { terminal: true, .. })
    ));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// stream: five frames, 250ms apart, then the turn result
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stream_emits_five_chunks_then_pauses() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    // `stream me` contains the `stream` token.
    let started = Instant::now();
    prompt(&mgr, &sid, "stream me").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    let elapsed = started.elapsed();

    let deltas: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            DriverEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas,
        vec!["chunk0 ", "chunk1 ", "chunk2 ", "chunk3 ", "chunk4 "],
        "five chunks in order, each its own frame"
    );
    assert!(
        elapsed >= Duration::from_millis(1000),
        "5 × 250ms inter-frame pause must elapse before the result (elapsed {elapsed:?})"
    );
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// flood: 1200 back-to-back chunks (≥1000-entry transcript)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn flood_emits_1200_chunks() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    prompt(&mgr, &sid, "flood").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    let deltas: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            DriverEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas.len(), 1200, "flood emits exactly 1200 chunks");
    assert_eq!(deltas.first().copied(), Some("f0 "));
    assert_eq!(deltas.last().copied(), Some("f1199 "));
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// table: one deterministic rich-markdown frame
// ---------------------------------------------------------------------------

#[tokio::test]
async fn table_emits_one_rich_markdown_frame() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    prompt(&mgr, &sid, "table").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;

    let deltas: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            DriverEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas.len(), 1, "table is ONE frame: {deltas:?}");
    let md = deltas[0];
    assert!(md.contains("| c001 |"), "wide GFM table header: {md:?}");
    assert!(
        md.contains(&"x".repeat(220)),
        "220-char no-space code line must be present"
    );
    assert!(
        md.contains("中文连续长句"),
        "no-space CJK run must be present"
    );
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// hang / stall: silence, and cancel still ends the turn
// ---------------------------------------------------------------------------

/// Assert no event arrives on `sid` within `window` (a silent hang/stall).
async fn expect_silent(mgr: &SessionManager, sid: &str, window: Duration) {
    let got = tokio::time::timeout(window, mgr.next_event(sid)).await;
    assert!(
        got.is_err(),
        "expected silence for {window:?}, but an event arrived"
    );
}

#[tokio::test]
async fn hang_never_answers_until_cancelled() {
    let journal_dir = tempfile::tempdir().expect("tempdir for journal");
    let journal = journal_dir.path().join("journal.jsonl");
    let journal_str = journal.to_string_lossy().into_owned();
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--journal", &journal_str]).await;

    prompt(&mgr, &sid, "hang").await;
    // No content frames and no turn boundary: the prompt stays in flight.
    expect_silent(&mgr, &sid, Duration::from_millis(300)).await;

    // A cancel still ends it (StopReason::Cancelled → Finished).
    mgr.send(
        &sid,
        DriverCommand::Cancel {
            session_id: sid.clone(),
        },
    )
    .await
    .expect("send cancel");
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert!(
        matches!(events.last(), Some(DriverEvent::Finished { .. })),
        "cancel must end a hanging turn: {events:?}"
    );

    let lines = journal_lines(&journal);
    assert_eq!(journal_methods(&lines, "session/cancel").len(), 1);

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn stall_emits_one_frame_then_silence_until_cancelled() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    prompt(&mgr, &sid, "stall").await;
    // First frame: the turn is alive and working.
    match next_event(&mgr, &sid).await {
        DriverEvent::TextDelta { delta, .. } => assert_eq!(delta, "stalling..."),
        other => panic!("expected the `stalling...` frame, got {other:?}"),
    }
    // Then silence: no further frames, no prompt response.
    expect_silent(&mgr, &sid, Duration::from_millis(300)).await;

    // Cancel still ends the stalled turn.
    mgr.send(
        &sid,
        DriverCommand::Cancel {
            session_id: sid.clone(),
        },
    )
    .await
    .expect("send cancel");
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert!(
        matches!(events.last(), Some(DriverEvent::Finished { .. })),
        "cancel must end a stalled turn: {events:?}"
    );

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// refuse stays non-terminal: the session survives and answers the next prompt
// ---------------------------------------------------------------------------

#[tokio::test]
async fn refuse_is_non_terminal_and_session_survives() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    prompt(&mgr, &sid, "refuse").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert!(
        matches!(events.last(), Some(DriverEvent::Finished { .. })),
        "refusal is a clean turn boundary: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DriverEvent::Error { .. })),
        "refusal must not surface an error: {events:?}"
    );

    // The session still works: a following prompt completes normally.
    prompt(&mgr, &sid, "hello").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert!(
        text_of(&events).contains("echo:"),
        "a prompt after refusal must run: {events:?}"
    );
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// slow scenario + --delay-ms: silent, then reply
// ---------------------------------------------------------------------------

#[tokio::test]
async fn slow_scenario_delays_then_replies() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--scenario", "slow", "--delay-ms", "200"]).await;

    let started = Instant::now();
    prompt(&mgr, &sid, "take your time").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    let elapsed = started.elapsed();

    assert!(
        text_of(&events).contains("slow reply"),
        "slow scenario replies after the delay: {events:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(150),
        "the slow scenario must stay silent for --delay-ms (elapsed {elapsed:?})"
    );
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// tool-loop scenario: gated tool call → result → post-loop text
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tool_loop_scenario_runs_gated_tool() {
    let journal_dir = tempfile::tempdir().expect("tempdir for journal");
    let journal = journal_dir.path().join("journal.jsonl");
    let journal_str = journal.to_string_lossy().into_owned();
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(
        &mgr,
        &["--scenario", "tool-loop", "--journal", &journal_str],
    )
    .await;

    // `run the loop` contains no trigger token → the tool-loop scenario.
    prompt(&mgr, &sid, "run the loop").await;
    let (request_id, tool_name, args) = wait_permission(&mgr, &sid).await;
    assert_eq!(request_id, "acp:toolu_loop-1");
    assert_eq!(tool_name, "Bash");
    assert_eq!(args, serde_json::json!({"command": "echo loop"}));

    reply(&mgr, &sid, &request_id, Decision::AllowOnce).await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert_eq!(
        tool_end_results(&events),
        vec![("Bash".to_string(), "loop done".to_string())]
    );
    assert!(text_of(&events).contains("tool loop finished"));
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    let lines = journal_lines(&journal);
    let results = journal_methods(&lines, "tool_result");
    assert_eq!(results[0]["tool_call_id"].as_str(), Some("toolu_loop-1"));
    assert_eq!(results[0]["text"].as_str(), Some("loop done"));

    mgr.kill(&sid).await;
}

// ---------------------------------------------------------------------------
// --default-reply: the default turn answers with a fixed text instead of echo
// ---------------------------------------------------------------------------

#[tokio::test]
async fn default_reply_flag_replaces_the_echo_text() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--default-reply", "hello world"]).await;

    prompt(&mgr, &sid, "hi").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert_eq!(text_of(&events), "hello world");
    assert!(matches!(events.last(), Some(DriverEvent::Finished { .. })));

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn unset_default_reply_still_echoes_the_session_id() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &[]).await;

    prompt(&mgr, &sid, "hi").await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    let text = text_of(&events);
    assert!(
        text.starts_with("echo:") && text.len() > "echo:".len(),
        "unset flag keeps echoing the ACP session id: {text}"
    );

    mgr.kill(&sid).await;
}

#[tokio::test]
async fn default_reply_does_not_override_trigger_scripts() {
    let mgr = acp_manager(Duration::from_secs(10));
    let sid = spawn(&mgr, &["--default-reply", "hello world"]).await;

    prompt(&mgr, &sid, "perm").await;
    let (request_id, _, _) = wait_permission(&mgr, &sid).await;
    reply(&mgr, &sid, &request_id, Decision::AllowOnce).await;
    let events = collect_until_done(&mgr, &sid, vec![]).await;
    assert!(
        text_of(&events).contains("perm turn finished"),
        "trigger script keeps its own post-loop text: {events:?}"
    );
    assert!(!text_of(&events).contains("hello world"));

    mgr.kill(&sid).await;
}
