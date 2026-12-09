## Purpose

Defines the in-process execution body for pi sessions: every `driver = "pi"` agent runs the pi agent runtime inside the sebas core process instead of spawning an external `pi` subprocess, with per-session isolation, spawn-time credential injection, pi-native session persistence, and honest availability.

## ADDED Requirements

### Requirement: pi sessions run in-process

The system SHALL execute every agent configured with `driver = "pi"` — including the built-in `native` slot — inside the sebas core process. No `pi` binary, Node runtime, or npm installation SHALL be required or invoked. Each session SHALL expose the same lifecycle as any other execution body: creation, prompt turns with streaming content, cancellation, model switching, and resumption of a persisted session. The wire vocabulary SHALL be unchanged: the built-in slot keeps its `native` id and `PI` display, and `driver` never appears on the wire.

#### Scenario: pi session completes without a pi binary

- **WHEN** the operator creates a session on the built-in `PI` slot on a host with no `pi` binary and no Node runtime installed
- **THEN** the turn completes with streamed content and reaches a finished state, and no `pi` subprocess is spawned

#### Scenario: operator-defined pi agent also runs in-process

- **WHEN** a configuration declares `[acp.agents.reviewer] driver = "pi"` and a session is created on `reviewer`
- **THEN** the session runs in-process under that agent's resolved `sessions_dir` / `work_dir`, and the wire request names only the agent id `reviewer`

#### Scenario: cancel settles the turn

- **WHEN** the operator cancels an in-flight pi turn
- **THEN** the runtime aborts the turn, the turn reaches its terminal state, and the session remains reusable for a following prompt

### Requirement: Per-session isolation and panic containment

Each in-process pi session SHALL own its execution resources (event runtime and agent state) independently of other sessions and of the host's async runtime. A panic raised inside the pi runtime for one session SHALL be contained: that session SHALL end with a terminal error carrying the panic, and the sebas core process and all other sessions SHALL keep running. Dropping a session (archive, idle reclaim, core shutdown) SHALL release its runtime and not leak threads.

#### Scenario: panic in one session does not take down core

- **WHEN** the pi runtime panics while executing a turn for session A and session B is idle
- **THEN** session A reports a terminal error, session B and the core process remain alive, and a new session can be created afterwards

#### Scenario: dropping a session releases its runtime

- **WHEN** a session is dropped after completion
- **THEN** the threads owned by that session's runtime have exited and no task belonging to it remains scheduled

### Requirement: Credentials are injected in memory at session creation

The system SHALL feed sebas's provider registry into the pi runtime at session creation: provider endpoints via the `models.json` bridge in sebas's own directory (`<SEBAS_HOME>/pi-agent/`), and provider keys via an in-memory credential store scoped to that session's creation. Keys SHALL NOT be written to disk by sebas, SHALL NOT be placed in the process environment, and SHALL NOT appear in argv. Credentials SHALL be resolved once at session creation; a provider change afterwards SHALL affect only sessions created later. sebas SHALL NOT read or write the operator's `~/.pi` directory, and a pi auth store on disk SHALL NOT be required.

#### Scenario: configured provider reaches the upstream without login

- **WHEN** sebas has an Anthropic-protocol provider configured and no pi-side login exists
- **THEN** the pi turn authenticates against that provider's endpoint with that provider's key, and no credential file under any pi directory is created or modified

#### Scenario: keys stay out of disk, env, and argv

- **WHEN** a pi session is created and a turn runs
- **THEN** the provider key does not appear in any file written during the session, in the core process's environment, or in any child process argument list

#### Scenario: credential rotation applies to new sessions only

- **WHEN** the operator changes a provider key while a pi session is running
- **THEN** the running session keeps using the key resolved at its creation, and a session created afterwards uses the new key

### Requirement: Availability reflects provider configuration

The built-in `PI` slot SHALL always be present in the agent catalog and selectable whenever at least one provider in sebas's registry can be resolved to an endpoint and a key. When no such provider exists, the slot SHALL be reported unavailable with an operator-facing cause pointing at Settings → Models; the cause SHALL NOT mention installation, binaries, or environment variable names. The catalog SHALL NOT probe for a `pi` binary or run any `pi` authentication check.

#### Scenario: configured provider makes the slot available

- **WHEN** the operator has configured a provider with an endpoint and key in Settings → Models
- **THEN** the catalog reports `native` as reachable and the composer allows creating a pi session with no further setup

#### Scenario: no provider reports an honest cause

- **WHEN** the provider registry is empty
- **THEN** the catalog reports `native` as unreachable with a cause naming Settings → Models, and the composer shows the slot unavailable with that cause

#### Scenario: availability recovers after configuration

- **WHEN** the operator configures a provider while the page stays open
- **THEN** the next catalog refresh reports `native` reachable without restarting the core

### Requirement: Session persistence and resume

A pi session SHALL be persisted in pi's native session format under the agent's configured `sessions_dir` (default `~/.pi/agent/sessions`), so that sessions created by sebas remain resumable after a core restart. Resuming a session SHALL locate the persisted session by its pi session id and continue its conversation; when the persisted session cannot be found or loaded, the system SHALL fall back to a fresh session with a new routing id, report `resumed = false`, and record the reason — it SHALL NOT claim a successful resume.

#### Scenario: resume continues the persisted conversation

- **WHEN** the operator focuses a persisted pi session after a core restart and sends a message
- **THEN** the runtime loads the saved session and the turn continues the earlier conversation

#### Scenario: missing or corrupt session falls back honestly

- **WHEN** the persisted session file for a routing id is missing or cannot be parsed
- **THEN** a fresh session is created with a new routing id, the spawn reports `resumed = false`, and the fallback reason is logged

### Requirement: pi agent configuration ignores launch keys

`[acp.agents.<name>]` entries with `driver = "pi"` SHALL continue to parse `path` and `args`, and those keys SHALL have no effect: the configuration loads, a startup warning names the ignored keys, and no subprocess is spawned with them. `sessions_dir`, `work_dir`, `display`, and the timeout keys SHALL keep their meaning.

#### Scenario: legacy path and args are ignored with a warning

- **WHEN** a configuration declares `[acp.agents.pi] driver = "pi" path = "/custom/pi" args = ["--provider", "x"]`
- **THEN** the configuration loads, a startup warning states that `path` and `args` are ignored for pi agents, and the session runs in-process

### Requirement: No permission gating on pi sessions

pi sessions SHALL NOT emit permission requests: tool calls execute as the pi runtime executes them, and a permission-mode change request on a pi session SHALL be answered as unsupported (non-terminal), exactly as before. No approval card SHALL be rendered for a pi session.

#### Scenario: tool call runs without an approval card

- **WHEN** the pi runtime issues a tool call during a turn
- **THEN** the tool executes and its result streams back, and no approval card appears in the webui

#### Scenario: mode change is reported unsupported

- **WHEN** the operator changes the permission mode on a pi session
- **THEN** the session reports the mode as unsupported without entering an error state
