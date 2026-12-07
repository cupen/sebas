## MODIFIED Requirements

### Requirement: 沙箱装配与清理边界

套件 SHALL 以一次性沙箱目录装配被测后端：`sebas`（无子命令）**单进程形态**（工作台与 web UI 同进程，无 router 进程、无核心通道），agent 为仓库自带 fake-acp-agent 桩；MUST 把全部默认路径钉进沙箱（`SEBAS_HOME` 与 `HOME` 指向沙箱目录，workspace root 与 skills dir 钉在沙箱内），MUST NOT 绑定 9797 或读写真实 `~/.sebas`。套件结束（无论成败）SHALL 结束后端进程并删除沙箱目录——POSIX 上后端 SHALL 优雅退出（SIGTERM），Windows 上允许硬终止、目录删除尽力而为；失败时 SHALL 保留现场目录并在输出中给出路径，供排障复用。

#### Scenario: 启动即隔离

- **WHEN** 套件拉起后端
- **THEN** 全部状态（config、DB、media、ACP 会话目录）位于一次性沙箱目录，工作台端口 ≠ 9797，进程 env 不含指向真实 `~/.sebas` 的路径；后端为单个 sebas 进程，无 router 进程、无通道 socket 或 secret

#### Scenario: 成功退出清理

- **WHEN** 全部用例通过、套件退出
- **THEN** 后端进程结束、沙箱目录被删除、端口恢复可用；POSIX 上后端为 SIGTERM 优雅退出，Windows 上允许硬终止（清理尽力而为）

#### Scenario: 失败保留现场

- **WHEN** 任一用例失败
- **THEN** 套件报告失败并在输出中保留沙箱目录路径，目录内含后端日志可供复现

### Requirement: ACP 桩驱动的浏览器呈现覆盖

浏览器级工作台旅程中凡断言 **ACP 驱动器行为**（并行审批卡片、thinking 呈现、流式结算形态）的用例，SHALL 以 `fake-acp-agent` 桩剧本经浏览器沙箱装配驱动；沙箱配置按既有惯例为所需剧本各提供独立 agent 装配段。

**与场景模型侧（`test 场景驱动的浏览器呈现覆盖`）的双载体分工（有意并行，非重复覆盖）**：同一浏览器呈现面在两条执行通路上各有独立用例，两者的**事件生产者不同**——本侧经 ACP 子进程（`fake-acp-agent` 桩）产生审批请求与流式帧，场景模型侧经 sebas 内核（模型直连 `sebas fake-provider` 场景上游）产生。浏览器呈现层虽同，但从生产者到 UI 的链路（ACP 驱动解析 / 审批泊车 / 帧投递 vs sebas 内核直投）不同，任一通路的回归都不能被另一通路发现。因此 `并行审批卡片` 在两侧各有一条浏览器旅程：本侧为桩驱动的 ACP 通路权威，场景模型侧为 sebas 通路权威；两侧 SHALL NOT 相互替代、SHALL NOT 因对方存在而豁免，账本按各自 capability 分别记行。桩剧本无法驱动而只能由场景模型驱动的浏览器呈现，SHALL 留给场景模型侧。

#### Scenario: 并行审批卡片各自独立（桩驱动）

- **WHEN** 以并行剧本 agent 会话在浏览器提交一个多工具任务
- **THEN** 两个审批卡片各自独立出现（独立卡片、独立工具名/参数），而非一张合并卡
- **AND** 逐一决策后回合继续推进，两个工具结果如实呈现

#### Scenario: thinking 过程折叠在浏览器中真链路呈现

- **WHEN** 以 thinking 剧本 agent 会话在浏览器完成一个 thinking/正文交替的回合
- **THEN** thinking 段落以过程折叠（collapsed process fold）呈现，正文独立于折叠之外按序展示
- **AND** 回合结算后 thinking 折叠与正文顺序保持、内容不丢失

#### Scenario: 流式正文在回合结算时切换为 markdown 渲染

- **WHEN** 以流式触发词（drip）会话在浏览器提交消息，turn_engaged 期间观察增量正文
- **THEN** 回合进行中增量正文以 live-tail 纯文本形态上屏（与 conversation-streaming 既有断言一致）
- **AND** 回合结算后同一正文转为 markdown 渲染且内容拼接一致，无重复或丢段

### Requirement: test 场景驱动的浏览器呈现覆盖

浏览器级工作台旅程中凡断言 **LLM 响应形状**的用例，SHALL 以 `test/<scenario>` 场景会话驱动（模型经 provider 配置直连 `sebas fake-provider` 场景上游；sebas 内核经该上游取得场景应答，装配遵循 `testsuite-acceptance`「sebas 链路验收策略」）。`fake-acp-agent` 桩的既有用例继续作为其**驱动器专属契约**（deny / crash / 流式触发词等 ACP 驱动行为）的权威，迁移按账本节奏进行且 SHALL NOT 降低覆盖口径。

**与 `add-acp-stream-approval-journeys` 的双载体分工（有意并行，非重复覆盖）**：`并行审批卡片` 的浏览器旅程在两侧各有一条，因两者的**事件生产者与执行通路不同**——本侧经 sebas 内核（模型直连 `sebas fake-provider` 场景上游）产生审批请求与流式帧，该 change 经 ACP 子进程（`fake-acp-agent` 桩）产生。浏览器呈现层虽同，生产者到 UI 的链路（sebas 内核直投 vs ACP 驱动解析 / 审批泊车 / 帧投递）不同，任一通路的回归都不能被另一通路发现。两侧 SHALL NOT 相互替代、SHALL NOT 因对方存在而豁免，账本按各自 capability 分别记行。同理，`流式中经 UI 取消` 亦为双载体：既有 `stop-settle.spec.ts` 以 `fake-acp-agent --slow-ms` 桩驱动（ACP 通路，账本 ✅），本 spec 的 `test/long` 用例是 sebas 通路的对应件，不构成重复。

场景模型使其**可确定性驱动、且桩驱动不了**的浏览器呈现 SHALL 纳入覆盖方向（新增用例按本 spec 既有规则落子功能并在 `COVERAGE.md` 加行）：

- 同回合多个 tool_use 的**并行审批卡片**（各自独立弹出与决策）；
- 零输出回合的**通知呈现**；
- **流式中经 UI 取消**（流停止、取消如实呈现、会话可继续）；
- **UI 模型切换后下一回合行为变化**（切换端到端生效的可见证明）。

#### Scenario: 并行审批卡片在浏览器中各自独立

- **WHEN** 以 `test/tools-parallel` 会话在浏览器提交一个多工具任务
- **THEN** 每个需要审批（被门控）的工具调用各自独立出现一张审批卡片；不需要审批的调用不出卡
- **AND** 逐一决策后回合继续推进

#### Scenario: 零输出通知在浏览器中呈现

- **WHEN** 以 `test/empty` 会话提交一条消息
- **THEN** 回合完成且 transcript 无可见输出
- **AND** 零输出通知出现在会话面

#### Scenario: 流式中经 UI 取消

- **WHEN** 以 `test/long` 会话流式呈现期间经 UI 发起取消
- **THEN** 流停止、取消如实呈现
- **AND** 会话此后可发起新回合

#### Scenario: UI 模型切换下一回合生效

- **WHEN** 会话先以 `test/text` 完成一回合，经 UI 切换模型为 `test/tool-use` 后提交含工具的任务
- **THEN** 下一回合出现审批卡片（新场景行为生效）
- **AND** 切换前后的回合各自保留其呈现形状

### Requirement: 浏览器旅程按用户语义适配新交互

既有鉴权、项目、会话、模型、审批、流式、设置、通知、主题与用量浏览器旅程 SHALL 在新应用中等价保留，并 SHALL 将旧框架内部 DOM 断言迁移为语义角色、可访问名称、用户可见状态或稳定测试标识。原有 ACP 与 sebas 两种执行通路的独立覆盖 SHALL NOT 相互替代或删减。

#### Scenario: 新旧旅程覆盖对账

- **WHEN** 迁移浏览器测试并更新覆盖账本
- **THEN** 每条既有旅程标记为等价迁移、因已评审交互变更而调整或明确删除并说明依据，不得以框架替换为由静默缩面

#### Scenario: 双执行通路保持独立

- **WHEN** 验收审批、thinking 或流式呈现
- **THEN** ACP 桩与 sebas test 场景分别运行对应真实浏览器旅程
