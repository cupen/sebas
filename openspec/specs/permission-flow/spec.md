# permission-flow Specification

## Purpose
Governs the full round-trip of a tool-permission request: from the gated tool call raised by the built-in `sebas` agent's policy gate or by an ACP driver, through the workbench approval card with Allow-once / Allow-session / Deny buttons, back to the execution body that unblocks the tool call. Defines how per-session mode gating suppresses repeat prompts and how stale clicks, session ends, and unanswered requests stay fail-closed.

## Requirements

### Requirement: Gated tool call permission request

The system SHALL surface every gated tool invocation — raised by the built-in sebas agent's policy gate or by an ACP driver — as a permission decision point keyed by the driver-emitted `request_id`. The system SHALL park the permission request until a decision is returned, and SHALL correlate the decision to the request strictly by `request_id`, never by position or arrival order.

This SHALL hold for every turn of a session, not only the first: a session that has already decided at least one approval in an earlier turn SHALL register subsequent tool approvals exactly like the first — the pending request SHALL appear in the per-session approvals read model and SHALL render an approval card in every connected workbench client without a page reload. A turn whose approval request fails to register SHALL NOT remain silently parked: it MUST be observable as pending (read model + rail waiting badge) or must not park at all; an unregistered-but-parked turn that only cancel can recover is a violation.

#### Scenario: First-time tool call emits a permission card

- **WHEN** the agent invokes a tool whose `(tool, args)` signature is not on the session's allowlist
- **THEN** the system emits a `PermissionRequest` event carrying the session id, the `request_id`, the tool name, and the tool arguments
- **AND** the workbench renders an approval card with three buttons: `Allow once`, `Allow session`, `Deny`
- **AND** the pending request is recorded under its `request_id` so a later click can be correlated

#### Scenario: Parallel tool calls each get their own request id

- **WHEN** the agent invokes multiple tools concurrently
- **THEN** each permission request parks an independent oneshot under its own `request_id`
- **AND** replies to one request do not resolve any other request

#### Scenario: 每一轮工具环的审批请求都到达审批面

- **WHEN** a session in ask mode completes a decided approval turn (allow or deny) and a later turn in the same session requests another tool approval
- **THEN** the new pending request appears in the session approvals read model and an approval card renders in the workbench without a page reload

#### Scenario: 第二轮审批不丢（进程级）

- **WHEN** a session driven through two tool-approval turns (first decided via the API, second observed read-only)
- **THEN** the approvals read model lists the second pending request while the turn waits, and the session is decidable through the same surface as the first

### Requirement: Three decision outcomes

The system SHALL support three user decisions on a permission card in the workbench: `Allow once`, `Allow session`, and `Deny`. This capability owns the workbench-side rendering; the cross-driver decision vocabulary (including `escalate`) and `request_id` namespacing are governed by `agent-driver`. Each decision maps to a distinct answer delivered to the owning execution body and a distinct post-click card state. `Allow session` SHALL mean: allow the current request AND switch the session's mode to `auto` — it is the workbench's mode-switching surface; the former key-level grant-all allowlist is retired and mode gating is the only "stop asking" mechanism. `auto` SHALL leave an audit trail when selected from the card: the card SHALL flip in place to a "✅ 已切换自动模式" state.

#### Scenario: Allow once approves this call only

- **WHEN** the user clicks `Allow once`
- **THEN** the parked request is answered `allow` for this `request_id`
- **AND** the session's mode is NOT changed
- **AND** the card flips in place to a resolved "已允许（仅本次）" state

#### Scenario: Allow session approves and remembers

- **WHEN** the user clicks `Allow session`（「本会话不再询问」）
- **THEN** the parked request is answered `allow` for this `request_id`（当前请求立即放行）
- **AND** the session's mode is switched to `auto`（生效与 `desired`/`effective` 的既有语义一致）
- **AND** the card flips in place to the "✅ 已切换自动模式" audit-trail state

#### Scenario: Allow session with failed mode switch is honest

- **WHEN** the user clicks `Allow session` but the mode switch is rejected or cannot reach the execution body
- **THEN** the current request is still allowed（点击的首要语义不回退）
- **AND** the card presents the failure honestly（mode 未切换的如实状态），不伪装成已切换

#### Scenario: Deny rejects the call

- **WHEN** the user clicks `Deny`
- **THEN** the parked request is answered `deny`
- **AND** the session's mode is not modified
- **AND** the card flips in place to a resolved "已拒绝" state

### Requirement: Stale click handling

The system SHALL distinguish a live permission card from an already-resolved one. A click on a resolved card SHALL NOT resolve any parked request and SHALL surface a "请求已过期" notice to the user.

#### Scenario: Second click on a resolved card

- **WHEN** the user clicks a button on a permission card whose `request_id` has already been consumed
- **THEN** the workbench surfaces the "⚠ 请求已过期" notice
- **AND** no `PermissionReply` is emitted for that `request_id`

### Requirement: Fail-closed on missing responder

The system SHALL default to `deny` whenever a permission request cannot be answered — including when the session is gone or a reply arrives for an unknown `request_id`.

#### Scenario: Reply for unknown request_id is dropped

- **WHEN** a `PermissionReply` arrives for a `request_id` that has no parked responder
- **THEN** the reply is logged and dropped
- **AND** the parked request (if still pending elsewhere) resolves to `deny` via its own drop path

#### Scenario: Session termination while awaiting click

- **WHEN** the owning session terminates while a permission card is still awaiting user click
- **THEN** the parked oneshot is dropped
- **AND** the parked request resolves to `deny`
- **AND** the tool call does not execute

#### Scenario: unreachable control plane parks instead of denying

- **WHEN** a permission request is parked while no browser is connected (the workbench process keeps running)
- **THEN** the request stays parked and is not resolved to `deny` by the absence
- **AND** it is resolved when a client connects and answers, or when its session terminates

### Requirement: 待批请求可按会话枚举（读模型）

The system SHALL expose the currently parked permission requests of a session through a read model: for each parked request the session key, the permission `request_id`, the tool name, and the tool arguments SHALL be retrievable while the request is undecided. The read model SHALL reflect additions and resolutions immediately, and SHALL be empty once no request is parked. This read model is independent of the push channel: event delivery (the WS push) remains the realtime surface, but the read model SHALL NOT depend on having received the original event.

#### Scenario: 未决请求可从读模型取得

- **WHEN** an agent turn parks a permission request (request still undecided)
- **THEN** the session's read model lists that request with its `request_id`, tool name, and tool arguments

#### Scenario: 刷新或重连后仍可取得

- **WHEN** a client (re)opens the session or the page is reloaded while a request is parked
- **THEN** the read model still lists the pending request without any prior event delivery being required

#### Scenario: 批复后从读模型消失

- **WHEN** a parked request receives its decision
- **THEN** the read model no longer lists that request

### Requirement: Cancel 释放泊车审批（fail-closed）

When a turn is cancelled (stop-reply / interrupt) or a session is terminated while permission requests are parked, the system SHALL release every parked request of that turn fail-closed: no parked request survives as an orphan, and `turn_engaged` SHALL fall back to false once the turn has ended (no phase in flight AND no parked requests). A released request SHALL NOT be resolvable afterwards.

#### Scenario: 停止回复清空未决审批

- **WHEN** the operator stops the reply while a permission request is parked
- **THEN** every parked request of the session is released and the session reports no pending approvals

#### Scenario: 释放后回合状态复位

- **WHEN** a cancelled turn had parked requests that are now released
- **THEN** the session's engaged-turn state is false (the stop control no longer applies) and survives page reloads

#### Scenario: 释放的请求不可再批复

- **WHEN** a parked request has been released by a cancel
- **THEN** a later decision submission for that `request_id` is rejected instead of unblocking anything

### Requirement: 模式切换在转写留痕

A confirmed permission-mode switch on a session SHALL produce a persisted,
mode-specific transcript entry (the existing `permission_mode_result` entry
kind) recording the requested mode and the effective outcome. The entry
SHALL be written by the session backend at the point the switch is applied —
not synthesized client-side — so it survives page reloads and appears in
every connected client's transcript for that session. A switch that fails
SHALL surface its failure through the normal error surfaces and SHALL NOT
write a success contract entry. The transcript entry kind SHALL remain
renderable by the WebUI transcript view as a first-class entry (not folded
into generic markdown).

#### Scenario: 切换后条目即时落转写

- **WHEN** the operator switches a started session's mode via the composer
  menu and the switch is applied
- **THEN** a `permission_mode_result` entry appears in the session transcript
  naming the effective mode, without a page reload

#### Scenario: 条目跨刷新存活

- **WHEN** the operator reloads the page after a mode switch
- **THEN** the transcript still contains the mode-switch contract entry for
  that switch

#### Scenario: 切换失败不写成功条目

- **WHEN** a mode switch request is rejected (unknown mode, session not
  started)
- **THEN** no success contract entry is written; the failure is presented
  through the existing typed-rejection surface

#### Scenario: 空切换不留痕

- **WHEN** the requested mode equals the session's current desired mode (e.g.
  a session created with the default `ask` on an agent that advertises no
  session modes)
- **THEN** no `permission_mode_result` entry is written and the desired mode
  stays as it was — a switch that changes nothing reports nothing

### Requirement: 审批决策结果可见

After a parked permission request is decided (allow once, allow for
session, deny, or escalate), the outcome SHALL be observable in the UI
without manual unfolding: the tool call block produced by the approved or
denied call SHALL carry its execution outcome marker (已执行 / 已拒绝) on its
collapsed affordance, and the containing process fold's summary row SHALL
carry the same outcome marker, so a denied call is visually distinguishable
from a successful one at a glance. No fold SHALL be the only way to learn
the outcome. The result content itself SHALL be reachable through that
call's own block as the only content-fold toggle: ancestor folds on the
path may need expanding to reach the block (pure navigation that hides no
content), but no other content fold's state SHALL need toggling, and any
fold toggle SHALL never collapse or hide another layer (no deadlock).

#### Scenario: 放行后结果可见

- **WHEN** the operator allows a gated tool call and the tool executes
- **THEN** the corresponding tool call block shows its success outcome marker
  while still collapsed, and — after expanding the containing process fold
  to reach it — expanding that block alone reveals the result content, with
  no other content fold needing to be toggled

#### Scenario: 拒绝结果可辨识

- **WHEN** the operator denies a gated tool call
- **THEN** the tool call block renders the denial as an error-class outcome
  marker that is distinguishable from a success at a glance

### Requirement: Decision results are readable in the transcript

审批决策完成后，决策结果标识（已执行/已拒绝）SHALL 在**收起态**即可读（工具调用块的收起标题，以及其所属过程折叠的汇总行）；tool 结果内容 SHALL 以「展开该调用块本身」为唯一的内容开合动作即可读达——到达路径上的祖先过程折叠可为到达而展开（纯导航，不隐藏任何内容），除此之外无任何其它**内容**折叠需要切换；任一折叠的开合绝不连带隐藏另一层（无「点子折叠先折叠父级」的死路）——层级绝不死锁。单工具审批回合 SHALL 呈现工具环之后的 assistant 正文，不得丢失。

#### Scenario: allow then read the result

- **WHEN** 操作员批准一张权限卡且工具执行完成
- **THEN** 该调用块的收起标题即标明「已执行」，展开其所属过程折叠到达该块后、展开该块本身即读到结果内容（除此之外无任何其它内容折叠需要切换），且其后的 assistant 正文完整呈现

#### Scenario: decision stays labeled

- **WHEN** 已决策的审批条目被渲染（含页面刷新后）
- **THEN** 该条目上仍可见其结果标识（已执行/已拒绝）

### Requirement: Parallel approvals render concurrently

同一回合同时挂起多个权限请求时，每个待批请求 SHALL 同时拥有各自可直达的决策入口（可独立寻址，不排队串行呈现）；决策完成后，每个请求的条目（无论允许或拒绝）SHALL 连同各自结果保留在转写中，不得整体消失。

每张待批卡 SHALL 与唯一 `request_id` 精确配对：操作员在任一张卡上做出的决定 SHALL 原样携带该卡的 `request_id` 到达引擎，并被路由到对应的待批请求——任何到达顺序、合并顺序或页面刷新后重排都不得引起错配。待批卡的显示顺序 SHALL 确定：同一待批集合在刷新前后不得无因翻转（排序键任选，稳定即可）。

#### Scenario: two pending requests both decidable

- **WHEN** 一个回合同时挂起两个权限请求
- **THEN** 操作员可同时看到两张卡并独立决策，无需先处理完第一张才能触达第二张

#### Scenario: allowed entry remains after decision

- **WHEN** 并行请求之一被允许、另一个被拒绝
- **THEN** 两个工具条目都留在转写中，各带自己的结果（成功文本 / 错误标识）

#### Scenario: decision routes to the clicked card

- **WHEN** 两张待批卡（工具 A、工具 B）同时呈现，操作员对工具 A 的卡点 Allow、对工具 B 的卡点 Deny（先后顺序任意，包括先 Deny 后 Allow 的乱序）
- **THEN** 工具 A 被允许执行、工具 B 被拒绝，两者的 tool_result 与各自身份一致，不发生互换

#### Scenario: decision after reload still routes correctly

- **WHEN** 两个请求同时挂起期间刷新页面，挂起卡按稳定顺序重新呈现后操作员再决策
- **THEN** 每张卡的决策仍精确路由到该卡自己的 `request_id`，结果不互换

#### Scenario: pending card order is stable

- **WHEN** 同一待批集合在决策前后的两次呈现（含刷新页面后重建审批面）
- **THEN** 卡片显示顺序保持一致，不随无关状态翻转

### Requirement: Mode descriptions state behavioral equivalence honestly

模式菜单的描述文案 SHALL 如实陈述各模式的门控行为；行为同档的模式 SHALL 被描述为等价——任何描述不得暗示不存在的行为差异。

#### Scenario: equivalent modes say so

- **WHEN** 操作员查看两个门控行为完全一致的模式（如 allow 与 auto 同为全放行档）的描述
- **THEN** 两段描述不声称任何行为差异，且明确说明二者等价

### Requirement: Approval answer surfacing and observability

The review card SHALL bound its `answering` state: if the answer POST neither succeeds nor fails within 10 seconds, the card SHALL return to a retryable pending state with a visible error naming the timeout, instead of remaining silently disabled. The core SHALL log every approval answer it accepts (request_id, decision, session) at info level, so a click that never took effect can be distinguished from one that was never sent by comparing the browser network log with the core log.

#### Scenario: answer request hangs

- **WHEN** the operator clicks a decision and the POST to the answer endpoint never completes
- **THEN** within 10 seconds the card shows a visible timeout error, leaves the buttons enabled for retry, and the turn remains parked (fail-closed unchanged)

#### Scenario: answer accepted is traceable

- **WHEN** an answer POST reaches the core and is delivered to the parked request
- **THEN** the core log contains one info line naming the request_id, the decision, and the session, correlating with the browser's network log

### Requirement: Session mode gates whether the policy gate asks for a decision

Each session SHALL carry a mode (`ask`, `edit`, `allow`, `auto`, and any further values the shared vocabulary defines) that decides whether a tool action needs a decision at all. Under `auto` the session SHALL run without producing permission requests. The mode SHALL be a desired value held by the workbench backend, and the execution side SHALL report the mode it actually enforces. An execution body that cannot enforce a mode SHALL report that fact rather than appearing to enforce it. `auto` SHALL NOT be the default mode and SHALL leave an audit trail when selected.

The mode SHALL be selectable at session creation time from the workbench surfaces (web session create and mid-session mode switch), not only assigned by defaults. The built-in sebas agent SHALL enforce the mode in its policy gate (see below); an execution body that receives a mode it cannot apply SHALL NOT fail the session (non-fatal, same posture as model selection).

**Policy-gate gating（内置 sebas agent）**: the built-in sebas agent's policy gate SHALL consult the session's currently effective mode (the shared mode unit maintained by session creation and by the mid-session mode switch) before producing a permission request. Under a bypass tier (`allow`/`auto`) the gate SHALL resolve `allow` directly — no `PermissionRequest`, no permission card, silently and identically across every surface (the WebUI and any other consumer of the same driver path). A runtime mode switch SHALL take effect for subsequent gate consults without respawning.

The permission card's `Allow session` button（「本会话不再询问」）SHALL act as a mode-switching surface: allow the current request and switch the session mode to `auto` (see「Three decision outcomes」).

Sessions created without an explicit mode SHALL default to no mode (≈`ask`): every gated action asks. The mode, once set, lives on the session mapping (`desired_mode`) and SHALL be re-applied to the execution body on resume — at spawn for a driver-backed agent, on the policy gate for the built-in agent; `/new` and session end naturally return to the default tier.

#### Scenario: auto runs without prompting

- **WHEN** a session's mode is `auto` and its agent invokes a tool that would otherwise be gated
- **THEN** no permission request is produced and the tool proceeds

#### Scenario: desired and effective mode can differ

- **WHEN** the workbench sets a mode an execution body cannot enforce
- **THEN** the reported effective mode states what is actually enforced, and the difference is visible to the operator

#### Scenario: auto is an explicit choice

- **WHEN** a session is created without an explicit mode
- **THEN** it does not default to `auto`

#### Scenario: built-in sebas session honors allow at creation

- **WHEN** a built-in sebas session is created with mode `allow` and its agent invokes a gated tool
- **THEN** the tool proceeds without a permission request (the policy gate resolves `allow` under the bypass tier)

#### Scenario: built-in sebas mid-session switch to edit relaxes edit gating

- **WHEN** a running built-in sebas session is switched from `ask` to `edit` and then invokes a file-edit tool
- **THEN** the edit proceeds without a permission request while other gated categories still ask

#### Scenario: unknown mode is rejected, not degraded

- **WHEN** a create or switch request carries a mode outside the vocabulary
- **THEN** the request is rejected with an explicit error and the session's mode is unchanged

#### Scenario: policy gate is silent across surfaces

- **WHEN** a built-in sebas session's effective mode is a bypass tier (`allow`/`auto`) and its policy gate fires for a gated tool
- **THEN** the gate resolves `allow` directly — no permission request and no card appears on any surface (the WebUI included)

#### Scenario: runtime switch takes effect on the next policy-gate consult

- **WHEN** a running built-in sebas session is switched from `ask` to `allow` mid-turn
- **THEN** the next gated tool invocation's gate consult sees the new mode and resolves `allow` without producing a request, no respawn required

#### Scenario: 会话未设 mode 时默认逐次询问

- **WHEN** a session is created from the workbench with no mode set and its agent invokes a gated tool
- **THEN** the permission card flow runs as usual (default ≈ `ask`)

#### Scenario: resume re-issues the session mode

- **WHEN** a session with `desired_mode` = `auto` is resumed
- **THEN** the mode is re-applied to the execution body on resume and the gate stays silent from the first tool call

### Requirement: 升级决策的降级在转录可见

当会话的执行体不支持「升级（escalate）」语义时，审批卡提交升级 SHALL 产生可见结果：转录追加系统条目，说明该决策已按「仅放行一次」降级、以及操作者填写的原因已被记录；该路径下工具的执行 SHALL NOT 无任何痕迹。

#### Scenario: ACP 会话提交升级
- **WHEN** 操作者在 ACP 驱动会话的审批卡上选择「升级」并填写原因
- **THEN** 转录出现一条系统条目说明降级与原因去向，而非静默放行

#### Scenario: sebas 会话提交升级不回归
- **WHEN** 操作者在 sebas 内核会话的审批卡上选择「升级」
- **THEN** 升级按既有路径原样上抛，行为不因本需求回归
