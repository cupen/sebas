## RENAMED Requirements

- FROM: `### Requirement: Hook-driven permission request`
- TO: `### Requirement: Gated tool call permission request`

## MODIFIED Requirements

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

## REMOVED Requirements

### Requirement: Session mode gates whether a decision is requested

**Reason**: 该要求的模式落地条款绑定 claude 执行路径——claude CLI 的权限模式映射（`--permission-mode` / acceptEdits / bypassPermissions）与 PreToolUse hook 侧门控随 Claude Code 桥整包停放 `drafts/claude-bridge/`，产品内不再有该路径。

**Migration**: 模式语义与门控改由内置 sebas agent 的审批门承担，见新增的「Session mode gates whether the policy gate asks for a decision」；通用条款（模式词表、desired/effective 差异、auto 非默认、未知模式拒绝、resume 重放）原样保留。

### Requirement: 升级决策的可见降级

**Reason**: 该要求的场景以执行体 slug 命名，内置 agent 由 `native` 改名为 `sebas` 后场景名不再对应现行 slug。

**Migration**: 见新增的「升级决策的降级在转录可见」，条款与场景内容不变，仅执行体命名随之更新。

## ADDED Requirements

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
