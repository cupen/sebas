//! A programmable mock ACP agent (the agent/stdio side of ACP) used by the
//! ACP integration tests (openspec/changes/add-opencode-acp and successors).
//!
//! It speaks the real `agent-client-protocol` v1 wire (the same one a native
//! ACP agent such as `opencode` speaks) over stdio and is scripted per scenario
//! via argv. Everything below is the *driver-side* contract: suites drive the
//! generic ACP driver against this stub and assert `DriverEvent`s / journals.
//!
//! # Load behaviour (`[scenario]` positional or `--scenario <name>`)
//!
//! - `load-ok` (default; aliases `default` / `hello`) → advertises
//!   `load_session` and `session/load` succeeds (resume keeps the conversation).
//! - `unavailable` → does NOT advertise `load_session`; every resume falls back
//!   to a fresh session.
//! - `load-fails` → advertises `load_session`, but `session/load` responds with
//!   an error (conversation gone) — the driver must fall back to fresh.
//! - `empty` → every prompt turn ends with zero content blocks and `EndTurn`.
//! - `thinking` → every prompt turn alternates `agent_thought_chunk` and
//!   `agent_message_chunk` segments (`hmm`, `thought out loud`, `hmm again`,
//!   `and the answer`), then `EndTurn`.
//! - `slow` → stay silent for `--delay-ms` ms (answering nothing — the engine's
//!   stall watchdog is the only backstop), then emit `slow reply` and end.
//! - `tool-loop` → one tool call (`toolu_loop-<n>` / `Bash` / `{"command":"echo
//!   loop"}`) gated by a permission request; allow → result `loop done`, deny →
//!   `denied by fake`; post-loop text `tool loop finished`, then `EndTurn`.
//! - `unreachable` → the child exits before answering `initialize`, modelling an
//!   agent that cannot be reached (the driver must surface a spawn failure).
//!
//! # Prompt trigger words (token matching, this stub's scripted vocabulary)
//!
//! The raw prompt text is split on **non-alphanumeric boundaries**; a script
//! fires when any token equals it. So `parallel please` and `crash mid-turn`
//! fire their scripts, while `check permissions` / `permanent` do **not** fire
//! `perm` (and `streaming` does not fire `stream`).
//!
//! Triggers take precedence over the `--scenario` reply shape:
//!
//! - `perm` → one tool call (`tc-<n>` / `Bash` / `{"command":"rm -rf /"}`): emit
//!   a `tool_call` update, send ONE `session/request_permission`; on allow the
//!   `tool_call_update` result is `perm done`, on deny `denied by fake`; then
//!   post-loop text `perm turn finished` and a normal `EndTurn`.
//! - `parallel` → one turn emits TWO tool calls (`tc-par-<n>` / `Bash` /
//!   `{"command":"echo first"}` and `tc-par-<n+1>` / `Read` /
//!   `{"file_path":"/tmp/fake-parallel.txt"}`) and sends TWO permission
//!   requests that are **both in flight at once** (the second is sent while the
//!   first is still undecided — `futures::join!`). Each tool gets its own
//!   result matching its own decision (allow → `Bash ok` / `Read ok`, deny →
//!   `denied by fake`); after both settle, post-loop text
//!   `parallel tools finished` and a normal `EndTurn`.
//! - `drip` → streams `drip0 `, `drip1 `, `drip2 ` as three
//!   `agent_message_chunk` notifications spaced `--delta-gap-ms` apart (default
//!   400ms) with a 150ms settle pause, then `EndTurn`.
//! - `stream` → FIVE `agent_message_chunk` frames (`chunk0 ` … `chunk4 `)
//!   spaced 250ms apart (`5 × 250ms`), then the `--slow-ms` settle dwell and
//!   `EndTurn` — a deterministic multi-frame WORKING window for the debounced
//!   pump's transient states.
//! - `flood` → 1200 `agent_message_chunk` frames (`f0 ` … `f1199 `) emitted
//!   back-to-back with no pauses — a ≥1000-entry transcript for the
//!   small-summary performance journey, then `EndTurn`.
//! - `table` → ONE `agent_message_chunk` carrying the deterministic rich
//!   markdown reply (a 160-column GFM table + a 220-char no-space code line +
//!   a no-space CJK run), then `EndTurn` — the transcript-layout data source.
//! - `hang` → **silent hang**: no content frames and never answers the
//!   in-flight `session/prompt` (the process stays connected and healthy). Only
//!   a `session/cancel` (or process kill) ends it.
//! - `stall` → emit one `stalling...` frame, then stay alive but silent: no
//!   further frames, no prompt response. `[dispatch] turn_stall_timeout` is the
//!   only backstop; a `session/cancel` still ends it.
//! - `refuse` → the agent refuses the turn: the prompt is answered with
//!   `StopReason::Refusal` (ACP v1's refusal stop reason). NON-terminal — the
//!   session survives and the next prompt still works.
//! - `crash` → one `boom` content frame, then the child process dies mid-turn
//!   (`exit(1)`) so the driver must surface a terminal error.
//!
//! # Tool-call ids
//!
//! ACP defines `tool_call_id` as unique **within the session**, so every tool
//! call this stub emits takes the next number of a monotonic per-process
//! sequence (`<n>`): `perm` → `tc-<n>`, `tool-loop` → `toolu_loop-<n>`,
//! `parallel` → `tc-par-<n>` + `tc-par-<n+1>`. Reusing an id across turns would
//! collide with the previous turn's decided request in the driver, leaving the
//! second approval undecidable.
//!
//! # Suite phrasings that deliberately do NOT trigger a script
//!
//! These prompts contain no trigger token and fall through to the reply shape
//! their agent was configured with:
//!
//! - `say nothing` (and `say nothing light` / `say nothing dark`) → the
//!   `--scenario empty` agent's zero-content turn.
//! - `take your time` → the `--scenario slow` agent's silent-then-reply turn.
//! - `run the loop` → the `--scenario tool-loop` agent's tool loop.
//! - `hello`, `hello again`, `run the release checklist`, `标题还没来我先命名` →
//!   the default `echo:<session_id>` reply (or `--default-reply <text>`).
//! - `check permissions`, `permanent`, `streaming` → the default reply (token
//!   matching keeps them from firing `perm` / `stream`).
//! - `tool please`, `reject me`, `long turn opener`, `long turn for remove`,
//!   `queued while busy`, `queued while stalled`, `queued while hung`,
//!   `queued behind the permission` → no trigger token; these are either
//!   queued-behind-an-in-flight-turn prompts (never executed) or native-kernel
//!   prompts outside this stub.
//!
//! # Cancellation (`session/cancel` notification)
//!
//! While a turn is in flight (dwelling on `--slow-ms`, dripping, or parked
//! waiting for a permission decision), a `session/cancel` notification stops
//! further frames, answers the in-flight `session/prompt` with
//! `StopReason::Cancelled`, and leaves the session usable — a subsequent
//! prompt still runs. The received cancel is journaled as
//! `{"method":"session/cancel","session_id":"…"}`.
//!
//! # Flags
//!
//! - `--journal PATH` → append one JSON object per line (see below).
//! - `--hang-init` → never answers `initialize` (startup-timeout handshake).
//! - `--delay-init-ms N` → answers `initialize` only after N ms (handshake
//!   window / slow-start case).
//! - `--slow-ms N` → after the content frames, dwell N ms before answering the
//!   prompt (turn-stays-running window for stop/settle journeys). The sleep is
//!   async, so the stub's connection stays responsive while it dwells.
//! - `--delay-ms N` → the `slow` scenario stays silent for N ms before replying
//!   (the engine stall-watchdog data source).
//! - `--delta-gap-ms N` → gap between `drip` chunks (suites use 500; default
//!   400). Non-numeric values fall back to 0 (i.e. the default gap).
//! - `--model-options m1,m2,…` → return a `configOptions` `model` select on
//!   `session/new`/`session/load` with `currentValue = <first>`.
//! - `--reject-model m` → `session/set_config_option` for `m` is answered with
//!   an RPC error (invalid model).
//! - `--mode-options ask,plan,…` → advertise a `modes` state on
//!   `session/new`/`session/load` (`currentModeId` = the first id) and accept
//!   `session/set_mode` for every advertised id. Without this flag the stub
//!   advertises **no** session modes — an agent that does not support mode
//!   selection at all.
//! - `--reject-mode <id>` → `session/set_mode` for that id is answered with an
//!   RPC error (invalid mode id). Ids that were never advertised are rejected
//!   the same way: a real agent does not accept a mode it does not offer.
//! - `--commands "goal:<hint>,compact"` → advertise that command table after
//!   `session/new` / `session/load` and again on EVERY `session/prompt`.
//! - `--advertise-commands` → shorthand for `--commands "goal,compact"` (used
//!   when `--commands` is absent).
//! - `--default-reply <text>` → replace the default `echo:<session_id>` reply
//!   with a fixed text (suites that assert on stable reply text, e.g. the
//!   browser harness). Missing value or empty string = no override. Trigger
//!   scripts and the other `--scenario` reply shapes are unaffected.
//!
//! # Journal contract (`--journal PATH`, append-only, one JSON object/line)
//!
//! Every existing line shape is preserved verbatim (tests assert these
//! substrings / fields):
//!
//! ```text
//! {"method":"initialize"}
//! {"method":"session/new"}
//! {"method":"session/load","load_id":"…"}
//! {"method":"session/set_config_option","session_id":"…","config_id":"…","value":"…"}
//! ```
//!
//! New facts (append-only; relays assert them offline):
//!
//! ```text
//! {"method":"session/set_mode","session_id":"<ACP session id>","mode_id":"<id>"}
//! {"method":"session/prompt","prompt":"<raw prompt text>"}
//! {"method":"session/cancel","session_id":"<ACP session id>"}
//! {"method":"session/request_permission","request_id":"<tool_call_id>","tool_name":"<title>","args":<raw_input>}
//! {"method":"permission_decision","request_id":"<tool_call_id>","decision":"allow"|"deny","option_id":"<selected id>"|""}
//! {"method":"tool_result","tool_call_id":"<id>","tool_name":"<title>","status":"completed"|"failed","text":"<result text>"}
//! ```
//!
//! The prompt line keeps the `"method":"session/prompt"` prefix intact (the
//! prompt text is an added field, not a new shape); the `session/load` and
//! `session/set_config_option` lines stay byte-for-byte the old format.

use agent_client_protocol::schema::v1::{
    AgentCapabilities, AvailableCommand, AvailableCommandInput, AvailableCommandsUpdate,
    CancelNotification, Content, ContentBlock, ContentChunk, InitializeRequest, InitializeResponse,
    LoadSessionRequest, LoadSessionResponse, NewSessionRequest, NewSessionResponse,
    PermissionOption, PermissionOptionKind, PromptRequest, PromptResponse,
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption, SessionMode,
    SessionModeState, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse,
    SetSessionModeRequest, SetSessionModeResponse, StopReason, TextContent, ToolCall,
    ToolCallContent, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields,
    UnstructuredCommandInput,
};
use agent_client_protocol::schema::v1::{SessionNotification, SessionUpdate};
use agent_client_protocol::{Agent, Client, ConnectionTo, Error as AcpError, Stdio};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

const INITIALIZE: &str = "initialize";
const NEW_SESSION: &str = "session/new";
const LOAD_SESSION: &str = "session/load";
const PROMPT: &str = "session/prompt";
const SET_CONFIG_OPTION: &str = "session/set_config_option";
const SET_MODE: &str = "session/set_mode";

/// Scripted argv, parsed once at startup.
struct Flags {
    scenario: Scenario,
    journal: Option<PathBuf>,
    hang_init: bool,
    delay_init_ms: u64,
    slow_ms: u64,
    delay_ms: u64,
    delta_gap_ms: u64,
    model_options: Vec<String>,
    reject_models: Vec<String>,
    mode_options: Vec<String>,
    reject_modes: Vec<String>,
    commands_spec: Option<String>,
    advertise_commands: bool,
    default_reply: Option<String>,
}

impl Default for Flags {
    fn default() -> Self {
        Self {
            scenario: Scenario::LoadOk,
            journal: None,
            hang_init: false,
            delay_init_ms: 0,
            slow_ms: 0,
            delay_ms: 0,
            delta_gap_ms: 0,
            model_options: Vec::new(),
            reject_models: Vec::new(),
            mode_options: Vec::new(),
            reject_modes: Vec::new(),
            commands_spec: None,
            advertise_commands: false,
            default_reply: None,
        }
    }
}

/// How the stub answers `session/load` and shapes a prompt turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scenario {
    /// Advertise load_session and succeed (default).
    LoadOk,
    /// Advertise load_session as unavailable (resume must fall back).
    Unavailable,
    /// Advertise load_session but fail the load request (conversation gone).
    LoadFails,
    /// Zero content blocks per turn, then EndTurn.
    Empty,
    /// Alternate thought/text segments, then EndTurn.
    Thinking,
    /// Stay silent for `--delay-ms`, then emit `slow reply` and end.
    Slow,
    /// One gated tool call, then post-loop text and EndTurn.
    ToolLoop,
    /// Die before answering `initialize` (agent cannot be reached).
    Unreachable,
}

impl Scenario {
    /// `session/load` behaviour implied by the scenario (reply-shape scenarios
    /// behave like `load-ok`).
    fn load_behavior(self) -> LoadBehavior {
        match self {
            Scenario::Unavailable => LoadBehavior::Unavailable,
            Scenario::LoadFails => LoadBehavior::Fails,
            Scenario::LoadOk
            | Scenario::Empty
            | Scenario::Thinking
            | Scenario::Slow
            | Scenario::ToolLoop
            | Scenario::Unreachable => LoadBehavior::Succeeds,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadBehavior {
    /// Advertise load_session as unavailable (resume must fall back).
    Unavailable,
    /// Advertise load_session but fail the load request (conversation gone).
    Fails,
    /// Advertise load_session and succeed.
    Succeeds,
}

fn parse_scenario(name: &str) -> Scenario {
    match name {
        "load-ok" | "default" | "hello" => Scenario::LoadOk,
        "unavailable" => Scenario::Unavailable,
        "load-fails" => Scenario::LoadFails,
        "empty" => Scenario::Empty,
        "thinking" => Scenario::Thinking,
        "slow" => Scenario::Slow,
        "tool-loop" => Scenario::ToolLoop,
        "unreachable" => Scenario::Unreachable,
        other => {
            eprintln!(
                "unknown scenario {other:?}; expected \
                 load-ok|unavailable|load-fails|empty|thinking|slow|tool-loop|unreachable"
            );
            std::process::exit(2);
        }
    }
}

/// Parse `goal:<hint>,compact` into ACP `AvailableCommand` entries
/// (description auto-generated; hint only when present and non-empty).
fn parse_commands(spec: Option<&str>) -> Vec<AvailableCommand> {
    let Some(spec) = spec else {
        return Vec::new();
    };
    spec.split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|item| {
            let item = item.trim();
            let (name, hint) = match item.split_once(':') {
                Some((n, h)) if !h.trim().is_empty() => (n, Some(h.to_string())),
                _ => (item, None),
            };
            let mut cmd = AvailableCommand::new(name, format!("Mock command {name}"));
            if let Some(h) = hint {
                cmd = cmd.input(Some(AvailableCommandInput::Unstructured(
                    UnstructuredCommandInput::new(h),
                )));
            }
            cmd
        })
        .collect()
}

/// Build the model `configOptions` entry returned with new/load responses
/// when `--model-options` was given. `currentValue` = 第一个选项（与
/// `SessionConfigOption::select` 的语义一致）。
fn model_config_options(model_options: &[String]) -> Option<Vec<SessionConfigOption>> {
    let first = model_options.first()?;
    let items: Vec<SessionConfigSelectOption> = model_options
        .iter()
        .map(|m| SessionConfigSelectOption::new(m.clone(), m.clone()))
        .collect();
    Some(vec![
        SessionConfigOption::select("model", "Model", first.clone(), items)
            .category(SessionConfigOptionCategory::Model),
    ])
}

/// Build the `modes` state advertised on new/load responses when
/// `--mode-options` was given: `currentModeId` = the first id, `availableModes`
/// = every id (same convention as `model_config_options`). `None` = the stub
/// advertises no session modes at all.
fn mode_state(mode_options: &[String]) -> Option<SessionModeState> {
    let first = mode_options.first()?;
    Some(SessionModeState::new(
        first.clone(),
        mode_options
            .iter()
            .map(|id| SessionMode::new(id.clone(), id.clone()))
            .collect(),
    ))
}

/// Append-only JSONL journal. Cloned into every handler; `None` = no journal.
#[derive(Clone, Default)]
struct Journal(Option<std::sync::Arc<PathBuf>>);

impl Journal {
    fn new(path: Option<PathBuf>) -> Self {
        Self(path.map(std::sync::Arc::new))
    }

    fn write(&self, line: &str) {
        let Some(path) = self.0.as_deref() else {
            return;
        };
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            use std::io::Write;
            let _ = writeln!(f, "{line}");
        }
    }

    /// Bare method line (`{"method":"…"}`) — the original shape.
    fn method(&self, method: &str) {
        self.write(&format!(r#"{{"method":"{method}"}}"#));
    }

    /// `session/load` line — byte-for-byte the original shape.
    fn load(&self, method: &str, load_id: &str) {
        self.write(&format!(
            r#"{{"method":"{method}","load_id":{}}}"#,
            json_str(load_id)
        ));
    }

    /// `session/set_config_option` line — byte-for-byte the original shape.
    fn set_config(&self, session_id: &str, config_id: &str, value: &str) {
        self.write(&format!(
            r#"{{"method":"{SET_CONFIG_OPTION}","session_id":{},"config_id":{},"value":{}}}"#,
            json_str(session_id),
            json_str(config_id),
            json_str(value),
        ));
    }

    /// `session/set_mode` line.
    fn set_mode(&self, session_id: &str, mode_id: &str) {
        self.write(&format!(
            r#"{{"method":"{SET_MODE}","session_id":{},"mode_id":{}}}"#,
            json_str(session_id),
            json_str(mode_id),
        ));
    }

    /// Prompt text (the `session/prompt` method prefix is preserved).
    fn prompt(&self, prompt: &str) {
        self.write(&format!(
            r#"{{"method":"{PROMPT}","prompt":{}}}"#,
            json_str(prompt)
        ));
    }

    /// A `session/cancel` notification the stub received.
    fn cancel(&self, session_id: &str) {
        self.write(&format!(
            r#"{{"method":"session/cancel","session_id":{}}}"#,
            json_str(session_id)
        ));
    }

    /// One `session/request_permission` the stub sent (tool identity + args).
    fn permission_request(&self, request_id: &str, tool_name: &str, args: &Value) {
        self.write(&format!(
            r#"{{"method":"session/request_permission","request_id":{},"tool_name":{},"args":{}}}"#,
            json_str(request_id),
            json_str(tool_name),
            args,
        ));
    }

    /// One decision the stub received for a permission request.
    fn decision(&self, request_id: &str, decision: &str, option_id: Option<&str>) {
        self.write(&format!(
            r#"{{"method":"permission_decision","request_id":{},"decision":{},"option_id":{}}}"#,
            json_str(request_id),
            json_str(decision),
            json_str(option_id.unwrap_or("")),
        ));
    }

    /// One tool result the stub emitted.
    fn tool_result(&self, tool_call_id: &str, tool_name: &str, status: &str, text: &str) {
        self.write(&format!(
            r#"{{"method":"tool_result","tool_call_id":{},"tool_name":{},"status":{},"text":{}}}"#,
            json_str(tool_call_id),
            json_str(tool_name),
            json_str(status),
            json_str(text),
        ));
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn status_label(status: ToolCallStatus) -> &'static str {
    match status {
        ToolCallStatus::Completed => "completed",
        ToolCallStatus::Failed => "failed",
        ToolCallStatus::InProgress => "in_progress",
        ToolCallStatus::Pending => "pending",
        _ => "unknown",
    }
}

/// Join the text blocks of a prompt (the trigger-word surface).
fn prompt_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_flags() -> Flags {
    let mut flags = Flags::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--journal" => flags.journal = args.next().map(PathBuf::from),
            "--hang-init" => flags.hang_init = true,
            "--delay-init-ms" => {
                flags.delay_init_ms = args.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--slow-ms" => {
                flags.slow_ms = args.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--delay-ms" => {
                flags.delay_ms = args.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            // 非数值回落 0（= 缺省间距），与 `--slow-ms` 同款宽容语义。
            "--delta-gap-ms" => {
                flags.delta_gap_ms = args.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--model-options" => {
                flags.model_options = args
                    .next()
                    .map(|s| s.split(',').map(str::to_string).collect())
                    .unwrap_or_default();
            }
            "--reject-model" => {
                if let Some(m) = args.next() {
                    flags.reject_models.push(m);
                }
            }
            "--mode-options" => {
                flags.mode_options = args
                    .next()
                    .map(|s| s.split(',').map(str::to_string).collect())
                    .unwrap_or_default();
            }
            "--reject-mode" => {
                if let Some(m) = args.next() {
                    flags.reject_modes.push(m);
                }
            }
            "--commands" => flags.commands_spec = args.next(),
            "--advertise-commands" => flags.advertise_commands = true,
            // 缺省回复文案覆盖（缺值 / 空串 = 不覆盖，仍回显会话 id）。
            "--default-reply" => {
                flags.default_reply = args.next().filter(|s| !s.is_empty());
            }
            // 键值形态的场景选择：`--scenario <name>`（缺值 = 输入错误，退出 2）。
            "--scenario" => match args.next() {
                Some(name) => flags.scenario = parse_scenario(&name),
                None => {
                    eprintln!("--scenario requires a value");
                    std::process::exit(2);
                }
            },
            other if other.starts_with('-') => {
                eprintln!("unknown flag {other:?}");
                std::process::exit(2);
            }
            // 位置形态的场景名（既有兼容）。
            other => flags.scenario = parse_scenario(other),
        }
    }
    flags
}

#[tokio::main]
async fn main() {
    let flags = parse_flags();
    // `--advertise-commands` 是 `--commands "goal,compact"` 的简写；显式
    // `--commands` 优先。
    let commands_spec = flags
        .commands_spec
        .clone()
        .or_else(|| flags.advertise_commands.then(|| "goal,compact".to_string()));
    let commands = parse_commands(commands_spec.as_deref());

    // 不可达形态：握手之前就死掉，驱动必须以 spawn 失败如实上报。
    if flags.scenario == Scenario::Unreachable {
        std::process::exit(3);
    }

    run(flags, commands).await;
}

async fn run(flags: Flags, commands: Vec<AvailableCommand>) {
    let behavior = flags.scenario.load_behavior();
    let journal = Journal::new(flags.journal.clone());
    let journal_init = journal.clone();
    let model_config = model_config_options(&flags.model_options);
    let model_config_new = model_config.clone();
    let model_config_load = model_config.clone();
    let model_config_set = model_config.clone();
    let reject_models = flags.reject_models.clone();
    let modes = mode_state(&flags.mode_options);
    let modes_new = modes.clone();
    let modes_load = modes.clone();
    let mode_options = flags.mode_options.clone();
    let reject_modes = flags.reject_modes.clone();
    let commands_new = commands.clone();
    let commands_load = commands.clone();
    let commands_prompt = commands.clone();
    let hang_init = flags.hang_init;
    let delay_init_ms = flags.delay_init_ms;
    let scenario = flags.scenario;
    let default_reply = flags.default_reply.clone();
    let timings = Timings {
        delta_gap_ms: flags.delta_gap_ms,
        slow_ms: flags.slow_ms,
        delay_ms: flags.delay_ms,
    };
    // 当前在飞回合的取消信号：`session/cancel` 通知取走发送端并触发它。
    // 每个新 prompt 换一条新通道（旧回合结束后残留的发送端无害）。
    let cancel_slot: CancelSlot = std::sync::Arc::new(std::sync::Mutex::new(None));
    let cancel_slot_prompt = cancel_slot.clone();
    let cancel_slot_notif = cancel_slot.clone();
    let journal_cancel = journal.clone();

    Agent
        .builder()
        .name("sebas-mock-acp")
        .on_receive_request(
            async move |req: InitializeRequest, responder, _cx| {
                if hang_init {
                    // Never answer initialize: exercises the manager's
                    // startup-timeout handshake wait.
                    tokio::time::sleep(Duration::from_secs(120)).await;
                    return Ok(());
                }
                if delay_init_ms > 0 {
                    // 慢启动：握手窗口内的确定性构造器（进程级套件的
                    // `--delay-init-ms` 用例）。
                    tokio::time::sleep(Duration::from_millis(delay_init_ms)).await;
                }
                journal_init.method(INITIALIZE);
                let caps = match behavior {
                    LoadBehavior::Unavailable => AgentCapabilities::new(),
                    LoadBehavior::Fails | LoadBehavior::Succeeds => {
                        AgentCapabilities::new().load_session(true)
                    }
                };
                responder
                    .respond(InitializeResponse::new(req.protocol_version).agent_capabilities(caps))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let journal = journal.clone();
                async move |_req: NewSessionRequest, responder, cx| {
                    journal.method(NEW_SESSION);
                    // The ACP session id is application-chosen; mint a fresh
                    // one so tests can tell "new" sessions apart from the
                    // loaded conversation id.
                    let sid = format!("acp-new-{}", nanoid());
                    let mut resp = NewSessionResponse::new(sid);
                    if let Some(opts) = &model_config_new {
                        resp = resp.config_options(opts.clone());
                    }
                    if let Some(state) = &modes_new {
                        resp = resp.modes(state.clone());
                    }
                    // session-slash-commands 1.3：会话建立后立即广告命令表。
                    if !commands_new.is_empty() {
                        let _ = cx.send_notification(SessionNotification::new(
                            resp.session_id.to_string(),
                            SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(
                                commands_new.clone(),
                            )),
                        ));
                    }
                    responder.respond(resp)
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let journal = journal.clone();
                async move |req: LoadSessionRequest, responder, cx| {
                    // Record the id the driver actually asked to load — a
                    // test asserts the driver uses the caller-provided real
                    // ACP session id, not the routing id.
                    journal.load(LOAD_SESSION, &req.session_id.to_string());
                    match behavior {
                        LoadBehavior::Fails => responder
                            .respond_with_error(AcpError::internal_error().data("no such session")),
                        LoadBehavior::Succeeds => {
                            let mut resp = LoadSessionResponse::new();
                            if let Some(opts) = &model_config_load {
                                resp = resp.config_options(opts.clone());
                            }
                            if let Some(state) = &modes_load {
                                resp = resp.modes(state.clone());
                            }
                            // session-slash-commands 1.3：load 后同样广告。
                            if !commands_load.is_empty() {
                                let _ = cx.send_notification(SessionNotification::new(
                                    req.session_id.to_string(),
                                    SessionUpdate::AvailableCommandsUpdate(
                                        AvailableCommandsUpdate::new(commands_load.clone()),
                                    ),
                                ));
                            }
                            responder.respond(resp)
                        }
                        LoadBehavior::Unavailable => {
                            // Should never be reached; fail loudly if it is.
                            responder.respond_with_error(
                                AcpError::method_not_found().data("load_session not advertised"),
                            )
                        }
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let journal = journal.clone();
                async move |req: SetSessionConfigOptionRequest, responder, _cx| {
                    // Journal the wire request: session_id 必须走真实 ACP 会话
                    // id（非路由 id）、configId 必须是 "model"、value 是所选项。
                    let value = match &req.value {
                        agent_client_protocol::schema::v1::SessionConfigOptionValue::ValueId {
                            value,
                        } => value.0.to_string(),
                        other => format!("{other:?}"),
                    };
                    journal.set_config(&req.session_id.to_string(), &req.config_id.0, &value);
                    // 脚本化拒绝无效 model：返回 RPC 错误（等价于 agent 拒绝）。
                    if reject_models.iter().any(|m| m == &value) {
                        responder.respond_with_error(
                            AcpError::invalid_params().data("invalid model id"),
                        )?;
                        return Ok(());
                    }
                    // 成功：回显最新 configOptions（currentValue 更新为所选项）。
                    let mut opts = model_config_set.clone().unwrap_or_default();
                    if let Some(first) = opts.first_mut()
                        && let agent_client_protocol::schema::v1::SessionConfigKind::Select(sel) =
                            &mut first.kind
                    {
                        sel.current_value =
                            agent_client_protocol::schema::v1::SessionConfigValueId::new(
                                value.clone(),
                            );
                    }
                    responder.respond(SetSessionConfigOptionResponse::new(opts))
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let journal = journal.clone();
                async move |req: SetSessionModeRequest, responder, _cx| {
                    let mode_id = req.mode_id.0.to_string();
                    journal.set_mode(&req.session_id.to_string(), &mode_id);
                    // 脚本化拒绝与「未广告的 id」同款：真实 agent 不会接受
                    // 自己没提供的 mode。
                    if reject_modes.iter().any(|m| m == &mode_id)
                        || !mode_options.iter().any(|m| m == &mode_id)
                    {
                        responder.respond_with_error(
                            AcpError::invalid_params().data("invalid mode id"),
                        )?;
                        return Ok(());
                    }
                    responder.respond(SetSessionModeResponse::new())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let journal = journal.clone();
                let cancel_slot = cancel_slot_prompt;
                async move |req: PromptRequest, responder, cx| {
                    let session_id = req.session_id.to_string();
                    let prompt = prompt_text(&req.prompt);
                    journal.prompt(&prompt);
                    // session-slash-commands 1.4：每次 prompt 前重新广告命令
                    // 表——「二次通知覆盖旧表」的集成测试数据源（驱动不对其
                    // 去重或丢帧）。无命令表时零行为变化。
                    if !commands_prompt.is_empty() {
                        let _ = cx.send_notification(SessionNotification::new(
                            session_id.clone(),
                            SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(
                                commands_prompt.clone(),
                            )),
                        ));
                    }
                    // 本回合的取消通道：`session/cancel` 取走发送端并触发它。
                    let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
                    *cancel_slot.lock().expect("cancel slot") = Some(cancel_tx);
                    // 回合在**派生任务**里跑：dispatch 循环必须保持空闲来接收
                    // `session/request_permission` 的应答——`parallel` 回合有
                    // 两个请求同时在飞，处理器内联 await 会把它序列化。
                    cx.spawn({
                        let cx = cx.clone();
                        let journal = journal.clone();
                        let session_id = session_id.clone();
                        let default_reply = default_reply.clone();
                        async move {
                            // 取消抢占整回合：停留/流式/泊车任一状态被取消都
                            // 停止出帧，并以 `StopReason::Cancelled` 收尾。
                            let stop_reason = tokio::select! {
                                _ = &mut cancel_rx => StopReason::Cancelled,
                                reason = run_turn(
                                    &cx,
                                    &journal,
                                    &session_id,
                                    &prompt,
                                    scenario,
                                    timings,
                                    default_reply.as_deref(),
                                ) => reason,
                            };
                            if let Err(e) = responder.respond(PromptResponse::new(stop_reason)) {
                                tracing::warn!(error = %e, "failed to answer prompt");
                            }
                            Ok(())
                        }
                    })?;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            {
                let journal = journal_cancel;
                let cancel_slot = cancel_slot_notif;
                async move |notification: CancelNotification, _cx| {
                    // 取消通知：journal 收据 + 触发在飞回合的取消信号（无在飞
                    // 回合时静默——会话仍可用）。
                    journal.cancel(&notification.session_id.to_string());
                    let sender = cancel_slot.lock().expect("cancel slot").take();
                    if let Some(sender) = sender {
                        let _ = sender.send(());
                    }
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_to(Stdio::new())
        .await
        .expect("mock acp agent exits cleanly");
}

/// The in-flight turn's cancellation signal (one sender per prompt turn).
type CancelSlot = std::sync::Arc<std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>>;

/// Token-based trigger: fire a script when any alphanumeric token of the prompt
/// equals it. This keeps `perm`/`parallel`/`drip`/… working for both the bare
/// prompt and contains-style phrasings (`parallel please`, `crash mid-turn`),
/// while `check permissions` / `permanent` / `streaming` do not fire.
fn trigger(prompt: &str) -> Option<&'static str> {
    prompt
        .split(|c: char| !c.is_alphanumeric())
        .find_map(|token| match token {
            "perm" => Some("perm"),
            "parallel" => Some("parallel"),
            "drip" => Some("drip"),
            "stream" => Some("stream"),
            "flood" => Some("flood"),
            "table" => Some("table"),
            "hang" => Some("hang"),
            "stall" => Some("stall"),
            "refuse" => Some("refuse"),
            "crash" => Some("crash"),
            _ => None,
        })
}

/// Turn-timing knobs (`--delta-gap-ms` / `--slow-ms` / `--delay-ms`), bundled
/// so `run_turn` stays under the argument-count lint.
#[derive(Clone, Copy)]
struct Timings {
    delta_gap_ms: u64,
    slow_ms: u64,
    delay_ms: u64,
}

/// Run one scripted prompt turn. Trigger scripts win over the `--scenario` reply
/// shape; `--slow-ms` dwells after the content frames.
async fn run_turn(
    cx: &ConnectionTo<Client>,
    journal: &Journal,
    session_id: &str,
    prompt: &str,
    scenario: Scenario,
    timings: Timings,
    default_reply: Option<&str>,
) -> StopReason {
    let Timings {
        delta_gap_ms,
        slow_ms,
        delay_ms,
    } = timings;
    match trigger(prompt) {
        Some("perm") => perm_turn(cx, journal, session_id).await,
        Some("parallel") => parallel_turn(cx, journal, session_id).await,
        Some("drip") => drip_turn(cx, session_id, delta_gap_ms).await,
        Some("stream") => stream_turn(cx, session_id).await,
        Some("flood") => flood_turn(cx, session_id).await,
        Some("table") => table_turn(cx, session_id).await,
        // 静默挂起：不出帧、永不应答在飞 prompt（进程保持连接且健康）。
        Some("hang") => return std::future::pending::<StopReason>().await,
        // 停滞：先出一帧「活着」，随后对引擎完全沉默（唯一兜底是引擎看门狗）。
        Some("stall") => {
            send_text(cx, session_id, "stalling...").await;
            return std::future::pending::<StopReason>().await;
        }
        Some("refuse") => {
            // 拒绝：ACP v1 的 `StopReason::Refusal`（会话据此如实呈现拒绝）。
            return StopReason::Refusal;
        }
        Some("crash") => {
            // 中途崩溃：先落一帧正文，再让子进程死掉（驱动必须以终态错误
            // 如实上报，而非静默停在 working）。
            send_text(cx, session_id, "boom").await;
            // 给 outgoing writer 一点时间把帧刷出去（进程退出前必须已在
            // 线上，否则驱动看不到「崩溃前的最后一帧」）。
            tokio::time::sleep(Duration::from_millis(150)).await;
            std::process::exit(1);
        }
        Some(_) => unreachable!("every trigger is handled above"),
        // 无触发词：按 `--scenario` 的回复形状作答。
        None => match scenario {
            // 零输出回合：正常结束、零内容块。
            Scenario::Empty => {}
            // thinking 与正文**交替**（真模型「边想边答」的 wire 形态）。
            Scenario::Thinking => {
                send_thought(cx, session_id, "hmm").await;
                send_text(cx, session_id, "thought out loud").await;
                send_thought(cx, session_id, "hmm again").await;
                send_text(cx, session_id, "and the answer").await;
            }
            // 慢响应：先静默 `--delay-ms`（引擎看门狗唯一兜底），再出一段正文。
            Scenario::Slow => {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                send_text(cx, session_id, "slow reply").await;
            }
            // 完整工具环：tool_use → 审批 → tool_result → 环后正文 → 收尾。
            Scenario::ToolLoop => tool_loop_turn(cx, journal, session_id).await,
            // 缺省：回显 ACP 会话 id（既有恢复/映射测试依赖），`--default-reply`
            // 给出固定文案时改用它（浏览器套件要稳定文本）。
            Scenario::LoadOk | Scenario::Unavailable | Scenario::LoadFails => {
                let reply = match default_reply {
                    Some(text) => text.to_string(),
                    None => format!("echo:{session_id}"),
                };
                send_text(cx, session_id, &reply).await;
            }
            // `unreachable` 在 `main` 里就已退出，不会跑到这里。
            Scenario::Unreachable => unreachable!("unreachable exits before the handshake"),
        },
    }
    // `--slow-ms`：内容帧之后先停留再应答（回合保持 running 的确定性窗口）。
    // 异步 sleep——连接在停留期间仍可处理其它消息。
    if slow_ms > 0 {
        tokio::time::sleep(Duration::from_millis(slow_ms)).await;
    }
    StopReason::EndTurn
}

/// `stream` 剧本：5 段正文增量，段间 250ms（debounce 泵的瞬时态窗口），随后
/// 由通用 `--slow-ms` 停留收尾。
async fn stream_turn(cx: &ConnectionTo<Client>, session_id: &str) {
    for i in 0..5 {
        send_text(cx, session_id, &format!("chunk{i} ")).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// `flood` 剧本：1200 段正文增量背靠背（≥1000 条转录的性能旅程），无停顿。
async fn flood_turn(cx: &ConnectionTo<Client>, session_id: &str) {
    for i in 0..1200u32 {
        send_text(cx, session_id, &format!("f{i} ")).await;
    }
}

/// `table` 剧本：一帧确定性富 markdown 回复（宽 GFM 表格 + 无空格长代码行 +
/// 无空格 CJK 长句）——转录布局旅程的数据源。
async fn table_turn(cx: &ConnectionTo<Client>, session_id: &str) {
    send_text(cx, session_id, &rich_markdown_reply()).await;
}

/// Monotonic per-process tool-call sequence. ACP requires `tool_call_id` to be
/// unique within the session (this stub serves one session per process), and a
/// reused id makes the driver key both turns' requests the same — the second
/// approval then has no decidable card.
static TOOL_CALL_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn next_tool_call_seq() -> u64 {
    TOOL_CALL_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

/// `tool-loop` 剧本：一个工具调用 + 一条审批请求，结果随决定（allow →
/// `loop done`，deny → `denied by fake`），环后正文再正常收尾。
async fn tool_loop_turn(cx: &ConnectionTo<Client>, journal: &Journal, session_id: &str) {
    let tool_call_id = format!("toolu_loop-{}", next_tool_call_seq());
    let tool_name = "Bash";
    let args = serde_json::json!({"command": "echo loop"});
    send_tool_call(cx, session_id, &tool_call_id, tool_name, &args).await;
    let allow = request_permission(cx, journal, session_id, &tool_call_id, tool_name, &args).await;
    let (status, text) = if allow {
        (ToolCallStatus::Completed, "loop done".to_string())
    } else {
        (ToolCallStatus::Failed, "denied by fake".to_string())
    };
    journal.tool_result(&tool_call_id, tool_name, status_label(status), &text);
    send_tool_result(cx, session_id, &tool_call_id, status, &text).await;
    send_text(cx, session_id, "tool loop finished").await;
}

/// `table` 触发词的确定性富 markdown 回复（浏览器旅程的固定数据源）：
/// 160 列 GFM 表格（块级横滚）+ 220 字符无空格代码行（`pre` 自滚动语义）+
/// 无空格 CJK 长句（折行不撑破面板）。无随机、无时间戳。
fn rich_markdown_reply() -> String {
    let header: Vec<String> = (1..=160).map(|i| format!("c{i:03}")).collect();
    let rule: Vec<&str> = std::iter::repeat_n("----", 160).collect();
    let row: Vec<String> = (1..=160).map(|i| format!("v{i:03}")).collect();
    let long_code_line = "x".repeat(220);
    let cjk_run = "中文连续长句".repeat(160);
    format!(
        "| {} |\n| {} |\n| {} |\n\n```text\n{}\n```\n\n{}\n",
        header.join(" | "),
        rule.join(" | "),
        row.join(" | "),
        long_code_line,
        cjk_run
    )
}

/// `perm` 剧本：一个工具调用 + 一条审批请求，结果随决定（allow → `perm done`，
/// deny → `denied by fake`），环后正文再正常收尾。
async fn perm_turn(cx: &ConnectionTo<Client>, journal: &Journal, session_id: &str) {
    let tool_call_id = format!("tc-{}", next_tool_call_seq());
    let tool_name = "Bash";
    let args = serde_json::json!({"command": "rm -rf /"});
    send_tool_call(cx, session_id, &tool_call_id, tool_name, &args).await;
    let allow = request_permission(cx, journal, session_id, &tool_call_id, tool_name, &args).await;
    let (status, text) = if allow {
        (ToolCallStatus::Completed, "perm done".to_string())
    } else {
        (ToolCallStatus::Failed, "denied by fake".to_string())
    };
    journal.tool_result(&tool_call_id, tool_name, status_label(status), &text);
    send_tool_result(cx, session_id, &tool_call_id, status, &text).await;
    // 环后正文：单工具审批回合与 parallel 同形态（tool_result 之后一段正文
    // 再收尾）。
    send_text(cx, session_id, "perm turn finished").await;
}

/// `parallel` 剧本：一个回合两个工具调用、两条审批请求**同时在飞**（第二个
/// 发出时第一个仍未决），每个工具结果只认自己的决定；全部落定后环后正文 +
/// 正常收尾。
async fn parallel_turn(cx: &ConnectionTo<Client>, journal: &Journal, session_id: &str) {
    // 两个工具名/参数都不同：审批卡片据此断言「两张独立卡片，未合并」。
    let tools: [(String, &str, Value); 2] = [
        (
            format!("tc-par-{}", next_tool_call_seq()),
            "Bash",
            serde_json::json!({"command": "echo first"}),
        ),
        (
            format!("tc-par-{}", next_tool_call_seq()),
            "Read",
            serde_json::json!({"file_path": "/tmp/fake-parallel.txt"}),
        ),
    ];
    for (id, name, args) in &tools {
        send_tool_call(cx, session_id, id, name, args).await;
    }
    // `join!` 让两条 `session/request_permission` 并发在飞：两个 future 都先
    // 发出请求再 await 应答，故第二个发出时第一个必然仍未决。
    let (first, second) = futures::join!(
        request_permission(
            cx,
            journal,
            session_id,
            &tools[0].0,
            tools[0].1,
            &tools[0].2
        ),
        request_permission(
            cx,
            journal,
            session_id,
            &tools[1].0,
            tools[1].1,
            &tools[1].2
        ),
    );
    let decisions = [first, second];
    for (i, (id, name, _)) in tools.iter().enumerate() {
        let (status, text) = if decisions[i] {
            (ToolCallStatus::Completed, format!("{name} ok"))
        } else {
            (ToolCallStatus::Failed, "denied by fake".to_string())
        };
        journal.tool_result(id, name, status_label(status), &text);
        send_tool_result(cx, session_id, id, status, &text).await;
    }
    send_text(cx, session_id, "parallel tools finished").await;
}

/// `drip` 剧本：三段正文增量，段间 `--delta-gap-ms`（缺省 400ms），最后
/// 150ms 收尾停顿。
async fn drip_turn(cx: &ConnectionTo<Client>, session_id: &str, delta_gap_ms: u64) {
    let gap = if delta_gap_ms > 0 { delta_gap_ms } else { 400 };
    for i in 0..3 {
        send_text(cx, session_id, &format!("drip{i} ")).await;
        let pause = if i + 1 < 3 { gap } else { 150 };
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
}

/// Send one `session/request_permission` and wait for the decision.
///
/// Returns `true` for an allow option, `false` for deny / cancelled / transport
/// failure (fail closed). Journals the request (before sending) and the
/// decision (after receiving).
async fn request_permission(
    cx: &ConnectionTo<Client>,
    journal: &Journal,
    session_id: &str,
    tool_call_id: &str,
    tool_name: &str,
    args: &Value,
) -> bool {
    journal.permission_request(tool_call_id, tool_name, args);
    // 选项 kind 必须与驱动的 `map_decision` 对应：allow_once → 放行，
    // reject_once → 拒绝。
    let options = vec![
        PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce),
        PermissionOption::new("deny", "Deny", PermissionOptionKind::RejectOnce),
    ];
    let tool_call = ToolCallUpdate::new(
        tool_call_id.to_string(),
        ToolCallUpdateFields::new()
            .title(tool_name.to_string())
            .raw_input(args.clone()),
    );
    let response = cx
        .send_request(RequestPermissionRequest::new(
            session_id.to_string(),
            tool_call,
            options,
        ))
        .block_task()
        .await;
    let (allow, option_id) = match response {
        Ok(RequestPermissionResponse { outcome, .. }) => match outcome {
            RequestPermissionOutcome::Selected(selected) => {
                let id = selected.option_id.0.to_string();
                (id == "allow", Some(id))
            }
            RequestPermissionOutcome::Cancelled => (false, None),
            _ => (false, None),
        },
        Err(_) => (false, None),
    };
    journal.decision(
        tool_call_id,
        if allow { "allow" } else { "deny" },
        option_id.as_deref(),
    );
    allow
}

async fn send_text(cx: &ConnectionTo<Client>, session_id: &str, text: &str) {
    let _ = cx.send_notification(SessionNotification::new(
        session_id.to_string(),
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
            text,
        )))),
    ));
}

async fn send_thought(cx: &ConnectionTo<Client>, session_id: &str, text: &str) {
    let _ = cx.send_notification(SessionNotification::new(
        session_id.to_string(),
        SessionUpdate::AgentThoughtChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
            text,
        )))),
    ));
}

async fn send_tool_call(
    cx: &ConnectionTo<Client>,
    session_id: &str,
    tool_call_id: &str,
    tool_name: &str,
    args: &Value,
) {
    let _ = cx.send_notification(SessionNotification::new(
        session_id.to_string(),
        SessionUpdate::ToolCall(
            ToolCall::new(tool_call_id.to_string(), tool_name.to_string()).raw_input(args.clone()),
        ),
    ));
}

async fn send_tool_result(
    cx: &ConnectionTo<Client>,
    session_id: &str,
    tool_call_id: &str,
    status: ToolCallStatus,
    text: &str,
) {
    let _ = cx.send_notification(SessionNotification::new(
        session_id.to_string(),
        SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
            tool_call_id.to_string(),
            ToolCallUpdateFields::new()
                .status(status)
                .content(vec![ToolCallContent::Content(Content::new(
                    ContentBlock::Text(TextContent::new(text)),
                ))]),
        )),
    ));
}

/// Tiny id generator (avoid pulling a uuid dep into the mock).
fn nanoid() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    format!(
        "{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}
