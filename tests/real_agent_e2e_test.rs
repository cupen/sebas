//! Real-agent e2e (`invoke testsuite-real-agents`): one first-message
//! round-trip journey against a REAL ACP agent CLI — 项目管理 (project
//! registration), 会话管理 (session spawn/close) and agent 通信 (the first
//! message completes with a real model reply).
//!
//! Opt-in only (`#[ignore]`, run with `--test-threads=1`): every turn costs
//! REAL tokens and takes 10–120 s of wall clock. Run via
//! `cargo test --test real_agent_e2e_test -- --ignored --test-threads=1`
//! or `invoke testsuite-real-agents`.
//!
//! Which agent: `SEBAS_REAL_AGENT_ARGV` (JSON string array, e.g.
//! `["opencode","acp"]`) overrides the default `["opencode","acp"]`; the argv
//! is registered in the sandbox config as `[acp.agents.real]` with
//! `driver = "acp"`. The CLI must be installed and logged in with its own
//! auth; when it cannot be spawned the journey prints one 「未验证」 line and
//! returns — an unverified leg, never a fake green.
//!
//! Isolation: the shared process-level `Sandbox` (tests/support/mod.rs) pins
//! every sebas-owned location (config, settings.db / projects.db, media,
//! skills, workspace root, probed free port ≠ 9797), so the operator's real
//! instance is never touched. One deliberate deviation from the AGENTS.md
//! sandbox rule: `HOME` is re-pointed at the operator's real home via
//! `start_extra`, because the agent CLI resolves its own credentials there
//! (authorized for this operator-run suite only). sebas's own paths stay in
//! the sandbox because `SEBAS_HOME` and the config's `[media]` /
//! `[workspace]` / `[skills]` keys are pinned explicitly.
//!
//! Transcript: the sentinel `SEBAS_E2E_OK` is part of the prompt, so the wait
//! joins **content** entries only (`kind == "content"`) — a prompt echo must
//! never count as the model's reply.

use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

mod support;

use support::{Sandbox, forward_slash, http_client, post_json};

/// First prompt sent to the real agent: forces a reply that is trivially
/// attributable (the verbatim sentinel) without asserting model wording.
const PROMPT: &str = "用一句话介绍你自己，然后原样输出:SEBAS_E2E_OK";
const SENTINEL: &str = "SEBAS_E2E_OK";
/// Agent id the real CLI is registered under (`[acp.agents.real]`).
const AGENT_ID: &str = "real";

/// Real LLM latency budget for the first turn (10–120 s typical).
const TURN_BUDGET: Duration = Duration::from_secs(240);
/// Grace window for the DONE phase after the reply text has landed.
const DONE_GRACE: Duration = Duration::from_secs(30);
/// Poll cadence for real-LLM waits (2 s — no rapid-fire retries).
const POLL: Duration = Duration::from_secs(2);

/// The real agent's argv: `SEBAS_REAL_AGENT_ARGV` (JSON string array) wins,
/// default is opencode's native ACP server.
fn real_agent_argv() -> Vec<String> {
    match std::env::var("SEBAS_REAL_AGENT_ARGV") {
        Ok(raw) if !raw.trim().is_empty() => {
            let argv: Vec<String> = serde_json::from_str(&raw).unwrap_or_else(|e| {
                panic!(
                    "SEBAS_REAL_AGENT_ARGV 必须是 JSON 字符串数组（如 [\"opencode\",\"acp\"]）: {e}"
                )
            });
            assert!(!argv.is_empty(), "SEBAS_REAL_AGENT_ARGV 不能是空数组");
            argv
        }
        _ => vec!["opencode".to_string(), "acp".to_string()],
    }
}

/// True when `bin` can be spawned at all (installed + executable). The exit
/// code is ignored: some CLIs reject `--version` while still being usable.
fn cli_installed(bin: &str) -> bool {
    std::process::Command::new(bin)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

/// Replace the sandbox's stub `[acp.agents.claude]` section with the real
/// agent's `[acp.agents.real]` section. Real CLIs get a long startup budget
/// and no idle kill: a thinking agent can stay silent for minutes.
fn write_real_agent_config(sb: &Sandbox, argv: &[String]) {
    let config = std::fs::read_to_string(&sb.config_path)
        .unwrap_or_else(|e| panic!("read config {}: {e}", sb.config_path.display()));
    let start = config
        .find("[acp.agents.claude]")
        .expect("sandbox config must carry the stub agent section");
    let end = start
        + config[start..]
            .find("\n\n")
            .expect("stub agent section must be followed by a blank line");
    // JSON string escaping is a subset of TOML basic-string escaping.
    let command = argv
        .iter()
        .map(|arg| serde_json::to_string(arg).expect("argv element is a string"))
        .collect::<Vec<_>>()
        .join(", ");
    let section = format!(
        "[acp.agents.{AGENT_ID}]\ndriver = \"acp\"\ncommand = [{command}]\n\
         startup_timeout_secs = 120\nidle_kill_secs = 900"
    );
    std::fs::write(
        &sb.config_path,
        format!("{}{section}{}", &config[..start], &config[end..]),
    )
    .unwrap_or_else(|e| panic!("write config {}: {e}", sb.config_path.display()));
}

async fn get_detail(cli: &reqwest::Client, sb: &Sandbox, key: &str) -> Option<serde_json::Value> {
    cli.get(format!("{}/api/sessions/{key}", sb.webui_url()))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()
}

/// Agent-produced transcript text: `kind == "content"` entries only (the
/// prompt carries the sentinel too — see the file header).
fn transcript_of(detail: &serde_json::Value) -> String {
    detail["entries"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| entry["kind"].as_str() == Some("content"))
                .filter_map(|entry| entry["content"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

fn status_slug(detail: &serde_json::Value) -> &str {
    detail["status_slug"].as_str().unwrap_or_default()
}

/// Poll the session transcript (2 s cadence) until the agent reply carries
/// the sentinel; aborts early when the turn honestly failed.
async fn wait_first_reply(cli: &reqwest::Client, sb: &Sandbox, key: &str) -> String {
    let deadline = Instant::now() + TURN_BUDGET;
    loop {
        if let Some(detail) = get_detail(cli, sb, key).await {
            let transcript = transcript_of(&detail);
            if transcript.contains(SENTINEL) {
                return transcript;
            }
            if status_slug(&detail) == "failed" {
                panic!(
                    "real-agent turn FAILED; transcript so far: {transcript:?} (log at {})",
                    sb.core_log.display()
                );
            }
        }
        assert!(
            Instant::now() < deadline,
            "timeout waiting for the real model reply ({SENTINEL}); log at {}",
            sb.core_log.display()
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Wait (2 s cadence, bounded) for the turn to reach the DONE phase.
async fn wait_done(cli: &reqwest::Client, sb: &Sandbox, key: &str, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    loop {
        if let Some(detail) = get_detail(cli, sb, key).await
            && status_slug(&detail) == "done"
        {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// 项目管理 → 会话管理 + agent 通信 → 会话管理 (close), against one real
/// ACP CLI.
async fn first_message_roundtrip(argv: &[String]) {
    let sb = Sandbox::new("real_agent_e2e", "agent");
    write_real_agent_config(&sb, argv);
    let cli = http_client();
    // HOME → the operator's real home (file header); every sebas-owned path
    // stays pinned by SEBAS_HOME + the config keys.
    let real_home = std::env::var("HOME").expect("HOME must be set for the real-agent suite");
    let mut core = sb.start_extra(&[("HOME", real_home.as_str())]).await;

    // 项目管理: register a sandbox subdir as a project; assert it lists back.
    let project_dir = sb.path.join("work");
    let canonical = std::fs::canonicalize(&project_dir).expect("canonicalize project dir");
    let project_path = forward_slash(&canonical);
    let (status, body) = post_json(
        &cli,
        &format!("{}/api/projects", sb.webui_url()),
        serde_json::json!({ "path": project_path }),
    )
    .await
    .expect("register project");
    assert_eq!(status, 201, "register project: {body}");
    let project_id = body["id"].as_str().expect("project id").to_string();
    let projects = cli
        .get(format!("{}/api/projects", sb.webui_url()))
        .send()
        .await
        .expect("list projects")
        .json::<serde_json::Value>()
        .await
        .expect("projects json");
    assert!(
        projects.to_string().contains(&project_path),
        "registered project must list back: {projects}"
    );

    // 会话管理 + agent 通信: first prompt → real agent → real model reply.
    let (status, resp) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({
            "project_id": project_id,
            "agent": AGENT_ID,
            "prompt": PROMPT,
        }),
    )
    .await
    .expect("create session");
    assert_eq!(status, 201, "create session: {resp}");
    let key = resp["key"].as_str().expect("session key").to_string();
    assert!(!key.is_empty());

    let started = Instant::now();
    let transcript = wait_first_reply(&cli, &sb, &key).await;
    eprintln!(
        "[real-agent] {AGENT_ID}: first model reply landed after {:?} (transcript {} chars)",
        started.elapsed(),
        transcript.len()
    );

    // Turn completion: Done is part of the same-vocabulary contract.
    if !wait_done(&cli, &sb, &key, DONE_GRACE).await {
        panic!(
            "{AGENT_ID}: turn never reached Done within {DONE_GRACE:?} after the reply; \
             transcript: {transcript:?}"
        );
    }
    eprintln!("[real-agent] {AGENT_ID}: turn reached Done");

    // 会话管理: close; assert accepted and the session leaves the active list.
    let close = cli
        .post(format!("{}/api/sessions/{key}/close", sb.webui_url()))
        .send()
        .await
        .expect("close session");
    assert_eq!(close.status().as_u16(), 200, "close session");
    let close_body: serde_json::Value = close.json().await.expect("close body");
    assert_eq!(close_body["status"], "closed", "close body: {close_body}");

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let gone = matches!(
            cli.get(format!("{}/api/sessions/{key}", sb.webui_url()))
                .send()
                .await,
            Ok(resp) if resp.status().as_u16() == 404
        );
        let list = cli
            .get(format!("{}/api/sessions", sb.webui_url()))
            .send()
            .await
            .expect("list sessions")
            .json::<serde_json::Value>()
            .await
            .expect("sessions json");
        if gone && !list.to_string().contains(&key) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "closed session must leave the active list (detail 404 + absent from /api/sessions)"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    core.kill().await.expect("kill workbench");
}

/// Real ACP CLI journey (`#[ignore]`, opt-in). Skips honestly — one
/// 「未验证」 line — when the CLI cannot be spawned.
#[cfg(unix)]
#[tokio::test]
#[ignore = "real-agent e2e: costs real LLM tokens (10-120s/turn); run with -- --ignored --test-threads=1 or invoke testsuite-real-agents"]
async fn real_agent_first_message_roundtrip() {
    let argv = real_agent_argv();
    let bin = argv[0].clone();
    if !cli_installed(&bin) {
        eprintln!(
            "[未验证] real_agent_first_message_roundtrip: `{bin}` 无法启动——真实 ACP CLI 回合未验证；\
             装好并登录后重跑 `invoke testsuite-real-agents`（或用 SEBAS_REAL_AGENT_ARGV 指定 argv）"
        );
        return;
    }
    first_message_roundtrip(&argv).await;
}
