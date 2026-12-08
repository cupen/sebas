## MODIFIED Requirements

<!-- note: token 模式无用户库，故「注册用户名」词表与 `bd --actor <username>` 只在 `rbac` 模式成立；token 模式按「视为 root 的人类操作者」处理（评审限制被绕过），评论作者回落 `BEADS_ACTOR`。 -->

### Requirement: Task lifecycle and state machine

A task SHALL progress through the states `open → in_progress → in_review → done`, with `cancelled` as a terminal escape. `open → in_progress` SHALL happen via a claim; `in_progress → in_review` SHALL happen via the session-terminal hook (see「Session-terminal hook advances task」) or an explicit operator action; `in_review → done` SHALL be restricted (see「Close is gated to humans and the designated reviewer」). When auth is configured as `rbac`, a caller identity exists: the workbench resolves the calling principal — the session user for a browser caller, handed to beads as `bd --actor <username>` — and the close restriction is enforced against it. In `token` mode the caller is the single token principal, treated as root. When auth is not configured (key absent or `""`), no caller identity exists to restrict the close: the reviewer metadata stays recorded and displayed, but it is not enforced, exactly as today. The state machine SHALL be expressed in beads' native status vocabulary plus an `in-review` label: `open`/`in_progress` are beads statuses, `in_review` is the presence of the `in-review` label on an `in_progress` issue, `done` is `bd close`, and `cancelled` is `bd close --reason cancelled`.

#### Scenario: New task enters the public queue

- **WHEN** an operator creates a task without specifying an assignee
- **THEN** the task exists as a beads issue with status `open`, no assignee, and no `in-review` label, and appears in the project's unassigned queue

#### Scenario: Claim moves task to in_progress

- **WHEN** an operator or agent claims an `open` task
- **THEN** the issue's status becomes `in_progress`, the assignee is set to the claiming principal, and the task leaves the public queue

#### Scenario: Entering review adds the in-review label

- **WHEN** a task is moved from `in_progress` to review (by the session-terminal hook or by an explicit operator action)
- **THEN** the beads issue gains the `in-review` label and its status remains `in_progress`

#### Scenario: Done removes the issue from the active board

- **WHEN** a human or the designated reviewer closes an in-review task from the workbench
- **THEN** the beads issue is closed via `bd close`, the `in-review` label no longer matters, and the task appears in the collapsed "Done / Cancelled" region
- **AND** auth 未配置或为 `token` 模式时不存在身份判定，任何操作者发出的关闭照常进行（与今天一致）

#### Scenario: Cancellation records the reason

- **WHEN** an operator cancels a task in any non-terminal state
- **THEN** the beads issue is closed via `bd close --reason cancelled`, and the task is shown as cancelled in the collapsed region

### Requirement: Assignee vocabulary is validated at the WebUI boundary

The assignee field SHALL be one of: a registered WebUI username, or a configured agent kind (the set exposed by `/api/agents`). The username vocabulary exists only when auth is configured as `rbac`; in `token` mode (no user store) and when auth is not configured (key absent or `""`) only agent kinds are accepted, exactly as today. The WebUI SHALL validate the assignee before invoking `bd update --assignee` and SHALL reject unknown principals with 400. The same vocabulary applies to the `reviewer` field stored in issue metadata.

#### Scenario: Unknown assignee is rejected

- **WHEN** an operator submits an assign or claim request naming an unregistered user or unknown agent kind
- **THEN** the WebUI returns 400 with the unrecognized principal named and no `bd` invocation occurs

#### Scenario: Agent kind is a valid assignee

- **WHEN** an operator assigns a task to `claude` and `claude` is a configured agent
- **THEN** the assignee is accepted, the beads issue records `claude` as assignee, and the task is shown as held by that agent kind

#### Scenario: Registered username is a valid assignee

- **WHEN** auth is configured as `rbac` and an operator assigns a task to `alice`, a registered WebUI username
- **THEN** the assignee is accepted, the beads issue records `alice` as assignee, and the task is shown as held by that human principal

### Requirement: Close is gated to humans and the designated reviewer

`bd close <id>` SHALL only be invocable through the WebUI by a human operator or by the agent kind named in the issue's `reviewer` metadata field (set at task creation). Any other agent kind calling close SHALL receive 403. Humans bypass the reviewer restriction. The gate depends on a caller identity: when auth is configured as `rbac` the workbench resolves the calling principal (the session user, or the agent kind acting on its behalf) and enforces the gate against it; in `token` mode the single token principal is treated as root — a human operator — so the reviewer restriction is bypassed; when auth is not configured (key absent or `""`) no caller identity reaches the close path, the close path SHALL NOT perform an identity check, and the reviewer metadata SHALL be recorded and displayed but SHALL NOT be enforced — exactly as today.

#### Scenario: Reviewer agent may close

- **WHEN** auth is configured as `rbac`, the issue's reviewer metadata names `claude`, and `claude` calls close
- **THEN** the close proceeds and the task transitions to done

#### Scenario: Non-reviewer agent is refused

- **WHEN** auth is configured as `rbac`, the issue's reviewer metadata names `claude`, and `codex` calls close
- **THEN** the WebUI returns 403 and the beads issue is not modified

#### Scenario: Human always may close

- **WHEN** any human operator (authenticated when auth is configured) calls close on an in-review task
- **THEN** the close proceeds regardless of the reviewer metadata

#### Scenario: auth off performs no identity check

- **WHEN** auth is not configured and any caller issues close on an in-review task
- **THEN** the close proceeds — no identity check gates it and no 403 is produced, exactly as today

### Requirement: Task detail is a two-column page

The task detail page SHALL render a left main column (title, markdown description, comment stream) and a right sidebar (metadata: status/assignee/reviewer/created_at; action buttons; linked-session list). Action buttons SHALL be conditionally rendered by the current state and, when auth is configured as `rbac`, by the caller's identity; in `token` mode and when auth is not configured there is no caller identity and the buttons follow the state alone, exactly as today. A "Start a session for this task" button SHALL always be present for authorized callers and SHALL open the existing session-creation dialog (titled "Advance task bd-XX: <title>") with `task_id` attached.

#### Scenario: Detail page layout

- **WHEN** an operator opens a task
- **THEN** the left column shows title/description/comments and the right sidebar shows metadata, actions, and the session list

#### Scenario: Action buttons follow state and identity

- **WHEN** a task is in progress
- **THEN** the action buttons are "Release", "Enter review" and "Mark done"/"Cancel" as the state allows
- **AND** auth 配置为 `rbac` 时按钮按调用者身份收窄（无权关闭者不渲染关闭动作）；`token` 模式与 auth 未配置时没有身份可依据，按钮只按状态渲染

#### Scenario: Close is hidden from non-reviewer agents

- **WHEN** auth is configured as `rbac` and an agent that is not the designated reviewer views an in-review task
- **THEN** no "Mark done" button is rendered; only "Cancel" is available if permitted
- **AND** `token` 模式与 auth 未配置时无从分辨非评审 agent，"Mark done" 与 "Cancel" 照常渲染（与今天一致）

#### Scenario: Start session opens the creation dialog

- **WHEN** an operator clicks "Start a session for this task"
- **THEN** the existing session-creation dialog opens with title "Advance task bd-XX: <title>" and confirming creates a session whose `session_map.task_id` is set

### Requirement: Task comment stream is beads-backed

The task detail page's comment stream SHALL be backed by `bd comment` / `bd comments`. Each comment SHALL display author (with the same human/agent avatar convention as the assignee), timestamp, and markdown body. Agents MAY post comments via the same endpoint the WebUI exposes to humans; the comment author SHALL be the calling principal — when auth is configured as `rbac` that is the logged-in session user, handed to beads as `bd --actor <username>`; in `token` mode (no user store) and when auth is not configured (key absent or `""`) no login supplies a caller identity and the author is the configured `BEADS_ACTOR` (or beads' default), exactly as today.

#### Scenario: Posting a comment

- **WHEN** an operator or agent posts a comment on a task
- **THEN** the comment is recorded via `bd comment <id>` with the calling principal as author and appears in the stream
- **AND** `token` 模式与 auth 未配置时作者是配置的 `BEADS_ACTOR`（或 beads 缺省），与今天一致

#### Scenario: Comment stream displays author identity

- **WHEN** the stream renders comments from both a human and an agent
- **THEN** each comment shows the avatar type the recorded actor implies, and agent actors carry the `agent` chip

### Requirement: Task board is a three-column kanban

The task panel SHALL render three columns — `Unassigned`, `In progress`, `In review` — plus a collapsed `Done / Cancelled` region. Each column header SHALL show its task count. Cards SHALL support drag-and-drop between columns; a drag SHALL trigger the corresponding state transition (claim, release, add in-review label, close) via the existing HTTP API. Tasks in the `Done / Cancelled` region SHALL NOT be draggable.

#### Scenario: Columns reflect the live state

- **WHEN** the panel renders
- **THEN** each task appears in the column matching its beads state, column counts are accurate, and the done/cancelled region is collapsed by default

#### Scenario: Drag triggers the state transition

- **WHEN** an operator drags a card from `Unassigned` to `In progress`
- **THEN** the WebUI calls claim on that task for the current operator, and on success the card appears in `In progress`

#### Scenario: Drag to done requires the close permission

- **WHEN** a card is dragged from `In review` to `Done`
- **THEN** the WebUI performs the close through the gate stated in「Close is gated to humans and the designated reviewer」: when auth is configured as `rbac` and the caller is neither a human nor the designated reviewer, the close is refused with 403 and the card stays in `In review`; in `token` mode and when auth is not configured the close proceeds as today
