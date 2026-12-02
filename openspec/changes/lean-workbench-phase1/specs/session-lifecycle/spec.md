## MODIFIED Requirements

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

### Requirement: Terminal error teardown

On a terminal agent error, the system SHALL, in order: finalize the turn with a visible failure entry in the transcript, clear the session key's permission grants, remove the mapping (dropping any pending submissions), and clear the key's runtime state. The next message on that key SHALL start a fresh session. Dropped pending submissions SHALL be reported to the session's observers as not executed — the drop SHALL never be silent.

Teardown SHALL clear only the live binding and runtime state. The session's persisted record and transcript SHALL survive teardown: operators SHALL still find the session in the session list, its detail and transcript SHALL remain retrievable, and the terminal turn SHALL remain visible as a failure in that transcript. Removing the session record itself (list disappearance or detail unavailability) SHALL NOT be part of terminal teardown.

A child process that dies mid-turn (crash, non-zero exit, vanished without a result frame) SHALL be detected and finalized into a terminal state promptly: the turn SHALL NOT linger in a running/queued presentation for the full stall-watchdog window when the child's death is already observable. A message submitted after the child's death SHALL either spawn a fresh session immediately or be rejected with a typed, visible cause — it SHALL NOT be parked in a state whose only exit is the stall watchdog's forced sweep. The forced sweep MAY remain as a safety net, but it SHALL NOT be the primary path by which a crashed session becomes usable again.

#### Scenario: Terminal error cleans up all chat state

- **WHEN** a session dies with a terminal error
- **THEN** the transcript shows the failure entry, the key's permission grants are cleared, and the mapping is removed
- **AND** pending submissions awaiting the dead session are dropped, never delivered to a later session
- **AND** each dropped submission is reported as not executed to observers that were watching the session

#### Scenario: Next message after death spawns fresh

- **WHEN** a text message arrives after the mapping was torn down by a terminal error
- **THEN** the lazy-spawn path runs as if the key had never had a session

#### Scenario: Escalation kill keeps the session browsable

- **WHEN** the driver's hang kill ladder terminates the child during a turn and the driver emits its terminal error
- **THEN** the affected turn is finalized with a visible error-class transcript entry naming the cause
- **AND** the session remains present in the session list and its transcript remains retrievable via the session APIs
- **AND** no notification-free removal of the session record occurs

#### Scenario: child crash is finalized without the stall watchdog

- **WHEN** the agent child process exits mid-turn without emitting a result (crash) and the driver reports the death
- **THEN** the turn reaches a terminal failure state promptly (bounded by the driver's own death detection, not the stall-watchdog window), with a visible error entry
- **AND** the session does not present a running/queued state for the full stall-watchdog duration

#### Scenario: message after a crash is not zombie-parked

- **WHEN** the operator sends a message to a session whose child has crashed and whose turn has been finalized as failed
- **THEN** the message either spawns a fresh session immediately or is rejected with a typed visible cause
- **AND** it is not left parked in a queued state whose only exit is the stall watchdog's forced sweep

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

## REMOVED Requirements

### Requirement: Remote session lifespan is bound to its node

**Reason**: Remote execution nodes and the control plane moved to a later phase; there is no node to bind a session's lifespan to.

**Migration**: All sessions run in the workbench process. Session persistence, restore, and crash handling remain governed by the other session-lifecycle requirements.
