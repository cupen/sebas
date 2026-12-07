## Why

自研内核 `sebas-agent`（7.8k 行）已在树里，并通过 `SessionBackend` 接进 WebUI，但 `make-pi-the-builtin-agent` 把内置槽位改指 pi——为此我们付了 `vendor/pi_agent_rust` 1,164,123 行 + `[patch]` + MSRV/nightly pin 的代价，而 pi 自己的 agent core 只有 2,549 行。`sebas-acp` 里还藏着第二条靠 `vendor/cc-agent-sdk`（46,950 行，打过补丁）驱动的 claude 桥。两个 vendor 撑起两个「别人的 agent」，自研内核反而被降级。

## What Changes

- **BREAKING** 内置 agent 改名 `native` → `sebas`：kind slug、`execution_bodies` 键、账本 `protocol` 值（读时兼容旧值 `native`）。
- 重写 `crates/sebas-agent` 为 pi 形状的最小内核：有状态 `Agent` + `trait Tool` 六件套 + `trait AgentHooks` + 审批门 + 取消。多会话、转录落账、审批卡留在根 crate 的 `SebasBackend`。
- 新增叶子 crate `crates/sebas-llm`：唯一 wire 实现（合并 `sebas-provider/anthropic_wire.rs` 与 `sebas-agent/llm/anthropic.rs`）、`trait LlmClient`、流式事件词表。
- **BREAKING** 删除 `vendor/pi_agent_rust`、`sebas-pi-embedded` 与内置 pi 槽位。
- **BREAKING** `sebas-acp/src/claude/` 与 `vendor/cc-agent-sdk` 整包停放 `drafts/claude-bridge/`；第三方 agent 只走通用 ACP 驱动。
- 词表 `AcpEvent`/`AcpCommand` → `sebas-domain::driver::{DriverEvent, DriverCommand}`。
- 布局归一：活 crate 全进 `crates/`；停放件进根级 `drafts/`（`xtask`、旧内核 `sebas-agent-v1`、`claude-bridge`）。
- 套件改造：e2e / 验收 / GUI 的桩从 `fake-claude` 迁到 `fake-acp-agent` + `fake-provider`。
- spec 退役进 `openspec/drafts/specs/`：`pi-agent`、`claude-env-cover`、`agent-bench`（三份现为活规格，整份挪出 + 一行横幅 + 索引）。`acp-driver` **不退役**——它同时承载通用 ACP 驱动的子进程契约，本 change 只删其中 claude 专属条款，并把 Purpose 改写为通用 ACP 驱动。

## Capabilities

### New Capabilities

- `sebas-llm`: 供应商无关的模型调用面——唯一 wire 实现、流式事件词表、错误分类、凭据只经内存注入、叶子纪律（不依赖任何 `sebas-*`）。

### Modified Capabilities

- `agent-core`: 重写为新内核契约（hooks / 事件 / 六件套 / 审批门 fail-closed / 取消），删除 LSP、多模态、网络工具条款。
- `agent-driver`: 删除 `PiDriver` 与 `ClaudeDriver` 条款，保留开放注册表 + 通用 ACP 驱动。
- `acp-driver`: 删除 9 条 claude 专属条款（子进程 id 语义、握手超时、claude 恢复拒绝、SDK 事件泵、挂死升级阶梯、三条 claude 权限模式、argv 保真），把取消 / 终态事件 / env 注入 / 批复路由 / 模型切换改写为通用 ACP 驱动口径；Purpose 随同步改写。
- `acp-model-selection`、`acp-session-mapping`: 去掉 claude 专属分支（别名表、`[acp.claude] models`、claude 控制协议 `set_model`、claude 不查映射），通用 ACP 契约原样保留。
- `cli-service`: 处理「继承 `ANTHROPIC_*` 会在 claude 子进程生效」的启动告警要求（无 claude 子进程后按实况删除或改写）。
- `live-turn-stream`: 去掉以 claude 为例的措辞，规则改为执行体中立。
- `agent-workbench`: 内置槽位 `native` → `sebas`；「内置槽位跑 pi 子进程」改写为「内置槽位跑进程内内核」；内置体在四种控制面模式上的门控映射钉死；去掉 claude 专属的模式映射与示例。
- `agent-settings`: 内置条目改名、driver 标签去掉 `pi` 与 `claude`、安装配方清单随之收敛、仅 pi 使用的「配方运行时前置」机制随之删除。
- `shared-domain-layer`: driver 词表（`DriverEvent`/`DriverCommand`）归 `sebas-domain`。
- `webui`: `execution_bodies` 的 `native` 键改 `sebas`；agent 表单的驱动形态去掉 `claude`。
- `permission-flow`: claude hook 审批路径退役，内置 agent 的审批门成为主路径；hook 措辞改为审批缝措辞。
- `session-lifecycle`、`local-usage-capture`: 内置执行体命名与账本 `protocol` 值。
- `testsuite-process-e2e`、`testsuite-acceptance`、`testsuite-webui-browser`: 桩与装配从 fake-claude 迁到 fake-acp-agent + fake-provider。

## Impact

- 依赖：去掉 `pi_agent_rust`、`asupersync`、`cc-agent-sdk`、`[patch.crates-io]` 与 workspace `exclude`。
- 代码：`crates/sebas-agent`（重写）、`crates/sebas-llm`（新）、`crates/sebas-acp`（删 `claude/`）、`sebas-provider`（wire 上移）、`sebas-domain`（词表）、根 `src/sebas_backend.rs`、`src/agent_store.rs`、`src/agent_kinds.rs`、`src/run.rs`、`src/usage_local.rs`。
- 迁移：仓库根的 11 个 `sebas-*`（`sebas-pi-embedded` 随 pi 一并删除）搬进 `crates/`——纯 `git mv`，作为独立的第一个任务，让重写的 diff 保持可读。
- 文档：AGENTS.md crate 表与沙箱菜谱、`config/config.toml.example`。
- 恢复路径：`drafts/claude-bridge/`、`drafts/sebas-agent-v1/`、`openspec/drafts/specs/{pi-agent,claude-env-cover,agent-bench}`（本 change 挪入）。

## Non-goals

- 不做多 agent 编排、子 agent、plan mode、MCP、扩展/插件系统——pi 的这些能力本期不搬。
- 不做 LSP、多模态、网络工具、bench。
- 不保留 `claude` CLI 支持（整包停放，需要时挪回）。
- 不改 WebUI 视觉与交互面；不改持久层与任务中心。
- 不重写通用 ACP 驱动（`sebas-acp/src/acp_driver/` 保持现状）。
