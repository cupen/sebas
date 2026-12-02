## MODIFIED Requirements

### Requirement: 沙箱装配与清理边界

套件 SHALL 以一次性沙箱目录装配被测后端：`sebas`（无子命令）**单进程形态**（工作台与 web UI 同进程，无 router 进程、无核心通道），agent 为仓库自带 fake-claude 桩；MUST 把全部默认路径钉进沙箱（`SEBAS_HOME` 与 `HOME` 指向沙箱目录，workspace root 与 skills dir 钉在沙箱内），MUST NOT 绑定 9797 或读写真实 `~/.sebas`。套件结束（无论成败）SHALL 结束后端进程并删除沙箱目录——POSIX 上后端 SHALL 优雅退出（SIGTERM），Windows 上允许硬终止、目录删除尽力而为；失败时 SHALL 保留现场目录并在输出中给出路径，供排障复用。

#### Scenario: 启动即隔离

- **WHEN** 套件拉起后端
- **THEN** 全部状态（config、DB、media、ACP 会话目录）位于一次性沙箱目录，工作台端口 ≠ 9797，进程 env 不含指向真实 `~/.sebas` 的路径；后端为单个 sebas 进程，无 router 进程、无通道 socket 或 secret

#### Scenario: 成功退出清理

- **WHEN** 全部用例通过、套件退出
- **THEN** 后端进程结束、沙箱目录被删除、端口恢复可用；POSIX 上后端为 SIGTERM 优雅退出，Windows 上允许硬终止（清理尽力而为）

#### Scenario: 失败保留现场

- **WHEN** 任一用例失败
- **THEN** 套件报告失败并在输出中保留沙箱目录路径，目录内含后端日志可供复现

### Requirement: 设置面只读呈现覆盖

套件 SHALL 覆盖设置弹窗只读分区的浏览器呈现：About 分区的构建信息表、Env 分区的环境变量表。具体用例 SHALL 以对应 JSON API（About 分区以 `/api/about`）为真值做包含断言（不断字面量：listen 地址、uptime 随沙箱而变），Env 分区 SHALL 断关键变量行存在且值为占位语义（不泄露真实值）。Services 分区及其 `/api/admin/services` 真值来源随监督面移出，SHALL NOT 再作为呈现或断言对象。

#### Scenario: 只读分区与 API 对账

- **WHEN** 打开设置弹窗并切换到 About/Env 分区
- **THEN** 各分区渲染值与 API 真值一致（provider 数、version 等构建信息与占位环境变量行），无需修订本 spec 即可接纳新增分区用例

### Requirement: 设置面写操作诚实降级覆盖

工作台进程停止时一切设置面写操作注定失败（请求无法送达），套件 SHALL 覆盖该形态下的诚实语义：provider 新建/编辑/删除/探测与 defaults 写入的失败 SHALL 以内联错误外显（`.callout-error`），provider 列表与 defaults 真值 SHALL 不变（进程重启后经 API 复核），对话框 SHALL 保持可交互（可取消重试）。客户端前置校验（如空名称）SHALL 不经过网络即报错。具体用例 SHALL 只断「失败外显与状态不变」，不断错误文案字面量。

#### Scenario: 写降级失败外显且状态不变

- **WHEN** 在工作台进程停止的沙箱中（页面保持打开）执行任一设置面写操作
- **THEN** 内联错误可见、对话框保持可交互，进程重启后服务端列表与 defaults 与操作前一致，无需修订本 spec 即可接纳新增写面用例

### Requirement: 核心不可达横幅与降级提示旅程

套件 SHALL 验证工作台进程停止期间，打开中的页面如实呈现连接中断与降级提示；进程重启后页面无需重载即恢复。

#### Scenario: core 停止后横幅出现

- **WHEN** 单进程装配达可达后终止工作台进程，页面处于任意视图
- **THEN** 全局连接中断横幅出现且包含如实的失败提示

#### Scenario: core 停止期间加项目出现降级提示

- **WHEN** 停止期间经页面提交消息或注册项目
- **THEN** 请求失败被如实呈现（不可达态），不伪装成功

#### Scenario: core 恢复后横幅与降级态消失

- **WHEN** 工作台进程以同一沙箱配置重新启动
- **THEN** 无需刷新页面，横幅消失，composer 恢复可提交

### Requirement: ACP 桩驱动的浏览器呈现覆盖

浏览器级工作台旅程中凡断言 **ACP 驱动器行为**（并行审批卡片、thinking 呈现、流式结算形态）的用例，SHALL 以 `fake-claude` 桩剧本经浏览器沙箱装配驱动；沙箱配置按既有惯例（claude-empty / claude-stream）为所需剧本各提供独立 agent 装配段。

**与场景模型侧（`test 场景驱动的浏览器呈现覆盖`）的双载体分工（有意并行，非重复覆盖）**：同一浏览器呈现面在两条执行通路上各有独立用例，两者的**事件生产者不同**——本侧经 ACP 子进程（`fake-claude` 桩）产生审批请求与流式帧，场景模型侧经 native 内核（模型直连 `sebas fake-provider` 场景上游）产生。浏览器呈现层虽同，但从生产者到 UI 的链路（ACP 驱动解析 / hook 泊车 / 帧投递 vs native 内核直投）不同，任一通路的回归都不能被另一通路发现。因此 `并行审批卡片` 在两侧各有一条浏览器旅程：本侧为桩驱动的 ACP 通路权威，场景模型侧为 native 通路权威；两侧 SHALL NOT 相互替代、SHALL NOT 因对方存在而豁免，账本按各自 capability 分别记行。桩剧本无法驱动而只能由场景模型驱动的浏览器呈现，SHALL 留给场景模型侧。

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

浏览器级工作台旅程中凡断言 **LLM 响应形状**的用例，SHALL 以 `test/<scenario>` 场景会话驱动（模型经 provider 配置直连 `sebas fake-provider` 场景上游；native 内核经该上游取得场景应答，装配遵循 `testsuite-acceptance`「native 链路验收策略」）。`fake-claude` 桩的既有用例继续作为其**驱动器专属契约**（deny / crash / 流式触发词等 ACP 驱动行为）的权威，迁移按账本节奏进行且 SHALL NOT 降低覆盖口径。

**与 `add-acp-stream-approval-journeys` 的双载体分工（有意并行，非重复覆盖）**：`并行审批卡片` 的浏览器旅程在两侧各有一条，因两者的**事件生产者与执行通路不同**——本侧经 native 内核（模型直连 `sebas fake-provider` 场景上游）产生审批请求与流式帧，该 change 经 ACP 子进程（`fake-claude` 桩）产生。浏览器呈现层虽同，生产者到 UI 的链路（native 内核直投 vs ACP 驱动解析 / hook 泊车 / 帧投递）不同，任一通路的回归都不能被另一通路发现。两侧 SHALL NOT 相互替代、SHALL NOT 因对方存在而豁免，账本按各自 capability 分别记行。同理，`流式中经 UI 取消` 亦为双载体：既有 `stop-settle.spec.ts` 以 `fake-claude --slow-ms` 桩驱动（ACP 通路，账本 ✅），本 spec 的 `test/long` 用例是 native 通路的对应件，不构成重复。

场景模型使其**可确定性驱动、且桩驱动不了**的浏览器呈现 SHALL 纳入覆盖方向（新增用例按本 spec 既有规则落子功能并在 `COVERAGE.md` 加行）：

- 同回合多个 tool_use 的**并行审批卡片**（各自独立弹出与决策）；
- 零输出回合的**通知呈现**；
- **流式中经 UI 取消**（流停止、取消如实呈现、会话可继续）；
- **UI 模型切换后下一回合行为变化**（切换端到端生效的可见证明）。

#### Scenario: 并行审批卡片在浏览器中各自独立

- **WHEN** 以 `test/tools-parallel` 会话在浏览器提交一个多工具任务
- **THEN** 每个工具调用的审批卡片各自独立出现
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

## REMOVED Requirements

### Requirement: 鉴权与访问旅程

**Reason**: 多用户登录、角色与首启建户移出产品，工作台免登录直达，鉴权三形态（关闭/开启有户/开启零户）不再存在。

**Migration**: 免登录直达由「工作台、项目与会话管理面旅程」的首屏旅程覆盖；请求来源护栏（Host 校验）由 `single-process-workbench` 与 `webui` 规格承载，无需浏览器旅程。

### Requirement: detached 部署态旅程

**Reason**: detached 双进程沙箱变体（core + 独立 webui）随独立 webui 进程与核心通道移出产品，浏览器旅程一律运行于单进程工作台沙箱。

**Migration**: `invoke testsuite-webui --case deployment` 变体退役；进程停止/恢复形态的旅程由「核心不可达横幅与降级提示旅程」（改造后）承担。
