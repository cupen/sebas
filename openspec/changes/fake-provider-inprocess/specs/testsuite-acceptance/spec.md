## MODIFIED Requirements

### Requirement: 工作台验收载体 = 内置 test 模型

涉及 agent 回合的工作台行为验收（旅程级、进程级与浏览器级）SHALL 以场景模型（`test/<scenario>`）为标准 LLM 载体，载体传输 SHALL 是进程内 fake provider（`protocol = "fake"`）或 `sebas fake-provider` 独立上游：正文、thinking、工具环、权限流、零输出、长文流式、错误呈现等形状一律由 `test/<scenario>` 驱动，而非真实凭据。fake 上游 journey 的职责随之固定为两类：工作台行为验收（场景模型形状）与 provider 直连拨号路径的验收（上游 key 注入、SSE 透传），后者断言经 fake journal 离线完成。`fake-acp-agent` 桩在浏览器级继续作为其驱动器专属契约（ACP 驱动行为）的权威，其 LLM 形状类用例按账本节奏向场景模型迁移。载体切换 SHALL NOT 降低覆盖口径：核心簇账本（`tests/acceptance/COVERAGE.md`）保持 100% 硬指标——证据可以随载体更换重指，requirement 分母与命中率口径不变；账本 SHALL 记录本次载体定向作为变更说明。

#### Scenario: 工作台旅程由 test 模型驱动

- **WHEN** 一条涉及 agent 回合的工作台验收旅程被编写或改写
- **THEN** 其 LLM 响应来自 `test/<scenario>` 场景模型
- **AND** 旅程不依赖真实凭据或真实上游（场景载体为进程内 fake provider 或 `sebas fake-provider`）

#### Scenario: 拨号路径 journey 职责不变

- **WHEN** 验收对象是 provider 直连拨号链路（上游 key 注入、SSE 透传）
- **THEN** 该 journey 以自定义 provider 指向 fake 上游完成
- **AND** 断言经 fake journal 离线完成，不依赖真实凭据

#### Scenario: 载体切换不降低覆盖口径

- **WHEN** 一条既有 journey 的 LLM 载体从其他形态换为场景模型
- **THEN** 其命中的 requirement 在账本中的证据被重指到新 journey
- **AND** 核心各簇的 requirement 分母与 100% 命中率口径不变

#### Scenario: 账本记录载体定向

- **WHEN** 载体定向落地
- **THEN** `COVERAGE.md` 的账本规则段记录「工作台行为验收 = 场景模型（进程内 fake 或 fake-provider 上游）」及其日期
- **AND** 核心集增删说明段落载本次定向

#### Scenario: 进程内 fake 载体同样零凭据

- **WHEN** 一条旅程改用 `protocol = "fake"` 的 provider 行作为场景载体
- **THEN** 它不需要端点、凭据或额外进程，回合形状与 HTTP 假上游载体一致
- **AND** 需要 journal 或拨号透传断言的旅程仍以 `sebas fake-provider` 完成

### Requirement: sebas 链路验收策略

sebas 内核旅程 SHALL 以 in-process 沙箱形态（模型经 provider 配置走场景模型载体：进程内 fake provider 或 fake-provider 上游）纳入套件（sebas 旅程用例已入账）。矩阵 SHALL 记录该用例 id 与其命中的 sebas 相关条目；后续新增 sebas 旅程按「验收矩阵账本」同步更新。

#### Scenario: sebas 旅程入账

- **WHEN** 审阅验收矩阵
- **THEN** sebas 相关条目标注为"已纳入"并引用套件内旅程用例 id，不再以 spike 过程叙事作为规约
