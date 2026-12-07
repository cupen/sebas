## REMOVED Requirements

### Requirement: Native-backed sessions report lifecycle truth

**Reason**: 本 change 把内置执行体由 `native` 更名为 `sebas`，该要求的标题与全部五条 scenario 名都以 native 措辞表述，保留原名会与新措辞并存。语义本身不变，由下方 ADDED 的同名要求承接。

**Migration**: 无需迁移——同一执行体的生命周期真值语义原样保留，只把 native 措辞换成 sebas，见本文件 ADDED 的「Sebas-backed sessions report lifecycle truth」。

### Requirement: Terminal error teardown

**Reason**: pending QA 缺陷（bd sebas-6ufm）把「升级 kill 后会话仍可浏览」的 scenario 钉在一个产品中并不存在的机制上——`crates/sebas-acp/src` 没有中断或升级 kill 阶梯（只有权限决定的降级），实际后备机制是回合中途的子进程死亡、空闲 kill 与 stall 强制清扫。实测行为是「回合被终态化为可见错误条目 + 会话记录保留可查」。`openspec validate --strict` 禁止在 MODIFIED 块里重命名 scenario，也不允许同名要求同时出现在 REMOVED 与 ADDED，故整条要求连同名称以 REMOVED + ADDED 对重写。

**Migration**: 无需迁移——条款语义不变，只把要求名与 scenario 措辞对齐实际机制（可见错误条目、会话仍在列表、详情/转录可取、无无通知移除）。

## ADDED Requirements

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

## MODIFIED Requirements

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
