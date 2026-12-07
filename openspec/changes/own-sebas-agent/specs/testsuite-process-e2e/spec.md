## MODIFIED Requirements

### Requirement: 一键运行入口

套件 SHALL 提供单条命令入口 `invoke testsuite-e2e`：先构建工作区二进制（含 `sebas` 与 `fake-acp-agent`），再运行全部进程级 e2e 用例。套件 MUST 也能不经 invoke 直接以 `cargo test --test testsuite_e2e_test -- --ignored` 运行。命令的退出码 SHALL 如实反映套件通过与否。

#### Scenario: 一条命令完成构建与校验

- **WHEN** 操作员在仓库根执行 `invoke testsuite-e2e`
- **THEN** 工作区完成构建后套件全部用例被执行，任一用例失败则命令以非零码退出，全部通过则以零码退出

#### Scenario: 不依赖 invoke 也可运行

- **WHEN** 操作员执行 `cargo test --test testsuite_e2e_test -- --ignored`
- **THEN** 套件用例同样全部运行（二进制已构建的前提下）

### Requirement: 会话往返全链路

套件 SHALL 经工作台的 HTTP 面验证完整会话往返：创建会话（ACP 执行体）→ 消息在进程内驱动 ACP 子进程（fake-acp-agent 桩）→ 会话状态到达 Done 且应答内容可查。

#### Scenario: 创建会话到回合完成

- **WHEN** `POST /api/sessions` 以 ACP 后端提交一条文本，随后轮询会话状态
- **THEN** 会话最终状态为 Done，会话详情含 fake-acp-agent 的应答文本

### Requirement: ACP 桩并行工具环剧本

`fake-acp-agent` 桩 SHALL 提供「并行工具环」驱动剧本（触发词形态）：单个 ACP 回合产生两个 tool_use，并连发两个审批请求使其**同时待批**，两个请求都在待批中时才开始等待决定；每个请求收到决定后各自落 tool_result（allow → 成功文本，deny → is_error），全部落定后输出环后正文并以 result 正常收尾。桩的既有恢复剧本（`unavailable` / `load-fails` / `load-ok`）行为 SHALL NOT 改变。

#### Scenario: 单回合并发产生两个待批请求

- **WHEN** 以触发词 `parallel` 驱动桩完成一个回合
- **THEN** 该回合先后发出两个不同 request_id 的审批请求，且第二个发出时第一个仍待批
- **AND** 两个请求逐一收到决定后，回合以终文本与 result 正常收尾

#### Scenario: 决定组合逐请求生效

- **WHEN** 两个待批请求收到不同决定组合（allow/allow、allow/deny、deny/deny）
- **THEN** 每个 tool_use 的 tool_result 与其自身收到的决定一致，互不影响
- **AND** deny 不阻止另一工具的执行与回合收尾

### Requirement: 旅程证明标准——绿即工作台可用且稳定

test 模型 journey 的价值在于其**证明力**，套件 SHALL 按以下标准设计与断言，使 journey 全绿即构成「agent 工作台正常、稳定、可用」的证据：

- **用户面保真**：journey SHALL 经工作台的用户面驱动——工作台 HTTP API 提交操作、WS/SSE 接收事件——不得为图省事绕过用户面直调内部接口；断言的对象 SHALL 是操作员可见的行为（转录呈现、会话状态、通知），不是内部数据结构。
- **路径完整**：journey 集 SHALL 合计覆盖操作员完整路径——项目注册/选择 → 创建会话 → 提交消息 → 流式呈现 → 权限决策 → 结果确认 → 关闭/归档；任一环节无 journey 命中即为缺口。
- **可重复即稳定**：场景的确定性 SHALL 被 journey 消费——同一 journey 重复执行 SHALL 产生相同的转录形状与会话终态，套件 SHALL 至少对一条代表性 journey 断言重复一致性；单次绿不构成稳定性证明。
- **失败也诚实**：错误路径 journey SHALL 同时断言「失败如实呈现」与「失败后工作台仍可操作」（其余会话可继续创建与使用）。

#### Scenario: 完整操作员路径在用户面走通

- **WHEN** 以工作台 HTTP API 注册项目、创建 sebas 会话（模型 `test/tool-use`）、经 WS 提交消息并完成一次权限批准
- **THEN** 流式事件、权限请求、终文本均出现在用户面
- **AND** 会话经用户面关闭，全程零真实上游外呼

#### Scenario: 重复执行结果一致

- **WHEN** 代表性 journey（工具环）连续执行两次（独立会话）
- **THEN** 两次的转录块形状、权限交互次数与会话终态一致
- **AND** 差异仅允许出现在时间戳与 id 类字段

#### Scenario: 会话取消在流式中生效

- **WHEN** 以 `test/long` 驱动长流会话，流式期间经用户面发起取消
- **THEN** 流式停止、取消被如实呈现（非伪装完成）
- **AND** 会话此后仍可发起新回合或被关闭

#### Scenario: 模型切换在下一回合生效

- **WHEN** 会话先以 `test/text` 完成一回合，再经用户面把模型切换为 `test/tool-use` 并提交含工具的任务
- **THEN** 下一回合的 LLM 行为符合新场景（产生 tool_use 与权限请求）
- **AND** 切换前后的回合各自保留其呈现形状

#### Scenario: 失败后工作台仍可操作

- **WHEN** 一个会话因 `test/error` 回合失败后
- **THEN** 操作员仍可创建新会话并完成一次正常回合（如 `test/text`）
- **AND** 工作台不因单个会话的失败进入不可用状态

## REMOVED Requirements

### Requirement: mode 透传与中途切换用例

**Reason**: 该要求的 argv 透传条款与 `perm` 场景断言绑定 fake-claude 桩及 claude CLI 的 `--permission-mode` 映射，二者随 Claude Code 桥退役；`argv 透传断言` / `allow 模式下 perm 场景免审批` / `中途切换记录于 journal` 三个场景已无对应执行体。

**Migration**: mode 链路的进程级覆盖改由内置 sebas agent 的审批门加 `sebas fake-provider` 场景模型承担，见新增的「sebas mode 透传与中途切换用例」。

### Requirement: agent-loop journey（零 token）

**Reason**: 该 journey 以真实 claude-code 二进制为 ACP 执行体；Claude Code 桥随 `sebas-acp/src/claude/` 与 `vendor/cc-agent-sdk` 整包停放 `drafts/claude-bridge/`，产品内不再有 claude 驱动与 claude 安装配方。

**Migration**: 完整 agent 工具环（消息 → tool_use → 工具执行 → tool_result → 终文本 → Done）由「test 模型场景 journey（内置 agent 通路）」的 `test/tool-use` 与 `test/tools-parallel` 场景承担（见本 spec 改造后文本）；第三方 agent 的 ACP 通路由 `fake-acp-agent` 桩旅程承担。

### Requirement: test 模型场景 journey

**Reason**: 该要求的场景名以旧 slug 命名（`native kernel 工具环经权限流到 Done`），内置 agent 由 `native` 改名为 `sebas` 后不再对应现行执行体。

**Migration**: 见新增的「test 模型场景 journey（内置 agent 通路）」，场景矩阵与断言口径不变，仅执行体命名随之更新。

### Requirement: Fake agent stub simulates full model behavior

**Reason**: `tests/bin/fake-claude.rs` 桩随 Claude Code 桥一并退役，产品内不再有以 fake-claude 模拟真实模型回合全部行为面的测试层驱动器。

**Migration**: LLM 形状（正文增量流式、thinking、工具环、空响应、慢响应、错误响应）一律由 `sebas fake-provider` 独立上游的 `test/<scenario>` 场景模型承担（`test`、`test/text`、`test/long`、`test/thinking`、`test/tool-use`、`test/tools-parallel`、`test/full`、`test/empty`、`test/error`）；ACP 驱动器专属行为由可编程 mock ACP agent `sebas-acp/tests/bin/fake-acp-agent.rs` 承担。

## ADDED Requirements

### Requirement: sebas mode 透传与中途切换用例

进程级 e2e 套件 SHALL 覆盖 agent mode 链路，全部用例走既有桩与场景上游（`fake-acp-agent` / `sebas fake-provider`），零真模型调用：

- **行为差异化用例**：以 mode=allow 创建 sebas 会话并发送 `test/tool-use` 场景消息，断言门控放行、回合完成且未产生审批卡片（与 ask 模式下同场景产生审批形成对照）。
- **中途切换用例**：对运行中的 sebas 会话 POST mode 切换，断言运行时模式切换生效、快照 mode 更新（接受路径），以及失败路径产生非致命错误且会话存活。
- **拒绝用例**：未知 mode 的创建/切换请求返回 400。

#### Scenario: allow 模式下工具环场景免审批

- **WHEN** 以 mode=allow 创建的 sebas 会话收到 `test/tool-use` 场景消息
- **THEN** 内置 sebas agent 的审批门不产生权限请求，工具直接执行并完成回合

#### Scenario: 中途切换生效于会话快照

- **WHEN** 对运行中的 sebas 会话切换 mode
- **THEN** 会话快照的 mode 更新为新值，后续回合按新模式门控

### Requirement: test 模型场景 journey（内置 agent 通路）

套件 SHALL 以 `sebas fake-provider` 独立上游的场景模型（`test/<scenario>`）驱动进程级验收 journey，覆盖核心功能集中**LLM 形状相关**的工作台能力，全程零真实凭据、零真实上游外呼；沙箱装配为单进程工作台 + 场景上游（内置 agent 旅程无 agent 桩；ACP 通路旅程另配 `fake-acp-agent`），模型经 provider 配置直连场景上游。场景与被覆盖能力的对应关系 SHALL 按 `extend-test-model-scenarios` 的覆盖矩阵执行：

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
