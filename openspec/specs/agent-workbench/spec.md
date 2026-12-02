## Purpose
Defines the project-centric agent workbench: how a project is registered and
persisted, how sessions are attributed to projects, how the turn stream marks
what arrived while the operator was away, what the composer may promise, and how
several projects' agents are driven concurrently.

## Requirements

### Requirement: Project as the organizing unit

A project SHALL be a directory path on a named execution node, normally a git
repository root; the host running the workbench is itself one such node. The
workbench SHALL present projects as the top-level unit, SHALL name the node each
project lives on, and every agent session SHALL be reachable through exactly one
project grouping. Whether a path is usable SHALL be judged by the node the
project names, not by the workbench host.

#### Scenario: register a project

- **WHEN** the operator supplies a directory path for a named node and the path
  is an existing directory on that node
- **THEN** it is registered as a project, appears in the project list naming its
  node, and survives a WebUI restart

#### Scenario: path does not exist

- **WHEN** the operator supplies a path that is not an existing directory on the
  named node
- **THEN** registration is rejected with a message naming the node, the path and
  what is wrong with it, and no project is created

#### Scenario: duplicate registration

- **WHEN** the operator registers a path that is already a project on the same
  node
- **THEN** no second project is created and the existing one is surfaced

#### Scenario: the same path on two nodes is two projects

- **WHEN** the operator registers the same path against two different nodes
- **THEN** two distinct project entries exist, each naming its node, and neither
  is treated as the other

#### Scenario: local registration stays implicit

- **WHEN** the operator registers a path without naming a node
- **THEN** it is registered against the local node, preserving the behavior of
  existing registrations

### Requirement: Project registry persistence is WebUI-owned

The project registry SHALL persist to its own file, separate from the router's
state file. The WebUI SHALL NOT write the router state file, because that file
is rewritten atomically in full by the core on every mutation and concurrent
writers would discard each other's changes.

#### Scenario: registry survives restart

- **WHEN** the WebUI process is restarted after projects were registered
- **THEN** the same projects are listed

#### Scenario: core state untouched

- **WHEN** a project is registered, renamed, or removed
- **THEN** the router state file is not modified

#### Scenario: unreadable registry

- **WHEN** the registry file is absent or cannot be parsed
- **THEN** the workbench starts with an empty project list and reports that the
  registry could not be read, rather than failing to start

### Requirement: Session attribution

A session SHALL record the node and project directory it runs in, and SHALL
group under the project entry that matches both. A session with no recorded
project directory — which is every Feishu-originated session, the only source
of project-less sessions since webui creation always binds a project — SHALL
stay out of the project rail entirely (no Inbox group exists; see「History
group is the archive」in project-session-actions): its conversation is
presented by its originating surface, and it SHALL be placed on the configured
default execution node.

#### Scenario: workbench-started session attributed

- **WHEN** the operator starts a session from a project
- **THEN** that session records the project's node and directory and appears
  under that project

#### Scenario: Feishu session stays on its originating surface

- **WHEN** a session originates in Feishu and has no project directory
- **THEN** it appears in no rail grouping and is not attributed to any
  registered project; its conversation remains on the Feishu surface
- **AND** it runs on the default execution node

#### Scenario: removing a project does not close its sessions

- **WHEN** a project is removed from the registry while it has live sessions
- **THEN** those sessions keep running and remain reachable, and the operator
  is told where they moved

### Requirement: Concurrent projects

The workbench SHALL allow sessions in different projects to be active at the
same time, and switching the displayed project SHALL NOT interrupt, close, or
re-route any other project's session.

#### Scenario: two projects working at once

- **WHEN** a session is working in project A and the operator switches to
  project B and sends a message there
- **THEN** both sessions are working, and project A's session is unaffected

#### Scenario: switching is display-only

- **WHEN** the operator switches the displayed project
- **THEN** no session is closed and no message routing changes

### Requirement: Unseen-turn seam

The turn stream SHALL mark the boundary between turns the operator has already
seen and those that arrived since, showing how many arrived and over what span.
When a session has unseen turns, opening it SHALL position the stream at that
boundary rather than at the newest turn. The seen-boundary SHALL be per-browser
state and SHALL NOT be recorded server-side. The boundary SHALL fall between two turns and SHALL count turns rather than transcript entries, so one agent turn rendered as a single bubble is never split across the seam.

Turns that arrive while their session is focused and the document is visible
SHALL advance the seen-boundary as they render, sharing the unread cursor
semantics with the `session-unread-badge` capability: content the operator has
watched arrive SHALL NOT be flagged by the seam on a later reopen. This holds
in particular for the first exchange of a freshly created placeholder session
(no scroll position to preserve and no prior boundary). The seam SHALL appear
only for turns that arrived while the session was not focused, or while the
page was hidden, or while the operator was scrolled away from the live edge.

#### Scenario: opening a session with unseen turns

- **WHEN** the operator opens a session that received turns since their last
  visit
- **THEN** the stream opens positioned at the boundary, with the boundary
  marked and the count of turns below it stated

#### Scenario: nothing unseen

- **WHEN** the operator opens a session with no turns since their last visit
- **THEN** no boundary is drawn and the stream opens at the newest turn

#### Scenario: boundary is per-browser

- **WHEN** the operator opens the same session from a different browser
- **THEN** that browser's own seen-boundary applies, and the server holds no
  record of either

#### Scenario: the seam never splits a turn

- **WHEN** the operator opens a session whose unseen turns include one long agent turn composed of streamed text, thinking and tool calls
- **THEN** the boundary is drawn above that whole turn and no part of it appears on the seen side
- **AND** the stated count is the number of turns below the boundary, not the number of transcript entries

#### Scenario: watched arrivals leave no seam

- **WHEN** the operator sends a message into the focused, visible session and the reply completes while they remain at the live edge, then closes and reopens the session
- **THEN** no seam boundary is drawn for those turns and no "~N new since you last viewed" marker appears

#### Scenario: first exchange of a placeholder session leaves no seam

- **WHEN** the operator creates a placeholder session, sends the first message, and watches the spawned child's first reply in the focused view
- **THEN** the anchor is established from the empty-stream state and the reply is treated as seen

### Requirement: Composer promises only what the process can do

The composer SHALL deliver every accepted submission to the core over the session channel, in every process configuration, and SHALL NOT accept a message it cannot deliver. When the channel reports the core unreachable, the composer SHALL render disabled with that cause stated, and SHALL become enabled again on reconnection without a manual reload.

The composer SHALL always be in follow-up mode targeting the webui-side focused-session pointer; it SHALL NOT offer session creation — creation lives in the rail's creation dialog. Focusing a session — via the `/api/sessions/{key}/switch` endpoint, the rail creation dialog, or by visiting the session's deep-link page — SHALL update the pointer so that a composer submission follows the focused session. When no session is focused, the workbench SHALL present the no-focus empty state, the composer SHALL render no creation controls, and an explicit hint SHALL direct the operator to the rail's creation entry.

#### Scenario: composer drives in either configuration

- **WHEN** the workbench runs detached or in-process and the core is reachable
- **THEN** the composer is enabled and a sent message reaches the agent in both

#### Scenario: core unreachable disables with a cause

- **WHEN** the session channel reports the core unreachable
- **THEN** the composer is disabled and states that the core is not connected, rather than presenting an enabled control

#### Scenario: no silent discard

- **WHEN** the core is unreachable
- **THEN** no code path accepts a composer submission and reports success

#### Scenario: recovery needs no reload

- **WHEN** the core returns after being unreachable while the page stays open
- **THEN** the composer becomes enabled again without the operator reloading

#### Scenario: focus follows switch and deep-link

- **WHEN** the operator switches to a session (switch endpoint or deep-link page) and then submits the composer
- **THEN** the submission is delivered to that focused session

#### Scenario: no focus means creation mode

- **WHEN** no session is focused (fresh workbench, or the focused session was just closed)
- **THEN** the workbench presents the no-focus empty state, the composer renders no creation controls and no agent selector, and an explicit hint directs the operator to the rail's creation entry instead of offering in-composer creation

#### Scenario: creation mode requires an explicit agent

- **WHEN** the rail creation dialog is open and the operator has not chosen an agent
- **THEN** the dialog's confirm control is disabled until an agent is chosen from the `/api/agents` list — the composer itself renders no agent choice

#### Scenario: no creation chip in the composer

- **WHEN** a session is focused and the operator looks at the composer toolbar
- **THEN** no "new session" control is rendered — a new session can only be started from the rail's creation dialog

### Requirement: Session origin is visible

Each session SHALL show whether it originated in Feishu or in the workbench, so
the operator can tell which surface a conversation started on. **Deferred**：
origin 标签尚未在任何视图渲染（会话行携带 `channel` 字段，UI 未消费）——当前
仅能经会话键形状间接推断；落一个 origin 徽标属小改动。

#### Scenario: origin shown per session

- **WHEN** a session is displayed
- **THEN** its origin is stated as Feishu or workbench（deferred：当前渲染缺位，
  见上）

### Requirement: Project view states real working-copy context

A project's header SHALL show context the operator recognizes about the
directory — its path and, when the directory is a git repository, its current
branch. When that context cannot be read, the header SHALL omit it rather than
showing a placeholder.

#### Scenario: git project shows branch

- **WHEN** the project directory is a git repository
- **THEN** the header shows the path and current branch

#### Scenario: non-git project omits branch

- **WHEN** the project directory is not a git repository
- **THEN** the header shows the path and no branch field appears

### Requirement: Session execution over the native agent kernel

The built-in agent slot (wire id `native`, displayed as `PI`) SHALL execute sessions
through the pi coding agent. The slot SHALL always be present and non-deletable, and
SHALL resolve its launch configuration from the pi agent's configured definition (the
`[acp.agents.pi]` seed or the agents-store row) with pi driver defaults as fallback.
Session creation, the turn loop, the tool set, model switching, and cancellation for
this slot SHALL run in the `pi --mode rpc` child process via the pi driver, under pi's
own semantics: no permission requests or approval cards (pi has no permission system),
pi's tool set and usage reporting, and pi's session persistence. The sebas-agent
in-process kernel SHALL remain in the codebase solely for legacy `agent-*` sessions
(resume and archive read paths); newly created `native` sessions SHALL NOT run on the
kernel.

#### Scenario: WebUI session on the native kernel

- **WHEN** a WebUI create-session request carries `agent = "native"`
- **THEN** the session runs in a pi child process (`pi --mode rpc`) instead of the
  in-process kernel, appears in the WebUI snapshot with project_dir honored and zero
  turns until the first prompt

#### Scenario: Feishu session on the native kernel

- **WHEN** feishu is enabled and a feishu inbound message routes to the built-in slot
- **THEN** the session executes on the pi driver and exists in the same shared
  snapshot visible to the WebUI, with its tool traces and completion text readable
  via the WebUI turn-content API

#### Scenario: Default execution body stays ACP

- **WHEN** no execution-body hint is present (feishu or WebUI default)
- **THEN** the session executes on the ACP bridge as today, preserving behavior

#### Scenario: built-in slot follows the pi agent definition

- **WHEN** the operator customizes `[acp.agents.pi]` (args, sessions_dir) and creates
  a session on the built-in slot
- **THEN** the pi child spawns with that definition, without any process restart

#### Scenario: legacy native sessions keep the kernel resume path

- **WHEN** a previously created kernel session (native key) is reopened or restored
  from archive
- **THEN** it routes to the retained kernel path and its recorded history remains
  readable, while newly created native sessions do not reach that path

### Requirement: Gated call approval on the native kernel

The native kernel SHALL surface gated tool calls (bash / write / edit / apply_patch in Ask mode) as approval requests rather than executing them. When the WebUI is present, the approval SHALL be presented through the WebUI review-card channel; the operator's decision (allow-once / allow-session / deny with reason) SHALL round-trip to the kernel's approver. Failure to answer SHALL fail closed (the call is not executed).

#### Scenario: WebUI answers a native gated call

- **WHEN** a native session requests approval for a gated tool call
- **THEN** the WebUI review card presents it with decision options
- **AND** an allow-once decision lets only that call through, a deny rejects it, and no answer leaves it unexecuted

#### Scenario: No WebUI attached to a native gated call

- **WHEN** a native session requests approval but no WebUI consumer is attached
- **THEN** the request is denied (fail-closed) and the tool call is not executed

### Requirement: Add project via directory browser

The workbench SHALL provide a modal dialog with a server-side directory browser and a manual path input, either of which SHALL register a project directory. The registered project name SHALL be the directory's basename. The system SHALL probe the directory for a git branch after registration.

#### Scenario: add project via directory browser

- **WHEN** the operator clicks the "Browse Directories…" button in the Add Project dialog
- **THEN** the system fetches a directory listing from `GET /api/fs/browse?path=…`, presents it in a navigable tree, and the operator selects a directory, which registers it as a project

#### Scenario: add project via manual path

- **WHEN** the operator types a path into the manual input field and clicks "Add project"
- **THEN** the path is validated and registered, with the same behaviour as the browser path

#### Scenario: project name from directory name

- **WHEN** a project is registered at `/home/user/work/my-repo`
- **THEN** the project name is `my-repo`

### Requirement: New session without prompt

The workbench SHALL support creating a 0-turn placeholder session without requiring a prompt. The placeholder SHALL appear in the session list immediately and SHALL be activated. An ACP child SHALL NOT block creation: focusing a placeholder session that has no live child SHALL start the child in the background — resuming the recorded conversation when the session mapping allows it and reporting honestly when it does not — and the first message SHALL also start the child if focus never did (for example the operator submits from the rail preview without switching). Clicking it SHALL open a creation dialog — the ONLY place an agent can be chosen — which SHALL require an explicit agent choice drawn from `/api/agents` (no implicit or "null" agent), SHALL preselect the target project's remembered default agent when one exists, SHALL carry a permission-mode choice (`ask | edit | allow | auto`) prefilled with `ask` and sent unconditionally on the wire (there is no "agent default = omit the field" path), and MAY carry an optional two-level model choice (provider, then model) drawn from the Settings catalog, preselected per the operator's last-used pair (see「Model selector offers the backend catalog before any session」). Confirming the dialog SHALL create and activate the placeholder; cancelling SHALL create nothing. A failed background start SHALL NOT kill the placeholder: it stays in the list and the failure is surfaced where it happened.

#### Scenario: dialog requires an explicit agent

- **WHEN** the operator opens the creation dialog and has not chosen an agent
- **THEN** the confirm control is disabled until an agent is chosen from the `/api/agents` list

#### Scenario: create empty session from project

- **WHEN** the operator confirms the creation dialog opened from a project row's `+` button
- **THEN** a new session with zero turns is created bound to that project and the chosen agent, the project is selected, the session is activated, and the composer is ready for the first message

#### Scenario: cancel creates nothing

- **WHEN** the operator cancels the creation dialog
- **THEN** no session is created and no focus change occurs

#### Scenario: first message spawns the child

- **WHEN** the operator sends a message into a zero-turn placeholder session whose child was never started (or has not finished starting)
- **THEN** the system spawns the ACP child and the session transitions to working

#### Scenario: dialog carries the permission-mode choice

- **WHEN** the creation dialog is open and the operator leaves the mode dropdown on its prefilled default
- **THEN** confirming creates the session with `mode=ask` on the wire; choosing `edit` creates it with `mode=edit`

#### Scenario: focusing the placeholder starts the child with resume

- **WHEN** the operator focuses a placeholder session that has no live child, and the session carries a persisted conversation mapping
- **THEN** the child starts in the background and continues the recorded conversation, and the session becomes usable without the operator sending a prompt first

#### Scenario: failed background start keeps the placeholder

- **WHEN** the background start of a placeholder's child fails
- **THEN** the session remains in the list as a placeholder and the failure is stated, not silently swallowed

### Requirement: Session archive

The rail session row's overflow menu SHALL be the ONLY operator-facing archive entry: archiving moves the session to the History group and carries the close semantics (the child is killed if active and staged or queued submissions are discarded, which the confirm dialog warns about with the pending count). The focused session's header SHALL render no action buttons and no navigation link — no "All sessions", no Archive, no Close, and no mode switcher. An archived session SHALL be read-only — the operator cannot send messages into it, cannot close it, and cannot switch to it as the active session. An archived session SHALL be restorable to its original project by clicking it in the History group.

#### Scenario: archive a session

- **WHEN** the operator picks archive in a rail session row's overflow menu and confirms
- **THEN** the session is moved to the History group, marked as read-only, and any pending submissions are reported as discarded in the confirm dialog before the action

#### Scenario: restore archived session

- **WHEN** the operator clicks an archived session in the History group
- **THEN** the session is restored to its original project, becomes writable, and is activated

#### Scenario: focused session header offers no actions

- **WHEN** a session is focused and the operator looks at the session header
- **THEN** the header shows display information only — no action buttons, no mode switcher, and no "All sessions" link

### Requirement: History group is the archive

The History group SHALL contain only archived sessions, listed newest-first by archive time. Each archived entry SHALL present the operator label that was current at archive time（改名后归档的会话 SHALL 显示新名，不得回退到更早的自动标题）. The rail SHALL render one group per registered project and SHALL NOT render an Inbox group: every session the webui presents belongs to a project, and the only project-less sessions are Feishu-originated ones, which remain out of the rail entirely and are presented by their originating surface. The History group SHALL show the total count of archived sessions and be collapsible.

#### Scenario: History holds only archived sessions

- **WHEN** the History group is expanded
- **THEN** every session listed has been archived

#### Scenario: History is sorted newest-first

- **WHEN** sessions are archived at different times
- **THEN** the History group lists them in descending order of archive time

#### Scenario: History shows the current label at archive time

- **WHEN** a session is renamed and then archived
- **THEN** the History entry shows the renamed label, not an earlier auto title

#### Scenario: restore keeps the label

- **WHEN** a renamed session is restored from History
- **THEN** it returns to the rail with the same renamed label

#### Scenario: Inbox for unbound sessions

- **WHEN** a session has no project directory
- **THEN** the only such sessions are Feishu-originated ones: it appears in no rail group — the Inbox group does not exist — and History does not list it either; every webui-created session belongs to a project and is listed under it

### Requirement: Archive expiry

The system SHALL permanently delete archived sessions whose `archived_at` timestamp is older than the configured retention period. The default retention SHALL be 30 days, configurable via `[service.webui] archive_retention_days` in the config file. Expired sessions SHALL be removed on WebUI startup and on every session list request.

#### Scenario: expired session cleaned up

- **WHEN** the WebUI starts or the session list is requested and an archived session exceeds the retention period
- **THEN** that session is permanently removed from the archive list

#### Scenario: retention configured

- **WHEN** `[service.webui] archive_retention_days = 7` is set in the config
- **THEN** archived sessions older than 7 days are removed at startup and on list requests

### Requirement: Execution-body availability is stated, not discovered

The composer's execution-body selector and the creation dialog's agent list SHALL
reflect, for each execution body, whether it can serve new sessions in the current
process configuration. The built-in `native` (PI) slot's availability SHALL be
derived from the pi coding agent's presence (its resolved binary), NOT from provider
credentials: provider credentials configured in sebas SHALL NOT gate this slot,
because pi does not require an interactive login to serve sessions. When pi is absent,
the slot SHALL be presented as unavailable with its cause stated and SHALL NOT be
selectable; the remediation copy SHALL point at the pi installation surface
（Settings → Agent 一键安装 pi）rather than credential configuration. When pi is
present but unauthenticated (`pi auth check` not ready), the slot SHALL remain
selectable with the authentication state stated as an advisory cause. Availability
SHALL be derived from the session backend's own report of the execution bodies, not
from the client alone, and SHALL recover without reload when the blocking cause is
resolved while the page stays open. Other execution bodies keep their existing
availability semantics.

#### Scenario: native kernel without credentials shown as unavailable

- **WHEN** the built-in slot cannot serve new sessions because the pi binary is not
  installed (the slot no longer has a credential gate)
- **THEN** the `native` (PI) option is shown as unavailable with the cause stated,
  and submitting a spawn on it is prevented at the surface rather than failing at the
  core

#### Scenario: unavailable cause speaks operator language

- **WHEN** the built-in slot is unavailable because pi is not installed
- **THEN** the visible cause names the remediation surface
  （Settings → Agent 一键安装 pi）and contains no environment variable identifier such
  as `SEBAS_AGENT_PROVIDER_API_KEY`

#### Scenario: pi present but unauthenticated stays selectable

- **WHEN** pi is installed but `pi auth check` reports not_ready, and no sebas
  provider env applies
- **THEN** the slot remains selectable, with the authentication state stated as an
  advisory cause rather than a blocker

#### Scenario: both bodies available

- **WHEN** both the ACP bridge and the built-in slot can serve new sessions
- **THEN** the selector offers both without degradation notices

#### Scenario: availability recovers without reload

- **WHEN** the blocking cause (pi installation) is resolved while the page stays open
- **THEN** the selector offers the built-in slot again without the operator reloading

#### Scenario: native cause names the core env condition

- **WHEN** the native kernel is unavailable because the core process was
  started without `SEBAS_AGENT_PROVIDER_API_KEY` and without
  `SEBAS_AGENT_ROUTER_URL`
- **THEN** the visible cause names at least one of those environment variable
  identifiers and states that it cannot be configured inside the WebUI
- **AND** the cause does not direct the operator to a settings surface（如
  「设置 → 模型」）as a way to enable native

### Requirement: Model selection covers the native kernel

The composer SHALL offer model selection for built-in-slot (native/PI) sessions drawn
from the models the pi child advertises (`get_available_models`, `provider/id`
vocabulary — no hardcoded model table), and a model chosen for such a session SHALL
apply to its subsequent turns via the `set_model` round-trip, with the session's
current model visible afterwards. A native session created with no model chosen — or
with a catalog model that does not map into pi's vocabulary — SHALL run on pi's own
default model, and the composer SHALL NOT show a false "selected" state for it. A
`set_model` failure (for example a model whose provider lacks injected credentials)
SHALL surface as a non-terminal error with the session remaining usable. Sessions on
other execution bodies keep their existing model-selection behavior unchanged.

#### Scenario: native session model dropdown is populated

- **WHEN** the operator opens the model dropdown for a built-in-slot session
- **THEN** it lists the models the pi child advertises rather than being empty

#### Scenario: chosen model applies to subsequent turns

- **WHEN** the operator selects a model on a built-in-slot session and sends a message
- **THEN** the turn runs with the selected model (`set_model` → `ModelChanged`), and
  the session's current model is visible afterwards

#### Scenario: unselected falls back to default

- **WHEN** a built-in-slot session is created with no model chosen
- **THEN** its turns run with pi's own default model and the composer shows no false
  "selected" state

#### Scenario: unmapped catalog model fails honestly and session survives

- **WHEN** a model is applied whose provider has no injected credentials in the pi
  child, and pi rejects it
- **THEN** the failure surfaces as a non-terminal error naming the cause, and the
  session remains usable

### Requirement: Model selector offers the backend catalog before any session

The creation dialog's model selector SHALL offer the catalog the operator configured in Settings — every configured provider's model list, presented as two levels (provider, then model) — so the operator can pick a model for the first turn of a new session. There is no configured default provider/model feeding this preselection: the dialog SHALL preselect, in order, the operator's last-used (provider, model) pair — remembered globally in the browser and written only by a creation-dialog confirmation — when that pair still exists in the catalog; otherwise the catalog's first pair. When the catalog is empty or unavailable, the dialog SHALL NOT offer an empty or fabricated list: it SHALL present an explicit indication that no provider models are configured and direct the operator to Settings → Models to add one. That indication SHALL also state that proceeding without a selection runs the session on the agent's own default model, so the indication does not imply that session creation is blocked when it is not. Catalog changes SHALL be reflected in the dialog without requiring a restart; a remembered pair that has vanished from the catalog SHALL NOT be preselected.

The workbench composer SHALL present the focused session's model selection as a single chip at the composer's bottom-right, offering that session's `available_models`, because a mid-session switch is valid only if the session's execution body accepts the chosen model. The chip SHALL NOT derive its options from the catalog or from another session's `available_models`, and switching a session's model SHALL NOT write the last-used pair remembered for creation. While the focused session's child is starting (the eager start of a placeholder or a re-opened session), the chip SHALL state that startup is in progress rather than claiming no models exist. When the focused session's child has finished starting and exposes no models, the chip SHALL state that honestly rather than rendering an empty menu. The chip SHALL note that its options come from the session's execution body, so an empty provider catalog and a populated chip are not read as a contradiction.

#### Scenario: selector populated before any session

- **WHEN** the operator opens the creation dialog with a non-empty catalog and no last-used pair remembered
- **THEN** the dialog's model selector offers the catalog's models with the catalog's first pair preselected

#### Scenario: provider and model are chosen in two levels

- **WHEN** the creation dialog is open with two providers configured in Settings
- **THEN** the selector first offers the providers, and choosing one offers that provider's models

#### Scenario: last-used pair wins the preselection

- **WHEN** the operator previously confirmed a creation with `openai / gpt-5` and opens the creation dialog again with `gpt-5` still present in the catalog
- **THEN** the selector preselects provider `openai` and model `gpt-5`, not the catalog's first pair

#### Scenario: vanished last-used pair falls back to the first pair

- **WHEN** the remembered last-used pair's model (or provider) no longer exists in the catalog
- **THEN** the selector preselects the catalog's first pair instead, without surfacing the stale pair as an option

#### Scenario: creating writes the memory, session switches do not

- **WHEN** the operator confirms a creation with a chosen (provider, model) pair, or separately switches a focused session's model via the composer chip
- **THEN** only the creation confirmation updates the remembered last-used pair; the session-level switch leaves it untouched

#### Scenario: existing sessions keep session-sourced options

- **WHEN** a session exposes `available_models` and the operator opens the composer's model chip
- **THEN** the chip offers that session's options in a two-level menu grouped by provider, with the current model marked

#### Scenario: no catalog and no session models is stated honestly

- **WHEN** no provider catalog exists and the focused session exposes no models
- **THEN** the creation dialog and the composer chip each present an explicit unavailability indication rather than an empty list

#### Scenario: empty catalog directs the operator to configure one

- **WHEN** the creation dialog opens with an empty or unavailable catalog
- **THEN** the model area states that no provider models are configured and directs the operator to Settings → Models, rather than rendering an empty selector

#### Scenario: empty catalog does not imply blocked creation

- **WHEN** the creation dialog opens with an empty provider catalog while the chosen execution body still serves sessions with its own default model
- **THEN** the indication states that creating now runs on the agent's default model, and the create action remains enabled

#### Scenario: chip without session models is stated honestly

- **WHEN** the focused session exposes no `available_models` after its child has finished starting
- **THEN** the chip presents an explicit unavailability indication rather than an empty menu

#### Scenario: chip states startup in progress

- **WHEN** the focused session's child is starting and has not reported models yet
- **THEN** the chip states that the agent is starting rather than showing "no models available"

#### Scenario: chip names its source

- **WHEN** the operator opens the composer's model chip while no provider catalog is configured
- **THEN** the chip presents the session's own model options and notes they come from the session's execution body

### Requirement: Rail project removal entry

Each project row SHALL expose its remove action inside the row's overflow (`...`) menu. When the project has at least one non-archived session, the removal SHALL be rejected — the backend SHALL refuse the remove request and the dialog SHALL state that sessions must be archived or closed first, naming the session count. When no non-archived sessions remain, confirming the dialog SHALL call `POST /api/projects/{id}/remove` and the project row SHALL disappear from the rail without a page reload; the dialog SHALL present the typed error inline when the backend rejects the removal. Cancelling SHALL leave the registry untouched.

#### Scenario: remove a project from the rail

- **WHEN** the operator removes a project that has no non-archived sessions and confirms the dialog
- **THEN** `POST /api/projects/{id}/remove` is called, the project disappears from the rail, and no page reload is required

#### Scenario: live sessions survive project removal

- **WHEN** a project with live sessions is about to be removed from the rail
- **THEN** the removal is refused with a message naming the session count, so the sessions stay registered under their project until they are archived or closed

#### Scenario: removal rejection surfaces inline

- **WHEN** the backend rejects the removal (core-side error)
- **THEN** the dialog presents the backend's typed error inline and the project row stays in the rail

#### Scenario: cancel leaves the registry untouched

- **WHEN** the operator opens the remove confirmation and clicks cancel
- **THEN** no remove request is sent and the project stays registered

### Requirement: Rail session close entry

Each session row in the workbench rail SHALL expose a close action inside the row's overflow (`...`) menu, with the same semantics as `POST /api/sessions/{key}/close` (kill the child when active, drop the mapping). Closing SHALL require no confirmation for inactive (dormant/done/failed) sessions and SHALL require an inline confirmation for active (starting/queued/working) sessions. When the session being closed has pending submissions, the confirmation SHALL state how many will be discarded and never executed. When the closed session was the focused one, the workbench SHALL return to the no-focus empty state.

#### Scenario: close a dormant session from the rail

- **WHEN** the operator picks Close from a dormant session row's overflow menu
- **THEN** the session is closed immediately, the row disappears, and no confirmation dialog is shown

#### Scenario: closing a working session asks first

- **WHEN** the operator picks Close on a session whose child is still running
- **THEN** an inline confirmation is shown first, and only on confirm is the close request sent

#### Scenario: closing with pending submissions names the loss

- **WHEN** the operator picks Close on a session that has pending submissions
- **THEN** the confirmation states how many pending submissions will be discarded, and closing removes them without delivering them to any later session

#### Scenario: closing the focused session clears the stage

- **WHEN** the operator closes the session that is currently focused
- **THEN** the workbench stage returns to the no-focus empty state and the composer re-enters creation mode

### Requirement: Placeholder session is immediately writable

After the operator creates a 0-turn placeholder session (rail `+` button), the workbench composer SHALL enter follow-up mode for that session — the focused-session pointer SHALL be set so that the first composer submission is delivered to the placeholder via `POST /api/sessions/{key}/message` and SHALL NOT be interpreted as a request to spawn another session.

#### Scenario: first message reaches the placeholder session

- **WHEN** the operator creates a placeholder session from the rail and types a message in the workbench composer
- **THEN** the message is posted to the placeholder session's message endpoint, the session spawns its child, and no second session is created

#### Scenario: composer shows follow-up mode after placeholder creation

- **WHEN** a placeholder session has just been created and focused
- **THEN** the composer renders its follow-up mode (read-only agent label, no execution-backend dropdown) for that session

### Requirement: Session agent binding is immutable

A session SHALL record the agent it was created with, and that binding SHALL NOT change for the lifetime of the session. Any API or channel request that attempts to re-target an existing session to a different agent SHALL be rejected with a typed rejection. Models within the bound agent MAY be changed mid-session via the existing model endpoint; agents themselves are not interchangeable because different agents cannot resume each other's conversation state.

#### Scenario: agent is locked at creation

- **WHEN** a session is created with `agent = "claudecode"`
- **THEN** every subsequent turn for that session runs on `claudecode`, and no request can re-target it to another agent

#### Scenario: attempt to change agent is rejected

- **WHEN** a client sends a request that would change an existing session's agent
- **THEN** the backend rejects it with a typed rejection (4xx) and the session continues on its original agent

#### Scenario: model may change, agent may not

- **WHEN** the operator changes the model on a session bound to `claudecode`
- **THEN** the model change applies to subsequent turns, and the session's agent remains `claudecode`

#### Scenario: UI communicates immutability

- **WHEN** a session is displayed in the workbench or detail view
- **THEN** the bound agent is shown as read-only with a lock affordance and tooltip stating it was chosen at creation, and no agent-switch control is rendered

### Requirement: Composer submissions always deliver

A composer submission that the UI reports as accepted SHALL be delivered to the agent — the system SHALL NOT acknowledge a message and then leave the session without a spawned child. A placeholder session awaiting its first prompt SHALL be identified by an explicit marker, not inferred from optional fields; the first message on such a session SHALL trigger spawn and SHALL NOT be enqueued without a consumer.

#### Scenario: first message on a placeholder spawns the child

- **WHEN** a placeholder session created with any valid `agent` value receives its first composer message
- **THEN** the message spawns the agent child and the session transitions to working, regardless of which agent id was chosen

#### Scenario: accepted means delivered

- **WHEN** `POST /api/sessions/{key}/message` returns 200
- **THEN** the message is either already delivered to a live child, queued on a live spawn that will drain it, or the response was not 200; no code path acknowledges a message that will never be processed

#### Scenario: placeholder marker survives restart

- **WHEN** the daemon restarts after a placeholder session was created
- **THEN** the restored mapping still identifies the session as awaiting its first prompt, and the first post-restart message spawns the child

### Requirement: Project-level default agent

Each project SHALL remember the agent most recently used to create a session under it. When the operator opens the creation dialog for that project, the agent selector SHALL preselect that remembered agent. The default is stored in the project registry and survives a restart.

#### Scenario: default agent follows last use

- **WHEN** the operator creates a session in project A with `agent = "codex"` and later opens project A's creation dialog
- **THEN** the agent selector preselects `codex`

#### Scenario: different projects remember different agents

- **WHEN** project A was last used with `codex` and project B with `claudecode`
- **THEN** project A's dialog preselects `codex` and project B's dialog preselects `claudecode`

#### Scenario: first visit falls back honestly

- **WHEN** a project has no recorded default agent
- **THEN** the selector preselects the first reachable agent and marks no project default as chosen

### Requirement: Pending submissions stack above the composer

The workbench SHALL render the focused session's pending submissions directly above the composer input, in delivery order, without occupying transcript space. Each entry SHALL state its disposition: submissions staged during a spawn SHALL read as combining into the session's first message, and submissions queued behind a running turn SHALL read as waiting, with their position. When the queue is not advancing, the stack SHALL state why — naming the blocking condition (the running turn, or the permission decision the operator owes) and when the wait began — so an idle-looking session with a growing stack is never unexplained. A submission SHALL NOT appear in the transcript until it starts (or is combined at activation); at that moment it SHALL leave the stack and the transcript SHALL show it as a submission entry.

The stack SHALL support removal of any entry and drag-reordering within the entry's own disposition group. Entries carrying priority (`/btw`) SHALL be rendered as priority and SHALL NOT be draggable, and no drag SHALL place a non-priority entry ahead of a priority one. Submitting while entries are pending SHALL append to the stack — it SHALL NOT replace, discard, or silently merge into an existing entry's text.

Rejections of removal or reorder SHALL be handled in two tiers: when the server's post-operation truth has already converged with the operator's intent (a race lost to a concurrent start), the stack SHALL silently reconcile; any other rejection (unknown entry, out-of-range target, priority conflict, or the entry still present after the operation) SHALL surface as a low-severity transient notice naming the entry and the reason — the stack SHALL NEVER fail silently on an operation the server did not perform.

When the session ends or is closed while entries are pending, those entries SHALL be reported as not executed in a single explicit notice naming them (the stack itself disappears with the session, so the notice is the record); the stack SHALL never shrink without an explanation.

#### Scenario: stack renders pending submissions in order

- **WHEN** the focused session has submissions staged during spawn and submissions queued behind a running turn
- **THEN** the region above the composer lists them in delivery order, distinguishing "combining into the first message" from "waiting" with position

#### Scenario: submitting appends instead of replacing

- **WHEN** the operator submits a message while entries are already pending
- **THEN** the new submission appears as an additional stack entry and no existing entry's text is altered

#### Scenario: remove and reorder take effect

- **WHEN** the operator removes a pending entry, or drags a non-priority entry to a new position in its group
- **THEN** the stack reflects the change immediately and still reflects it after the next refresh

#### Scenario: priority entries are pinned

- **WHEN** the stack contains a `/btw` priority entry
- **THEN** it is rendered as priority, cannot be dragged, and no drag can place another entry ahead of it

#### Scenario: a started submission leaves the stack and enters the transcript

- **WHEN** a pending submission starts its turn (or is combined at activation)
- **THEN** it is removed from the stack and appears in the transcript as a submission entry, so the conversation shows what is actually running

#### Scenario: pending entries are not silently dropped at session end

- **WHEN** the focused session fails or is closed while entries are pending
- **THEN** a notice names those entries as not executed, and the stack clears only together with that notice

#### Scenario: the stack explains a queue that is not advancing

- **WHEN** entries have been pending because the running turn is parked on the operator's permission decision
- **THEN** the stack names that condition and when the wait began, instead of rendering bare position labels on a session that looks idle

#### Scenario: deterministic rejection is visible

- **WHEN** a remove or reorder is rejected with a typed error (unknown entry, out-of-range, priority conflict) and the server's pending list still contains the entry
- **THEN** a transient low-severity notice names the entry and the reason, and the stack reconciles to the server's list

#### Scenario: race lost to a concurrent start reconciles silently

- **WHEN** a remove or reorder targets an entry that started its turn between the render and the click, so the server's post-operation list no longer contains it
- **THEN** the stack silently reconciles to the server's list without a notice

### Requirement: Workbench renders the focused session as a conversation

The workbench SHALL render the focused session as a conversation between the
operator and the agent, in transcript order: each submission the operator made
SHALL appear as their own turn, rendered as a lightly tinted block without
card chrome (no border or shadow), and each agent turn SHALL render as a
natural conversation flow — the author label followed by the turn's content
laid out directly in the conversation, not wrapped in a large bubble or card
container. One agent turn SHALL be composed of everything the agent produced
for that turn — the streamed text concatenated in arrival order and its
thinking and tool invocations — and SHALL NOT be rendered as a series of
per-chunk bubbles. Within an agent turn, entries SHALL be split in arrival
order into alternating text runs and process runs: every run of contiguous
thinking/tool entries SHALL become ONE collapsed-by-default process fold
positioned between the text segments at the run's actual position in the
turn (replacing the former single turn-wide fold); each fold SHALL contain
sub-folds — one per thinking segment and one per tool call — each collapsed
by default, titled per the structured-title rule. A tool call's invocation and
its result SHALL render as ONE sub-fold inside the process fold (see
"Tool call blocks merge invocation and result"); there SHALL be no
top-level tool-result block rendered outside the process fold. Process
folds SHALL stay collapsed while their entries stream in, and the fold's
summary row SHALL update live during streaming (the running tool's title and
the entry count); when the operator has expanded a fold, newly streamed
entries of that fold SHALL append in place. A submission SHALL appear in the
conversation only when its turn starts. A turn that terminates in an engine
error — including a refusal result or any `is_error` terminal — SHALL render
a visible error entry in the conversation naming the failure; the operator
SHALL NEVER see a submitted message followed by silence with no agent-side
entry. The error entry's summary label SHALL state the actual failure class
(such as spawn failure or turn stall) rather than a fixed generic string.

Text and thinking deltas that arrive while the turn is in flight SHALL render
into that turn's text run as they arrive — the operator SHALL see partial
agent output while the turn is still running, and SHALL NOT have to wait for
the turn's terminal phase before any of it appears. This live rendering SHALL
be observable in the browser DOM of the focused conversation, not merely in
the server-side transcript.

The collapsed affordance of every process fold and sub-fold SHALL be
a lightweight inline text control — a link-style toggle carrying the fold's
summary (label and count) — and SHALL NOT be rendered as a large button,
bordered block, or card chrome. Clicking the affordance SHALL expand that fold
in place; clicking it again SHALL collapse it. Toggling a sub-fold SHALL NOT
collapse, or otherwise alter the open state of, the process fold that contains
it — no nesting level may make another level's content unreachable.

When the operator expands a sub-fold whose content exceeds the
presentation's truncation threshold, the body SHALL render the truncated
portion together with an explicit truncation notice stating how much was
omitted, plus a "view all" control. The "view all" control SHALL open the
entry's full content in an isolated overlay outside the conversation's scroll
container; closing the overlay SHALL remove its content from the DOM so that
the conversation's scroll surface gains no lasting nodes.

#### Scenario: both sides of the conversation are visible

- **WHEN** the operator opens a session in which they submitted messages across several turns
- **THEN** the workbench shows their submissions and the agent's replies in transcript order, each submission as the operator's own tinted block

#### Scenario: one agent turn is one bubble

- **WHEN** an agent turn arrives as many streamed text chunks plus thinking plus tool invocations
- **THEN** the workbench renders that turn as one continuous natural flow — the text in order with all thinking and tool entries interleaved as collapsed process folds at their positions — and not as a series of per-chunk bubbles nor as a card-wrapped block

#### Scenario: process folds interleave in arrival order

- **WHEN** an agent turn produces text, then a run of thinking and tool entries, then more text
- **THEN** one collapsed process fold sits between the two text segments, at the position where those entries occurred

#### Scenario: folds stay collapsed with a live summary while streaming

- **WHEN** thinking and tool entries stream into a process run while its fold is collapsed
- **THEN** the fold does not open by itself, and its summary row updates live to reflect the running tool and the accumulated entry count

#### Scenario: streamed deltas appear while the turn is still running

- **WHEN** the agent's turn emits text deltas spaced in time and the session is still in its running phase
- **THEN** the deltas already rendered into the turn's text run are visible in the conversation at that moment, before the turn reaches its terminal phase

#### Scenario: an expanded fold appends streamed entries in place

- **WHEN** the operator has expanded a process fold while its turn is still streaming
- **THEN** new entries of that run appear inside the fold as they arrive, without collapsing it

#### Scenario: tool invocations are not mistaken for prose

- **WHEN** an agent turn invokes tools
- **THEN** those invocations are rendered as sub-folds inside their process fold and are distinguishable from the turn's prose

#### Scenario: no tool result renders outside the process fold

- **WHEN** an agent turn completes a tool call whose result entry has landed
- **THEN** the result is reachable inside that call's sub-fold within the process fold, and no separate top-level result block is rendered alongside the process fold

#### Scenario: fold affordance is a lightweight link

- **WHEN** a process fold or a sub-fold renders in its collapsed state
- **THEN** its affordance is a single inline text control carrying the fold's summary, with no large button, border, or card chrome around it

#### Scenario: clicking the affordance toggles the fold

- **WHEN** the operator clicks a collapsed fold's link affordance
- **THEN** the fold expands in place to reveal its body
- **WHEN** the operator clicks the same affordance again
- **THEN** the fold returns to its collapsed summary

#### Scenario: toggling a sub-fold leaves its parent open

- **WHEN** the operator expands a process fold and then expands and collapses a sub-fold inside it
- **THEN** the process fold stays expanded throughout, and the sub-fold's own body is reachable without re-expanding any ancestor

#### Scenario: long entry expands truncated with a view-all escape

- **WHEN** the operator expands a sub-fold whose content exceeds the truncation threshold
- **THEN** the body shows the truncated portion with a notice stating how much was omitted, and a "view all" control

#### Scenario: view-all overlay is isolated from the conversation scroll

- **WHEN** the operator activates "view all" on a truncated entry
- **THEN** the full content opens in an overlay outside the conversation's scroll container, and closing it removes that content from the DOM without changing the conversation's scroll layout

#### Scenario: a submission appears when its turn starts

- **WHEN** a submission is accepted while the agent is still working
- **THEN** it is not rendered as a started turn until its turn actually begins

#### Scenario: a refused turn renders an error entry

- **WHEN** an agent turn ends with a refusal or other `is_error` result that produced no text entries
- **THEN** the conversation shows a visible error entry for that turn following the operator's submission, and the session remains usable for the next submission

#### Scenario: error entries name their failure class

- **WHEN** a turn is force-settled by the stall watchdog
- **THEN** its error entry's summary label identifies the stall (not a generic spawn-failure label), while a genuine spawn failure is labeled as such

#### Scenario: a denied tool result shows a denied marker

- **WHEN** an expanded process fold contains a denied tool result
- **THEN** the denied entry's detail is prefixed with a denied marker consistent with its collapsed title, not an approved marker

#### Scenario: text never wears a process chip

- **WHEN** an agent turn renders its text segments (含 thinking 与正文交错的回合：thinking 前置、正文在后)
- **THEN** 正文段不携带任何「PROCESS …」类过程芯片或折叠提示；过程芯片只出现在过程折叠的收起行与第二级折叠上

#### Scenario: thinking fold is titled and distinguishable

- **WHEN** 一个含 thinking 段的回合按缺省（收起）形态呈现
- **THEN** thinking 段在过程折叠内以标明 thinking 的第二级折叠存在，其收起行与正文段落形态可区分（操作者不展开即可识别此处有 thinking）

#### Scenario: thinking 折叠组展开显示实际内容

- **WHEN** a turn produces thinking entries (element_type `thinking` with non-empty content) and the operator views the process fold in the workbench
- **THEN** the fold shows the thinking text (e.g. the entry content) rather than a generic placeholder, matching the session detail API for the same entries

### Requirement: Workbench is the single conversation surface

The workbench SHALL be the only conversation surface. Selecting a session in the
rail SHALL focus it in place — the operator SHALL NOT be navigated away from the
workbench to a separate detail page. The `/sessions/{key}` deep link SHALL keep
resolving and SHALL render the same workbench with that session focused, so
bookmarks and links keep working. The rail's current-session marker SHALL follow
the focused-session pointer rather than the browser location. Every per-session
action the retired detail page offered — close, archive, and the gated-call
review cards — SHALL remain reachable from the workbench. Selecting a session in
the rail SHALL take effect immediately: the workbench MUST render the selected
session's conversation without waiting for an unrelated session event to refresh
the focus pointer.

#### Scenario: selecting a session keeps the operator in the workbench

- **WHEN** the operator selects a session in the rail
- **THEN** that session becomes the focused one and the workbench renders its conversation without a page change to a different surface

#### Scenario: rail selection renders the conversation immediately

- **WHEN** the operator selects a session in the rail while a different session is displayed, and no other session event occurs
- **THEN** the workbench renders the selected session's conversation within the focus-follow latency of an ordinary session event (no dependence on subsequent unrelated events)

#### Scenario: deep link renders the workbench

- **WHEN** a bookmarked `/sessions/{key}` is opened
- **THEN** the workbench renders with that session focused, rather than a separate detail page

#### Scenario: the rail marker follows focus

- **WHEN** the focused session changes through any supported path
- **THEN** the rail marks the focused session as current regardless of the browser location

#### Scenario: per-session actions stay reachable

- **WHEN** the operator focuses a session whose child is running
- **THEN** close, archive and that session's gated-call review cards are reachable from the workbench

### Requirement: Execution node availability is stated, not discovered

The workbench SHALL show, for each project and session, the node it belongs to
and whether that node is currently online. A node that is offline SHALL be
presented as offline with its cause stated, and the composer SHALL prevent
starting a session against a project whose node is offline rather than failing
on submission. Availability SHALL recover without the operator reloading the
page.

#### Scenario: offline node is visible before submission

- **WHEN** a project's node is offline and the operator opens that project
- **THEN** the project is marked with its node offline and the cause, and
  starting a session from it is prevented at the composer

#### Scenario: availability recovers without reload

- **WHEN** the node comes back online while the page stays open
- **THEN** the project is offered again and starting a session becomes possible
  without a reload

### Requirement: Desired and effective session mode are both visible

A session's desired permission mode and its effective mode SHALL both be visible in the workbench, and the composer mode control SHALL offer the session mode set (ask / edit / allow / auto) with the current desired mode selected.

When two offered mode values map to the same effective behavior on the session's backend (allow and auto both resolving to the agent's bypass level), the mode control SHALL state that equivalence in its option labeling or helper text, so the operator can distinguish the choices without reading the docs. The labeling SHALL NOT change which mode value is sent or how it gates approvals.

#### Scenario: unenforceable mode is shown as such

- **WHEN** a session's execution body cannot enforce the desired mode
- **THEN** the session shows both values and states that the desired mode is not
  enforced

#### Scenario: auto session is distinguishable

- **WHEN** a session runs in `auto` mode
- **THEN** the workbench marks it as ungated so an operator can tell it apart
  from a session that asks for decisions

#### Scenario: 等价模式有标注

- **WHEN** the operator opens the composer mode menu on a claude-driver session (where allow and auto both resolve to bypassPermissions)
- **THEN** the allow and auto options (or their helper text) state that both take effect identically on this backend

### Requirement: Parked remote approvals surface in the workbench

Permission requests that stayed parked while the control plane was away SHALL be surfaced to the operator on return, grouped so that a session waiting on a decision is distinguishable from one that is working. A session waiting on a parked decision SHALL be presented as waiting, not as running. The workbench SHALL rebuild the permission review surface from the read model when a waiting session is opened or reloaded, merging it with realtime push by `request_id` so no request is rendered twice and no push for an already-decided request resurrects a card.

#### Scenario: returning operator sees what is waiting

- **WHEN** the operator returns to a control plane that was away while requests were parked
- **THEN** every session waiting on a decision is presented as waiting, with its parked requests reachable

#### Scenario: waiting is not reported as working

- **WHEN** a remote session is blocked on an unanswered permission request
- **THEN** the workbench does not present it as actively working

#### Scenario: 刷新后审批面从读模型重建

- **WHEN** the page is reloaded while a session has a parked permission request
- **THEN** the permission review surface (allow / deny actions) is presented again for that request without any new push

#### Scenario: 重建与推送按 request_id 幂等合并

- **WHEN** a request was rebuilt from the read model and a push for the same `request_id` arrives
- **THEN** only one decision surface for that `request_id` is shown

### Requirement: Composer toolbar composition

The composer toolbar SHALL place the focused session's read-only agent identity (with the lock affordance) at the bottom-left, and the model chip and submit control at the bottom-right. The bottom-left tool group SHALL carry the session's permission-mode switch, rendered as a compact select: its resting width SHALL fit the selected label (max-content behaviour) within a small cap (about 110px), and its option labels SHALL be Title Case (Ask/Edit/Allow/Auto) — the wire vocabulary stays lowercase. The mode switch SHALL always present a definite value: every session's `desired_mode` SHALL be one of the four control-plane words and SHALL NOT be nullable on the wire or in memory — the `Option<String>` shape is dropped entirely. **The control-plane default is `ask`** — the domain's `SessionMode::#[default]` (every gated action pauses for operator approval). A session created without an explicit mode choice SHALL be stored with `desired_mode = "ask"`, the creation dialog SHALL preselect `ask`, and any pre-existing database row whose stored value is null SHALL be rewritten to `"ask"` by a one-shot startup migration before it is ever projected. There SHALL be no read-path fallback that interprets null as ask — the migration is the single point where null goes away, and every projection afterwards reads the migrated value verbatim. The composer SHALL NOT render an empty or placeholder mode state. The toolbar's left and right tool groups SHALL align on a shared baseline (a stable grid or equivalent), so controls of different intrinsic heights line up horizontally instead of floating apart. The composer SHALL NOT render a settings entry — the app shell owns settings — and SHALL NOT render any creation control; the toolbar mode switch is the mid-session surface, and the creation dialog owns the creation-time choice.

Each of the four control-plane words SHALL map to a definite executor behaviour on every supported agent, or produce an explicit typed report that the executing body cannot honour it:

- **claude**: `ask` maps to the driver's Default permission mode (every gated action asks), `edit` maps to AcceptEdits, `allow` and `auto` map to BypassPermissions; the mapping SHALL be applied both at spawn time (via the driver's argv choice) and mid-session (via the driver's runtime SetMode command) so switching takes real effect.
- **generic ACP agents**: the ACP protocol carries no permission-mode vocabulary; a mode switch SHALL surface an explicit typed notice that the mode cannot be applied to this body and the session's previous mode SHALL remain in effect. The system SHALL NOT pretend the switch succeeded.
- **native (agent-*) sessions**: mode switching SHALL surface an explicit typed unavailability report; the system SHALL NOT pretend the switch succeeded.

#### Scenario: toolbar places identity left, actions right

- **WHEN** a session is focused and the composer renders
- **THEN** the locked agent identity appears at the bottom-left and the model chip and submit control appear at the bottom-right

#### Scenario: mode select is compact and titled

- **WHEN** the operator inspects the composer's mode switch
- **THEN** the select hugs its label within the small width cap, the options read Ask/Edit/Allow/Auto, and switching still sends the lowercase wire value

#### Scenario: unset mode is stored and rendered as Ask

- **WHEN** the operator creates a session without explicitly choosing a mode
- **THEN** the session is stored with `desired_mode = "ask"`, the composer presents Ask as the selected mode, and any subsequent read (list, detail, composer binding) returns `"ask"`

#### Scenario: legacy null mode is migrated to ask at startup

- **WHEN** the binary starts against a database whose session rows contain a null `desired_mode`
- **THEN** a startup migration rewrites those rows to `"ask"` before any projection is served, and every subsequent read (list, detail, composer binding) observes `"ask"` — no read-path fallback for null remains in the code

#### Scenario: mode switch on an agent that cannot honour it

- **WHEN** the operator switches the mode on a generic ACP or native session
- **THEN** the system surfaces a typed notice that the executing body cannot apply the new mode, and the session's previous mode remains in effect

#### Scenario: toolbar rows share a baseline

- **WHEN** the toolbar renders controls of different intrinsic heights (select, chip, icon button)
- **THEN** the groups align on one horizontal baseline with no control sitting visibly higher or lower than its neighbours

#### Scenario: no mode control in the composer

- **WHEN** a session is focused and the operator inspects the composer toolbar
- **THEN** the permission-mode switch renders in the toolbar's left tool group as a compact select（本场景随 spec 漂移修正改写：mode 切换已自会话头迁入 composer 底沿左端，本 delta 以代码现状为基线——创建期选择仍归创建对话框）

#### Scenario: no settings entry in the composer

- **WHEN** the operator inspects the composer toolbar
- **THEN** no settings control is rendered; settings remain reachable from the app shell's sidebar entry

### Requirement: Submit control reflects submission and turn state

The composer's submit control SHALL reflect the state of the input and the focused session's turn:

- empty input and no in-flight work: the control SHALL render disabled;
- non-empty input and no in-flight work: the control SHALL render as the enabled send affordance;
- a submission POST in flight: the control SHALL render an in-progress indication instead of the send affordance;
- the focused session has a turn in flight and the input is empty: the control SHALL render as a stop affordance, and activating it SHALL request cancellation of the session's in-flight turn;
- the focused session has a turn in flight and the input is non-empty: the control SHALL render a queued affordance, and submitting SHALL enqueue the submission via the existing turn queue without dropping or replacing pending entries;
- the focused session's child is starting (spawn requested or in flight, no live turn yet) with the input non-empty: the control SHALL render a starting affordance that is visually distinct from the queued affordance — the submission is staged for the starting child, and the workbench SHALL NOT present it as queued behind a running turn;
- when the turn ends (or the cancel completes), the control SHALL return to the send affordance.

"Turn in flight" SHALL mean the core-side truth that a turn occupies the session — a working phase OR a spawn window OR a turn parked on a pending permission request OR the accepted-receipt phase (the operator's submission has been accepted and recorded as the newest transcript entry while no agent output entry has landed yet) — and SHALL NOT be derived from a display-only status slug that renames those states (e.g. waiting). While the turn is in flight only because the session awaits the operator's permission decision, the control SHALL additionally indicate that the session is waiting on the operator, so submitting reads as queueing behind an answerable prompt rather than disappearing into an unexplained queue.

#### Scenario: empty input is disabled

- **WHEN** the input is empty and the focused session has no turn in flight
- **THEN** the submit control is disabled

#### Scenario: typed input enables send

- **WHEN** the operator types into the composer and the focused session has no turn in flight
- **THEN** the submit control becomes the enabled send affordance

#### Scenario: submission in flight shows progress

- **WHEN** a submission POST is in flight
- **THEN** the control shows an in-progress indication and returns to the send affordance when the request settles

#### Scenario: streaming with empty input offers stop

- **WHEN** the focused session is streaming a turn and the input is empty
- **THEN** the control renders as a stop affordance; activating it sends the cancel request and the control returns to the send affordance once the turn is no longer in flight

#### Scenario: accepted receipt without agent output offers stop

- **WHEN** the focused session's newest transcript unit is the operator's just-accepted submission, no agent output entry has landed, and the input is empty
- **THEN** the control renders as a stop affordance; activating it requests cancellation of the accepted turn instead of leaving the operator without a self-service exit

#### Scenario: streaming with text offers queueing

- **WHEN** the focused session is streaming a turn and the input is non-empty
- **THEN** the control renders a queued affordance and submitting appends the text to the pending stack

#### Scenario: starting child stages rather than queues

- **WHEN** the focused session's child is starting and the operator submits a message
- **THEN** the control renders the starting affordance, distinct from the queued affordance, and the message is staged for the child that is starting

#### Scenario: cancel does not drop pending submissions

- **WHEN** the operator cancels the in-flight turn while pending submissions are queued
- **THEN** the in-flight turn is interrupted and the pending submissions remain queued

#### Scenario: submission while a permission prompt is parked queues visibly

- **WHEN** the focused session's turn is parked on a pending permission request and the operator submits a message
- **THEN** the control shows the queued affordance together with an indication that the session waits on the operator's decision, and the submission lands in the pending stack instead of silently displacing the perceived send

#### Scenario: stop stays reachable while parked

- **WHEN** the focused session's turn is parked on a permission request and the input is empty
- **THEN** the control renders as a stop affordance so the operator can cancel the parked turn without hunting for the approval card

### Requirement: Workbench layout is resizable

The workbench SHALL expose two draggable boundaries: between the project rail and the main area (rail width adjustable within a bounded range), and between the conversation stage and the composer (composer height adjustable within a bounded range, the stage taking the remainder). Both dimensions SHALL persist locally in the browser and SHALL be restored on the next load without server round-trips. On narrow screens the workbench SHALL degrade to the fixed layout without draggable boundaries.

#### Scenario: dragging changes the rail width

- **WHEN** the operator drags the rail/main boundary
- **THEN** the rail width follows the pointer within the allowed range and the main area takes the remainder

#### Scenario: dragging changes the composer height

- **WHEN** the operator drags the stage/composer boundary
- **THEN** the composer height follows the pointer within the allowed range and the conversation stage keeps the remainder scrollable

#### Scenario: dimensions survive a reload

- **WHEN** the operator reloads the page after resizing
- **THEN** the rail width and composer height are restored to the persisted values

#### Scenario: narrow screens degrade

- **WHEN** the viewport is narrower than the breakpoint
- **THEN** the boundaries are not draggable and the layout falls back to the fixed arrangement

### Requirement: Workbench regions read as floating islands

The workbench SHALL visually separate its regions by layering, not by hard rules: the app background SHALL use a distinct canvas tone, and the rail, conversation stage, and composer SHALL render as rounded surfaces set off from the canvas by spacing. Draggable boundaries SHALL present no affordance at rest and SHALL reveal a drag affordance on hover. The treatment SHALL respect the design tokens and the reduced-motion preference.

#### Scenario: regions are separated by spacing and tone

- **WHEN** the workbench renders
- **THEN** the rail, conversation stage, and composer read as distinct rounded surfaces against the canvas tone rather than areas divided by hard full-height rules

#### Scenario: drag affordance appears on hover

- **WHEN** the operator hovers a draggable boundary
- **THEN** a drag affordance appears; at rest the boundary shows no persistent affordance

### Requirement: Assistant turn identity shows the bound agent

The author identity of each assistant turn SHALL display the display name of
the agent kind bound to the session (e.g. `Claude Code`), resolved from the
agent catalog (`/api/agents`) by the session's `agent_kind`; the reserved
`native` kind SHALL display its catalog name. When no display name is
available the raw slug SHALL be shown. The avatar remains text-form (icon
graphics are out of scope).

#### Scenario: agent display name is shown

- **WHEN** the focused session is bound to an agent kind whose catalog
  display name is `Claude Code`
- **THEN** the assistant turns' author label reads `Claude Code` rather than
  a generic `assistant`

#### Scenario: missing display falls back to slug

- **WHEN** the agent kind has no display name in the catalog
- **THEN** the author label falls back to the raw `agent_kind` slug

### Requirement: Operator submission receipt

After the operator's submission is accepted by the server (the entry is
present in the session payload) and before the agent's output for that turn
begins arriving, the operator's message SHALL show a low-key receipt badge
indicating the message was received. The badge SHALL disappear once entries
of the agent's reply turn start arriving. The badge is a visual hint only —
it SHALL NOT change turn ordering or persistence semantics.

#### Scenario: badge shows while waiting

- **WHEN** the operator sends a message and the server has accepted it, but no agent output entries for the reply turn have arrived yet
- **THEN** the operator's message block shows the receipt badge

#### Scenario: badge clears when the reply streams

- **WHEN** the first entry of the agent's reply turn arrives
- **THEN** the receipt badge on the operator's message disappears

### Requirement: Process fold titles summarize entries

Tool entries SHALL carry an optional structured `title` on the wire
（`TurnEntry` 增可选字段，缺省 None，旧持久化条目无需迁移）, built by the
backend as the tool name plus its key argument (e.g. the path a `read` call
reads). Tool entries SHALL likewise carry an optional `tool_use_id` on the
wire, taken from the upstream tool-call identifier, so that a tool call's
invocation and result entries can be paired without positional guessing.
Each sub-fold's collapsed title SHALL show the entry's `title` when present;
thinking folds show a generic stable label. Titles
longer than the title area SHALL be middle-truncated（保留首尾、中部省略号）.
Entries without a title SHALL fall back to a generic label.

#### Scenario: tool fold shows name and path

- **WHEN** a `read` tool call entry with title `read · src/main.rs` renders
  inside the process fold
- **THEN** its sub-fold's collapsed title shows the tool name and
  the path

#### Scenario: long title is middle-truncated

- **WHEN** an entry title is longer than the fold title area allows
- **THEN** the title is displayed with head and tail preserved and the
  middle replaced by an ellipsis marker

#### Scenario: legacy entries fall back

- **WHEN** a persisted tool entry predates the `title` field (absent/None)
- **THEN** its fold falls back to a generic label (e.g. the tool count-free
  form) without errors

#### Scenario: tool call entries carry their upstream call id

- **WHEN** a tool invocation is projected into the transcript
- **THEN** its entry carries the upstream `tool_use_id`, and the paired result entry carries the same id

### Requirement: Conversation incremental sync

The workbench SHALL fetch conversation entries incrementally using the
entries' monotonic positions as the sync cursor. The workbench SHALL keep an
in-memory cursor per session — the highest position it currently renders.
The first fetch of a session within a page lifetime (initial load, deep
link, F5 reload, or a session never focused before) SHALL fetch the full
sequence; every subsequent fetch of that session (WebSocket-event refetches,
post-action refetches) SHALL request only entries after the cursor and
append the result to the locally rendered sequence. Cursors SHALL be
per-session and survive session switching within the page lifetime; a page
reload resets all cursors (the next fetch is full again). The cursor SHALL
advance only after a successful merge; a failed fetch SHALL keep the local
sequence and cursor unchanged.

#### Scenario: first fetch is full

- **WHEN** the operator focuses a session for the first time in this page
  lifetime
- **THEN** the workbench fetches and renders the full entry sequence from
  position 0

#### Scenario: refetch is incremental and appends

- **WHEN** a WebSocket event triggers a refetch of the focused session
  whose local cursor is position N
- **THEN** the workbench requests entries after N and appends only the new
  entries to the rendered sequence, without re-rendering or re-fetching
  earlier entries

#### Scenario: switching sessions keeps per-session cursors

- **WHEN** the operator switches between two focused sessions and back
- **THEN** each session resumes from its own cursor (incremental), not a
  full refetch, as long as the page has not reloaded

#### Scenario: failed fetch does not advance the cursor

- **WHEN** an incremental fetch fails (network or server error)
- **THEN** the local sequence and cursor stay unchanged, and the next
  successful refetch resumes from the same cursor without gaps

#### Scenario: reload resets cursors

- **WHEN** the page is reloaded (F5) and the same session is reopened
- **THEN** the first fetch is full again (no stale localStorage cursor)

### Requirement: Rail selection hierarchy is visually distinct

The rail SHALL render the project-selection highlight and the focused-session
marker as visually distinct states: the focused-session marker SHALL keep the
accent treatment (accent background), while the selected project row SHALL
emphasize with a neutral treatment (elevated surface and brighter text, not
the accent color). When a project row and a session row are highlighted at
the same time — including the session focused inside the selected project —
the two states SHALL be distinguishable at a glance. The selected-project
semantics are unchanged: the highlight still names the project the workbench
is displaying.

#### Scenario: project selection and focused session are both visible

- **WHEN** the operator selects a project whose session is the focused one
- **THEN** the project row and the session row are both highlighted, and the two highlights use clearly different visual treatments rather than the same accent style

#### Scenario: focused-session marker keeps the accent

- **WHEN** a session becomes the focused session
- **THEN** its rail row keeps the accent-background marker regardless of any project selection state

#### Scenario: selected project uses neutral emphasis

- **WHEN** the operator selects a project row
- **THEN** the row is emphasized with a neutral surface and brighter text and is not rendered with the accent background used by the focused-session marker

### Requirement: Creating a session lands focus on the placeholder

Confirming the new-session dialog SHALL leave the target project's group
expanded (or expand it), make the new placeholder's rail row visible and
marked as the current session, and move keyboard focus into the composer
input so the operator can type the first message immediately. The creation
flow SHALL NOT collapse the project group it was opened from.

#### Scenario: project group stays expanded after creation

- **WHEN** the operator confirms the creation dialog opened from an expanded project row
- **THEN** the project group remains expanded and the new session row is visible under it

#### Scenario: placeholder row is selected

- **WHEN** the creation dialog is confirmed
- **THEN** the new placeholder's rail row is marked as the current session

#### Scenario: composer input has keyboard focus

- **WHEN** the creation dialog is confirmed and the workbench renders the placeholder
- **THEN** the composer text input holds keyboard focus and the first keystroke goes into it

### Requirement: Workbench chrome density and alignment

The workbench layout SHALL keep the rail, conversation stage, and composer visually adjacent: the draggable boundary between rail and main area SHALL be slim (at most 8px rendered divider), the conversation stage and the composer SHALL share the same horizontal inset so their left and right edges align, and the vertical gap between the stage and the composer SHALL be minimal. On viewports at least 1440px wide, the rail SHALL default to 280px with a drag ceiling of 520px, sized so a session row title keeps at least 12 CJK characters visible at the standard title size.

#### Scenario: edges align between stage and composer

- **WHEN** the workbench renders with a focused session
- **THEN** the conversation stage and the composer share the same left and right edges

#### Scenario: slim divider

- **WHEN** the rail is resized
- **THEN** the visible divider between rail and main area stays within 8px

#### Scenario: rail shows twelve CJK characters

- **WHEN** a rail session row has a 12-character Chinese title and the rail is at its default width on a viewport of at least 1440px
- **THEN** the title is visible without truncation

### Requirement: Focused session drives project context

When the workbench focuses a session (via a rail session click, creation landing, or restore activation), the main region's project context (title and project scope) SHALL follow the focused session's project immediately — without requiring the operator to click the project row. Clicking a project row SHALL continue to select the project independently.

#### Scenario: rail 切换会话后项目标题跟随

- **WHEN** the operator clicks a different session row in the rail while a project context is not selected
- **THEN** the main region's project title shows the focused session's project without any further interaction

#### Scenario: 新建会话落地后项目标题跟随

- **WHEN** a new session is created and focus lands on its placeholder
- **THEN** the main region's project title shows the session's project immediately

#### Scenario: 项目行点击仍独立生效

- **WHEN** the operator clicks a project row itself
- **THEN** the project context switches to that project as before (existing behavior preserved)

### Requirement: Stop reply fully settles the turn

Stopping a turn SHALL be a full settlement: the turn's end SHALL append a visible transcript entry stating the turn was stopped (an error-class entry with a readable cause), and the stop control SHALL disappear once the turn has settled. The settled state SHALL be stable across page reloads — a reloaded page SHALL NOT present a stopped turn as still in flight.

#### Scenario: 停止后 transcript 有停止条目

- **WHEN** the operator stops an in-flight turn
- **THEN** the conversation shows a transcript entry stating the turn was stopped, instead of the user's message silently hanging

#### Scenario: 停止控件随回合结算消失

- **WHEN** a stopped turn has settled (no in-flight phase and no parked approvals)
- **THEN** the composer no longer shows the stop control

#### Scenario: 刷新后不复活在飞状态

- **WHEN** the page is reloaded after a turn was stopped and settled
- **THEN** the session is presented as idle (no stop control), regardless of the pre-reload presentation

### Requirement: Rail expansion state is persistent and predictable

The rail's project expansion (which projects show their session list) SHALL be persisted in the browser and restored on reload. A project whose session is focused SHALL be presented expanded by default when no persisted state exists for it. Expansion SHALL NOT change on its own across refreshes or focus changes.

#### Scenario: 展开状态跨刷新保持

- **WHEN** the operator expands a project's session list and reloads the page
- **THEN** the project's session list is still expanded

#### Scenario: 聚焦会话所在项目缺省展开

- **WHEN** no persisted expansion state exists and a session of project P is focused
- **THEN** project P's session list is shown expanded on load

#### Scenario: 无操作不自行收起

- **WHEN** the page is reloaded with no operator interaction on the rail
- **THEN** the expansion state does not differ from the persisted state

### Requirement: Session status lives in one place

Session-lived status SHALL be presented exactly once, on the rail: each session row SHALL carry a compact coloured dot keyed by the session's status slug (starting, queued, working, waiting, done, failed, dormant), using the existing `--sebas-status-*` token set. The same session's status SHALL NOT be re-expressed in the conversation stage — the session-head card SHALL present identity and action affordances (chat, agent, model, mode, actions) and SHALL NOT render a status badge (no `<sebas-status-badge>` with the session's slug/label/glyph), SHALL NOT render a status-coloured border, banner, or equivalent treatment. The project header SHALL NOT render a session-count badge, an active/idle pill, or a second copy of the focused session's status badge; a focused-session link MAY keep the session's stable chat identity as the anchor text, but SHALL NOT re-express the session's status slug. Message-level queueing SHALL remain an attribute of the message surface (the pending stack above the composer) and SHALL NOT be projected onto any session-level chrome — no header, banner, or rail text SHALL label a session as "queued" because of queued messages. The `<sebas-status-badge>` component itself MAY remain for other views that still use it; this requirement governs the workbench surface only.

#### Scenario: rail dot reflects each session's status slug

- **WHEN** the rail lists sessions in mixed states (e.g. one working, one queued, one failed)
- **THEN** each row carries the coloured dot matching its own slug, and that dot is the only per-row expression of status

#### Scenario: session-head card renders no session-status treatment

- **WHEN** the operator focuses a session whose slug is `queued`, `working`, `waiting`, or any other
- **THEN** the session-head card renders identity (chat / agent / model / mode / actions) without a `<sebas-status-badge>` for the session status, without a status-keyed border, banner, or color

#### Scenario: project header has no session-count or status-badge copies

- **WHEN** the operator views the workbench with sessions in any state
- **THEN** the project header renders the project name, execution node chip, and branch pill, and SHALL NOT render a `X sessions` count, an `active`/`idle` pill, or a `<sebas-status-badge>` inside the focused-session link

#### Scenario: queued messages do not leak into session chrome

- **WHEN** a session has queued messages while its own slug is `working`
- **THEN** the queued count appears only in the pending stack above the composer; nothing on the session row, session-head card, or project header marks the session itself as queued

### Requirement: Compact island spacing

The workbench's floating surfaces SHALL be separated by the compact spacing token (8px): the gap between the project rail and the main area, and the seam between the conversation stage and the composer, SHALL each present as a narrow breathing space rather than a wide band; the stage column and the composer column SHALL share identical horizontal padding so their content edges line up. Reducing the gaps SHALL NOT eliminate the draggable boundaries — both resize affordances SHALL remain reachable.

#### Scenario: rail and main area sit close together

- **WHEN** the operator views the workbench at desktop width
- **THEN** the space between the rail island and the main area matches the compact spacing token, with the divider still hoverable for resizing

#### Scenario: stage and composer edges align

- **WHEN** the operator compares the stage island's and the composer island's horizontal content edges
- **THEN** both columns share the same inset, and the vertical breathing space between them matches the compact spacing token while remaining draggable

### Requirement: Sessions belong to a project

Every session presented by the webui SHALL belong to a registered project. Creating a session SHALL require a target project: `POST /api/sessions` without a usable `project_id` (omitted, `null`, blank, or unknown) SHALL be rejected with a typed 400 naming `project_id` — no project-less session SHALL ever come into existence through any path, and no Inbox group SHALL be reintroduced. A session's project ownership SHALL be part of its identity: a spawn failure SHALL NOT detach the session from its project or from the agent that was asked to serve it. The one exception is Feishu-originated sessions, which have no project directory by nature and are presented by their originating surface (see the `feishu-option` capability).

#### Scenario: Creation without a project is rejected

- **WHEN** a create-session request omits `project_id`, sends `null`, sends a blank value, or names an unknown project
- **THEN** the request is rejected with HTTP 400 and an error message naming `project_id`
- **AND** no session, mapping, or placeholder is created

#### Scenario: Creation with a project binds every layer

- **WHEN** a create-session request names a registered project
- **THEN** the session's working directory and execution node are resolved server-side from that project's registration
- **AND** the created session appears under that project in the workbench rail

#### Scenario: A failed spawn keeps the session's ownership

- **WHEN** a session's agent spawn fails (unknown agent, missing binary, handshake failure)
- **THEN** the session's mapping keeps its project directory and requested agent kind/mode
- **AND** the session remains listed under its project in the rail with the failure state
- **AND** the failure reason is presented inline in the workbench

#### Scenario: Project-less persisted sessions are dropped

- **WHEN** the session state is restored or dumped and an entry carries no project directory on a non-Feishu channel
- **THEN** that entry is dropped with a warning rather than loaded or persisted
- **AND** internal archive records (`closed-*`, acp-session-mapping) are exempt and keep their original mapping's project identity

### Requirement: Session creation failure is surfaced, not silent

When a creation attempt from the new-session dialog does not produce a session
— whether the submit is not dispatched (for example the owning project is not
currently selected) or the backend rejects it — the dialog SHALL present an
inline error naming the cause, and SHALL NOT close itself as if the creation
had succeeded. A creation that succeeds SHALL land a visible session row
under the owning project without requiring the operator to select the project
first.

#### Scenario: creation with no dispatched request is not silent

- **WHEN** the operator submits the new-session dialog in a state where no
  creation request is dispatched (for example the owning project is registered
  but not selected)
- **THEN** either the request is dispatched normally, or the dialog presents
  an inline error — in no case does the dialog close with no session created
  and no feedback

#### Scenario: failed backend creation stays in the dialog

- **WHEN** the backend rejects a creation request
- **THEN** the dialog stays open with the rejection reason shown inline, and
  the operator's inputs are preserved for retry

### Requirement: Creation confirmation activates immediately

The session creation dialog SHALL activate its confirmation control on the first
activation attempt — pointer click or keyboard activation alike — regardless of
whether the operator interacted with the agent picker or any other control inside
the dialog beforehand. While a creation request is in flight, the dialog SHALL
present a busy state on the confirmation control and SHALL ignore further
activation attempts instead of issuing duplicate creation requests.

#### Scenario: First click after picking an agent creates the session

- **WHEN** the operator opens the creation dialog, selects a non-default agent from
  the agent picker, and clicks the confirmation control once
- **THEN** exactly one session creation request is issued and the dialog resolves
  (closes on success, or stays open with an inline cause on failure)
- **AND** the confirmation control does not require a second activation

#### Scenario: In-flight creation shows busy state and ignores re-activation

- **WHEN** a creation request has been issued and the operator clicks the
  confirmation control again before it resolves
- **THEN** no additional creation request is issued
- **AND** the control presents a busy (in-flight) state for the duration of the
  request

### Requirement: Focused session arrivals never badge

While a session is the focused session and the document is visible, its rail
row SHALL NOT present an unread badge, whatever the stored read anchor
currently says — the unread badge exists for arrivals in unfocused sessions,
and a focused session's watched arrivals become read through the transcript
advancing the shared read anchor (bottom-follow). The suppression SHALL NOT
apply while the document is hidden: arrivals observed in a background tab
SHALL present the badge as usual. Re-activating the focused session's row (a
same-session no-op switch) SHALL re-advance the read anchor to the row's
current message count, so a badge that appeared while the session was
unfocused is cleared by the click that focuses it and stays cleared on
repeated clicks.

#### Scenario: Streaming arrival into the focused session does not badge

- **WHEN** visible reply segments arrive — streamed or via a snapshot
  refetch — in the focused session while the document is visible
- **THEN** the session's rail row presents no unread badge

#### Scenario: Repeated focus keeps the badge cleared

- **WHEN** an unfocused session shows an unread badge and the operator clicks
  its row, then clicks the same row again without switching away
- **THEN** the first click clears the badge by advancing the stored read
  anchor to the row's current message count
- **AND** the repeated same-session click leaves the badge cleared

### Requirement: Rail project order is operator-controlled

项目栏 SHALL 提供重排序入口（每个项目条目的菜单或拖拽任选其一），操作员调整的顺序 SHALL 经既有项目重排序端点持久化，刷新后保持。未手动排序时维持既有缺省序。重排序只影响呈现顺序，不改变任何会话路由或焦点指针。

#### Scenario: reorder entry exists

- **WHEN** 操作者打开项目条目的上下文菜单（或拖拽条目）
- **THEN** 存在可用的重排序操作（上移/下移或拖拽），操作后条目顺序即时更新

#### Scenario: reorder persists across reload

- **WHEN** 操作者调整项目顺序后刷新页面
- **THEN** 项目栏保持调整后的顺序

#### Scenario: reorder is presentation-only

- **WHEN** 任一项目被移动
- **THEN** 该项目的会话、焦点指针与消息路由均不受影响

### Requirement: core 连接状态常驻指示

主界面 SHALL 提供一个常驻的 core 连接状态指示（徽标/圆点），数据源为既有 `core.reachability` 订阅与主动查询：可达时以低调的常态呈现（不抢注意力），不可达时转为醒目呈现并与既有断线横幅联动（同一事实两种强度，不互相矛盾），恢复可达时自动翻回常态。指示的 kind/cause 细节 SHALL 可经悬停等轻交互获知。

#### Scenario: 健康时低调呈现

- **WHEN** core 可达（reachability.ok = true）
- **THEN** 常驻指示显示正常态，不附加告警文案

#### Scenario: 断连时醒目且联动

- **WHEN** core 断连（ok = false，kind = disconnected 等）
- **THEN** 指示转为醒目异常态，悬停可见 cause
- **AND** 页面既有断线横幅同时存在，两者状态一致

#### Scenario: 恢复自动翻转

- **WHEN** core 恢复可达
- **THEN** 指示自动翻回正常态，断线横幅消失，无需刷新页面

### Requirement: Dialog entrance never swallows the opening click

Dialog-opening interactions in the workbench (create-session, add-project, settings sections, new-agent form) SHALL tolerate a click that lands during the dialog's entrance: the click that opens a dialog SHALL NOT be re-interpreted as a backdrop dismissal, and the dialog's own controls SHALL accept clicks as soon as they are visible. A dialog that closes itself because the opening interaction's coordinates were still animating is a violation. An operator who clicks a visible section button inside an open dialog SHALL see that section activate; the dialog SHALL NOT silently ignore the click nor dismiss itself.

#### Scenario: 快速点击不误关对话框

- **WHEN** the operator clicks a settings entry (e.g. ＋新建 agent) and immediately clicks a visible control inside the opened dialog
- **THEN** the dialog stays open and the clicked control takes effect

#### Scenario: 分区按钮点击即生效

- **WHEN** the settings modal is open and the operator clicks a visible section button (e.g. 模型)
- **THEN** that section becomes active on the first click, without retrying

### Requirement: 转录任意内容不破坏布局

会话转录区 SHALL 在任意合法输入（含无空格超长 token、GFM 表格、长作者名/长 receipt 文本）下保持布局完整：转录滚动容器的横向 scrollWidth SHALL NOT 超出其视口宽度，用户消息与 agent 回复 SHALL 始终落在可视区内，且侧栏与主面板的相对位置 SHALL 不因单条内容而漂移。该约束 SHALL 在主题切换等重渲染后依然成立。

正文换行 SHALL 采用参与固有宽度收缩的折行策略（`overflow-wrap: anywhere` 级别），而非仅依赖不参与 min-content 计算的 `break-word`；markdown 管线产出的 `<table>` SHALL 以块级横向滚动呈现（不撑破父容器）；meta 行中的作者名等弹性文本 SHALL 具备收缩守卫（min-width:0 + 省略）。

#### Scenario: 无空格超长文本不撑破面板

- **WHEN** 操作者发送一条 2000+ 字符的无空格消息（如连续 `x`）
- **THEN** 转录滚动容器的 scrollWidth 与视口宽度同量级，用户气泡完整可见
- **AND** 切换主题或离开再回到该会话后，布局仍不横向溢出，横向滚动位置不漂移

#### Scenario: GFM 表格横向滚动

- **WHEN** agent 回复包含一张宽于容器的 markdown 表格
- **THEN** 表格以块级横向滚动呈现，转录容器本体不产生横向溢出

#### Scenario: 长作者名不挤占时间戳

- **WHEN** 消息 meta 行的作者名过长（或 receipt 文本过长）
- **THEN** 作者名收缩并省略，时间戳与回执芯片保持原位不被推出

### Requirement: 转录为操作者提交渲染用户气泡（不分执行体）

工作台转录区 SHALL 为操作者提交的每条用户消息渲染用户侧气泡，无论会话由 ACP 驱动还是 native 内核执行；native 面不得出现「只见回复不见提问」的转录。

#### Scenario: native 会话发出消息
- **WHEN** 操作者在 native 内核会话中提交一条消息并等待回合完成
- **THEN** 转录区在该回合回复之前出现这条消息的用户气泡，内容与提交原文一致

### Requirement: 排队提交在 native 会话可见

会话存在尚未开始执行的排队提交时，工作台 SHALL 呈现待执行栈（条目、顺序调整、移除），且该呈现不因执行体不同而缺失；native 内核会话的排队提交同样可见。

#### Scenario: native 回合进行中追加提交
- **WHEN** native 会话回合进行中操作者再提交一条消息
- **THEN** 待执行栈出现该提交的条目，可将其移除；回合结束后队列按序执行

### Requirement: 转录滚动跟随与跳到最新

转录区 SHALL 在未处于贴底跟随状态且有新内容到达时呈现「跳到最新」浮标；点击浮标 SHALL 滚动到底部并恢复自动跟随；打开带未读缝的会话定位后 SHALL 保持脱离跟随（由浮标承接回底），仅操作者主动上滚/回底后才重新建立或脱离跟随；打开已全部读过的会话 SHALL 保持自动跟随。

#### Scenario: 未读缝在场时新条目到达
- **WHEN** 打开带未读缝的会话（定位停在中部）且会话随后产生新条目
- **THEN** 「跳到最新」浮标出现，新内容不要求操作者手动滚动即可一键到达

#### Scenario: 点击浮标恢复跟随
- **WHEN** 操作者点击「跳到最新」浮标
- **THEN** 转录滚动到底部、浮标消失，此后新条目自动跟随滚动

#### Scenario: 打开已全读的会话
- **WHEN** 操作者打开一个没有未读内容的会话
- **THEN** 转录贴底自动跟随，新条目到达即自动滚动

### Requirement: 全局连接徽标不遮挡工作台功能

全局核心连接徽标 SHALL NOT 遮挡或拦截工作台头部右侧元素与归档只读视图的操作按钮的点击。

#### Scenario: 工作台首页点击聚焦链接
- **WHEN** 存在聚焦会话且工作台处于首页
- **THEN** 头部右侧的聚焦链接完整可见且可点击

#### Scenario: 归档只读视图点击恢复
- **WHEN** 操作者打开归档会话的只读视图
- **THEN** 「恢复到原项目」按钮完整可见且可点击

### Requirement: 项目菜单移动动作后关闭

项目行的上移/下移动作执行后，行菜单 SHALL 立即关闭，且不得重锚到其它项目行上。

#### Scenario: 两项目时执行上移
- **WHEN** 操作者在第二个项目行的菜单中点击「上移」
- **THEN** 顺序更新且菜单关闭，不残留悬浮菜单

### Requirement: 全部会话页有固定入口

工作台 SHALL 提供到达 `/sessions` 总览页的可见入口（历史分组组头链接或等价常驻入口），不再只能手输 URL。

#### Scenario: 点击历史分组组头
- **WHEN** 操作者点击项目树中「历史」分组的组头链接区
- **THEN** 导航到全部会话总览页

### Requirement: 会话内模型切换留痕

会话进行中切换模型成功后，转录 SHALL 追加一条系统条目记录新旧模型；该留痕在 ACP 与 native 两条执行体上行为一致。

#### Scenario: 中程切换模型
- **WHEN** 操作者通过模型芯片把会话模型从 A 切到 B 且切换成功
- **THEN** 转录出现一条包含新旧模型名的系统条目，后续回合正常执行

### Requirement: 编码会话标识展示友好化

面向操作者的界面文案（审批面板、聚焦链接等）展示会话标识时 SHALL 使用友好形式（渠道名 + 本地标识段），SHALL NOT 直接呈现含 `%00` 的 URL 编码串。

#### Scenario: 审批面板展示会话标识
- **WHEN** 审批面板或聚焦链接需要展示会话标识
- **THEN** 呈现的是可读的渠道 + 本地标识形式，而非含 NUL 编码的原始串

### Requirement: 未闭合围栏不吞并后续转录

转录区的 markdown 渲染 SHALL 对未闭合代码围栏容错：围栏效果只作用于该条目自身，不得影响后续条目的渲染。

#### Scenario: 消息含未闭合代码围栏
- **WHEN** 某条目内容含未闭合的 ``` 围栏
- **THEN** 该条目之后的转录条目按正常形态渲染，不被卷入代码块

### Requirement: 操作者取消中性呈现

操作者主动停止回合时，转录 SHALL 以中性「已取消」形态收尾，SHALL NOT 使用错误语义色或错误文案呈现主动取消。

#### Scenario: 流式回合中点击停止
- **WHEN** 操作者在回合进行中点击停止并成功取消
- **THEN** 转录出现中性取消条目，不出现红色错误卡

### Requirement: 思考过程增量聚合呈现

同一回合内的相邻思考过程增量 SHALL 聚合为连续段落呈现，SHALL NOT 按帧拆成大量碎片行。

#### Scenario: thinking 场景回合结束
- **WHEN** 含 thinking 增量的回合完成
- **THEN** 展开思考过程后呈现的是少量连续段落，而非逐帧碎片

### Requirement: Rail history badge reflects live session counts

The rail's history (archive) entry SHALL display the same session statistic the sessions view uses, and SHALL update when sessions are created, closed, or archived — it MUST NOT remain a static zero while the sessions view reports non-zero totals.

#### Scenario: Badge tracks session creation

- **WHEN** the operator creates a session while the history badge shows a count
- **THEN** the rail statistic that counts sessions reflects the new session without a full reload

### Requirement: Live transcript never blank-paints

During a running turn, the transcript panel SHALL keep rendering its entries: a streaming or follow-up turn after an oversized (wide-table) turn MUST NOT leave the transcript visually blank while the underlying entries exist. If entries are present in the document, they SHALL be visible without a reload.

#### Scenario: Streaming turn after a wide-table turn

- **WHEN** a session contains a turn with an oversized wide table, and the operator submits another prompt that streams output
- **THEN** the transcript shows the streaming content as it arrives (screenshot-verifiable), with no full-panel blank state
- **AND** the page requires no reload to make the entries visible

### Requirement: Oversized content stays inside the transcript container

The transcript container SHALL NOT be stretched by oversized content (wide tables, long code lines): the conversation surface keeps its layout width regardless of entry content. Horizontally scrollable regions inside entries (wide tables, code blocks) SHALL present a visible scrollbar affordance.

#### Scenario: Wide table does not stretch the conversation

- **WHEN** an assistant turn renders a GFM table wider than the transcript panel
- **THEN** the transcript container width stays at its layout width (no hidden thousands-of-pixels overflow)
- **AND** the table scrolls horizontally inside its own region with a visible scrollbar

### Requirement: Turn model badge is frozen at observation time

A transcript entry's model badge SHALL render the model observed for that turn (the value carried by the turn's frames), and SHALL NOT be rewritten when the session's current model changes later. Historical entries keep the model they ran under.

#### Scenario: Switching models does not rewrite history

- **WHEN** earlier turns ran under model A and the operator then switches the session to model B
- **THEN** the earlier entries still display model A and only new turns display model B

### Requirement: 停滞收尾通知如实描述时序

停滞看门狗的强制收尾通知 SHALL 如实描述机制口径：写明判定阈值（配置的 `turn_stall_timeout`）与「最迟约两个扫描周期内收尾」的检测迟滞，而不是把阈值宣称成收尾时刻。

#### Scenario: 通知文案与机制一致

- **WHEN** 看门狗以 15 秒阈值强制收尾一个停滞回合
- **THEN** 通知说明「静默超过 15 秒即判定停滞，最迟约 30 秒内强制收尾」一类与机制一致的口径，不出现「15 秒已强制收尾」式的阈值即时刻误述

### Requirement: 回合帧呈现生效模型

回合帧（转录中的助手回合块）SHALL 呈现该回合的生效模型名（帧观察值或会话当前模型），与会话头部的模型标识一致；模型不可知时如实缺省，不伪造。

#### Scenario: 回合帧带模型名

- **WHEN** 一个会话完成回复回合
- **THEN** 该回合块呈现模型名，与 API 报告的 current_model 一致

### Requirement: 设置弹窗可访问语义

设置弹窗 SHALL 具备对话框可访问语义（`role="dialog"` 与 `aria-modal`，可访问名），其内容 SHALL 进入可访问性树，读屏与 ARIA 快照可见各分区。

#### Scenario: 快照可见设置分区

- **WHEN** 操作者打开设置弹窗
- **THEN** 弹窗以 dialog 语义呈现，分区内容出现在可访问性树中

### Requirement: 会话重命名弹窗 Enter 提交

会话重命名弹窗在输入框聚焦时 SHALL 响应 Enter 提交（与确认按钮等效）；空名提交按既有校验拒绝。

#### Scenario: Enter 提交重命名

- **WHEN** 操作者在重命名弹窗输入新名后按 Enter
- **THEN** 提交生效、弹窗关闭、rail 行即时更新

### Requirement: 重启后工作台状态恢复

core 重启后重新打开工作台 SHALL 恢复操作员上次的工作台形态：会话树的项目分组展开态与聚焦会话恢复如前（聚焦会话存在时）；无上次形态（首次使用）按现行默认。

#### Scenario: 重启后回到原聚焦会话

- **WHEN** 操作员正聚焦某会话时 core 重启，操作者随后重新打开工作台
- **THEN** 该会话仍处于聚焦态、其项目分组保持展开，不折叠回全收起

### Requirement: Message bubbles preserve submitted line breaks

Multi-line submissions SHALL be rendered with their line breaks preserved in
the conversation: user bubbles and agent entries derived from them SHALL
render each submitted line on its own line (pre-wrap semantics). The wire
format already carries the newlines; the transcript renderer MUST NOT collapse
them into spaces. Long single-token lines keep the existing overflow handling.

#### Scenario: three-line message renders as three lines

- **WHEN** the operator submits a message containing three lines (two `\n`)
- **THEN** the user bubble renders the text as three visual lines
- **AND** an agent entry echoing the same text also renders three lines

#### Scenario: reload keeps the line structure

- **WHEN** the page is reloaded after a multi-line exchange
- **THEN** the restored transcript still renders the submitted line breaks

### Requirement: Closed-session deep link settles without polling

When the focused session cannot be loaded because it does not exist or has
been closed, the workbench SHALL present the existing clear unavailable state
and SHALL NOT loop: each fetcher that probes the unavailable session (detail,
activate, parked approvals, periodic sync) SHALL fire at most once per
navigation, and background refreshes that re-enter the unavailable session
SHALL skip it instead of repeating the failing request. The presentation
(centered notice, error entry, disabled composer) SHALL NOT change.

#### Scenario: deep link to a closed session stops after one miss

- **WHEN** the operator opens the deep link of a closed session and stays on the page
- **THEN** the unavailable state is presented after the initial failing loads
- **AND** no fetcher retries the unavailable session in a loop (request count per fetcher is bounded at one per navigation, with no periodic re-entry)

#### Scenario: reload of an unavailable deep link behaves the same

- **WHEN** the page is reloaded while focused on the unavailable session
- **THEN** the same bounded single-miss behavior applies, with no polling loop

### Requirement: Session usage accumulation survives agent restarts

The session head's cumulative token usage (total input / output) SHALL be owned
by the session's persisted record, not by the agent child's in-memory counter.
When the agent child restarts (for example after a crash is recovered), the
displayed and persisted cumulative values SHALL NOT regress to a lower count:
reports arriving from a freshly restarted child SHALL be merged monotonically
(never below the persisted value), and subsequent completed turns SHALL
continue accumulating on top of the preserved value. A crashed turn itself
SHALL NOT erase or distort the contributions of previously completed turns.

#### Scenario: crash does not roll back the accumulator

- **WHEN** a session has completed turns accumulating to a nonzero usage total
- **AND** the agent crashes (`crash` trigger) and the session recovers with further turns
- **THEN** the session head's cumulative usage never shows a value below the pre-crash total
- **AND** the value after recovery equals or exceeds the pre-crash total and grows with each completed turn

#### Scenario: reload keeps the preserved total

- **WHEN** the page is reloaded after a crash-and-recover sequence
- **THEN** the session head shows the preserved cumulative total, not the restarted child's fresh count

### Requirement: Model-switch receipts are operator-driven and uniform

A successful operator-initiated model switch SHALL append exactly one system
receipt entry to the conversation transcript naming the previous and the new
model, and this SHALL hold identically for every agent kind (Claude driver,
generic ACP agents, native kernel). Model information reported by the agent
child on its own initiative — including the startup default after a crash
recovery and any re-report on child restart — SHALL NOT produce a switch
receipt. A rejected switch keeps the existing typed rejection presentation and
SHALL NOT produce a success receipt.

#### Scenario: switch receipt appears for every agent kind

- **WHEN** the operator switches the model of a session, for each agent kind (claude, generic ACP, native)
- **THEN** exactly one system receipt naming the old and new model appears in the transcript
- **AND** the next turn runs under the chosen model

#### Scenario: child restart does not fake a switch receipt

- **WHEN** the agent child crashes and the session recovers
- **AND** subsequent turns run on the child's restart default model
- **THEN** no「模型已切换」receipt appears for the restart-implied model
- **AND** a later operator-initiated switch still produces exactly one receipt naming the actual previous and new model

### Requirement: History group expanded state persists

The History group's expanded/collapsed state SHALL persist locally in the
browser alongside the persisted pane dimensions and SHALL be restored on the
next load without server round-trips, so a deliberately expanded history does
not snap back to collapsed on reload.

#### Scenario: expanded history survives a reload

- **WHEN** the operator expands the History group and reloads the page
- **THEN** the History group renders expanded with its persisted count

#### Scenario: collapsed history survives a reload

- **WHEN** the operator collapses the History group and reloads the page
- **THEN** the History group renders collapsed

### Requirement: Rail rows surface lifecycle state

Each session row in the project rail SHALL present the session's lifecycle
state as projected by the session update frame's `status_slug`
(`starting | queued | working | done | failed | waiting | dormant`), so the
operator can tell an in-flight session from a dormant or failed one at a
glance without opening it. The presentation SHALL update in real time as
`session.updated` frames arrive, including the force-settle flip emitted by
the stall watchdog, and SHALL NOT keep showing a stale state word or pending
count after the frame that ended it.

#### Scenario: working session is distinguishable from a dormant one

- **WHEN** a session's turn is running while a sibling session sits dormant
- **THEN** the rail rows present different lifecycle states for the two
  sessions (e.g. 进行中 vs 休眠), driven by their latest frames

#### Scenario: force-settle clears the waiting presentation

- **WHEN** a turn parked on approvals is force-settled by the stall watchdog
- **THEN** the row's waiting presentation (state word and pending count) is
  replaced by the settled state carried by the corresponding
  `session.updated` frame, with no stale 等待 marker remaining

### Requirement: Creation dialog accepts an optional session title

The rail's creation dialog SHALL accept an optional session title field.
When provided, the placeholder session SHALL be created under that title and
the rail SHALL show it immediately; when left empty, the current naming
behavior applies unchanged. The title SHALL be editable afterwards exactly
like any renamed session.

#### Scenario: titled creation

- **WHEN** the operator types a title into the creation dialog and creates
  the session
- **THEN** the placeholder appears in the rail under that title without a
  separate rename step

#### Scenario: untitled creation keeps current behavior

- **WHEN** the operator leaves the title empty and creates the session
- **THEN** the session is named exactly as before this requirement existed

### Requirement: Tool call blocks merge invocation and result

A tool invocation and its result SHALL be presented as ONE collapsed-by-default
tool call block (a sub-fold of the process fold), not as two independent
blocks. The two transcript entries SHALL be paired by their `tool_use_id`;
pairing SHALL NOT rely on arrival position or tool name, so that concurrent
calls — including repeated calls to the same tool — pair correctly. The
block's collapsed title SHALL show the tool name plus its key argument
(`Read · src/main.rs`, `Grep · TODO`, `Bash · cargo test`) and SHALL carry the
call's outcome marker (已执行 / 已拒绝) so the outcome is readable without
expanding. Expanding the block SHALL reveal both the invocation's arguments
and the result content, each subject to the truncation and view-all rules.

An invocation whose result never arrived — the turn was interrupted, the call
failed, or the transcript was truncated — SHALL still render as its own
collapsed tool call block carrying the invocation-state title (no outcome
marker), so that no invocation and no argument detail is dropped.

#### Scenario: invocation and result render as one block

- **WHEN** a tool call's invocation entry and its result entry both exist in the transcript
- **THEN** the turn renders one collapsed tool call block for that call, not two blocks

#### Scenario: collapsed title carries the key argument

- **WHEN** a tool call block is collapsed
- **THEN** its title shows the tool name and its key argument, so the operator can tell what the call targeted without expanding it

#### Scenario: expanding reveals arguments and result

- **WHEN** the operator expands a tool call block
- **THEN** both the invocation's arguments and the result content are rendered in the block's body

#### Scenario: concurrent calls to the same tool pair correctly

- **WHEN** one turn issues two concurrent calls to the same tool with different arguments
- **THEN** each result is paired with its own invocation by `tool_use_id`, so each block shows the arguments belonging to its own call

#### Scenario: an unpaired invocation still renders

- **WHEN** an invocation has no result entry in the transcript
- **THEN** it still renders as its own collapsed tool call block with the invocation-state title and its arguments available on expansion

#### Scenario: outcome marker is visible while collapsed

- **WHEN** a tool call block whose call was denied renders collapsed
- **THEN** its title carries the denied marker without requiring expansion

### Requirement: 工作台以当前任务为中心重组信息层级

桌面工作台 SHALL 提供可收起及调整宽度的项目导航和单一主工作区；项目导航 SHALL 统一呈现项目、活动会话与历史归档，主工作区 SHALL 呈现当前会话的对话和输入区。全局通知、连接状态、用量与设置入口 SHALL 有稳定且可发现的位置，但不得与当前消息、审批和错误争夺同等视觉优先级。窄屏 SHALL 将项目导航转为可关闭的抽屉，返回后恢复当前会话与输入状态。

#### Scenario: 桌面完成项目与会话切换

- **WHEN** 用户在项目导航选择项目或活动会话
- **THEN** 主工作区就地显示对应上下文，其他项目中的运行会话不被中断

#### Scenario: 窄屏切换会话后回到对话

- **WHEN** 用户在窄屏打开导航抽屉并选择会话
- **THEN** 抽屉关闭并显示目标对话，未发送输入按既有浏览器语义保留

### Requirement: 会话深链与操作入口在新信息架构中保持一致

`/sessions/{key}` SHALL 继续通过 SPA fallback 在工作台内聚焦对应会话，`/sessions` SHALL 继续提供跨项目会话概览；退休路径 SHALL 保持既有重定向，未知路径 SHALL 保持既有回退。会话创建 SHALL 保留在项目上下文中并要求明确选择 agent，归档 SHALL 保留在会话行操作并具备包含待提交数量的确认，归档会话 SHALL 保持只读且可恢复。

#### Scenario: 深链不是另一套详情页

- **WHEN** 用户直接打开或连续切换会话深链
- **THEN** 同一工作台正确聚焦目标会话，模型、待办及输入不会串到另一会话

#### Scenario: 归档保持安全语义

- **WHEN** 用户归档带未开始提交的会话或打开已归档会话
- **THEN** 前者确认中说明将丢弃的数量，后者不能发送消息且可以恢复

### Requirement: 会话内待办优先且不打断阅读

当前会话的审批请求、排队提交、运行状态和错误 SHALL 在统一待办区域按优先级呈现，操作结果 SHALL 就地反馈并同步到转录。审批 SHALL 保留单次允许、会话级允许与拒绝语义；并行请求 SHALL 各自独立。待办呈现不得遮罩当前转录或改变已读位置，fatal core 不可达 SHALL 继续锁定工作区，恢复后无需刷新解锁。

#### Scenario: 并行审批逐一完成

- **WHEN** 当前会话出现两个独立审批请求
- **THEN** 两项可分别决策且显示对应工具与结果，不会因一项完成而误完成另一项

#### Scenario: 核心连接翻转

- **WHEN** 核心从不可达恢复为可达
- **THEN** 工作区锁定与通知状态自动更新，排队及审批真值从服务端恢复

### Requirement: 设置按任务域组织且不产生虚假路由

设置 SHALL 以浮于工作台之上的独立窗口呈现（不内嵌占用工作区，也不产生独立路由），窗口内具有分区导航与独立内容区，覆盖服务、用户、模型、别名、agent、skills、环境和外观。分区入口 SHALL 依据 RBAC 隐藏无权限操作，读取、校验、写入中、失败与成功状态 SHALL 清晰且保留用户输入。设置窗口 SHALL 不新增或复活 `/settings` 等退休路由，关闭后 SHALL 返回此前会话上下文。主题与外观切换 SHALL 只存在于设置窗口的外观分区，导航轨 SHALL NOT 另设主题快捷开关。

#### Scenario: 设置中往返不丢工作上下文

- **WHEN** 用户从聚焦会话进入设置，浏览或修改后返回
- **THEN** 原聚焦会话及未发送输入仍在，地址栏不产生退休设置路由

#### Scenario: 写入失败可恢复

- **WHEN** 设置写入失败或用户切换分区
- **THEN** 失败原因就地呈现且未提交输入不丢失，不会展示虚假的成功状态

### Requirement: 视觉语言服务开发工具的密度与状态辨识

新视觉方向 SHALL 以中性色应用画布、清晰层级和单一主强调色为基线，使用紧凑但可读的间距、系统字体与一致的矢量图标。状态色 SHALL 区分机器运行状态与需要用户操作的信号，且配合文字或形状表达；不得使用装饰性渐变、营销式 hero、圆形头像对话或表情符号充当结构性图标。具体色值、密度及动效以评审蓝图为准。

#### Scenario: 状态视觉不混淆

- **WHEN** 会话同时具有运行状态、待审批请求与未读内容
- **THEN** 三类信息通过不同且一致的视觉及文字线索表达，不仅依赖颜色

#### Scenario: 长转录阅读与输入

- **WHEN** 用户阅读长转录并编辑多行输入
- **THEN** 正文保持可读宽度、代码与长内容可控溢出，输入区不会遮挡转录或关键操作

### Requirement: Stage area gains a "Tasks" tab alongside "Conversation"

The workbench stage SHALL offer two view tabs when a project is selected: `Conversation` (the existing session-focused view) and `Tasks` (the new task board). The rail SHALL be unchanged: it continues to list projects and their sessions; tasks SHALL NOT appear in the rail. Switching between `Conversation` and `Tasks` SHALL NOT close, interrupt, or re-route any session, and SHALL NOT change the focused-session pointer. The tab state SHALL be per-project: switching projects preserves each project's last-active tab.

#### Scenario: Tabs are visible when a project is selected

- **WHEN** an operator selects a project in the rail
- **THEN** the stage header shows `Conversation` and `Tasks` tabs, with the project's last-active tab selected

#### Scenario: Switching tabs does not affect sessions

- **WHEN** an operator switches from `Conversation` to `Tasks` while a session is actively streaming
- **THEN** the session continues uninterrupted, no focus change occurs, and switching back to `Conversation` shows the session exactly as it was

#### Scenario: Tab state is per-project

- **WHEN** project A is on the `Tasks` tab and project B is on `Conversation`, and the operator switches between them
- **THEN** each project renders its own last-active tab

### Requirement: Task detail offers "Start a session for this task"

The task detail page SHALL expose a button that opens the existing session-creation dialog (agent selector, model selector, permission-mode selector), retitled to "Advance task bd-XX: <task title>". The dialog's behavior SHALL be unchanged except that confirming SHALL call `POST /api/sessions` with the additional `task_id` field. On success, the stage SHALL switch to the `Conversation` tab focused on the newly created session, and the new session row SHALL appear in the rail under the same project.

#### Scenario: Dialog opens with the task context

- **WHEN** an operator clicks "Start a session for this task" on task bd-42
- **THEN** the existing creation dialog opens with title "Advance task bd-42: <task title>" and the agent/model/mode selectors behave exactly as in the rail creation flow

#### Scenario: Confirming creates a linked session

- **WHEN** the operator confirms the dialog
- **THEN** the create-session request carries `task_id = "bd-42"`, the new session is created and focused, and the stage switches to `Conversation`

#### Scenario: Cancel creates nothing

- **WHEN** the operator cancels the dialog
- **THEN** no session is created, the task detail page remains visible, and no focus change occurs

### Requirement: Session rows show the linked task as a back-link

When a session has a non-empty `task_id`, the session detail view SHALL render a back-link "Task bd-XX" near the session header. Clicking the link SHALL switch the stage to the `Tasks` tab and open that task's detail page. The rail session row itself SHALL NOT display the task link (rail density is preserved).

#### Scenario: Back-link appears on linked sessions

- **WHEN** an operator opens a session whose `task_id` is set
- **THEN** the session header area shows a "Task bd-XX" link

#### Scenario: Clicking the back-link opens the task

- **WHEN** an operator clicks the "Task bd-XX" link
- **THEN** the stage switches to the `Tasks` tab and renders task bd-XX's detail page

#### Scenario: Unlinked sessions have no back-link

- **WHEN** an operator opens a session with no `task_id`
- **THEN** no "Task …" link is rendered in the session header
