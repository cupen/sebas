## REMOVED Requirements

### Requirement: Web tool surface

**Reason**: 本期只做必要部分——内置 agent 收敛到六件套，网络工具面停放。`web_search` / `web_fetch` 不再是内置 agent 的能力。

**Migration**: 需要外部检索时由操作员在会话里显式授权 `bash` 调用（受审批门约束）。原实现保留在 `drafts/sebas-agent-v1/`，恢复时整模块挪回并重新接入策略层。

### Requirement: Multimodal and language tool capability declaration

**Reason**: `read_image` 与 `lsp` 依赖可选的多模态与语言服务能力，本期不实现；工具面只保留六件套。

**Migration**: 原实现保留在 `drafts/sebas-agent-v1/`（`tools/image.rs` 与 `LspBackend`）。恢复时挪回并重新声明能力门。

### Requirement: Long-running background work isolation

**Reason**: 该要求的主体是网络抓取等长耗时后台工作，本期既移除了网络工具面，也未实现专用 worktime pool（原文已标注 Deferred）。

**Migration**: 无需迁移——原实现从未落地。若日后恢复网络工具面，再连同专用 pool 一起设计。

### Requirement: LLM channel

**Reason**: 原文钉的是「内核自己说 Anthropic Messages 流式协议」；本 change 把协议实现整体上移到 `sebas-llm`，内核只经客户端缝出网。条款由「LLM channel through the shared client seam」取代。

**Migration**: 无需迁移——出网行为不变（同一 endpoint、同一凭据、无路由层），只是实现归属从内核移到 `sebas-llm`。

## ADDED Requirements

### Requirement: LLM channel through the shared client seam

The system SHALL reach the LLM exclusively through the `sebas-llm` client seam (see the `sebas-llm` capability), which owns the provider protocol, streaming normalization and error classification. The kernel SHALL NOT embed any provider SDK and SHALL NOT implement a provider protocol of its own. The endpoint and credential SHALL come from the workbench's provider settings and SHALL be used directly; there is no routing layer between the session and the provider. Tool call arguments SHALL be assembled from incremental fragments delivered by the stream before any tool executes.

#### Scenario: Tool arguments arrive as fragments

- **WHEN** a streamed response delivers a tool call's arguments as multiple incremental fragments
- **THEN** no tool starts executing before the arguments assemble into valid JSON
- **AND** the executed tool receives the complete argument object

#### Scenario: Direct provider endpoint without a routing layer

- **WHEN** the session is configured with a provider base URL and credential directly
- **THEN** requests are sent to that endpoint
- **AND** no routing layer exists between the session and the provider

#### Scenario: Model calls go through the shared client seam

- **WHEN** a session is configured with a provider base URL and credential
- **THEN** every model call is issued through the `sebas-llm` client seam
- **AND** the kernel contains no provider protocol implementation of its own

## MODIFIED Requirements

### Requirement: Approval-first webui surface and event vocabulary

The system SHALL support the webui as the first approval answerer: it SHALL emit `PermissionRequest` events for policy-gated calls and SHALL define the decision vocabulary that drives the webui review card as the approval seam (permission decision requests) — the `PermissionRequest` event plus a stable policy-decision result outcome (emitted as the `ToolPolicy` event with outcome `allowed_once | allowed_session | escalated | denied | unavailable`). The kernel SHALL NOT render UI itself.

sebas 执行体的事件词汇 SHOULD 包含工具执行进度事件：长时间运行的工具（如 bash）宜在执行期间发出进度事件，供呈现面（webui、IM 卡）在工具开始与结束之间展示活跃状态；进度事件 MUST NOT 计入未读。本变更范围内该词汇已定义但接线为可选后续（proposal 标注「可选」，tasks 未列）——呈现面在事件缺席时按工具开始/结束边界呈现，不得因此视为缺陷。事件词汇的呈现面消费规则沿用既有审批与事件路由语义。

#### Scenario: The approval decision is a distinct event outcome

- **WHEN** a gated call is answered through the webui seam
- **THEN** the kernel ends the permission flow with a stable policy-decision outcome (the `ToolPolicy` event), distinct from a normal tool finish

#### Scenario: long tool call shows progress

- **WHEN** a sebas session runs a tool that takes more than a few seconds and the progress vocabulary is wired
- **THEN** progress events flow to the presentation surface between tool start and tool end, so the turn does not appear frozen

#### Scenario: progress events do not create unread

- **WHEN** progress events arrive while the operator is away
- **THEN** the session unread count is unchanged by them

### Requirement: Streaming event vocabulary

The system SHALL emit incremental events as they occur — text and thinking deltas while streaming, a tool-start event before each tool execution with its name and arguments, and a tool-end event with the result after it completes — using the agent event vocabulary. Policy-gated calls SHALL additionally emit `PermissionRequest` events (and the `ToolPolicy` decision outcome) through the approval seam defined by「Approval-first webui surface and event vocabulary」; the approval surface is the only sanctioned producer of permission-request events.

#### Scenario: Deltas arrive during streaming

- **WHEN** the model streams text or thinking content
- **THEN** corresponding delta events are emitted as each increment arrives, before the turn completes

### Requirement: Uniform tool interface with six-tool base set

The system SHALL expose the six-tool base set — bash, read, write, edit, glob, grep — each declaring its name, usage description, and JSON-schema parameters. Tool outputs SHALL be size-capped with truncation indicated. File-modifying tools (write, edit) SHALL refuse to modify an existing file that was not read earlier in the same session.

#### Scenario: Write without prior read is refused

- **WHEN** the model calls write on a file that exists but was never read in this session
- **THEN** the tool returns a refusal carrying the reason, and the file is unchanged

#### Scenario: Edit with ambiguous match is refused

- **WHEN** the model calls edit and the old text matches zero or multiple locations without replace-all
- **THEN** the tool returns an error stating the actual number of matches, and the file is unchanged

#### Scenario: Glob is capped and ordered

- **WHEN** a glob pattern matches more than one hundred files
- **THEN** the result lists at most one hundred files ordered by modification time and is marked truncated

#### Scenario: Grep is capped

- **WHEN** a grep matches more than two hundred fifty lines
- **THEN** the result carries at most two hundred fifty line matches and is marked truncated

#### Scenario: Read supports paged re-reading

- **WHEN** the model reads a file with an offset and limit
- **THEN** the result contains the requested line range with line numbers

### Requirement: Session lifecycle and concurrency

The system SHALL support creating multiple concurrent agent sessions in one process, each bound to a working directory, accepting prompts and cancellation, and exposing a per-session event stream. The kernel's own session state SHALL live in the hosting process's memory; the kernel SHALL NOT be responsible for persistence. The workbench session store SHALL persist each built-in session's mapping and transcript, and on restart SHALL restore it as a dormant session whose kernel is built lazily on the first message, seeded with the persisted text-only conversation history — tool traffic, notices, errors and model-change receipts are not rebuilt as conversation turns.

#### Scenario: Two sessions do not cross events

- **WHEN** two sessions are created with different working directories and both are prompted
- **THEN** each session's event stream contains only events for its own session id
- **AND** the tool executions of one session never observe the other's working directory

#### Scenario: Session stays usable after a cancelled turn

- **WHEN** a turn is cancelled and the operator prompts the same session again
- **THEN** the new turn executes normally on top of the preserved history

#### Scenario: Restored session seeds the kernel with prior text

- **WHEN** a built-in session is restored after a restart and the operator sends the next message
- **THEN** the kernel is built at that moment with the persisted user/assistant text as its history, adjacent same-role text merged and the oldest pairs truncated to the kernel's message/token budgets
- **AND** tool calls, notices, errors and model-change receipts from the persisted transcript are not replayed as conversation turns
