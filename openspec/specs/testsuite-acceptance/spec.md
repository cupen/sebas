# testsuite-acceptance Specification

## Purpose

以能力×旅程矩阵为账本的全功能验收套件：对仓库主 specs 的全部能力维护"关键功能是否被验收命中"的全局账（能力数与 requirement 数以 `tests/acceptance/COVERAGE.md` 的复核记录为准，规格正文不固定具体基数）；核心功能集（四簇：agent workbench 相关、项目管理、会话管理、models 管理）命中 ≥90% 为唯一硬指标，其余能力矩阵可见不设门槛，测不了的面以豁免清单明示，并提供一键复跑入口。

## Requirements

### Requirement: 验收矩阵账本

套件 SHALL 维护 `tests/acceptance/COVERAGE.md` 验收矩阵：仓库主 specs 的每个能力一行，行内关键 requirement SHALL 标注命中证据——验收用例 id、既有测试（单元/集成）引用，或豁免标记（必须注明 cause）。未命中且未豁免的条目即构成缺口清单。矩阵 MUST 与能力变更同步更新：新增/修改能力的变更落地时，同一变更 SHALL 更新对应矩阵行。

#### Scenario: 每个能力都有账面行

- **WHEN** 审阅 `tests/acceptance/COVERAGE.md`
- **THEN** 主 specs 下每个能力目录都有一行，行内条目均带命中证据或豁免 cause，不存在空白条目

#### Scenario: 缺口可见

- **WHEN** 存在未命中且未豁免的能力条目
- **THEN** 矩阵的缺口清单段列出这些条目，直到补用例或转豁免为止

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

### Requirement: 套件运行预算

全套验收用例 MUST 以显式超时为界，单用例与全套总时长 SHOULD 有预算上限（单用例 ≤30s、全套 ≤5 分钟量级）；用例 MUST 以 `#[ignore]` 标注不进默认 `cargo test`，平台门控遵循 `testsuite-process-e2e` 约定。

#### Scenario: 默认路径不受扰

- **WHEN** 开发者运行默认 `cargo test`
- **THEN** 验收用例不执行，既有测试全绿不受影响

### Requirement: 工作台验收载体 = 内置 test 模型

涉及 agent 回合的工作台行为验收（旅程级、进程级与浏览器级）SHALL 以场景模型（`test/<scenario>`）为标准 LLM 载体，载体传输 SHALL 是进程内 fake provider（`base_url = "fake://"`）或 `sebas fake-provider` 独立上游：正文、thinking、工具环、权限流、零输出、长文流式、错误呈现等形状一律由 `test/<scenario>` 驱动，而非真实凭据。fake 上游 journey 的职责随之固定为两类：工作台行为验收（场景模型形状）与 provider 直连拨号路径的验收（上游 key 注入、SSE 透传），后者断言经 fake journal 离线完成。`fake-acp-agent` 桩在浏览器级继续作为其驱动器专属契约（ACP 驱动行为）的权威，其 LLM 形状类用例按账本节奏向场景模型迁移。载体切换 SHALL NOT 降低覆盖口径：核心簇账本（`tests/acceptance/COVERAGE.md`）保持 100% 硬指标——证据可以随载体更换重指，requirement 分母与命中率口径不变；账本 SHALL 记录本次载体定向作为变更说明。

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

- **WHEN** 一条旅程改用 `base_url = "fake://"` 的 provider 行作为场景载体
- **THEN** 它不需要端点、凭据或额外进程，回合形状与 HTTP 假上游载体一致
- **AND** 需要 journal 或拨号透传断言的旅程仍以 `sebas fake-provider` 完成

### Requirement: 真实环境冒烟入口

套件 SHALL 提供 operator 手跑的真实环境冒烟入口（`invoke smoke-real` 形态）：在
operator 显式经环境提供真实凭据的前提下，以沙箱拓扑（全部状态路径钉进一次性目录）
对真实上游完成一次基本回合（注册项目→创建会话→发送消息→收到非错误应答），并随路
输出 env posture 检查结果。入口 MUST NOT 进 CI，MUST NOT 由 agent 自动运行，
MUST NOT 读取或复制 operator 运行实例的凭据与状态文件；凭据缺失时 SHALL 明确拒绝
并给出设置指引。

#### Scenario: 冒烟通过

- **WHEN** operator 预置真实凭据环境变量后运行冒烟入口
- **THEN** 沙箱拓扑内一次真实回合收到非错误应答，入口退出码为 0 并打印 env
  posture 结论

#### Scenario: 凭据缺失时拒绝

- **WHEN** 未预置凭据环境变量即运行冒烟入口
- **THEN** 入口以非零退出码明确拒绝，并打印所需环境变量的设置指引，不启动任何进程

### Requirement: QA 验收技能与分派入口

仓库 SHALL 提供 QA 验收技能（`.agents/skills/` 下，可被 agent 会话显式调用）：
启动后先询问验收范围（核心五簇 / 非核心能力 / 全量 / 快速冒烟），再按所选范围
分派对应测试层（验收旅程、进程级 e2e、浏览器级旅程、覆盖账本复核）并汇报结论。
技能 SHALL 定义可分派的 subagent 承接实际执行；执行 SHALL 只读代码与账本、仅经
既有套件入口跑测试，MUST NOT 绕过沙箱规矩触碰真实凭据或 operator 运行实例。

#### Scenario: 启动先问范围

- **WHEN** 用户调用 QA 验收技能
- **THEN** 技能先呈现范围选项（核心五簇/非核心/全量/快速冒烟）待选择，未选择前
  不启动任何测试

#### Scenario: 按范围执行并汇报

- **WHEN** 用户选择「核心五簇」
- **THEN** 技能派 subagent 跑验收旅程与覆盖账本复核，汇报每簇命中证据与结论，
  全程未触碰真实凭据

### Requirement: sebas 链路验收策略

sebas 内核旅程 SHALL 以 in-process 沙箱形态（模型经 provider 配置走场景模型载体：进程内 fake provider 或 fake-provider 上游）纳入套件（sebas 旅程用例已入账）。矩阵 SHALL 记录该用例 id 与其命中的 sebas 相关条目；后续新增 sebas 旅程按「验收矩阵账本」同步更新。

#### Scenario: sebas 旅程入账

- **WHEN** 审阅验收矩阵
- **THEN** sebas 相关条目标注为"已纳入"并引用套件内旅程用例 id，不再以 spike 过程叙事作为规约
