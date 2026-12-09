## Context

现状（详见 proposal.md - Why）：三条执行体并存——自研内核 `sebas-agent`（7.8k 行，已实现 `SessionBackend`）、`sebas-acp` 的通用 ACP 驱动、以及 `vendor/pi_agent_rust`（116 万行）撑起的嵌入式 pi；另有一条靠 `vendor/cc-agent-sdk`（4.7 万行，打过补丁）的 claude 桥。内置槽位在 `make-pi-the-builtin-agent` 之后指向 pi，自研内核被降级。

约束：
- 单进程工作台，tokio 主运行时；`libactor` 已确立「执行模型的唯一定义处」纪律，叶子 crate 有机械依赖树断言的先例。
- 事件词表 `AcpEvent`/`AcpCommand` 定义在 `sebas-acp/src/session.rs`，却被内置 agent、dispatch、webui 一起消费——名字与归属都已失真。
- WebUI 只认 `SessionBackend` seam；审批、转录、排队、未读等呈现契约由 `live-turn-stream` / `session-transcript-durability` / `permission-flow` / `session-lifecycle` / `local-usage-capture` 钉住，本 change 除改名外不改它们。

## Goals / Non-Goals

**Goals:**
- 让自研内核成为默认且唯一的内置执行体，行为契约尽量不动——重写的是实现，不是产品行为。
- 把「供应商协议」收敛成一处（`sebas-llm`），把「驱动词表」收敛成一处（`sebas-domain`）。
- 让停放件（`drafts/`）与活件（`crates/`）在目录层面一眼可分，且每个停放件都有明确恢复路径。

**Non-Goals:**
- 不做内核的能力扩张（多 agent、子 agent、plan mode、MCP、扩展系统）。
- 不重写通用 ACP 驱动；不改 WebUI 呈现面；不改持久层与任务中心。
- 不在本次把 claude 桥改写成自研 stream-json 客户端。

## Decisions

### D1 内置 agent 叫 `sebas`

kind slug、`execution_bodies` 键、`/api/agents` 内置条目 id、账本 `protocol` 值统一为 `sebas`；账本读时兼容旧值 `native`（历史行不回写）。

*备选*：保留 `native`（实现视角命名，且与「native ACP agent」长期互相污染）；`builtin`（描述性但不是名字）。选 `sebas` 因为它就是产品内置的那个 agent，且与 acp 天然区分。

### D2 内核按 pi 的形状重写，但用 Rust 的 object style

pi 的 agent core 是「一个有状态的 `Agent` + 注入钩子 + 事件订阅 + 两个队列」。照搬形状，不照搬函数式配置字段：

- `Agent` 持有 `Arc<dyn LlmClient>`、`Vec<Arc<dyn Tool>>`、`Arc<dyn AgentHooks>`、`Arc<dyn Policy>`，公开 `prompt` / `continue_` / `abort` / `wait_idle` / `reset` / `steer` / `follow_up` / `subscribe`。
- pi 的可选函数字段（`beforeToolCall` / `afterToolCall` / `prepareRequest` / `finishTurn`）落成 `trait AgentHooks` + 默认空实现，调用方注入 `Arc<dyn AgentHooks>`。
- **多会话、转录落账、审批卡、排队重排不进内核**，留在根 crate 的 `SebasBackend`。这正是 pi 的 `agent` / `coding-agent` 分野，也是内核能小的原因。

*备选*：沿用 v1 的 `SessionManager`（内核自带多会话与事件流）——否决：它把产品接线（转录、审批、排队）拉进内核，正是 7.8k 行的主要来源。*备选*：照抄 pi 的函数式 `agentLoop(config)`——否决：与 object style 契约冲突，且 Rust 里钩子字段只能落成 `Box<dyn Fn>`，读起来比 trait 差。

### D3 抽 `sebas-llm`，并合并两份 wire

`sebas-provider/src/anthropic_wire.rs`（777 行）与 `sebas-agent/src/llm/anthropic.rs`（623 行）合并为叶子 crate `crates/sebas-llm`：`Message`/`ContentBlock`/`Usage`/`LlmRequest`/`LlmEvent`/`trait LlmClient`/`AnthropicClient`/SSE 解析/脚本化 fake。`sebas-provider` 保留目录、preset、探测、模型表与 `fake-provider` 上游服务（复用 `sebas-llm` 的类型造应答）。叶子纪律：`cargo tree -p sebas-llm` 不含 `sebas-*`，机械断言进测试。

*备选*：wire 留在 `sebas-provider`——否决：内核要依赖 provider 才能出网，方向反了（provider 是产品面，llm 是执行面）。*备选*：wire 留在内核——否决：探测、fake 上游、内核三处都要用。

### D4 pi 整体删除，不停放

删 `vendor/pi_agent_rust`（116 万行）、`sebas-pi-embedded`、`[patch]`、`exclude` 与 MSRV/nightly pin。恢复路径是外部的：`../pi_agent_rust` 克隆仍在，契约在 `openspec/drafts/specs/pi-agent/`。

*备选*：停放 `drafts/`——否决：116 万行停在树里等于没删，`cargo` 仍要 exclude、补丁仍要维护。

### D5 claude 桥整包停放 `drafts/claude-bridge/`

`sebas-acp/src/claude/` 与 `vendor/cc-agent-sdk` 一起 `git mv` 出去，产品只留通用 ACP 驱动。

规格侧：`acp-driver` 能力**保留**——它同时承载通用 ACP 驱动的子进程契约（终态事件、批复路由、session/load 恢复、configOptions、模型切换）。本 change 只删其中 9 条 claude 专属条款、把 5 条改写为通用口径，Purpose 随同步改写为通用 ACP 驱动；`claude-env-cover` 整份退役。判据是实现核实：握手超时、挂死升级阶梯、claude 恢复拒绝串、位置参数解析期拒绝都只在 claude 侧实现，通用驱动分别走 SDK `connect()`、`CancelNotification`、`session/load` 回退与 `command` argv 数组。

*备选 B*：自写精简 stream-json 客户端替掉 SDK——否决：要复刻 interrupt-and-heal、hang 检测、PreToolUse hook 关联与 resume 语义（现 `driver.rs` ~2.5k 行 + 80KB 的 `fake-claude` 桩就是为这些存在的），而自研内核已是默认执行体，claude 桥属于「第二个 agent 实现」而非必要部分。*备选 C*：直接删除——否决：整包停放可一行 `git mv` 挪回，成本为零。

### D6 驱动词表搬到 `sebas-domain`，改名 `DriverEvent`/`DriverCommand`

内置 agent「不等于 acp」，词表就不该叫 `Acp*`，也不该住在 `sebas-acp`。搬到 `sebas-domain::driver` 后，任何驱动 crate 只依赖 domain 即可实现，不必依赖既有驱动。内核发自己的 `AgentEvent`，由 `SebasBackend` 直接翻译成产品事件，**不经过驱动词表**——两条路在 `SessionBackend` 汇合。

*备选*：留在 `sebas-acp` 只改名——否决：`sebas-pi-embedded` 当年就为复用词表而依赖 `sebas-acp`，这种反向依赖会一直长。

### D7 布局：`crates/` 是活家，`drafts/` 是停车场（与 `src/` 平级）

仓库根的 11 个 `sebas-*`（`sebas-pi-embedded` 随 D4 删除）搬进 `crates/`；`xtask`（`update-models` 写已删除的 `sebas-router`）、旧内核 `sebas-agent-v1`（含 bench，故 `agent-bench` 规格随之退役）、`claude-bridge` 进 `drafts/`。搬迁是**独立的第一个任务**（纯 `git mv` + path 依赖 + workspace members），让重写的 diff 保持可读。

*备选*：只把新 crate 放 `crates/`、既有 crate 留根——否决：两套约定并存比不搬更糟。

### D8 object style 契约（写进 `openspec/config.yaml` rules 与 AGENTS.md）

1. 一个概念一个 struct，行为是它的 `impl`；多态用 trait + `Arc<dyn Trait>`，**不用泛型参数传染**。
2. 依赖构造注入；除装配点外不读全局 env / 单例。
3. 自由函数只许是纯计算（解析 / 格式 / 判定）。
4. 类型名用领域名词（`Agent` / `Tool` / `Policy`）；禁用 `Manager` / `Handler` / `Helper` 这类空词，禁用 `native` 这类实现视角命名。
5. 一个文件一个主类型，模块 ≤ ~400 行；内核错误用 thiserror 具名枚举。

（v1 内核现状是 60 个 impl 内方法 vs 9 个自由函数——契约与现状同向，新代码不许开倒车。）

### D9 重写不改行为：保留 v1 的既有契约，只移除已声明停放的能力

保留（spec 不动）：策略门与 fail-closed、一次性升级重试、策略错误分离、**bash 沙箱**（整文件移植 `policy/sandbox.rs`，不重写）、上下文管理、并发工具执行、会话并发、回合循环、**三重预算**、取消安全、流式事件、六件套、工具失败语义、项目记忆注入。

移除（见 agent-core delta 的 REMOVED）：网络工具面、多模态与 LSP 能力声明、长耗时后台池。

> 修订说明：早期讨论里说过「v1 不做三重预算」。定稿改为**保留**——它只有几十行，却防住失控回合，且 spec 已经要求；删掉等于用「只做必要部分」换一次无收益的行为收缩。沙箱同理：安全属性不该因为重写而变弱。

### D10 套件桩迁移

`tests/bin/fake-claude.rs`（80KB，讲 claude stream-json 方言）随 claude 桥退役。ACP 旅程改用 `sebas-acp/tests/bin/fake-acp-agent.rs`；内置 agent 旅程继续用 `sebas fake-provider` 的场景模型。

现状缺口（实现期必须补齐，否则三套 suite 无法迁移）：`fake-acp-agent` 今天只有 `unavailable` / `load-fails` / `load-ok` 三个恢复剧本与 `--journal`，而套件要求它提供——

- 审批请求剧本：单个请求，以及并行双请求同时待批、各自独立 tool_result（allow / deny 两路）。
- 流式增量剧本（`drip` 形态）与慢响应开关（`--slow-ms`），供增量呈现与流式中取消断言。
- 失败面剧本（拒绝 / 崩溃 / 不可达），供 deny / crash 旅程。

这些剧本是套件 spec 的既有要求，不是本 change 新增的产品行为；本 change 只负责把它们从 fake-claude 迁到 fake-acp-agent。

### D11 内置体在四种控制面模式上有确定映射

pi 没有权限系统，所以「内置槽位切模式」此前如实报不可用。内核有策略门与审批器，内置体成为默认执行体后，模式开关不能在默认 agent 上说谎。映射：

- `ask`：每个策略门控调用都发审批请求。
- `edit`：文件改写类（write / edit）自动放行，其余门控类别仍问。
- `allow` / `auto`：不发审批请求。

策略分级与 bash 沙箱在四种模式下都仍在——模式只决定「问不问」，不决定「隔不隔离」。通用 ACP 驱动仍无模式词表，继续按 typed 提示处理（既有要求不变）。

*备选*：内核只支持 `ask`、其余三档报 typed 不可用——否决：默认执行体上模式开关全程失效，等于把 pi 时代的降级原样留给新内核。

## Risks / Trade-offs

- **新内核漏掉既有呈现契约**（转录持久化、审批往返、未读、排队）→ 实现期逐条对照 `live-turn-stream` / `session-transcript-durability` / `permission-flow` / `session-lifecycle` / `local-usage-capture` 验收；这些 spec 本次不改（除改名），因此任何偏差都是缺陷而非变更。
- **重写丢失 v1 的边角语义**（升级重试、并发事件序、取消收尾）→ v1 整包停在 `drafts/sebas-agent-v1/` 作对照；单测用 `sebas-llm` 的脚本化 fake 钉住事件序、预算收尾与取消。
- **沙箱移植出错**（Landlock + 防火墙回退）→ 整文件移植不重写，并保留其单测。
- **`crates/` 归一搬迁的机械风险**（path 依赖、workspace members、Dockerfile、tasks.py、AGENTS.md）→ 独立任务 + `cargo check --workspace` 与既有套件门禁。
- **ACP 桩迁移使 e2e 旅程面变化** → `fake-acp-agent` 剧本需补齐；旅程断言从 claude 方言改为 ACP 方言，失败时先对号再判缺陷。
- **命名迁移的账本兼容** → 读时兼容旧 `protocol = "native"`，历史行不回写。
- **删除 pi 的外部性** → 操作员若已配置 `[acp.agents.pi]` 或 store 行，启动须给 typed 拒绝而非静默忽略（agent-driver delta 已钉「退休 driver 标签 fails fast」）。

## Migration Plan

1. 机械搬迁：`crates/` 归一 + `drafts/` 停放 + 删 pi（独立 commit，可单独回滚）。
2. `sebas-llm` 抽离（wire 合并，行为不变）。
3. 新内核 + 单测（fake client 驱动，零网络）。
4. 词表搬 `sebas-domain` + `sebas-acp` 收敛。
5. `SebasBackend` 接线 + 命名迁移 + 内置槽位改 `sebas`。
6. spec 同步（`acp-driver` Purpose 改写为通用 ACP 驱动；`pi-agent` / `claude-env-cover` / `agent-bench` 整份挪入 `openspec/drafts/specs/` 并建索引）+ AGENTS.md crate 表 / 沙箱菜谱 / `config.toml.example`。
7. 套件改造 + 全量验收。

回滚：每一步独立可回滚；停放件与草稿规格是恢复入口（`drafts/claude-bridge/`、`drafts/sebas-agent-v1/`、`openspec/drafts/specs/{pi-agent,claude-env-cover,agent-bench}`——这三份现在是 `openspec/specs/` 下的活规格，由本 change 挪入；`acp-driver` 不挪）。

## Open Questions

- 内核是否暴露 pi 的 `steer` / `follow_up` 队列：工作台已有「排队提交在会话可见」的产品面语义，内核级队列可能重复。默认不实现，需要时再评估（不影响本 change 的 spec 与任务）。
- `agent-bench`（评测面）何时从草稿恢复：本期不进产品，恢复时另立 change。
