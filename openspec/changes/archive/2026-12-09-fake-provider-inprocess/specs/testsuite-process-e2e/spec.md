## MODIFIED Requirements

### Requirement: test 模型场景 journey（内置 agent 通路）

套件 SHALL 以场景模型（`test/<scenario>`）驱动进程级验收 journey，覆盖核心功能集中**LLM 形状相关**的工作台能力，全程零真实凭据、零真实上游外呼；沙箱装配为单进程工作台（内置 agent 旅程无 agent 桩；ACP 通路旅程另配 `fake-acp-agent`），模型经 provider 配置走场景载体。载体 SHALL 是**进程内 fake provider**（`protocol = "fake"`：零进程、零端口、零凭据）或 `sebas fake-provider` 独立上游（需要 journal、`--scenario` 剧本或拨号透传断言时）；两种载体 SHALL 给出同一套场景形状。场景与被覆盖能力的对应关系 SHALL 按 `extend-test-model-scenarios` 的覆盖矩阵执行：

- **sebas kernel 工具环 journey**（`test/tool-use`）：tool_use → 权限请求 → 批准 → 工具执行 → tool_result → 终文本 → Done；
- **并行权限 journey**（`test/tools-parallel`）：一回合多个 tool_use 各自产生独立权限请求，逐一批准/拒绝后回合继续；
- **thinking 呈现 journey**（`test/thinking`）：thinking 进转录且与正文呈现形态可区分；
- **混排 journey**（`test/full`）：thinking / 正文 / tool_use 同回合按序呈现；
- **零输出通知 journey**（`test/empty`）：回合完成但无可见输出时追加通知；
- **长文流式 journey**（`test/long`）：流式背压路径与增量呈现，拼接结果与非流式一致；
- **错误呈现 journey**（`test/error`）：LLM 失败如实呈现（错误进回合/会话状态），不伪装成功。

对话连续性 SHALL 由 echo 句式显式证明：`test/text` 的应答回显最后一条用户消息，journey SHALL 断言该回显内容与会话历史一致，使「完整对话历史送达 LLM」成为被断言的事实而非隐含假设。

各 journey 的断言 SHALL 使用场景的确定性形状（块顺序、stop_reason、固定非零 usage）；bare `test` 场景（固定文案 + 回显用户消息）SHALL 保持其既有语义。

#### Scenario: sebas kernel 工具环经权限流到 Done

- **WHEN** 以 sebas 后端创建模型为 `test/tool-use` 的会话并提交一条任务
- **THEN** 首回合产生 tool_use 并触发权限请求，批准后工具执行、tool_result 回传
- **AND** 次回合返回终文本，会话到达 Done，usage 记录为场景的确定性非零值，全程无真实上游外呼

#### Scenario: 并行工具调用各自获得独立权限请求

- **WHEN** 以 `test/tools-parallel` 驱动一个声明了多个工具的会话
- **THEN** 同一回合的每个 tool_use 各自产生独立的权限请求（互不串扰）
- **AND** 逐一决策后回合继续推进

#### Scenario: thinking 进入转录且与正文可区分

- **WHEN** 创建模型为 `test/thinking` 的会话并提交一条任务
- **THEN** 回合转录含 thinking 内容块，其呈现形态与正文块可区分
- **AND** 会话正常到达 Done

#### Scenario: echo 回显证明对话历史完整送达

- **WHEN** 会话经历多轮消息后以 `test/text` 完成一回合
- **THEN** 应答中回显的正是本轮最后一条用户消息的原文
- **AND** 更早轮次的消息不污染回显（回显取的是最后一条）

#### Scenario: 零输出回合追加通知

- **WHEN** 创建模型为 `test/empty` 的会话并提交一条任务
- **THEN** 回合完成且转录无可见输出
- **AND** 通知路径被触发（零输出通知出现在会话面）

#### Scenario: 长文流式保持拼接一致

- **WHEN** 创建模型为 `test/long` 的会话并提交一条任务
- **THEN** 流式呈现期间无帧丢失，最终拼接文本与非流式 body 一致
- **AND** 会话正常到达 Done

#### Scenario: LLM 错误如实呈现

- **WHEN** 创建模型为 `test/error` 的会话并提交一条任务
- **THEN** 失败以错误状态如实呈现（回合/会话面可见错误，不伪装成功）
- **AND** 会话状态迁移遵循既有终局错误语义

#### Scenario: 既有 echo 断言不改而通过

- **WHEN** 会话或直连请求以模型 `test` 命中场景上游
- **THEN** 应答为固定文案并回显最后一条用户消息
- **AND** 既有 bare `test` 断言的语义不变（不因场景模型的引入而改变）

#### Scenario: 进程内 fake 载体跑通同一场景

- **WHEN** 一条 journey 以 `protocol = "fake"` 的 provider 行驱动 `test/<scenario>` 回合
- **THEN** 回合的块顺序、stop_reason 与确定性 usage 与 HTTP 假上游载体一致
- **AND** 沙箱内没有任何假上游子进程，也没有真实上游外呼
