# Spec Delta

## ADDED Requirements

### Requirement: 执行体不可用时工作台给出可操作引导

工作台 SHALL 把 `/api/summary` 的 `execution_bodies` 中 `ok=false` 的执行体作为一等状态呈现。工作台空态与会话创建对话框 SHALL 对每个 `ok=false` 的执行体各给出一条可操作的引导，指向该执行体真实的启用条件；引导 SHALL 可点击并直达对应的设置分区（`sebas` → Models，`acp` → Agents）。`execution_bodies` 缺省时 SHALL NOT 渲染引导。

#### Scenario: 空态首页给出引导

- **WHEN** provider 注册表为空（sebas 执行体 `ok=false`）且操作者打开工作台首页
- **THEN** 首页呈现一条指向「设置 → 模型」的引导，点击后打开设置弹窗并聚焦 Models 分区

#### Scenario: 创建对话框给出同一引导

- **WHEN** 同一状态下操作者打开会话创建对话框
- **THEN** 对话框内呈现同一条可点击引导，不要求操作者展开下拉才能看到原因

#### Scenario: 零 agent 定义时指向 Agent 分区

- **WHEN** ACP agent 目录为空（`acp` 执行体 `ok=false`）且操作者打开工作台首页或会话创建对话框
- **THEN** 引导指向「设置 → Agent」，点击后打开设置弹窗并聚焦 Agents 分区

#### Scenario: 后端不区分执行体时不渲染引导

- **WHEN** `/api/summary` 不含 `execution_bodies` 段
- **THEN** 工作台空态与创建对话框都不渲染执行体引导

### Requirement: 模型字段提示不得与执行体不可用自相矛盾

执行体不可用时，会话创建对话框的模型字段提示 SHALL 如实反映「没有可用模型」，SHALL NOT 声称将使用 agent 默认模型。

#### Scenario: 目录不可用时不承诺默认模型

- **WHEN** 模型目录因执行体不可用而不可得，操作者打开会话创建对话框
- **THEN** 模型字段的提示说明没有可用模型并指向启用条件，不出现「将使用 agent 默认模型」

### Requirement: 会话详情与会话行恒带回合占用事实

`GET /api/sessions/{key}` 的响应以及 `/api/summary` 与 `SessionRow` 的会话行投影 SHALL 每次都携带 `turn_engaged` 布尔键，`false` 也上 wire，与 `session.updated` 帧的恒定键口径一致。消费端 SHALL NOT 依赖「键缺省 = false」，也 SHALL NOT 回退到 `status_slug` 字符串判定。

#### Scenario: 空闲会话的详情带 false

- **WHEN** 客户端读取一个回合未占用的会话详情
- **THEN** 响应含 `"turn_engaged": false`

#### Scenario: 在跑会话的详情带 true

- **WHEN** 客户端读取一个回合进行中的会话详情
- **THEN** 响应含 `"turn_engaged": true`

#### Scenario: 休眠会话的行带 false

- **WHEN** 客户端读取会话列表且其中某会话处于 `dormant`
- **THEN** 该行含 `"turn_engaged": false`

### Requirement: stall 解除队列的分级通知

`session.turn_stalled` 通知到达时，工作台 SHALL 经分级通知层弹出一条 warn 级提示，点名该会话与被释放的待执行提交条数。

#### Scenario: 队列解除卡死时提示

- **WHEN** 某会话的停滞回合被看门狗强制收尾、队列解除卡死，`session.turn_stalled` 帧到达
- **THEN** 通知层弹出一条 warn 级提示，点名该会话与释放条数

#### Scenario: 重复帧不刷屏

- **WHEN** 同一会话的 `session.turn_stalled` 在去重窗口内重复到达
- **THEN** 通知层只保留一条提示
