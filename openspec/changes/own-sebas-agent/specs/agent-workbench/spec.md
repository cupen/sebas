## REMOVED Requirements

### Requirement: Session execution over the native agent kernel

**Reason**: 原文钉的是「内置槽位跑 `pi --mode rpc` 子进程、内核只服务 legacy 会话」，与本 change 相反（pi 删除、内置槽位改跑进程内内核）。条款由「Session execution over the sebas agent kernel」取代。

**Migration**: 内置槽位 wire id 由 `native` 改为 `sebas`；`agent-*` 存量会话的转录读路径不变（见新条款的「legacy sessions stay readable」）。

### Requirement: Gated call approval on the native kernel

**Reason**: 条款随内置体改名，且原文的门控工具清单含内核并不提供的 `apply_patch`。条款由「Gated call approval on the sebas kernel」取代。

**Migration**: 无需迁移——fail-closed 与审批卡往返语义不变；门控工具清单按内核实际工具面收敛为 bash / write / edit。

### Requirement: Execution-body availability is stated, not discovered

**Reason**: 场景名 `native kernel without credentials shown as unavailable` 须随内置体改名，而工具禁止在 MODIFIED 中改场景名。条款由「Execution-body availability is stated from the backend's own report」取代。

**Migration**: 无需迁移——可用性口径与「操作员语言」措辞要求不变；内置槽位的唯一前置仍是可解析的 provider。

### Requirement: Model selection covers the native kernel

**Reason**: 原文钉的是「pi 子进程通告的模型表 + `set_model` 往返」，随 pi 删除失效。条款由「Model selection covers the sebas kernel」取代。

**Migration**: 无需迁移——内置会话的模型选择改由内核暴露的模型表提供；无法应用的切换仍是非终态错误、会话存活。

### Requirement: 转录为操作者提交渲染用户气泡（不分执行体）

**Reason**: 场景名 `native 会话发出消息` 须随内置体改名。条款由「转录为操作者提交渲染用户气泡（含内置 agent）」取代。

**Migration**: 无需迁移——转录呈现契约不变。

### Requirement: 排队提交在 native 会话可见

**Reason**: 条款与场景名均随内置体改名。条款由「排队提交在 sebas 会话可见」取代。

**Migration**: 无需迁移——排队栈呈现契约不变。

## ADDED Requirements

### Requirement: Session execution over the sebas agent kernel

The built-in agent slot (wire id `sebas`) SHALL execute sessions on the in-process
sebas agent kernel. The slot SHALL always be present and non-deletable, and SHALL NOT
resolve a launch definition, probe a binary, or spawn a child process: it is not a
driver-backed agent. The kernel SHALL own session creation, the turn loop, the
six-tool set (bash / read / write / edit / glob / grep), project memory injection, the
policy gate with its approval requests, model switching, and cancellation and budget
semantics. The slot's availability SHALL be stated from its only precondition — a
provider in the workbench's provider registry that resolves to an endpoint and a
credential — not from any external binary or routing layer.

Sessions created before this slot existed (`agent-*` keys) SHALL keep their recorded
history readable through the existing read paths and SHALL NOT be treated as a
separate execution body. Where a rebuild from archive cannot be served by the kernel,
the workbench SHALL answer with a typed rejection naming the cause instead of
fabricating a session.

#### Scenario: WebUI session on the sebas kernel

- **WHEN** a workbench create-session request carries `agent = "sebas"`
- **THEN** the session runs on the in-process kernel, appears in the workbench snapshot with project_dir honored and zero turns until the first prompt

#### Scenario: no agent hint resolves to the built-in agent

- **WHEN** a session is created without an explicit agent and `[acp] default` is unset
- **THEN** it executes on the built-in `sebas` agent and no third-party binary is probed

#### Scenario: built-in slot needs no launch definition

- **WHEN** the workbench starts with no `[acp.agents.*]` entry and an empty agents store
- **THEN** the `sebas` slot is present and can serve new sessions as soon as a provider resolves

#### Scenario: legacy sessions stay readable

- **WHEN** a previously created `agent-*` session is listed or reopened
- **THEN** its recorded turns and tool traces remain readable through the turn-content API, and the session is not routed to a second execution body

#### Scenario: unsupported archive rebuild is refused honestly

- **WHEN** a rebuild from archive is requested for a session the kernel cannot rebuild
- **THEN** the workbench answers with a typed rejection naming the cause and no session is fabricated

### Requirement: Gated call approval on the sebas kernel

The sebas kernel SHALL surface policy-gated tool calls (bash / write / edit in Ask mode) as approval requests rather than executing them. When a browser is connected to the workbench, the approval SHALL be presented as an approval card in the web UI; the operator's decision (allow-once / allow-session / deny with reason) SHALL round-trip to the kernel's approver. Failure to answer SHALL fail closed (the call is not executed).

#### Scenario: WebUI answers a sebas gated call

- **WHEN** a sebas session requests approval for a gated tool call while a browser is connected
- **THEN** the workbench presents it as an approval card with decision options
- **AND** an allow-once decision lets only that call through, a deny rejects it, and no answer leaves it unexecuted

#### Scenario: No WebUI attached to a sebas gated call

- **WHEN** a sebas session requests approval but no browser is connected
- **THEN** the request is denied (fail-closed) and the tool call is not executed

### Requirement: Execution-body availability is stated from the backend's own report

The composer's execution-body selector and the creation dialog's agent list SHALL
reflect, for each execution body, whether it can serve new sessions in the current
process configuration. An execution body that cannot serve new sessions — for
example the built-in `sebas` slot when no provider can be resolved — SHALL be presented
as unavailable with its cause stated, and SHALL NOT be selectable such that the
operator only discovers the failure on submission. Availability SHALL be derived
from the session backend's own report of every execution body, not from the ACP
side alone. The built-in slot's availability SHALL NOT depend on any external
binary or runtime being installed; its only precondition is a resolvable provider.

The cause SHALL be stated in operator-facing language: it SHALL name the
remediation surface (for example "未配置模型凭据 — 到 Settings → Models 配置
provider"), and SHALL NOT expose internal environment variable names or other
implementation identifiers in the default-visible copy; such identifiers MAY
appear in a tooltip or help link only. The cause SHALL NOT direct the operator
to install any agent binary.

#### Scenario: sebas kernel without credentials shown as unavailable

- **WHEN** the built-in `sebas` slot has no resolvable provider and the composer is rendered
- **THEN** the `sebas` option is shown as unavailable with the cause stated,
  and submitting a sebas spawn is prevented at the composer rather than
  failing at the core

#### Scenario: unavailable cause speaks operator language

- **WHEN** the sebas slot is unavailable for lack of a provider
- **THEN** the visible cause names the remediation surface and contains no
  environment variable identifier such as `SEBAS_AGENT_PROVIDER_API_KEY`, and
  no installation instruction

#### Scenario: both bodies available

- **WHEN** both an ACP agent and the built-in `sebas` slot can serve new sessions
- **THEN** the selector offers both without degradation notices

#### Scenario: availability recovers without reload

- **WHEN** the cause making an execution body unavailable is resolved while the
  page stays open
- **THEN** the selector offers that body again without the operator reloading

### Requirement: Model selection covers the sebas kernel

The composer SHALL offer model selection for built-in `sebas` sessions drawn from the
models the sebas execution body exposes (no hardcoded model table), and a model chosen
for such a session SHALL apply to its subsequent turns, with the session's current
model visible afterwards. A sebas session created with no model chosen SHALL run on
the execution body's default model, and the composer SHALL NOT show a false
"selected" state for it. A model switch that cannot be applied (for example a model
whose provider has no resolvable credential) SHALL surface as a non-terminal error
with the session remaining usable. Sessions on other execution bodies keep their
existing model-selection behavior unchanged.

#### Scenario: sebas session model dropdown is populated

- **WHEN** the operator opens the model dropdown for a built-in `sebas` session
- **THEN** it lists the models the sebas execution body exposes rather than being empty

#### Scenario: chosen model applies to subsequent turns

- **WHEN** the operator selects a model on a built-in `sebas` session and sends a message
- **THEN** the turn runs with the selected model, and the session's current model is visible afterwards

#### Scenario: unselected falls back to default

- **WHEN** a built-in `sebas` session is created with no model chosen
- **THEN** its turns run with the execution body's default model and the composer shows no false "selected" state

#### Scenario: unapplicable model fails honestly and session survives

- **WHEN** a model is applied whose provider has no resolvable credential and the switch is refused
- **THEN** the failure surfaces as a non-terminal error naming the cause, and the session remains usable

### Requirement: 转录为操作者提交渲染用户气泡（含内置 agent）

工作台转录区 SHALL 为操作者提交的每条用户消息渲染用户侧气泡，无论会话由 ACP 驱动还是 sebas 内核执行；sebas 面不得出现「只见回复不见提问」的转录。

#### Scenario: sebas 会话发出消息
- **WHEN** 操作者在 sebas 内核会话中提交一条消息并等待回合完成
- **THEN** 转录区在该回合回复之前出现这条消息的用户气泡，内容与提交原文一致

### Requirement: 排队提交在 sebas 会话可见

会话存在尚未开始执行的排队提交时，工作台 SHALL 呈现待执行栈（条目、顺序调整、移除），且该呈现不因执行体不同而缺失；sebas 内核会话的排队提交同样可见。

#### Scenario: sebas 回合进行中追加提交
- **WHEN** sebas 会话回合进行中操作者再提交一条消息
- **THEN** 待执行栈出现该提交的条目，可将其移除；回合结束后队列按序执行

## MODIFIED Requirements

### Requirement: Composer toolbar composition

The composer toolbar SHALL place the focused session's read-only agent identity (with the lock affordance) at the bottom-left, and the model chip and submit control at the bottom-right. The bottom-left tool group SHALL carry the session's permission-mode switch, rendered as a compact select: its resting width SHALL fit the selected label (max-content behaviour) within a small cap (about 110px), and its option labels SHALL be Title Case (Ask/Edit/Allow/Auto) — the wire vocabulary stays lowercase. The mode switch SHALL always present a definite value: every session's `desired_mode` SHALL be one of the four control-plane words and SHALL NOT be nullable on the wire or in memory — the `Option<String>` shape is dropped entirely. **The control-plane default is `ask`** — the domain's `SessionMode::#[default]` (every gated action pauses for operator approval). A session created without an explicit mode choice SHALL be stored with `desired_mode = "ask"`, the creation dialog SHALL preselect `ask`, and any pre-existing database row whose stored value is null SHALL be rewritten to `"ask"` by a one-shot startup migration before it is ever projected. There SHALL be no read-path fallback that interprets null as ask — the migration is the single point where null goes away, and every projection afterwards reads the migrated value verbatim. The composer SHALL NOT render an empty or placeholder mode state. The toolbar's left and right tool groups SHALL align on a shared baseline (a stable grid or equivalent), so controls of different intrinsic heights line up horizontally instead of floating apart. The composer SHALL NOT render a settings entry — the app shell owns settings — and SHALL NOT render any creation control; the toolbar mode switch is the mid-session surface, and the creation dialog owns the creation-time choice.

Each of the four control-plane words SHALL map to a definite executor behaviour on every supported agent, or produce an explicit typed report that the executing body cannot honour it:

- **sebas kernel**: `ask` gates every policy-gated call behind an approval request, `edit` auto-allows the file-modifying tools (write / edit) while still gating the rest, and `allow` and `auto` run without approval requests; the policy classification and the bash sandbox stay in force in every mode, and the mapping SHALL take effect mid-session so a switch changes real behaviour.
- **generic ACP agents**: the ACP protocol carries no permission-mode vocabulary; a mode switch SHALL surface an explicit typed notice that the mode cannot be applied to this body and the session's previous mode SHALL remain in effect. The system SHALL NOT pretend the switch succeeded.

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

- **WHEN** the operator switches the mode on a generic ACP session
- **THEN** the system surfaces a typed notice that the executing body cannot apply the new mode, and the session's previous mode remains in effect

#### Scenario: mode switch on the sebas kernel takes effect

- **WHEN** the operator switches a sebas session from `ask` to `allow` and then submits a prompt that calls a policy-gated tool
- **THEN** the call runs without an approval request, and switching back to `ask` gates the next policy-gated call again

#### Scenario: toolbar rows share a baseline

- **WHEN** the toolbar renders controls of different intrinsic heights (select, chip, icon button)
- **THEN** the groups align on one horizontal baseline with no control sitting visibly higher or lower than its neighbours

#### Scenario: no mode control in the composer

- **WHEN** a session is focused and the operator inspects the composer toolbar
- **THEN** the permission-mode switch renders in the toolbar's left tool group as a compact select

#### Scenario: no settings entry in the composer

- **WHEN** the operator inspects the composer toolbar
- **THEN** no settings control is rendered; settings remain reachable from the app shell's sidebar entry

### Requirement: Assistant turn identity shows the bound agent

The author identity of each assistant turn SHALL display the display name of
the agent kind bound to the session (e.g. `opencode`), resolved from the
agent catalog (`/api/agents`) by the session's `agent_kind`; the reserved
`sebas` kind SHALL display its catalog name. When no display name is
available the raw slug SHALL be shown. The avatar remains text-form (icon
graphics are out of scope).

#### Scenario: agent display name is shown

- **WHEN** the focused session is bound to an agent kind whose catalog
  display name is `opencode`
- **THEN** the assistant turns' author label reads `opencode` rather than
  a generic `assistant`

#### Scenario: missing display falls back to slug

- **WHEN** the agent kind has no display name in the catalog
- **THEN** the author label falls back to the raw `agent_kind` slug

### Requirement: 会话内模型切换留痕

会话进行中切换模型成功后，转录 SHALL 追加一条系统条目记录新旧模型；该留痕在 ACP 与 sebas 两条执行体上行为一致。

#### Scenario: 中程切换模型
- **WHEN** 操作者通过模型芯片把会话模型从 A 切到 B 且切换成功
- **THEN** 转录出现一条包含新旧模型名的系统条目，后续回合正常执行

### Requirement: Model-switch receipts are operator-driven and uniform

A successful operator-initiated model switch SHALL append exactly one system
receipt entry to the conversation transcript naming the previous and the new
model, and this SHALL hold identically for every agent kind (generic ACP agents
and the sebas kernel). Model information reported by the agent
child on its own initiative — including the startup default after a crash
recovery and any re-report on child restart — SHALL NOT produce a switch
receipt. A rejected switch keeps the existing typed rejection presentation and
SHALL NOT produce a success receipt.

#### Scenario: switch receipt appears for every agent kind

- **WHEN** the operator switches the model of a session, for each agent kind (generic ACP, sebas)
- **THEN** exactly one system receipt naming the old and new model appears in the transcript
- **AND** the next turn runs under the chosen model

#### Scenario: child restart does not fake a switch receipt

- **WHEN** the agent child crashes and the session recovers
- **AND** subsequent turns run on the child's restart default model
- **THEN** no「模型已切换」receipt appears for the restart-implied model
- **AND** a later operator-initiated switch still produces exactly one receipt naming the actual previous and new model
