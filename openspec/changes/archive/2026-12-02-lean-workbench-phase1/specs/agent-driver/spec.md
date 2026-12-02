## MODIFIED Requirements

### Requirement: AgentDriver abstraction with three implementations

The system SHALL define an `AgentDriver` trait that abstracts driving one third-party coding-agent subprocess: `spawn(config)` producing a session handle that streams `AcpEvent`s, accepts `AcpCommand`s, and cancels on demand. The system SHALL provide three implementations: a `ClaudeDriver` that keeps driving Claude Code through `cc-agent-sdk`, an `AcpDriver` that spawns a native ACP agent (e.g. `gemini --acp`) and speaks the Agent Client Protocol v1 through the `agent-client-protocol` crate, and a `PiDriver` that spawns `pi --mode rpc` and speaks pi's headless RPC protocol (stdio JSONL) — pi 官方无 ACP 支持（讨论 #4444 未立项），故不走通用 ACP 驱动。All three implementations SHALL emit the same `AcpEvent`/`AcpCommand` vocabulary, so downstream consumers need no driver-specific branches.

#### Scenario: Both drivers present the same vocabulary

- **WHEN** the session backend consumes events from any of the Claude, ACP, or Pi drivers
- **THEN** it observes only `AcpEvent` variants (`TextDelta`/`ThinkingDelta`/`ToolStart`/`ToolProgress`/`ToolEnd`/`PermissionRequest`/`Finished`/`Error`/`UsageUpdate`/`ModelChanged`/`ModeChanged`/`AvailableCommands`)
- **AND** no `agent-client-protocol`, `cc-agent-sdk`, or pi-protocol type leaks past the driver module boundary

#### Scenario: Claude driver preserves usage accounting

- **WHEN** Claude Code streams a result carrying `cache_read_input_tokens`
- **THEN** the Claude driver emits an `AcpEvent::UsageUpdate` carrying that count, which a generic ACP driver does not emit for agents that lack it

#### Scenario: ACP driver spawns a native ACP agent

- **WHEN** an agent is configured with `driver = "acp"` and a `command` such as `gemini --acp`
- **THEN** the ACP driver spawns that command as a subprocess, negotiates ACP v1 `initialize`, and streams its `session/update` events translated into `AcpEvent`s

#### Scenario: Pi driver spawns pi in RPC mode

- **WHEN** an agent is configured with `driver = "pi"` and a binary path resolving to the pi CLI
- **THEN** the Pi driver spawns `pi --mode rpc` as a subprocess, correlates JSONL commands and responses, and translates pi's session events into `AcpEvent`s (see `pi-agent` capability for the pi-specific contract)

### Requirement: Open agent registry keyed by kind, not a closed enum

The system SHALL key agents by an open `kind` slug (a string), not by a closed Rust enum. Each agent SHALL declare its driver via a serde tag (`driver = "claude"` for the dedicated Claude driver, `driver = "acp"` for the generic ACP driver). Adding a new native-ACP agent SHALL require only a new `agents.<slug>` config entry or an agents-store row created from Settings, with no code change or recompile. The spawn path SHALL resolve the requested kind dynamically: a kind absent from the config-built registry SHALL be resolved from the agents-store snapshot and spawned with the stored launch definition.

#### Scenario: Adding a native ACP agent is configuration-only

- **WHEN** the user adds `[acp.agents.cursor] driver = "acp", command = ["cursor-agent", "acp"]`
- **THEN** `sebas agent-kinds list` reports `cursor` as reachable when its binary is on `PATH`
- **AND** no Rust code is changed or recompiled

#### Scenario: Store-defined agent is spawnable without restart

- **WHEN** an agent row is created through the Settings surface while the workbench is running
- **THEN** a session created with that kind spawns with the stored definition, with no restart

#### Scenario: ACP agent reaches the same session surface as Claude

- **WHEN** a session is created with a backend hint selecting an ACP agent
- **THEN** the spawned session accepts prompts, streams text and tool events, and answers cancellation exactly like a Claude session

### Requirement: Decision vocabulary has a single shared definition

The cross-driver permission decision set (`allow_once` / `allow_session` / `deny` / `escalate`) SHALL be carried by exactly one shared definition. Each layer that previously declared its own decision type — the ACP driver, the web UI session backend, the native bridge, and the agent policy layer — SHALL use that single definition instead of a parallel declaration, converting only where a boundary's accepted subset genuinely differs. Every boundary SHALL preserve the exact serialized spelling it used before, and SHALL preserve the subset of values it actually sends today; unifying the type SHALL NOT cause any boundary to start sending a value it did not send before. An unrecognized decision value received on the wire SHALL be tolerated as an unknown decision rather than failing the message. The `escalate` downgrade for execution bodies without an escalate equivalent (delivered as `allow_once`, with the downgrade logged) SHALL remain the only semantic adaptation between layers.

#### Scenario: One decision type, not five

- **WHEN** the workspace is searched for types representing a permission decision
- **THEN** exactly one shared definition exists
- **AND** the ACP driver, web UI session backend, native bridge, and agent policy layer all use it
- **AND** no hand-written conversion between parallel decision enums remains

#### Scenario: An existing boundary sends the same values as before

- **WHEN** the workbench answers a permission request owned by an execution body that accepts only a subset of the decision set
- **THEN** the values sent on that boundary are exactly the set sent before the vocabulary was unified
- **AND** an `escalate` decision is delivered as `allow_once` with the downgrade logged

#### Scenario: Serialized spellings are unchanged

- **WHEN** any decision is serialized on the web UI surface
- **THEN** its serialized spelling is byte-identical to the pre-unification spelling

#### Scenario: An unknown decision is tolerated

- **WHEN** a decision value this build does not know arrives on the wire
- **THEN** the message is accepted and the unknown decision is surfaced
- **AND** no parked approval is silently resolved by a decision that could not be interpreted
