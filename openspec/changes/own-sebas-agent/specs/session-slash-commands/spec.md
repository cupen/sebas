## REMOVED Requirements

### Requirement: Session command list is discovered from the agent

**Reason**: 该要求的正文以 `claude` 路径（CLI 初始化握手 `get_server_info()` → `commands`）为一半载体，并点名 `AcpEvent::AvailableCommands` 与 `native` 引擎 slug；`claude` 桥随 `sebas-acp/src/claude/` 与 `vendor/cc-agent-sdk` 整体停放 `drafts/claude-bridge/`，产品内不再有该路径，事件词表也已改名为中立的 `DriverEvent`。首条 scenario 名以 `claude` 命名，按工具规则改名/删 scenario 必须退役旧标题。

**Migration**: 由新增的「Session command list comes from the agent's ACP advertisement」整体接替；仅通用 ACP 路径（`session/update` 的 `available_commands_update`）保留，内置 `sebas` agent 无命令面时按空列呈报。

## ADDED Requirements

### Requirement: Session command list comes from the agent's ACP advertisement

For each ACP-backed session, the system SHALL surface the set of slash commands advertised by the agent. The generic ACP path SHALL parse `session/update` notifications carrying `available_commands_update`. The driver SHALL translate that intake into the stable event vocabulary (`DriverEvent::AvailableCommands`), and the engine SHALL materialize the list into the session snapshot (per-session state, delivered to clients via the existing session payload and update events — no new API endpoint). The source SHALL be the agent's own advertisement — never a hardcoded list. When the agent advertises nothing (the built-in `sebas` agent, older agents), the session's command list SHALL be empty and consumers SHALL treat that as "no command surface", not an error. Re-advertisement (e.g. commands discovered mid-session) SHALL refresh the snapshot.

#### Scenario: generic ACP agent advertises commands

- **WHEN** an opencode-backed session receives `available_commands_update` from the agent
- **THEN** the driver emits the command list event, the snapshot refreshes, and the webui payload exposes it

#### Scenario: no discovery capability degrades honestly

- **WHEN** a session runs on an agent that advertises no command list（如内置 `sebas` agent）
- **THEN** the session snapshot's command list is empty, the composer renders no command palette, and a leading `/` in a submitted message is treated as ordinary prompt text
