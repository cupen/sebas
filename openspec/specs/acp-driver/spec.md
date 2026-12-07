# acp-driver Specification

## Purpose
Owns the lifecycle of one ACP agent subprocess per sebas session: spawn, resume through `session/load`, streaming event pump, cancel through the ACP cancel notification, and a guaranteed single terminal event on death. Speaks `agent-client-protocol` v1 over stdio to any ACP agent, and translates its protocol traffic into the neutral driver-vocabulary events and commands the session backend consumes, so the agent underneath can be replaced without changing the backend contract. Enforcement of the protocol boundary and the neutral driver vocabulary belongs to `agent-driver`; the routing-id ↔ agent-session-id correspondence is owned by a separate capability.

## Requirements

### Requirement: Single terminal event guarantee

The system SHALL emit exactly one terminal `DriverEvent::Error{terminal: true}` when a session dies without an explicit `kill`, regardless of the cause (crash, EOF, connect failure).

#### Scenario: Child exit surfaces one terminal event

- **WHEN** the driver loop exits without an explicit `kill` and without a prior terminal event
- **THEN** exactly one `Error{terminal: true}` event is emitted
- **AND** the session entry is removed from the manager's table

#### Scenario: Explicit kill does not emit terminal event

- **WHEN** `kill(session_id)` is invoked
- **THEN** the cancel sender fires
- **AND** the driver loop exits
- **AND** no synthetic terminal error is emitted

### Requirement: Permission reply routing

The system SHALL route `DriverCommand::PermissionReply` to the parked responder for the given `request_id`, bypassing the command channel. A reply for an unknown `request_id` SHALL be logged and dropped without erroring the caller.

#### Scenario: Reply resolves the parked oneshot

- **WHEN** a `PermissionReply { request_id, decision }` arrives and a responder is parked under that id
- **THEN** the responder is removed from the pending map
- **AND** the decision is delivered to the driver's parked permission responder

#### Scenario: Reply for unknown id is dropped

- **WHEN** a `PermissionReply` arrives for a `request_id` with no parked responder
- **THEN** the reply is logged with the set of currently-known request ids
- **AND** the call returns `Ok(())`

### Requirement: ACP session resume through session/load

The generic ACP driver SHALL implement resume for native ACP agents: when a session starts with a load request, the driver SHALL issue the ACP `session/load` request for the persisted session id and continue that conversation. When the agent declines or cannot load the session (unknown id, or the agent does not advertise load capability), the driver SHALL fall back to a fresh session with a new id and report `resumed = false`. A fallback SHALL NOT surface a raw protocol error to the caller.

#### Scenario: ACP resume continues the loaded conversation

- **WHEN** a native ACP agent is spawned in load mode with a persisted session id and the agent supports `session/load`
- **THEN** the driver issues a load for that id, the agent streams the resumed conversation in later prompts, and the spawn reports `resumed = true` with the same routing id

#### Scenario: ACP resume falls back to fresh when the session is gone

- **WHEN** the ACP agent responds to `session/load` with an error (conversation not found)
- **THEN** the driver starts a fresh session with a newly minted id
- **AND** the spawn reports `resumed = false` so the caller can tell the user the old conversation is gone

#### Scenario: Resume is rejected, not faked, for agents without load support

- **WHEN** the driver is asked to load a session but the ACP agent does not support load
- **THEN** resume is handled honestly: the fresh-session fallback applies (never a fabricated successful resume)
- **AND** the caller is informed via `resumed = false`

### Requirement: ACP resume loads by the real ACP session id

The generic ACP driver SHALL accept, in a load request, an explicit ACP session id that differs from the routing session id: when the caller provides the agent's real session id, the driver SHALL issue `session/load` with that id. The driver SHALL report the agent's real ACP session id (from `session/new` or the loaded conversation) back to the caller so the mapping can be persisted. When the load is rejected (unknown id or no load capability), the existing fresh-session fallback with `resumed = false` SHALL apply.

#### Scenario: Load uses the provided ACP session id

- **WHEN** a resume caller supplies an ACP session id distinct from the routing id
- **THEN** the driver issues `session/load` with the provided ACP id
- **AND** on success the routing id is unchanged and `resumed` is `true`

#### Scenario: Fresh spawn reports the agent session id

- **WHEN** a fresh ACP session is created
- **THEN** the spawn outcome carries the agent's real ACP session id (from `session/new`)
- **AND** the routing id maps to it for future resumes

#### Scenario: Rejected real-id load falls back to fresh

- **WHEN** the agent rejects `session/load` for the provided ACP session id
- **THEN** a fresh session starts with a new routing id
- **AND** `resumed` is `false`

### Requirement: ACP config options surface on session establishment

The generic ACP driver SHALL parse the `configOptions` from a `session/new` or `session/load` response and expose the model option (id "model", its select values, and the current value) to the caller as part of the spawn outcome. The driver SHALL NOT hardcode or filter model lists; the agent's response is the source of truth.

#### Scenario: Spawn outcome carries the model option

- **WHEN** an ACP session is established and the agent returns a `model` config option
- **THEN** the spawn outcome carries the model select values and current value
- **AND** a session without a model option reports no model surface

### Requirement: ACP model switch command

The generic ACP driver SHALL accept a session command to set the model and translate it to the standard ACP `session/set_config_option` (`configId = "model"`). A rejected value SHALL surface an explicit error; an agent without the method or option SHALL report the same explicit error.

#### Scenario: SetModel issues set_config_option

- **WHEN** a `SetModel { model_id }` command targets an ACP session
- **THEN** the driver sends `session/set_config_option` with the model value
- **AND** reports success or an explicit model-rejected error

#### Scenario: Unsupported agent reports explicit error

- **WHEN** the agent lacks `set_config_option`/the model option
- **THEN** the driver returns an explicit "model not supported" error instead of failing silently

### Requirement: Cancel via the ACP cancel notification

The generic ACP driver SHALL implement turn cancellation by issuing the ACP cancel notification for the agent's session. Cancellation SHALL NOT require respawning the child: the routing id SHALL stay unchanged and the session SHALL remain usable for subsequent prompts.

#### Scenario: /cancel keeps the session usable

- **WHEN** a `Cancel` command is issued mid-turn
- **THEN** the driver sends the ACP cancel notification for the agent's session id
- **AND** the routing id is unchanged from the workbench's perspective
- **AND** subsequent prompts continue the same conversation
