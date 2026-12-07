# session-lifecycle Specification

## Purpose
Owns the mapping between channel keys and agent sessions: per-key session identity, lazy spawn on first message, race-safe spawn bookkeeping, dormant sessions restored across daemon restarts, turn queuing with back-pressure, and the full cleanup contract when a session dies.

## Requirements

### Requirement: Session identity is per chat and thread

The system SHALL key session mappings by the channel-neutral session identity
(`ChannelKey`: channel name plus a channel-specific opaque reference, see
`channels` and `openspec/glossary.md`). Each key maps to at most one session,
and distinct keys map to independent sessions with independent conversation
history. Workbench sessions use synthetic references with no thread component
under the `web` channel.

#### Scenario: Two topics in one chat are separate sessions

- **WHEN** submissions arrive under two different channel keys
- **THEN** each key maps to its own session with its own conversation history

#### Scenario: Main chat maps independently of topics

- **WHEN** a session is addressed under a fresh key while other keys already hold sessions
- **THEN** the fresh key maps to its own session, separate from every other key's session

### Requirement: Lazy spawn on first message

The system SHALL NOT pre-create sessions. The first text message on an unmapped session key SHALL atomically create a Spawning placeholder and emit a spawn instruction; subsequent messages SHALL be routed once the session activates. Spawn instruction emission and child activation for one session SHALL be independent of every other session: another session's live turn, in-flight spawn, or queued submissions SHALL NOT delay or suppress this session's spawn instruction or its activation. The webui workbench SHALL be able to hold several sessions with live children at the same time, bounded only by the existing capacity limit. A placeholder that exists without a first message (`awaiting_first_prompt`) SHALL NOT count as a turn in flight: it MUST NOT arm the turn-stall watchdog, MUST NOT be force-settled by it, and MUST NOT have synthetic error entries (such as turn-stall notices) appended to its transcript. The watchdog MAY only consider a session stalled once a real turn — triggered by a message or an explicit activation — has begun.

#### Scenario: First text spawns a session

- **WHEN** a text message arrives for a key with no mapping
- **THEN** a Spawning placeholder is inserted synchronously under the session map's single write lock
- **AND** a spawn instruction is emitted

#### Scenario: Mapping activation drains queued messages

- **WHEN** the spawned session completes its handshake
- **THEN** the mapping transitions to Active with the new session id
- **AND** messages staged during spawning are drained, in arrival order, as one combined prompt (joined with newlines)
- **AND** those staged submissions leave the observable pending stack at the moment they are combined

#### Scenario: Second session spawns while the first is working

- **WHEN** a text message is submitted to a second (0-turn placeholder or dormant) session while the first session's child is streaming a turn
- **THEN** the second session's spawn instruction is emitted and its child starts without waiting for the first session's turn to end
- **AND** both sessions can hold live children and make progress concurrently

#### Scenario: A failed spawn does not strand submissions

- **WHEN** a session's spawn fails (for example the agent command cannot start)
- **THEN** the mapping enters the typed failed state with the reason recorded, the staged submissions are no longer held as queueable, and the failure is observable on the session row/detail
- **AND** the next message submitted to that session retries the spawn instead of being appended to a queue that nothing will ever drain

#### Scenario: idle placeholder is never stall-settled

- **WHEN** a placeholder session created without a prompt sits idle longer than the configured turn-stall timeout
- **THEN** no stall watchdog event fires for it, no synthetic error entry is appended to its transcript, and its status remains writable

#### Scenario: stall watchdog still guards real turns

- **WHEN** a real turn on an active session produces no events for longer than the configured turn-stall timeout
- **THEN** the watchdog force-settles that turn as today

### Requirement: Double-spawn race protection

While a spawn is in flight for a key, the system SHALL stage incoming messages instead of spawning again. The stage SHALL be capped at 16 submissions. A submission that would exceed the cap SHALL be rejected visibly at the submission surface (a typed rejection carrying the reason), SHALL NOT be silently discarded, and SHALL NOT displace staged submissions. Staging and draining SHALL be race-free against a concurrent spawn activation. A second `/new` during an in-flight spawn SHALL be ignored.

#### Scenario: Second text during spawn is queued

- **WHEN** a second text message arrives while the session for that key is still Spawning
- **THEN** the message is appended to the pending queue and no second spawn is emitted

#### Scenario: Queue overflow drops the newest

- **WHEN** a message arrives while the pending queue already holds 16 messages
- **THEN** the incoming message is dropped and the submitting client is told so with a typed rejection naming the cap as the reason
- **AND** no already-staged submission is displaced, and no code path reports the submission as accepted

#### Scenario: Rapid duplicate /new spawns once

- **WHEN** `/new` is issued twice in quick succession for the same key
- **THEN** only one spawn instruction is emitted and the second command is ignored

### Requirement: Dormant sessions resume lazily

Sessions persisted across a daemon restart SHALL be restored as Dormant. A Dormant mapping reads as dead for liveness purposes. The first text on a Dormant mapping SHALL atomically claim a resume (replacing the mapping with a Spawning placeholder so concurrent messages queue rather than double-resume) and emit a resume instruction for the old session id. `/new` on a Dormant mapping SHALL mean a fresh spawn, not a resume.

The restoration contract SHALL also cover sessions of the built-in sebas execution backend. A built-in session SHALL be restored as Dormant without constructing a kernel; the first message on it SHALL claim it through the session backend seam and build the kernel at that moment, with the persisted transcript seeded into the kernel's history as text-only turns. When the provider registry is empty or no provider resolves, the claim SHALL fail with a typed rejection that points at the provider settings (Settings → Models), the session SHALL stay Dormant, and the system SHALL NOT fabricate reachability or construct a half-built kernel.

#### Scenario: First text after restart resumes

- **WHEN** a text message arrives for a key whose mapping is Dormant
- **THEN** the mapping is claimed for resume under the write lock and a resume instruction referencing the old session id is emitted

#### Scenario: Dormant /new starts fresh

- **WHEN** `/new` is issued for a key whose mapping is Dormant
- **THEN** a fresh session is spawned (replacing the dormant mapping) rather than resuming

#### Scenario: Rejected resume falls back to fresh

- **WHEN** the agent rejects the resume of an old conversation id
- **THEN** a fresh session is started under a new id
- **AND** the user is informed that the old conversation is gone

#### Scenario: Built-in dormant session resumes in place on the first message

- **WHEN** the first message arrives on a restored dormant built-in sebas session
- **THEN** no child process and no resume instruction are involved; the kernel is built lazily for that session and its persisted text history is seeded
- **AND** the session flips to active and the turn runs on top of the seeded history

#### Scenario: Built-in resume without a usable provider stays dormant

- **WHEN** the provider registry is empty (or no provider resolves) and the operator sends the first message to a restored dormant built-in session
- **THEN** the message is rejected with a typed cause pointing at the provider settings (Settings → Models)
- **AND** the session remains Dormant and no kernel is constructed, and no reachability is fabricated

### Requirement: Terminal error teardown keeps the session browsable

On a terminal agent error, the system SHALL, in order: finalize the turn with a visible failure entry in the transcript, clear the session key's permission grants, retire the live binding (dropping any pending submissions), and clear the key's runtime state. Dropped pending submissions SHALL be reported to the session's observers as not executed — the drop SHALL never be silent.

Teardown SHALL clear only the live binding and runtime state. The session's persisted record and transcript SHALL survive teardown: operators SHALL still find the session in the session list, its detail and transcript SHALL remain retrievable, and the terminal turn SHALL remain visible as a failure in that transcript. Removing the session record itself (list disappearance or detail unavailability) SHALL NOT be part of terminal teardown. The next message on that key SHALL build a new live binding on the surviving record — a rebuilt kernel for built-in sessions, a resume or respawn for ACP sessions — and only an explicit operator close SHALL remove the record.

A child process that dies mid-turn (crash, non-zero exit, vanished without a result frame) SHALL be detected and finalized into a terminal state promptly: the turn SHALL NOT linger in a running/queued presentation for the full stall-watchdog window when the child's death is already observable. A message submitted after the child's death SHALL either spawn a fresh session immediately or be rejected with a typed, visible cause — it SHALL NOT be parked in a state whose only exit is the stall watchdog's forced sweep. The forced sweep MAY remain as a safety net, but it SHALL NOT be the primary path by which a crashed session becomes usable again.

#### Scenario: Terminal error cleans up all chat state

- **WHEN** a session dies with a terminal error
- **THEN** the transcript shows the failure entry, the key's permission grants are cleared, and the live binding is retired while the session record stays
- **AND** pending submissions awaiting the dead session are dropped, never delivered to a later session
- **AND** each dropped submission is reported as not executed to observers that were watching the session

#### Scenario: Next message after death rebuilds a live binding

- **WHEN** a text message arrives after the live binding was retired by a terminal error
- **THEN** the session record is still present and the message builds a new live binding on it (a rebuilt kernel for built-in sessions, a resume or respawn for ACP sessions)
- **AND** the record is removed only by an explicit operator close

#### Scenario: Child death mid-turn finalizes the turn and keeps the session browsable

- **WHEN** the agent child process is killed mid-turn (child death, e.g. SIGKILL) and the turn is finalized as failed
- **THEN** the affected turn is finalized with a visible error-class transcript entry naming the cause
- **AND** the session remains present in the session list, and its detail and transcript remain retrievable through the session APIs
- **AND** the session record is never removed without an operator-visible notification

#### Scenario: child crash is finalized without the stall watchdog

- **WHEN** the agent child process exits mid-turn without emitting a result (crash) and the driver reports the death
- **THEN** the turn reaches a terminal failure state promptly (bounded by the driver's own death detection, not the stall-watchdog window), with a visible error entry
- **AND** the session does not present a running/queued state for the full stall-watchdog duration

#### Scenario: message after a crash is not zombie-parked

- **WHEN** the operator sends a message to a session whose child has crashed and whose turn has been finalized as failed
- **THEN** the message either spawns a fresh session immediately or is rejected with a typed visible cause
- **AND** it is not left parked in a queued state whose only exit is the stall watchdog's forced sweep

#### Scenario: Built-in terminal error keeps the record and rebuilds lazily

- **WHEN** a built-in sebas turn fails with a terminal upstream error (e.g. an authentication failure) and the session had queued submissions
- **THEN** the failure entry stays in the session's transcript and a checkpoint including it is persisted before the live binding is torn down
- **AND** the session remains listed and dormant (not removed), its detail and transcript remain retrievable, and every dropped queued submission is reported to observers as not executed
- **AND** the next message on the same key rebuilds the kernel lazily and completes a new turn once a provider is usable

### Requirement: Expected turn completion keeps the session

A completed turn (agent Finished) SHALL NOT remove the mapping. Queued turns, if any, SHALL be drained to the still-live session for the next round.

#### Scenario: Queued turn runs after completion

- **WHEN** a turn completes while another turn is waiting in the queue
- **THEN** the queued turn is sent to the same session as the next prompt

### Requirement: Turn queue back-pressure while streaming

While a session is actively streaming a turn, an incoming text message SHALL be enqueued (not sent) with a waiting acknowledgement, rather than interleaved. This SHALL hold for every channel that can submit text, including the `web` channel driven by the WebUI — no channel SHALL bypass back-pressure by writing the prompt into the transcript at submission time. The queued submission SHALL enter the session transcript only when it actually starts its turn. Priority messages (`/btw`) SHALL be inserted at the front of the queue.

#### Scenario: Message during active turn queues

- **WHEN** a text message arrives while the session's current turn is still in flight
- **THEN** the message is enqueued and acknowledged with a waiting indicator
- **AND** it is delivered only after the current turn completes

#### Scenario: Web submission does not interleave with the streaming turn

- **WHEN** the WebUI submits a message while the session is streaming a turn
- **THEN** the submission is queued and appears in the observable pending stack, not in the transcript
- **AND** the transcript receives a submission entry for it only when its turn starts, so the running turn's output is never interleaved by a not-yet-started submission

#### Scenario: /btw jumps the queue

- **WHEN** `/btw <text>` arrives while earlier turns sit in the queue
- **THEN** the priority message is placed ahead of them and is delivered first

### Requirement: Capacity limit on concurrent sessions

The system SHALL enforce a configured maximum number of concurrent sessions. Spawn attempts beyond the limit SHALL be rejected with a capacity error and SHALL NOT displace existing mappings.

#### Scenario: Spawn beyond capacity is rejected

- **WHEN** a spawn would exceed the configured session capacity
- **THEN** the spawn is rejected with a capacity error

### Requirement: Restart recovery with corruption tolerance

On daemon start, the system SHALL restore the persisted session map from the state store: an empty store yields an empty table; restored entries become Dormant. Session-map entries SHALL be written per mutation, so that an unclean exit preserves every committed mapping and shutdown ordering no longer decides what survives. The daemon SHALL never refuse to start because of session-map state itself: a session map whose entries cannot be read is reported honestly and the daemon starts with an empty table. A state store that cannot be opened at all is governed by the state store's corruption rule and SHALL NOT be reset or recreated by session-map recovery.

#### Scenario: Corrupt session map is quarantined

- **WHEN** the persisted session-map entries cannot be read at startup
- **THEN** the unreadable data is set aside rather than presented as valid, with the reason logged
- **AND** the daemon starts with an empty session table
- **AND** a store that cannot be opened at all follows the state store's corruption rule instead (refuse to start with a diagnostic, never reset)

#### Scenario: Missing file starts empty

- **WHEN** no persisted session map exists at startup
- **THEN** the daemon starts with an empty table and no error

#### Scenario: Snapshot precedes shutdown kill

- **WHEN** the daemon shuts down while sessions are active
- **THEN** every mapping committed before shutdown is already durable in the state store
- **AND** shutdown ordering cannot lose a mapping, because no shutdown-time snapshot is required to persist it

#### Scenario: Unclean exit keeps the mapping

- **WHEN** the daemon is killed without a graceful shutdown while sessions are active
- **THEN** after restart the session map contains every mapping committed before the kill
- **AND** it does not depend on a snapshot having been written at the last graceful shutdown

### Requirement: Pending submissions are observable and manageable

Every submission the core has accepted but not yet started SHALL be observable to clients as a pending submission carrying a stable id, its text, its position, and its disposition:

- `staging` — accepted before the session existed (spawn window); it will be combined with its siblings into one prompt at activation;
- `turn` — accepted while a turn was in flight; it will run as its own turn, in order.

A priority (`/btw`) submission SHALL be observable as such and SHALL remain ahead of non-priority submissions. Clients SHALL be able to remove a pending submission by id and to reorder it within its own disposition group. Reordering SHALL NOT move a submission across disposition groups and SHALL NOT move a non-priority submission ahead of a priority one. Once a submission has left the pending stack (its turn started, or it was combined at activation), remove and reorder requests against its id SHALL be rejected with a typed reason rather than silently ignored.

#### Scenario: pending submission exposes id, order and disposition

- **WHEN** a client observes a session with submissions staged during spawn and submissions queued behind a streaming turn
- **THEN** every not-yet-started submission is listed with a stable id, its text, its position and its disposition (`staging` or `turn`)

#### Scenario: removing a pending submission

- **WHEN** a client removes a pending submission by id before it starts
- **THEN** it no longer appears in the pending stack and is never delivered to the agent

#### Scenario: reordering within a disposition group

- **WHEN** a client reorders a non-priority pending submission to a new position inside its own group
- **THEN** subsequent delivery follows the new order

#### Scenario: priority submissions stay ahead

- **WHEN** a client attempts to reorder a non-priority submission ahead of a priority one
- **THEN** the request is rejected with a typed reason and the order is unchanged

#### Scenario: a started submission can no longer be managed

- **WHEN** a client removes or reorders a submission whose turn has already started
- **THEN** the request is rejected with a typed reason stating that it is already running, and the running turn is unaffected

### Requirement: Spawn independence is observable in the workbench

While one session is working, the workbench SHALL present other sessions' startup progress from their own lifecycle state: a session whose child is starting SHALL be presented as starting (with its submissions staged), never as queued behind another session's turn, and a session whose spawn failed SHALL present the recorded reason at the surface where the operator submitted. The rail's per-session status SHALL reflect each session's own state without cross-session coupling.

#### Scenario: submitting to a placeholder while another session streams

- **WHEN** the operator sends the first message to a 0-turn placeholder while a different session is streaming
- **THEN** the placeholder's row moves to starting and the composer's submission is shown as staged for startup, not as a queued turn

#### Scenario: failed spawn names the cause

- **WHEN** a session's spawn fails and the operator focuses or submits to it
- **THEN** the workbench states the failure reason inline at the composer and the submission surface allows retry

### Requirement: Session map is persisted per mutation

Each committed change to a session's mapping SHALL be durable in the state store before it is observable to clients, so that an abrupt process exit cannot roll a mapping back to an earlier state. The session map SHALL NOT be persisted only at shutdown.

This SHALL apply to every execution backend, including built-in sebas sessions: their mapping (session identity, project directory, desired mode, current model, operator label, captured task id, first-prompt preview) SHALL be written per mutation — on creation, mode change, model change, label change, task-id capture, and close (close deletes the row) — and MUST NOT depend on a later event to become durable.

#### Scenario: A committed mapping survives a kill

- **WHEN** a session is created and its mapping is observable to a client, and the daemon is then killed immediately
- **THEN** after restart the mapping is present with the same session identity and desired mode

#### Scenario: Rolling back a mapping is not observable

- **WHEN** a mapping change is committed and a client then reads the session map
- **THEN** the read reflects the committed change
- **AND** a subsequent abrupt exit does not revert it

#### Scenario: Built-in session mutations are durable per mutation

- **WHEN** a built-in sebas session is created, or its mode, model, label or task association changes, or it is closed
- **THEN** the corresponding session_map row is written (deleted on close) before the change is observable to clients
- **AND** an abrupt process exit after the change does not revert it

### Requirement: Session state vocabulary is shared and closed

The session state vocabulary — the session phase reported by the workbench backend and the session mode (`desired` / `effective`) — SHALL be carried by a single shared definition rather than by ad-hoc strings redeclared per layer. The set of accepted values SHALL be closed and their spellings SHALL be fixed: every producer SHALL draw from one value set even though each surface emits only the subset valid for it. An unrecognized value received on the wire SHALL NOT fail deserialization, drop the message, or close the connection; it SHALL be carried as an explicitly-marked unknown value. The user-facing status shown by the workbench SHALL be derived from the phase by a type-checked mapping, never by matching on string literals.

#### Scenario: Both sides share one value set with fixed spellings

- **WHEN** the backend emits a session phase and the workbench renders it
- **THEN** both values come from the same shared definition
- **AND** every value retains the exact spelling it had before this vocabulary was typed (including hyphenated forms such as the spawn-failure phase)

#### Scenario: An unknown phase from a newer peer is tolerated

- **WHEN** a browser tab from an older build receives a phase value it does not know
- **THEN** the message is still accepted and the session remains observable
- **AND** the value is surfaced as an unknown phase rather than causing a deserialization failure or a dropped frame

#### Scenario: Adding a phase value cannot silently miss a handler

- **WHEN** a new phase value is added to the shared definition
- **THEN** every consumer that branches on the phase fails to compile until it handles the new value
- **AND** no consumer relies on a string comparison that would silently take a default branch instead

#### Scenario: Display status is derived, not string-matched

- **WHEN** the workbench renders a session's status for the operator
- **THEN** the status is produced by mapping the shared phase value to the presentation status
- **AND** a phase whose presentation mapping is missing is a compile-time omission, not a silently wrong label

#### Scenario: Session mode crosses every layer as one type

- **WHEN** a session's desired or effective mode is read or set through the web UI request surface
- **THEN** it is carried as the shared mode type rather than as a free-form string
- **AND** an unrecognized mode received on the wire is tolerated as an unknown mode instead of being rejected

### Requirement: 取消请求即时确认

When the operator issues a cancel (stop) for an in-flight turn, the UI SHALL
present an immediate acknowledgement of the pending cancel (composer control
state and/or a transcript notice) at click time — the acknowledgement SHALL
NOT wait for the agent's next output. If the backend cannot interrupt the
child immediately (silent period), the cancel SHALL remain visually pending
and the turn SHALL be finalized as cancelled as soon as the child becomes
responsive or exits; the system SHALL NOT present the turn as running with
no indication that a cancel is pending during that window. The final
cancelled outcome SHALL appear in the transcript once applied.

#### Scenario: 点击停止即时有反馈

- **WHEN** the operator clicks stop while the agent is in a silent period
- **THEN** within the click's response cycle the composer shows the cancel as
  pending (not a plain running state), before any agent output arrives

#### Scenario: 取消最终生效并留痕

- **WHEN** a pending cancel reaches the child and the turn is finalized
- **THEN** the transcript shows the turn was stopped, and the session is
  reusable for a follow-up message

### Requirement: Crash settles the backend turn promptly

agent 子进程回合中途死亡时，后端回合 SHALL 在 UI 错误卡片呈现的同一时间窗内进入终态——不得残留会趋向停滞看门狗地平线（数百秒）的 running/working 相位；终态可见后 SHALL 立即可接受新提交，无需等待停滞看门狗强制收尾。

#### Scenario: refocus after crash can send immediately

- **WHEN** agent 进程回合中途崩溃且 UI 已显示错误终态卡片，操作员随后重聚焦该会话
- **THEN** composer 立即可提交新消息（无残留的停止/运行中可供性），且后端回合此刻已是终态

#### Scenario: no stall-horizon residue

- **WHEN** 一次崩溃已将回合终态化
- **THEN** 该回合之后不需要停滞看门狗的强制收尾兜底（无二次「回合停滞」卡片）

### Requirement: Persisted spawning states settle on restore

恢复路径载入持久化状态时，任何处于 spawning 相位的会话 SHALL 被强制落定：要么按
既定 spawn 流程重新投递（spawn 指令重发，成功则照常激活），要么在会话投影追加一条
合成错误条目并转为明确的失败/idle 终态。恢复完成后 SHALL NOT 存在任何仍停留在
spawning 相位的会话。单个会话的落定 MUST NOT 延迟或抑制其它会话的恢复。

内置 sebas 会话 SHALL NOT 以 spawning 相位持久化：包括 0-turn 占位在内，内置会话
落库时恒带确定的 session id 且处于 dormant 形态，因此恢复落定对内置会话 SHALL NOT
重投任何 spawn 指令。恢复出来的内置 0-turn 占位 SHALL 呈现为空转录的休眠会话，
其首条消息照常认领内核。

#### Scenario: 重启后不留僵尸 spawning

- **WHEN** 实例在某会话处于 spawning 相位时退出，随后实例重启并恢复状态
- **THEN** 该会话不再处于 spawning 相位：或已重新进入 spawn 流程，或其投影含
  合成失败条目且状态为非 spawning 终态

#### Scenario: 落定不阻塞其余恢复

- **WHEN** 恢复时同时存在 spawning 会话与多个 dormant 会话
- **THEN** dormant 会话的恢复不被 spawning 会话的落定过程阻塞

#### Scenario: 内置 0-turn 占位以休眠空会话恢复

- **WHEN** 一个内置 sebas 的 0-turn 占位被持久化后实例重启
- **THEN** 它以带确定 session id 的休眠空会话恢复（保留命名/预览/任务关联），不触发任何 spawn 重投
- **AND** 操作者在其上发送首条消息时内核才被构建

### Requirement: Turn completing without visible output appends a notice

一个真实回合（由消息或显式激活触发）终止时，若未产生任何可见输出条目（正文、
thinking、工具、错误皆无），系统 SHALL 向会话投影追加一条合成提示条目，说明回合
已结束且无输出。该提示条目在会话时间线上 SHALL 与其它条目同样可见。MUST NOT 让
一个回合在时间线上不可见地消失。

#### Scenario: 空回合有落点

- **WHEN** 会话收到一条消息，子进程正常结束回合但未产生任何输出条目
- **THEN** 会话投影追加合成提示条目，回合在时间线上可见

#### Scenario: 正常回合不受影响

- **WHEN** 回合正常产生正文或工具输出后结束
- **THEN** 不追加零输出提示条目

### Requirement: Sebas-backed sessions report lifecycle truth

A session driven by the sebas agent kernel SHALL advance the shared session-state vocabulary exactly like ACP-backed sessions do — through the same metadata channel, with status derivation remaining the single shared function. The sebas path SHALL publish, at minimum: the turn-in-flight truth while a sebas turn is streaming or parked on a pending permission request; the terminal transition when a turn settles (done for a completed turn, failed for an errored one); and the session title derived from the operator's first message. Consequences that MUST hold for every observer (rail status dot, history cards, active/dormant counters, composer control): a sebas session that finished a turn SHALL NOT present as queued or active; the top-level active/active-vs-dormant counts SHALL reflect sebas sessions truthfully; and a sebas session SHALL NOT remain unnamed («未命名会话») after its first message when ACP sessions in the same view are named. A sebas session restored after a process restart SHALL report Dormant until its first message claims the kernel — it MUST NOT present as active, queued or working while no kernel exists.

#### Scenario: sebas turn reports in-flight while streaming

- **WHEN** a sebas session is streaming a turn (e.g. a long trickle scenario)
- **THEN** the session reports turn-in-flight truth on the shared channel
- **AND** the composer shows the stop affordance and the rail dot shows the working status

#### Scenario: sebas turn settles to done

- **WHEN** a sebas turn completes normally
- **THEN** the session's status advances to done on the rail and history cards
- **AND** the active/dormant counters no longer count it as active

#### Scenario: sebas turn settles to failed

- **WHEN** a sebas turn ends in an upstream error
- **THEN** the session's status advances to failed, not queued

#### Scenario: sebas session is named after the first message

- **WHEN** the operator sends the first message in a new sebas session
- **THEN** the rail and history present the session titled from that message, matching the ACP naming behavior

#### Scenario: counts include sebas sessions truthfully

- **WHEN** the history page renders with a mix of ACP and sebas sessions, of which some sebas turns have completed
- **THEN** the active and dormant counters agree with the per-session statuses shown on the same page

#### Scenario: restored sebas session reports dormant

- **WHEN** a sebas session is restored after a process restart and no message has been sent yet
- **THEN** its status is dormant — not queued, active or working — and the rail, history card and counters present it as dormant
- **AND** after the first message claims the kernel the status advances to active, and later turns settle as done/failed like any live sebas session

