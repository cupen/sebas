## MODIFIED Requirements

### Requirement: Project as the organizing unit

A project SHALL be a directory path on the machine the workbench runs on,
normally a git repository root. The workbench SHALL present projects as the
top-level unit, and every agent session SHALL be reachable through exactly one
project grouping. Whether a path is usable SHALL be judged by the workbench
host.

#### Scenario: register a project

- **WHEN** the operator supplies a directory path and the path is an existing
  directory on the workbench host
- **THEN** it is registered as a project, appears in the project list, and
  survives a workbench restart

#### Scenario: path does not exist

- **WHEN** the operator supplies a path that is not an existing directory
- **THEN** registration is rejected with a message naming the path and what is
  wrong with it, and no project is created

#### Scenario: duplicate registration

- **WHEN** the operator registers a path that is already a project
- **THEN** no second project is created and the existing one is surfaced

#### Scenario: the same path on two nodes is two projects

- **WHEN** the operator registers a path that is already a project
- **THEN** exactly one project entry exists — remote nodes no longer exist in this
  phase, so one path can never become two projects

#### Scenario: local registration stays implicit

- **WHEN** the operator registers a path
- **THEN** it is registered against the workbench host — the only machine in this
  phase — with no node naming step

### Requirement: Project registry persistence is WebUI-owned

The project registry SHALL persist across restarts of the workbench process,
in persistence owned by the web UI. The web UI SHALL NOT write any other
subsystem's persistence, and no other subsystem SHALL rewrite the registry.

#### Scenario: registry survives restart

- **WHEN** the workbench process is restarted after projects were registered
- **THEN** the same projects are listed

#### Scenario: core state untouched

- **WHEN** a project is registered, renamed, or removed
- **THEN** the session core's own persisted state (session mappings, transcripts)
  is not modified by that mutation

#### Scenario: unreadable registry

- **WHEN** the registry is absent or cannot be parsed
- **THEN** the workbench starts with an empty project list and reports that the
  registry could not be read, rather than failing to start

### Requirement: Session attribution

A session SHALL record the project directory it runs in, and SHALL group under
the project entry that matches it. Every session is created from the workbench
and binds a project, so a session SHALL NOT be attributed to any origin
outside the workbench.

#### Scenario: workbench-started session attributed

- **WHEN** the operator starts a session from a project
- **THEN** that session records the project's directory and appears under that
  project

#### Scenario: Feishu session stays on its originating surface

- **WHEN** the operator looks for a session attributed to a chat channel
- **THEN** no such session exists in this phase — every session originates in the
  workbench and is attributed to its project directory

#### Scenario: removing a project does not close its sessions

- **WHEN** a project is removed from the registry while it has live sessions
- **THEN** those sessions keep running and remain reachable, and the operator
  is told where they moved

### Requirement: Composer promises only what the process can do

The composer SHALL deliver every accepted submission to the session core, and
SHALL NOT accept a message it cannot deliver. When the browser's connection to
the workbench process is down, the composer SHALL render disabled with that
cause stated, and SHALL become enabled again on reconnection without a manual
reload.

The composer SHALL always be in follow-up mode targeting the workbench-side
focused-session pointer; it SHALL NOT offer session creation — creation lives
in the rail's creation dialog. Focusing a session — via the
`/api/sessions/{key}/switch` endpoint, the rail creation dialog, or by visiting
the session's deep-link page — SHALL update the pointer so that a composer
submission follows the focused session. When no session is focused, the
workbench SHALL present the no-focus empty state, the composer SHALL render no
creation controls, and an explicit hint SHALL direct the operator to the rail's
creation entry.

#### Scenario: composer drives in either configuration

- **WHEN** the workbench runs (its single in-process configuration) and the
  operator submits from the composer
- **THEN** the composer is enabled and the sent message reaches the agent

#### Scenario: core unreachable disables with a cause

- **WHEN** the browser's connection to the workbench process is down
- **THEN** the composer is disabled and states that the workbench is
  unreachable, rather than presenting an enabled control

#### Scenario: no silent discard

- **WHEN** the workbench is unreachable from the browser
- **THEN** no code path accepts a composer submission and reports success

#### Scenario: recovery needs no reload

- **WHEN** the connection returns after being down while the page stays open
- **THEN** the composer becomes enabled again without the operator reloading

#### Scenario: focus follows switch and deep-link

- **WHEN** the operator switches to a session (switch endpoint or deep-link
  page) and then submits the composer
- **THEN** the submission is delivered to that focused session

#### Scenario: no focus means creation mode

- **WHEN** no session is focused (fresh workbench, or the focused session was
  just closed)
- **THEN** the workbench presents the no-focus empty state, the composer
  renders no creation controls and no agent selector, and an explicit hint
  directs the operator to the rail's creation entry instead of offering
  in-composer creation

#### Scenario: creation mode requires an explicit agent

- **WHEN** the rail creation dialog is open and the operator has not chosen an
  agent
- **THEN** the dialog's confirm control is disabled until an agent is chosen
  from the `/api/agents` list — the composer itself renders no agent choice

#### Scenario: no creation chip in the composer

- **WHEN** a session is focused and the operator looks at the composer toolbar
- **THEN** no "new session" control is rendered — a new session can only be
  started from the rail's creation dialog

### Requirement: Session origin is visible

Each session SHALL state the surface it originated on, so the operator can
tell where a conversation started. In this phase every session originates in
the workbench: chat-channel origins no longer exist, and a session SHALL NOT
be presented as chat-originated.

#### Scenario: origin shown per session

- **WHEN** a session is displayed
- **THEN** its origin is stated as the workbench

### Requirement: Session execution over the native agent kernel

The built-in agent slot (wire id `native`, displayed as `PI`) SHALL execute sessions
through the pi coding agent. The slot SHALL always be present and non-deletable, and
SHALL resolve its launch configuration from the pi agent's configured definition (the
`[acp.agents.pi]` seed or the agents-store row) with pi driver defaults as fallback.
Session creation, the turn loop, the tool set, model switching, and cancellation for
this slot SHALL run in the `pi --mode rpc` child process via the pi driver, under pi's
own semantics: no permission requests or approval cards (pi has no permission system),
pi's tool set and usage reporting, and pi's session persistence. The slot's
availability SHALL be stated from its launch prerequisites — the pi binary and the
providers configured in the workbench that it rides for model access — not from any
routing layer. The sebas-agent in-process kernel SHALL remain in the codebase solely
for legacy `agent-*` sessions (resume and archive read paths); newly created `native`
sessions SHALL NOT run on the kernel.

#### Scenario: WebUI session on the native kernel

- **WHEN** a workbench create-session request carries `agent = "native"`
- **THEN** the session runs in a pi child process (`pi --mode rpc`) instead of the
  in-process kernel, appears in the workbench snapshot with project_dir honored and
  zero turns until the first prompt

#### Scenario: Feishu session on the native kernel

- **WHEN** a session is created on the built-in slot in this phase
- **THEN** it executes on the pi driver and exists in the same snapshot visible to
  the workbench, with its tool traces and completion text readable via the
  turn-content API — chat-channel-originated sessions no longer exist

#### Scenario: Default execution body stays ACP

- **WHEN** no execution-body hint is present (the workbench default)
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

The native kernel SHALL surface gated tool calls (bash / write / edit / apply_patch in Ask mode) as approval requests rather than executing them. When a browser is connected to the workbench, the approval SHALL be presented as an approval card in the web UI; the operator's decision (allow-once / allow-session / deny with reason) SHALL round-trip to the kernel's approver. Failure to answer SHALL fail closed (the call is not executed).

#### Scenario: WebUI answers a native gated call

- **WHEN** a native session requests approval for a gated tool call while a browser is connected
- **THEN** the workbench presents it as an approval card with decision options
- **AND** an allow-once decision lets only that call through, a deny rejects it, and no answer leaves it unexecuted

#### Scenario: No WebUI attached to a native gated call

- **WHEN** a native session requests approval but no browser is connected
- **THEN** the request is denied (fail-closed) and the tool call is not executed

### Requirement: History group is the archive

The History group SHALL contain only archived sessions, listed newest-first by archive time. Each archived entry SHALL present the operator label that was current at archive time（改名后归档的会话 SHALL 显示新名，不得回退到更早的自动标题）. The rail SHALL render one group per registered project and SHALL NOT render an Inbox group: every session the workbench presents belongs to a project. The History group SHALL show the total count of archived sessions and be collapsible.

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
- **THEN** no such session exists in this phase — every session belongs to a
  project, the Inbox group does not exist, and History lists only archived
  sessions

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
  and submitting a spawn on it is prevented at the surface rather than failing on
  submission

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

- **WHEN** the built-in `native` (PI) slot is unavailable because the pi binary is absent
- **THEN** the visible cause names the pi installation surface（Settings → Agent 一键安装 pi）and contains no environment variable identifier — availability is derived from the binary's presence, not from provider credentials

### Requirement: Parked remote approvals surface in the workbench

Permission requests that stayed parked while no browser was connected to the workbench SHALL be surfaced to the operator on return, grouped so that a session waiting on a decision is distinguishable from one that is working. A session waiting on a parked decision SHALL be presented as waiting, not as running. The workbench SHALL rebuild the permission review surface from the read model when a waiting session is opened or reloaded, merging it with realtime push by `request_id` so no request is rendered twice and no push for an already-decided request resurrects a card.

#### Scenario: returning operator sees what is waiting

- **WHEN** the operator reopens the workbench after it ran with no browser connected while requests were parked
- **THEN** every session waiting on a decision is presented as waiting, with its parked requests reachable

#### Scenario: waiting is not reported as working

- **WHEN** a session is blocked on an unanswered permission request
- **THEN** the workbench does not present it as actively working

#### Scenario: 刷新后审批面从读模型重建

- **WHEN** the page is reloaded while a session has a parked permission request
- **THEN** the permission review surface (allow / deny actions) is presented again for that request without any new push

#### Scenario: 重建与推送按 request_id 幂等合并

- **WHEN** a request was rebuilt from the read model and a push for the same `request_id` arrives
- **THEN** only one decision surface for that `request_id` is shown

### Requirement: Submit control reflects submission and turn state

The composer's submit control SHALL reflect the state of the input and the focused session's turn:

- empty input and no in-flight work: the control SHALL render disabled;
- non-empty input and no in-flight work: the control SHALL render as the enabled send affordance;
- a submission POST in flight: the control SHALL render an in-progress indication instead of the send affordance;
- the focused session has a turn in flight and the input is empty: the control SHALL render as a stop affordance, and activating it SHALL request cancellation of the session's in-flight turn;
- the focused session has a turn in flight and the input is non-empty: the control SHALL render a queued affordance, and submitting SHALL enqueue the submission via the existing turn queue without dropping or replacing pending entries;
- the focused session's child is starting (spawn requested or in flight, no live turn yet) with the input non-empty: the control SHALL render a starting affordance that is visually distinct from the queued affordance — the submission is staged for the starting child, and the workbench SHALL NOT present it as queued behind a running turn;
- when the turn ends (or the cancel completes), the control SHALL return to the send affordance.

"Turn in flight" SHALL mean the workbench's own truth that a turn occupies the session — a working phase OR a spawn window OR a turn parked on a pending permission request OR the accepted-receipt phase (the operator's submission has been accepted and recorded as the newest transcript entry while no agent output entry has landed yet) — and SHALL NOT be derived from a display-only status slug that renames those states (e.g. waiting). While the turn is in flight only because the session awaits the operator's permission decision, the control SHALL additionally indicate that the session is waiting on the operator, so submitting reads as queueing behind an answerable prompt rather than disappearing into an unexplained queue.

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
- **THEN** the project header renders the project name and branch pill, and SHALL NOT render a `X sessions` count, an `active`/`idle` pill, or a `<sebas-status-badge>` inside the focused-session link

#### Scenario: queued messages do not leak into session chrome

- **WHEN** a session has queued messages while its own slug is `working`
- **THEN** the queued count appears only in the pending stack above the composer; nothing on the session row, session-head card, or project header marks the session itself as queued

### Requirement: Sessions belong to a project

Every session presented by the workbench SHALL belong to a registered project. Creating a session SHALL require a target project: `POST /api/sessions` without a usable `project_id` (omitted, `null`, blank, or unknown) SHALL be rejected with a typed 400 naming `project_id` — no project-less session SHALL ever come into existence through any path, and no Inbox group SHALL be reintroduced. A session's project ownership SHALL be part of its identity: a spawn failure SHALL NOT detach the session from its project or from the agent that was asked to serve it.

#### Scenario: Creation without a project is rejected

- **WHEN** a create-session request omits `project_id`, sends `null`, sends a blank value, or names an unknown project
- **THEN** the request is rejected with HTTP 400 and an error message naming `project_id`
- **AND** no session, mapping, or placeholder is created

#### Scenario: Creation with a project binds every layer

- **WHEN** a create-session request names a registered project
- **THEN** the session's working directory is resolved server-side from that project's registration
- **AND** the created session appears under that project in the workbench rail

#### Scenario: A failed spawn keeps the session's ownership

- **WHEN** a session's agent spawn fails (unknown agent, missing binary, handshake failure)
- **THEN** the session's mapping keeps its project directory and requested agent kind/mode
- **AND** the session remains listed under its project in the rail with the failure state
- **AND** the failure reason is presented inline in the workbench

#### Scenario: Project-less persisted sessions are dropped

- **WHEN** the session state is restored and an entry carries no project directory
- **THEN** that entry is dropped with a warning rather than loaded or persisted
- **AND** internal archive records (`closed-*`, acp-session-mapping) are exempt and keep their original mapping's project identity

## REMOVED Requirements

### Requirement: Execution node availability is stated, not discovered

**Reason**: Remote execution nodes move to a later phase; the workbench runs entirely on one machine, so per-node online/offline availability no longer exists as a concept.

**Migration**: Projects and sessions are always local; the workbench surfaces no node availability state. Execution-body availability (built-in native slot and ACP) remains governed by "Execution-body availability is stated, not discovered".
