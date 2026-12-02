## ADDED Requirements

### Requirement: Scenario models are served by the fake upstream

The fake upstream SHALL treat the request's model name as a scenario
selector, serving deterministic response shapes with zero credentials and
no outbound calls. The bare model `test` SHALL keep its existing echo
behavior exactly (fixed text echoing the last user message) with all-zero
usage; the namespaced forms `test/text`, `test/long`, `test/thinking`,
`test/tool-use`, `test/tools-parallel`, `test/full`, `test/empty`, and
`test/error` SHALL each select a deterministic scenario. An unknown
namespace after `test/` SHALL fall back to the bare `test` echo.
Identical requests SHALL produce identical responses. Scenario responses
SHALL be composed of Anthropic content blocks of the kinds the scenario
names; a scenario-declared usage (`test` and `test/empty`: all zero)
overrides the default deterministic usage.

- `test/text` SHALL answer with a single text block whose content is the
  last user message verbatim.
- `test/long` SHALL produce a fixed deterministic text body over 1000
  characters, streamed in fixed 32-character text windows; the assembled
  stream SHALL equal the non-streaming body.
- `test/thinking` SHALL answer with a thinking block (carrying a
  signature) followed by a text block; streaming SHALL emit thinking
  deltas before text deltas; on the OpenAI protocol family it SHALL
  degrade to plain text.
- `test/tool-use` SHALL follow the deterministic agent-loop rules: a
  request with a non-empty `tools` array and no `tool_result` in history
  SHALL be answered with a `tool_use` block naming the first tool (input
  `mkdir -p .sebas-probe`, stop reason `tool_use`); a history containing a
  `tool_result` SHALL be answered with final text (stop reason
  `end_turn`); a request without tools SHALL be answered with plain text.
- `test/tools-parallel` SHALL answer the first such turn with one
  `tool_use` block per declared tool, each with a deterministic distinct
  input; subsequent turns follow the final-text rule.
- `test/full` SHALL answer a tools-bearing first turn with blocks in the
  order thinking → text → tool_use; the final round after the
  `tool_result` SHALL produce text without a thinking block.
- `test/empty` SHALL complete the turn with zero content blocks, stop
  reason `end_turn`, and all-zero usage.
- `test/error` SHALL answer with an error body instead of a message: HTTP
  5xx and type `api_error` on the Anthropic protocol; an OpenAI-protocol
  request SHALL receive that family's error shape. The error SHALL carry
  no retry hint.

#### Scenario: bare test echoes the last user message

- **WHEN** a request carries model `test`
- **THEN** the response is served by the fake upstream itself, echoing the
  last user message, with no outbound contact and all-zero usage

#### Scenario: thinking scenario emits thinking then text

- **WHEN** a request carries model `test/thinking` (non-streaming)
- **THEN** the response content contains a thinking block (with signature)
  followed by a text block
- **AND** streaming the same request emits thinking deltas before text
  deltas within the correct block events

#### Scenario: tool-use scenario drives the agent loop

- **WHEN** a request carries model `test/tool-use` with a non-empty
  `tools` array and no `tool_result` in history
- **THEN** the response contains a `tool_use` block naming the first tool
  with input `mkdir -p .sebas-probe` and stop reason `tool_use`
- **AND** when the history already contains a `tool_result`, the response
  is final text with stop reason `end_turn`

#### Scenario: parallel tools scenario emits one tool_use per tool

- **WHEN** a request carries model `test/tools-parallel` with two or more
  declared tools and no `tool_result` in history
- **THEN** the response contains one `tool_use` block per declared tool,
  each with a deterministic distinct input

#### Scenario: long scenario streams fixed windows

- **WHEN** a request carries model `test/long` with streaming enabled
- **THEN** the response streams a deterministic text body longer than 1000
  characters in 32-character text deltas
- **AND** the assembled text is identical to the non-streaming body

#### Scenario: full scenario mixes block kinds

- **WHEN** a request carries model `test/full` with a non-empty `tools`
  array and no `tool_result` in history
- **THEN** the response blocks appear in the order thinking → text →
  tool_use
- **AND** the final round after the `tool_result` produces text without a
  thinking block

#### Scenario: empty scenario completes without content

- **WHEN** a request carries model `test/empty`
- **THEN** the turn completes successfully with zero content blocks, stop
  reason `end_turn`, and all-zero usage

#### Scenario: error scenario answers with an upstream-style error

- **WHEN** a request carries model `test/error`
- **THEN** the response is an error body with HTTP 5xx and type
  `api_error`, and no message is produced
- **AND** an OpenAI-protocol request receives that family's error shape

#### Scenario: unknown scenario falls back to the echo

- **WHEN** a request carries model `test/no-such-scenario`
- **THEN** the response equals the bare `test` echo

#### Scenario: scenarios are deterministic

- **WHEN** the same scenario request is sent twice
- **THEN** both responses have identical content blocks, stop reason, and
  usage

## MODIFIED Requirements

### Requirement: 确定性 usage 计量

fake 上游 SHALL 为每个成功应答返回确定性非零 usage（input/output tokens）：默认值固定，scenario 可覆盖；同一场景下重复相同请求的 usage SHALL 完全一致，使 usage 断言无需真实模型。

#### Scenario: usage 确定可断言

- **WHEN** 同一场景下两次相同请求
- **THEN** 两次应答的 usage 数值完全一致且非零

### Requirement: scenario 文件编排

`--scenario <file>` SHALL 加载 JSON 剧本并按序消费预置条目：文本/工具块应答，或错误注入（指定状态码如 429/500 与 retry-after 头）；剧本耗尽后 SHALL 回落内置规则；未提供 scenario 时 SHALL 直接使用内置规则。剧本加载失败（文件不存在或非法 JSON）SHALL 视为启动失败：进程以非零状态退出并在 stderr 指明原因。

#### Scenario: 剧本按序消费

- **WHEN** scenario 预置三条应答且依次发起三个请求
- **THEN** 三个应答严格按预置顺序返回

#### Scenario: 错误注入透传

- **WHEN** scenario 条目为 429 加 retry-after
- **THEN** 该请求收到 429 与 retry-after 头，后续请求不受影响

#### Scenario: 剧本耗尽回落内置规则

- **WHEN** 剧本条目已全部消费后继续请求
- **THEN** 后续请求由内置规则应答，服务不失败

### Requirement: 请求留痕

fake 上游 SHALL 将收到的每个请求（方法、路径、header、body）以 NDJSON 逐行追加到 `--journal <file>` 指定的文件，供套件离线断言透传行为（上游 key 注入、下游凭据不泄漏）。

#### Scenario: 透传断言可离线完成

- **WHEN** 工作台进程以自定义 provider 指向 fake 上游并转发一条请求
- **THEN** journal 新增该请求记录，其 auth header 为 provider 上游 key 且不含工作台侧凭据
