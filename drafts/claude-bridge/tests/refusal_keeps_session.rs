//! sebas-9pz ⑤ regression: a refusal (agent declining the request) must NOT
//! tear the session down. The process is healthy — the next prompt must
//! still be answered. Before the fix, any `Result{is_error:true}` became a
//! terminal error and killed the session.

use sebas_acp::claude::manager::SessionManager;
use sebas_acp::claude::session::{DriverCommand, DriverEvent};
use std::path::PathBuf;
use std::time::Duration;

fn fake() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/debug/fake-claude-cli")
}

async fn drain_until<F: Fn(&DriverEvent) -> bool>(
    mgr: &SessionManager,
    id: &str,
    pred: F,
) -> DriverEvent {
    for _ in 0..10 {
        let evt = tokio::time::timeout(Duration::from_secs(3), mgr.next_event(id))
            .await
            .expect("event timeout")
            .expect("stream open");
        if pred(&evt) {
            return evt;
        }
    }
    panic!("no matching event within 10 reads");
}

#[tokio::test]
async fn refusal_is_non_terminal_and_session_survives() {
    let mgr = SessionManager::claude_only(Duration::from_secs(30));
    let id = mgr
        .create_claude_session(fake().to_str().unwrap(), vec![], None, vec![], "".into())
        .await
        .expect("spawn");

    // First turn: the agent refuses. Expect a NON-terminal error.
    mgr.send(
        &id,
        DriverCommand::CreateSession {
            session_id: id.clone(),
            prompt: "refuse".into(),
        },
    )
    .await
    .expect("refusal prompt");
    let evt = drain_until(&mgr, &id, |e| matches!(e, DriverEvent::Error { .. })).await;
    match evt {
        DriverEvent::Error {
            terminal, message, ..
        } => {
            assert!(
                !terminal,
                "refusal must be non-terminal (session survives), got: {message}"
            );
            assert!(
                message.contains("refusal") || message.contains("refused"),
                "expected refusal text, got: {message}"
            );
        }
        other => panic!("expected Error, got {other:?}"),
    }

    // The session must still be usable: a second prompt gets answered.
    mgr.send(
        &id,
        DriverCommand::ContinueSession {
            session_id: id.clone(),
            prompt: "again".into(),
        },
    )
    .await
    .expect("follow-up prompt");
    let evt = drain_until(&mgr, &id, |e| matches!(e, DriverEvent::Finished { .. })).await;
    assert!(
        matches!(evt, DriverEvent::Finished { .. }),
        "session survived the refusal"
    );
}
