## REMOVED Requirements

### Requirement: 会话级 token 用量可见

**Reason**: 该要求的首条 scenario 名与正文以 `claude` / `fake-claude` 会话为主体，而 `claude` 桥随 `sebas-acp/src/claude/` 与 `tests/bin/fake-claude.rs` 一并退役（产品与套件的 ACP 桩统一为 `crates/sebas-acp/tests/bin/fake-acp-agent.rs`）；内置执行体的 kind slug 也已由 `native` 改名为 `sebas`。按工具规则，改 scenario 名必须退役旧标题。

**Migration**: 由新增的「Session-level token usage is visible」整体接替；会话呈现面的累计 token 展示语义原样保留，仅把 `claude` / `fake-claude` 载体换为内置 `sebas` 会话。

## ADDED Requirements

### Requirement: Session-level token usage is visible

操作者 SHALL 能在会话呈现面（会话详情/转录区）看到该会话累计的 token 用量（input/output），数据源为调度引擎随会话快照输出的既有 usage 累计；展示 SHALL 随回合完成而增长。对未上报 token 计数的 agent（如通用 ACP 内核），界面 SHALL 如实呈现「未上报」语义，SHALL NOT 以 0 或其它实数冒充。

本需求不改变 `/usage` 页的口径与归属：该页仍由 `GET /api/usage/timeseries` 的本地账本聚合供给（单进程阶段 `source=router|local|all` 一律由本地账本产出，router 数据源不存在），会话级 token 芯片是会话呈现面的独立读数，不新增端点。

#### Scenario: 内置 agent 累计 token 随回合增长

- **WHEN** 一个内置 `sebas` 会话完成至少一个回合
- **THEN** 会话呈现面出现该会话的累计 input/output token，数值与引擎累计一致
- **AND** 再完成一个回合后数值增长

#### Scenario: 未上报 token 的 agent 如实呈现

- **WHEN** 一个通用 ACP 会话（不提供 token 计数）完成回合
- **THEN** 会话呈现面明确显示未上报/不可得语义，而非 0

#### Scenario: 用量页口径不受影响

- **WHEN** 操作者打开 `/usage` 页
- **THEN** 内容仍是 `GET /api/usage/timeseries` 的本地账本时序聚合（单进程阶段 `source=router|local|all` 一律由本地账本产出，router 数据源不存在），会话级 token 芯片不改变该页口径
