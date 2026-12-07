# agent-driver Specification

## Purpose

把 sebas 的三方 coding-agent 接入抽象成驱动层：`AgentDriver` trait 只描述驱动一个第三方 coding-agent 子进程的契约（`spawn(config)` 产出会话句柄，事件流出、命令流入、按需取消），当前唯一实现是通用 ACP 驱动（用 `agent-client-protocol` v1 驱动任意原生 ACP agent）。驱动事件与命令的防腐层词表由域层的 `sebas-domain::driver::{DriverEvent, DriverCommand}` 承载，下游 webui 只消费该词表，因此逐个新增三方 agent 只改配置、不改代码。内置 `sebas` agent 不走驱动——它在进程内执行、经会话后端缝接入；权限往返统一进入 webui 审查卡。

## Requirements

### Requirement: Legacy `[acp.claude]` block is rejected

Configurations using the legacy `[acp.claude]` table SHALL be rejected at parse time. The TOML deserializer reports the offending `[acp.claude]` line; the loader does not rewrite the block into `[acp.agents.claude]` and does not pick a default on the user's behalf. Configurations that declare only `[acp.agents.<kind>]` tables SHALL continue to load: the `driver` tag MUST be `acp` (the retired `claude` / `pi` tags are rejected at parse time, see the driver abstraction requirement), and no implicit single-agent default is inferred — with no explicit `default` the default kind is the built-in `sebas` slot.

#### Scenario: Legacy `[acp.claude]` block fails parse

- **WHEN** the TOML config contains `[acp.claude]`
- **THEN** parsing fails with an error naming the `[acp.claude]` line and the loader does not produce a `Config`

#### Scenario: New `[acp.agents.claude]` block loads

- **WHEN** the TOML config contains
  `[acp.agents.claude] driver = "acp" command = ["claude-acp", "acp"]`
- **THEN** parsing succeeds and `cfg.acp.agents["claude"]` is set
- **AND** with no other agent configured and no `default` set, `cfg.acp.default` stays unset and the default kind is the built-in `sebas` slot (no implicit single-agent inference)

### Requirement: Driver is a configuration-layer concept, not wire vocabulary

The driver (`acp`) that a configured agent uses SHALL remain a configuration concern, resolved server-side from the agent's config entry. The wire vocabulary for selecting an agent SHALL use the agent's configured name (id) directly, with no driver prefix or namespace; clients SHALL NOT need to know which driver backs a given agent. The `driver` field SHALL NOT appear in any API response payload.

#### Scenario: wire uses agent id, not driver name

- **WHEN** a client creates a session for the agent configured as `[acp.agents.reviewer]` (driver `acp`)
- **THEN** the request carries `agent = "reviewer"`, not `"acp"` or `"acp:reviewer"`

#### Scenario: driver does not leak into API payloads

- **WHEN** `GET /api/agents` is returned for a config with several `driver = "acp"` agents
- **THEN** no entry in the payload contains a `driver` field, and all entries use the same shape

#### Scenario: server resolves driver from agent id

- **WHEN** the backend receives `agent = "codex"` where `[acp.agents.codex] driver = "acp"`
- **THEN** the session spawns through the ACP driver without the client having named the driver

### Requirement: Decision vocabulary has a single shared definition

The cross-driver permission decision set (`allow_once` / `allow_session` / `deny` / `escalate`) SHALL be carried by exactly one shared definition. Each layer that previously declared its own decision type — the ACP driver, the web UI session backend, the sebas bridge, and the agent policy layer — SHALL use that single definition instead of a parallel declaration, converting only where a boundary's accepted subset genuinely differs. Every boundary SHALL preserve the exact serialized spelling it used before, and SHALL preserve the subset of values it actually sends today; unifying the type SHALL NOT cause any boundary to start sending a value it did not send before. An unrecognized decision value received on the wire SHALL be tolerated as an unknown decision rather than failing the message. The `escalate` downgrade for execution bodies without an escalate equivalent (delivered as `allow_once`, with the downgrade logged) SHALL remain the only semantic adaptation between layers.

#### Scenario: One decision type, not five

- **WHEN** the workspace is searched for types representing a permission decision
- **THEN** exactly one shared definition exists
- **AND** the ACP driver, web UI session backend, sebas bridge, and agent policy layer all use it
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

### Requirement: Permission routing through the webui review card

The system SHALL route permission requests from every execution body through the same downstream channel, so a permission request raised by either the built-in sebas agent or an ACP driver SHALL be addressable through the webui review card. The full decision vocabulary is `allow_once` / `allow_session` / `deny` / `escalate`. The `escalate` decision (a one-shot allow carrying the operator's reason) is meaningful only for the sebas kernel; when the owning execution body is an ACP driver, an `escalate` decision SHALL be delivered as `allow_once` and the downgrade SHALL be logged. The system SHALL name, in the `PermissionRequest` the execution body emits, the `request_id` as `<kind-slug>:<raw-id>` so ids from different bodies cannot collide, and SHALL decode it back to the raw id when delivering the answer to the owning body.

#### Scenario: Permission round-trip works for an ACP agent

- **WHEN** a native-ACP agent raises a permission request for a tool the policy gates
- **THEN** the webui shows the review card
- **AND** the chosen decision is delivered to the ACP driver, which answers the ACP permission with the mapped `PermissionOption.kind`
- **AND** the request id carries the kind slug so it is unambiguous across sessions

#### Scenario: escalate falls back to allow-once for an ACP agent

- **WHEN** the operator answers `escalate` on a permission request whose owning execution body is an ACP driver
- **THEN** the decision delivered to that ACP driver is `allow_once` (ACP has no escalate equivalent)
- **AND** the downgrade is logged

### Requirement: Reachability is reported per agent kind

The system SHALL provide a `sebas agent-kinds list` command and a webui agent catalog endpoint that report, for each configured agent, its id, display name, reachability, version when available, and a failure cause when unreachable. The reachability check SHALL probe the configured command's presence and its ability to report a version. The webui create-session form SHALL expose one entry per reachable agent plus a `sebas` entry for the built-in agent, and SHALL mark unreachable agents as unavailable with their cause. The agent catalog endpoint SHALL be the single source of truth for agent availability on the frontend.

#### Scenario: Reachability distinguishes present from absent

- **WHEN** `sebas agent-kinds list` runs and one configured agent's command is not on `PATH`
- **THEN** that agent reports `reachable=false` with a cause string, while present agents report `reachable=true`
- **AND** the webui dropdown lists only reachable agents

#### Scenario: sebas agent appears in the catalog

- **WHEN** the webui requests the agent catalog and the built-in sebas agent lacks provider credentials
- **THEN** the catalog includes a `sebas` entry with `reachable = false` and a cause, and the webui marks the sebas option unavailable with that cause

#### Scenario: catalog is the single availability source

- **WHEN** the webui composer renders its agent selector
- **THEN** the available/unavailable state and causes come from the agent catalog endpoint, not from a separate per-execution-body report

#### Scenario: Unsupported driver tag fails fast

- **WHEN** a configuration declares `driver = "foobar"` for an agent
- **THEN** the loader returns a configuration error naming the unsupported driver and refuses to start

### Requirement: AgentDriver abstraction with a single ACP implementation

The system SHALL define an `AgentDriver` trait that abstracts driving one third-party coding-agent subprocess: `spawn(config)` producing a session handle that streams driver events, accepts driver commands, and cancels on demand. The system SHALL provide exactly one implementation: an `AcpDriver` that spawns a native ACP agent (e.g. `gemini --acp`) and speaks the Agent Client Protocol through the `agent-client-protocol` crate. Every driver implementation SHALL emit the driver vocabulary defined in the domain layer, so downstream consumers need no driver-specific branches. The built-in sebas agent SHALL NOT be an `AgentDriver`: it runs in-process and is reached through the session backend seam.

#### Scenario: The single driver presents the shared vocabulary

- **WHEN** the session backend consumes events from the ACP driver
- **THEN** it observes only driver-vocabulary variants (text delta / thinking delta / tool start / tool progress / tool end / permission request / finished / error / usage update / model changed / mode changed / available commands)
- **AND** no `agent-client-protocol` type leaks past the driver module boundary

#### Scenario: ACP driver spawns a native ACP agent

- **WHEN** an agent is configured with `driver = "acp"` and a `command` such as `gemini --acp`
- **THEN** the ACP driver spawns that command as a subprocess, negotiates ACP `initialize`, and streams its `session/update` events translated into driver-vocabulary events

#### Scenario: Retired driver tags are rejected

- **WHEN** a configuration declares a driver tag the product has retired
- **THEN** the loader returns a configuration error naming the offending tag and refuses to start

### Requirement: Product default agent is sebas

默认 agent SHALL 是内置 `sebas` agent：它恒在、不需配置条目、不需探测二进制。显式 `[acp] default` 永远优先——它指向某个已配置的第三方 agent id；该 agent 不可达时 SHALL 在目录与 spawn 处如实报不可达及原因，不得静默改选内置 agent。系统 SHALL NOT 为解析默认 agent 而探测任何第三方二进制，未设 `default` 时也不做隐式单 agent 推断。随附的示例配置 SHALL 种子一个通用 ACP agent 条目（如 `opencode`）并保持 `default` 缺省，使内置 `sebas` agent 成为默认执行体。

#### Scenario: 未设 default 时默认是内置 sebas agent

- **WHEN** 以随附示例配置启动且未改动 `[acp]` 段
- **THEN** 默认 agent 解析为内置 `sebas` agent，且示例中的 ACP 条目仍在目录中可选

#### Scenario: explicit default still wins

- **WHEN** 配置声明 `[acp] default = "opencode"`（或任何已配置 agent 的 id）
- **THEN** 默认 agent 为该 id

#### Scenario: 显式默认不可达时如实失败

- **WHEN** `[acp] default` 指向的 agent 二进制不在 PATH
- **THEN** agent 目录将其报为不可达并带原因，未显式指定 agent 的新会话创建失败并如实点名缺失
- **AND** 系统不替操作员静默改用内置 `sebas` agent

#### Scenario: 不再探测第三方二进制

- **WHEN** 未设 `default` 且配置中没有任何 `[acp.agents.*]` 条目
- **THEN** 默认 agent 为内置 `sebas` agent，启动不探测任何第三方二进制

### Requirement: Open agent registry keyed by kind, with a built-in sebas entry

The system SHALL key agents by an open `kind` slug (a string), not by a closed Rust enum. Each third-party agent SHALL declare its driver via a serde tag (`driver = "acp"` for the generic ACP driver — the only third-party driver). The built-in `sebas` agent is not a driver-backed agent: it is always present as the built-in execution body and is never resolved through a launch definition. Adding a new native-ACP agent SHALL require only a new `agents.<slug>` config entry or an agents-store row created from Settings, with no code change or recompile. The spawn path SHALL resolve the requested kind dynamically: a kind absent from the config-built registry SHALL be resolved from the agents-store snapshot and spawned with the stored launch definition.

#### Scenario: Adding a native ACP agent is configuration-only

- **WHEN** the user adds `[acp.agents.cursor] driver = "acp", command = ["cursor-agent", "acp"]`
- **THEN** `sebas agent-kinds list` reports `cursor` as reachable when its binary is on `PATH`
- **AND** no Rust code is changed or recompiled

#### Scenario: Store-defined agent is spawnable without restart

- **WHEN** an agent row is created through the Settings surface while the workbench is running
- **THEN** a session created with that kind spawns with the stored definition, with no restart

#### Scenario: ACP agent reaches the same session surface as the built-in agent

- **WHEN** a session is created with a backend hint selecting an ACP agent
- **THEN** the spawned session accepts prompts, streams text and tool events, and answers cancellation exactly like a built-in sebas session
