# live-turn-stream Specification

## Purpose
定义回合内容从工作台进程到浏览器的实时流式契约：哪些增量、如何合并、按什么顺序与容错规则到达浏览器，以及流式到达与已读锚（session-unread-badge）如何保持一致。本阶段为单进程，不存在独立 core 或通道跃点。

## Requirements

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

### Requirement: Streaming respects the read anchor

当操作者聚焦某会话且滚动到最新回合时，流式到达的可见内容 SHALL 随渲染推进该浏览器的读锚——推进的是与 rail 徽标同一条「段计数」锚（会话的当前消息计数），角标不闪烁、已读缝不出现。当操作者未聚焦或未贴底时，流式到达的可见内容按 session-unread-badge 的既有规则计为未读。思考与工具类流事件 SHALL NOT 计入未读（与会话未读计数的既有一致）。流式推进与聚焦写锚、手动读到底部推进 SHALL 写同一个存储键的同一个字段，任何表面读到的已读水位一致。

#### Scenario: streaming while focused and at the bottom

- **WHEN** the operator is focused on a session and scrolled to the newest turn while output streams in
- **THEN** the rail shows no unread badge for that session and no seam is drawn inside the streaming turn

#### Scenario: streaming while scrolled up

- **WHEN** output streams into a session the operator is not viewing, or has scrolled away from the bottom
- **THEN** the session's unread count grows per the existing badge rules

#### Scenario: streaming advance equals focus advance

- **WHEN** the operator reads a streaming turn to the bottom and then switches away and back
- **THEN** the stored segment anchor equals the session's current message count, so no badge or seam reappears for the content just read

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

### Requirement: 零输出判定在终态时点求值

空回合 notice 的判定 SHALL 在回合终态（含错误条目落地）之后进行；以错误收尾的回合 SHALL NOT 被附加「零输出」notice。

#### Scenario: 错误回合不误报空回合
- **WHEN** 一个回合以错误形态收尾（上游 5xx 等）
- **THEN** 转录只呈现错误形态，不出现「本回合无输出」类 notice

#### Scenario: 真空回合 notice 不回归
- **WHEN** 一个回合确实零内容块且正常收尾
- **THEN** 空回合 notice 按既有语义照常出现
