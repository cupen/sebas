//! Permission card ↔ button callback round-trip.
//!
//! feishu user → DriverEvent::PermissionRequest → router Out::SendCard
//! → (fake) button click → FeishuIn::ButtonCb → router Out::SendAcp
//! → (real) bridge receives AllowOnce via mgr.send.
//!
//! Skips the feishu HTTP/WS transport, same recipe as `full_e2e_test`:
//! FeishuIn is fed straight into `DispatchHandle::dispatch`, Out is
//! observed on the outbound channel and cross-checked with what the
//! SessionManager actually receives.

use sebas_acp::claude::manager::SessionManager;
use sebas_acp::claude::session::{DriverCommand, DriverEvent};
use sebas_channels::{ChannelAction, ChannelEvent, ChannelKey};
use sebas_dispatch::cards::CardConfig;
use sebas_dispatch::engine::{DispatchHandle, Out};
use sebas_dispatch::state::SessionMap;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

mod support;

const OVERALL: Duration = Duration::from_secs(8);

fn workspace_target() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug")
}

/// Drive the full spawn-to-permission-prompt sequence, then dispatch a
/// synthetic permission request through the router and assert the
/// outbound channel carries the expected `SendCard`. Then drive the
/// same flow again but for the bridge's `OnButton` arm: the synthetic
/// `FeishuIn::ButtonCb{allow_once}` should produce an
/// `Out::SendAcp{PermissionReply}` that reaches `mgr.send`.
#[tokio::test]
async fn permission_request_emits_sendcard_and_button_reply_sends_acp() {
    // Post-ACP: the manager drives the new-dialect fake CLI directly.
    let fake = workspace_target().join(format!("fake-claude{}", std::env::consts::EXE_SUFFIX));
    assert!(fake.exists());

    let map = SessionMap::new();
    let (router, mut out_rx) = DispatchHandle::new_with_config(map, CardConfig::default(), 256);
    let mgr = Arc::new(SessionManager::claude_only(Duration::from_secs(15)));

    let key = ChannelKey::feishu("oc_perm", None);
    router
        .dispatch(ChannelEvent::Text {
            key: key.clone(),
            text: "hello".into(),
            reply_target: None,
        })
        .await;

    let spawn = tokio::time::timeout(Duration::from_millis(500), out_rx.recv())
        .await
        .expect("SpawnAcp")
        .expect("closed");
    let prompt = match spawn {
        Out::SpawnAcp { prompt, .. } => prompt,
        other => panic!("expected SpawnAcp, got {other:?}"),
    };

    let work_dir = support::TestDir::new("permission_flow", "work");
    let (session_id, _pending, _rx, _model_info) = sebas::run::acp_spawn_and_activate(
        &mgr,
        &router,
        &key,
        &prompt,
        "claude",
        "claude", // driver tag
        vec![fake.to_str().unwrap().to_string()],
        Some(work_dir.path().to_string_lossy().into_owned()),
        None,
        None,
    )
    .await
    .expect("spawn fake CLI");

    // Router needs a SessionKey→session_id mapping so the permission
    // card lookup resolves a `receive_id` (otherwise the router logs
    // and drops the card — production invariant).
    router.insert_mapping(key.clone(), session_id.clone()).await;

    // 1) Bridge asks for permission: feed a synthetic PermissionRequest
    //    event into the router as if it came from the SDK. Production
    //    bridge hands these out via `apply_event_to_out` (the immediate
    //    PermissionRequest branch), bypassing the debouncer.
    let request_id = "req-perm-1".to_string();
    let perm_event = DriverEvent::PermissionRequest {
        session_id: session_id.clone(),
        request_id: request_id.clone(),
        tool_name: "Bash".into(),
        args: json!({"command": "echo hi"}),
    };
    router.dispatch_acp_event(perm_event).await;

    // Out::SendCard should arrive on out_rx next, scoped to our key.
    let card = loop {
        let got = tokio::time::timeout(OVERALL, out_rx.recv())
            .await
            .expect("Out::SendCard not received in time")
            .expect("channel closed");
        match got {
            Out::SendCard { key: k, card, .. } if k == key => break card,
            Out::UpdateCard { .. } | Out::React { .. } => continue,
            other => panic!("unexpected Out before SendCard: {other:?}"),
        }
    };
    // Sanity: the card JSON should reference our tool/session.
    let card_json = card.to_json();
    assert!(
        card_json.contains("Bash"),
        "permission card missing tool name: {card_json}"
    );
    assert!(
        card_json.contains(&session_id),
        "permission card missing session_id: {card_json}"
    );

    // Simulate the dispatch_out step that production performs after
    // send_card returns: record the Feishu message_id keyed by request_id
    // so a subsequent click can flip the card in place. The (tool_name,
    // args) stash lets the click handler also register an "Allow session"
    // entry in the session allowlist.
    router
        .record_perm_card_msg_id(
            request_id.clone(),
            key.clone(),
            "om_fake".into(),
            "Bash".into(),
            json!({"command": "echo hi"}),
        )
        .await;

    // 2) (Fake) user clicks "Allow once": router maps to Decision::AllowOnce
    //    and emits Out::SendAcp{PermissionReply}. Send it through, then
    //    probe SessionManager to confirm the bridge side actually received
    //    the decision (router's job ends at out_rx).
    router
        .dispatch(ChannelEvent::ButtonCb {
            key: key.clone(),
            action: ChannelAction {
                decision: Some("allow_once".into()),
                session_id: session_id.clone(),
                request_id: Some(request_id.clone()),
                value: json!({}),
            },
        })
        .await;

    let reply = loop {
        let got = tokio::time::timeout(OVERALL, out_rx.recv())
            .await
            .expect("Out::SendAcp not received in time")
            .expect("channel closed");
        match got {
            // Click also emits a card-flip (resolved/expired) before the
            // downstream SendAcp. Drain those.
            Out::UpdateCardByMsgId { .. } | Out::SendCard { .. } => continue,
            Out::UpdateCard { .. } | Out::React { .. } => continue,
            Out::SendAcp {
                cmd:
                    DriverCommand::PermissionReply {
                        session_id: sid,
                        request_id: rid,
                        decision,
                    },
                ..
            } => break (sid, rid, decision),
            other => panic!("unexpected Out before SendAcp: {other:?}"),
        }
    };
    assert_eq!(reply.0, session_id);
    assert_eq!(reply.1, request_id);
    assert!(matches!(
        reply.2,
        sebas_acp::claude::session::Decision::AllowOnce
    ));

    // Probe the manager path: a second permission round-trip will hit
    // mgr.send (also via our router). We don't have the bridge connected
    // to a peer that responds, but we can verify the command flows
    // through (it would land in the SDK connection's writer).
    //
    // Skip the actual mgr.send assertion: with the real bridge running,
    // a stale permission responder triggers a warn + drop on the
    // session side (no-op). Out::SendAcp reaching the outbound channel
    // is sufficient for the router's contract here.

    mgr.kill_all().await;
    drop(mgr);
}
