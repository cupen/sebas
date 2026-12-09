# fake-provider-upstream Specification

## Purpose

为验收与本地演示提供零 token 的 Anthropic 线协议假上游：以确定性、可编排的应答替代真实模型 API，让 agent 相关用例在进程级测试中完整跑通且可离线断言；`test/<场景>` 场景模型也由它直接服务，供工作台行为类用例零凭据驱动。

## Requirements

### Requirement: fake-provider 服务生命周期

`sebas fake-provider` SHALL 在 127.0.0.1 上启动 HTTP 服务并持续应答，实际监听地址（含 0 端口随机分配后的实际值）SHALL 通过 stdout/日志可见；收到终止信号后 SHALL 优雅退出。服务 SHALL 暴露 Anthropic `/v1/messages` 协议面。

#### Scenario: 随机端口启动可见

- **WHEN** `sebas fake-provider --listen 127.0.0.1:0` 启动
- **THEN** 进程进入就绪且 stdout/日志输出实际绑定的 127.0.0.1 地址与端口

#### Scenario: 终止信号优雅退出

- **WHEN** 向运行中的 fake-provider 发送 SIGTERM
- **THEN** 进程优雅退出且端口释放，不留下监听残留

### Requirement: Anthropic /v1/messages 应答

fake 上游 SHALL 对 `/v1/messages` 返回符合 Anthropic 线协议的应答：非流式为 200 JSON message（含 content 块、stop_reason、usage）；`stream=true` 为 `text/event-stream` 的完整事件序列（message_start → content_block delta → message_delta → message_stop）。auth header SHALL 不校验具体值。应答内容 SHALL 由行为规则决定（内置规则或 scenario）。

#### Scenario: 非流式文本应答

- **WHEN** 以无 `tools` 的普通文本请求（stream=false）POST `/v1/messages`
- **THEN** 返回 200 JSON：assistant 文本应答、stop_reason=end_turn、usage 为确定性非零值

#### Scenario: 流式事件序列完整

- **WHEN** 同一请求以 stream=true 发送
- **THEN** 返回 200 text/event-stream，事件序列完整且文本内容与非流式一致

### Requirement: 内置 agent-loop 确定性规则

未配置 scenario 时，fake 上游 SHALL 按确定性规则应答以自动驱动标准工具环：请求含非空 `tools` 且消息历史中尚无 `tool_result` → 返回首个 tool 的 `tool_use` 块（stop_reason=tool_use，input 为确定性对象）；消息历史中已含 `tool_result` → 返回终文本应答（stop_reason=end_turn）；无 `tools` 的请求返回纯文本应答。相同请求 SHALL 产生相同应答。

#### Scenario: 首轮返回 tool_use

- **WHEN** 请求带非空 tools 且消息历史无 tool_result
- **THEN** 应答 content 含指向首个 tool 的 tool_use 块且 stop_reason=tool_use

#### Scenario: tool_result 后终局

- **WHEN** 请求消息历史已含 tool_result
- **THEN** 返回终文本应答且 stop_reason=end_turn，agent 工具环自然收敛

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

### Requirement: 进程内 fake provider 可由 provider 或模型名激活

内核 SHALL 支持不经任何上游进程、不占端口、不带凭据的进程内 fake provider，两种激活面等价：`base_url = "fake://"` 的 provider 行 SHALL 在无端点、无凭据时解析成功并由进程内客户端应答；任意 provider 上模型名为 `fake` 或 `fake/<scenario>` 的回合 SHALL 同样由进程内客户端应答（`test/*` 不拦截）。应答 SHALL 与 HTTP 假上游同源（场景表与内置 agent-loop 规则），并经真实 SSE 解析链装配成事件与回合。

#### Scenario: fake provider 行无需端点与凭据

- **WHEN** 注册 `base_url = "fake://"` 的 provider 行并用它建会话发消息
- **THEN** 该行解析成功、回合由进程内应答完成
- **AND** 不发起任何网络请求，也不拉起任何上游进程

#### Scenario: 模型名激活进程内 fake

- **WHEN** 在端点指向无人监听地址的 provider 上以模型 `fake/text` 发消息
- **THEN** 回合成功并给出场景模型的确定性应答
- **AND** 同一 provider 上的普通模型仍如实拨号并失败

#### Scenario: 应答与 HTTP 假上游同源

- **WHEN** 同一场景模型分别经进程内 fake 与 HTTP 假上游应答
- **THEN** 两者的 content 块、stop_reason 与 usage 一致

#### Scenario: 长文场景保持逐帧节流

- **WHEN** 以模型 `test/long` 或 `fake/long` 发起流式回合
- **THEN** 应答按固定窗口逐帧到达，增量拼接结果与非流式一致

### Requirement: UI fake provider entry is gated by build or environment

The settings provider editor SHALL offer a control that stores a provider with
`protocol = "fake"` only while the workbench reports the fake entry as enabled: a debug
build, or `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1` in the workbench process environment. A
release build without that variable SHALL NOT render the control. The gate SHALL affect
the surface only: the provider store SHALL continue to accept `protocol = "fake"` rows
from any client, and the kernel SHALL keep resolving them.

#### Scenario: debug build renders the fake control

- **WHEN** the workbench runs a debug build and the operator opens the provider editor
- **THEN** the editor renders the control that stores a provider with `protocol = "fake"`

#### Scenario: release build hides the fake control

- **WHEN** the workbench runs a release build without `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER`
  and the operator opens the provider editor
- **THEN** the editor renders no fake control

#### Scenario: environment variable enables the control in a release build

- **WHEN** a release build runs with `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1`
- **THEN** the editor renders the fake control

#### Scenario: the gate does not restrict the store

- **WHEN** a client creates a provider with `protocol = "fake"` through the provider API
  on a release build without the variable
- **THEN** the row is stored and the kernel resolves it as an in-process fake provider

#### Scenario: fake control stores no endpoint or credential

- **WHEN** the operator saves a provider with the fake control enabled
- **THEN** the stored row carries `protocol = "fake"` and no base URL and no key material
