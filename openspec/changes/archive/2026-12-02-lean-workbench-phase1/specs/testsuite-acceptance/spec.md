## MODIFIED Requirements

### Requirement: 覆盖通过标准

验收覆盖采用两级度量。**核心功能集**（界定见"核心功能集界定"）的命中 SHALL =100%，为套件通过的唯一硬指标；其余能力在矩阵中 SHALL 全量可见（命中证据、豁免 cause 或缺口标注），不设数字门槛。覆盖面按 requirement/旅程级命中计：一条 requirement 被任一测试层（验收用例、集成、单元测试）完整命中即计入，以代码行覆盖率为度量被明确排除。核心功能集的每一簇 SHALL 至少有一条套件内旅程用例命中，不得全靠引用既有单元测试凑数。豁免面（浏览器级 UI、真实模型语义）不计入分母，豁免 MUST 注明 cause 与替代验证手段。达标复核 SHALL 显式执行并记录数字；核心集或其 requirement 发生增删的 change 归档时 SHALL 同步重算并回填账本，使账本基数与工作树 specs 一致。

#### Scenario: 核心集达标复核

- **WHEN** 收尾复核运行
- **THEN** 核心各簇分别给出 requirement 总数、命中数与百分比，全部 =100% 且每簇至少一条套件内旅程用例，记录通过

#### Scenario: 非核心能力不挡通过

- **WHEN** 非核心能力存在未命中且未豁免的缺口
- **THEN** 套件仍可通过，该缺口保留在矩阵缺口清单中待补

#### Scenario: 豁免面明示

- **WHEN** 某能力条目被标为豁免
- **THEN** 矩阵注明 cause（如"需真实凭据"）及现有替代验证（如进程内集成测试引用）

### Requirement: 核心功能集界定

套件 SHALL 在矩阵中显式标注核心功能集，共四簇：agent workbench 相关（agent-workbench、permission-flow）、项目管理（project-session-actions 及 state-store/projects、webui projects 面）、会话管理（session-lifecycle、session-persistence、acp-session-mapping）、模型管理（acp-model-selection、provider-management）。核心集的增删 MUST 是显式变更：矩阵标注与变更说明同步更新，不得静默调整。

#### Scenario: 核心行有标注

- **WHEN** 审阅验收矩阵
- **THEN** 各簇对应的条目带"核心"标注，复核仅统计这些条目

#### Scenario: 边界调整留痕

- **WHEN** 某能力条目被加入或移出核心集
- **THEN** 矩阵标注更新且变更说明记录了这次调整

### Requirement: 旅程用例形态

验收用例 SHALL 是多步旅程级场景：以真实二进制（单进程工作台沙箱，按需辅以 fake agent 桩与 fake-provider 场景上游）经真实边界（HTTP、文件系统）串联多个能力，断言面向操作员可见结果。套件 MUST NOT 在进程级孤立重测单元层已覆盖的单点契约；无旅程命中的能力簇才新增用例。沙箱隔离、平台门控、显式超时、失败保留现场 MUST 遵循 `testsuite-process-e2e` 能力的同一约定。

#### Scenario: 一条旅程跨多个能力

- **WHEN** 一条验收用例执行
- **THEN** 它串联至少两个能力的用户可见行为（如 provider 治理：provider 配置修改 → 模型目录更新 → 会话内模型选择可见变化），并在矩阵中标注其命中的全部条目

#### Scenario: 不重测单点契约

- **WHEN** 某 requirement 已有单元/集成测试完整覆盖且无旅程级缺口
- **THEN** 矩阵行引用既有测试作为命中证据，不新增验收用例

### Requirement: 一键入口与诊断

套件 SHALL 提供单条命令入口 `invoke testsuite-acceptance`：构建工作区二进制后运行全部验收用例，退出码如实反映结果；`--case <用例名>` SHALL 透传为过滤器以手动单跑。用例失败时 MUST 保留沙箱目录与日志并打印路径（同 `testsuite-process-e2e` 约定）。

#### Scenario: 一键全量验收

- **WHEN** 操作员执行 `invoke testsuite-acceptance`
- **THEN** 构建完成后全部验收用例运行，任一失败则非零退出，全部通过则零退出

#### Scenario: 手动单跑与现场保留

- **WHEN** 开发者执行 `invoke testsuite-acceptance --case <用例名>`，且该用例失败
- **THEN** 仅该用例运行，其沙箱目录与工作台日志被保留并打印路径

### Requirement: native 链路验收策略

native 内核旅程 SHALL 以 in-process 沙箱形态（模型经 provider 配置直连 fake-provider 场景上游）纳入套件（native 旅程用例已入账）。矩阵 SHALL 记录该用例 id 与其命中的 native 相关条目；后续新增 native 旅程按「验收矩阵账本」同步更新。

#### Scenario: native 旅程入账

- **WHEN** 审阅验收矩阵
- **THEN** native 相关条目标注为"已纳入"并引用套件内旅程用例 id，不再以 spike 过程叙事作为规约

### Requirement: 工作台验收载体 = 内置 test 模型

涉及 agent 回合的工作台行为验收（旅程级、进程级与浏览器级）SHALL 以 `sebas fake-provider` 独立上游的场景模型为标准 LLM 载体：正文、thinking、工具环、权限流、零输出、长文流式、错误呈现等形状一律由 `test/<scenario>` 驱动，而非真实凭据。fake 上游 journey 的职责随之固定为两类：工作台行为验收（场景模型形状）与 provider 直连拨号路径的验收（上游 key 注入、SSE 透传），后者断言经 fake journal 离线完成。`fake-claude` 桩在浏览器级继续作为其驱动器专属契约（ACP 驱动行为）的权威，其 LLM 形状类用例按账本节奏向场景模型迁移。载体切换 SHALL NOT 降低覆盖口径：核心簇账本（`tests/acceptance/COVERAGE.md`）保持 100% 硬指标——证据可以随载体更换重指，requirement 分母与命中率口径不变；账本 SHALL 记录本次载体定向作为变更说明。

#### Scenario: 工作台旅程由 test 模型驱动

- **WHEN** 一条涉及 agent 回合的工作台验收旅程被编写或改写
- **THEN** 其 LLM 响应来自 `test/<scenario>` 场景模型
- **AND** 旅程不依赖真实凭据或真实上游（场景上游为 `sebas fake-provider`）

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
- **THEN** `COVERAGE.md` 的账本规则段记录「工作台行为验收 = fake-provider 场景模型」及其日期
- **AND** 核心集增删说明段落载本次定向

## REMOVED Requirements

### Requirement: 远端节点 mode 旅程

**Reason**: 远程执行节点与节点链路移出产品，远端节点会话不复存在。

**Migration**: mode 门控语义由本机 claude 会话旅程覆盖（见 `testsuite-process-e2e` 的「mode 透传与中途切换用例」），无远端形态。
