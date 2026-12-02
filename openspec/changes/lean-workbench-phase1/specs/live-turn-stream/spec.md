## MODIFIED Requirements

### Requirement: Turn content streams to the browser

The workbench process SHALL turn the turn events produced by the local
session driver (text deltas, thinking deltas, tool start/progress/end) into
WebSocket events broadcast to every connected client. There is no separate
core process and no channel hop: the producer and the WebSocket server live
in the same process. Text and thinking deltas SHALL be coalesced on the
transport side within a time window (about 250 ms, with an immediate flush
at a size cap) — coalescing SHALL NOT change the persisted turn entries; the
log remains the only truth. Events SHALL carry the session identifier and
intra-turn positioning (turn position, entry position, event sequence) so
the browser appends content to the right block. The front end SHALL tolerate
out-of-order, duplicate, and late stream events: snapshot refetch is the
convergence baseline and stream events are only increments. Body deltas
SHALL be visible within the coalescing window while the turn is running, not
only after it ends.

The driver SHALL emit increments during generation: an agent driver that
supports partial streams (such as claude) SHALL enable token-level partial
messages and map them to text deltas rather than emitting only at
message/block boundaries. The native execution body SHALL forward text
increments one by one to the workbench WebSocket surface, not accumulate
them until turn end or a tool boundary. This phase has no IM surface, so the
former webui/IM parity clause reduces to the webui stream alone.

Slow consumers SHALL converge: when the WebSocket push layer detects a
lagged subscription (`broadcast` Lagged) it SHALL send a resync signal to
that client and keep the connection; on receiving the signal the client
SHALL refetch the affected session snapshot and SHALL NOT silently drop
increments until some unrelated refresh.

#### Scenario: text streams during a turn

- **WHEN** an agent turn is producing output in a focused session
- **THEN** the browser appends the streamed text into the turn's block within the coalescing window, without waiting for the turn to finish

#### Scenario: claude streams at token granularity

- **WHEN** a claude session produces a long text answer
- **THEN** partial message events arrive during generation (multiple frames within a second), not one block at message completion

#### Scenario: native session streams on webui like on IM

- **WHEN** a native-kind session produces text deltas
- **THEN** the workbench WebSocket surface receives the per-delta stream directly, instead of one block at turn/tool boundaries; the IM bridge no longer exists in this phase

#### Scenario: tool cards appear live

- **WHEN** the agent starts and finishes a tool call during a turn
- **THEN** the tool card appears in the conversation at start and updates to its finished state at end, while the turn is still running

#### Scenario: coalescing does not corrupt the log

- **WHEN** several text deltas are merged into one streamed frame
- **THEN** the persisted turn entries still contain the same content as if no coalescing happened

#### Scenario: late or duplicate events are tolerated

- **WHEN** the browser receives a stream event that is out of order, already applied, or older than a refetched snapshot
- **THEN** the conversation view converges to the snapshot state and does not duplicate content

#### Scenario: lagged subscriber resyncs instead of silently dropping

- **WHEN** a slow client's broadcast subscription falls behind and frames are dropped
- **THEN** the client receives a resync signal and refetches the affected session snapshot, and no incremental content is permanently lost

#### Scenario: unknown stream events are ignored

- **WHEN** a client receives a stream event type it does not know
- **THEN** it ignores it without breaking the connection, as with any other unknown WebSocket event

### Requirement: Submission acknowledgment is bounded

Submission SHALL be acknowledged within a bounded time even when the backend
is slow: the composer SHALL show a visible accepted/queued indicator within
5 seconds, then align with the in-process dispatch once the turn actually
starts. The former channel-confirmation hop does not exist, so the bound
applies to the in-process dispatch handoff.

#### Scenario: 提交即时可见

- **WHEN** 用户在 composer 提交一条消息
- **THEN** 5 秒内提交面出现可见的已接收/排队指示

#### Scenario: 慢后端不吞反馈

- **WHEN** 回合启动前的处理延迟超过 5 秒
- **THEN** 提交面仍在 5 秒内呈现本地排队指示（乐观呈现即满足），后端确认后对齐
