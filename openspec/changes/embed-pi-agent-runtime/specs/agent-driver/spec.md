## MODIFIED Requirements

### Requirement: AgentDriver abstraction with two implementations

The system SHALL define an `AgentDriver` trait that abstracts driving one coding-agent execution body: `spawn(config)` producing a session handle that streams `AcpEvent`s, accepts `AcpCommand`s, and cancels on demand. The system SHALL provide three implementations: a `ClaudeDriver` that keeps driving Claude Code through `cc-agent-sdk`, an `AcpDriver` that spawns a native ACP agent (e.g. `gemini --acp`) and speaks the Agent Client Protocol v1 through the `agent-client-protocol` crate, and an embedded pi driver that runs the pi agent runtime in-process for every `driver = "pi"` agent (no subprocess). All implementations SHALL emit the same `AcpEvent`/`AcpCommand` vocabulary, so downstream consumers need no driver-specific branches. The pi driver's in-process behavior is specified in `pi-embedded-runtime`.

#### Scenario: Both drivers present the same vocabulary

- **WHEN** the router consumes events from the Claude driver, the ACP driver, or the embedded pi driver
- **THEN** the event stream is a sequence of `AcpEvent`s and commands are `AcpCommand`s
- **AND** no `agent-client-protocol`, `cc-agent-sdk`, or pi runtime type leaks past the driver module boundary

#### Scenario: Claude driver preserves usage accounting

- **WHEN** Claude Code reports token usage for a turn
- **THEN** the Claude driver emits an `AcpEvent::UsageUpdate` carrying that count, which a generic ACP driver does not emit for agents that lack it

#### Scenario: ACP driver spawns a native ACP agent

- **WHEN** an agent is configured with `driver = "acp"` and a `command` such as `gemini --acp`
- **THEN** the ACP driver spawns that command as a subprocess, negotiates ACP v1 `initialize`, and streams its `session/update` events translated into `AcpEvent`s

#### Scenario: pi driver spawns no subprocess

- **WHEN** an agent is configured with `driver = "pi"`
- **THEN** the driver builds the session in-process and no `pi` command is executed, regardless of any `path` configured for that agent

### Requirement: Honest reachability reporting per kind

The system SHALL provide a `sebas agent-kinds list` command and a webui agent catalog endpoint that report, for each configured agent, its id, display name, reachability, version when available, and a failure cause when unreachable. For subprocess agents the reachability check SHALL probe the configured command's presence and its ability to report a version; for pi agents reachability SHALL follow `pi-embedded-runtime` (provider-based, no binary probe). The webui create-session form SHALL expose one entry per reachable agent plus a `native` entry for the built-in slot, and SHALL mark unreachable agents as unavailable with their cause. The agent catalog endpoint SHALL be the single source of truth for agent availability on the frontend.

#### Scenario: Reachability distinguishes present from absent

- **WHEN** `sebas agent-kinds list` runs and one configured subprocess agent's command is not on `PATH`
- **THEN** that agent reports `reachable=false` with a cause string, while present agents report `reachable=true`
- **AND** the webui dropdown lists only reachable agents

#### Scenario: native kernel appears in the catalog

- **WHEN** the webui requests the agent catalog and the built-in slot cannot serve new sessions (no resolvable provider)
- **THEN** the catalog includes a `native` entry with `reachable = false` and a cause, and the webui marks the native option unavailable with that cause

#### Scenario: pi agent reachability does not probe a binary

- **WHEN** `sebas agent-kinds list` runs for an agent configured with `driver = "pi"`
- **THEN** its reachability is derived from provider configuration and no `pi` binary is looked up or executed

#### Scenario: catalog is the single availability source

- **WHEN** the webui composer renders its agent selector
- **THEN** the available/unavailable state and causes come from the agent catalog endpoint, not from a separate per-execution-body report

#### Scenario: Unsupported driver tag fails fast

- **WHEN** a configuration declares `driver = "foobar"` for an agent
- **THEN** the loader returns a configuration error naming the unsupported driver and refuses to start
