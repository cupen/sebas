## 0. 执行顺序（接力划分）

本 change 的任务**不按文件顺序执行**，按下表接力：

| 棒 | 任务 | 收口标志 |
|---|---|---|
| 1 | 1.1、1.2、1.6 | workspace 编译绿 |
| 2 | 2.1、2.2、3.1、3.2 | workspace 编译绿 + wire / 词表单测绿 |
| 3 | 1.4、4.1–4.6 | `cargo test -p sebas-agent` 绿（workspace 允许暂不绿，由棒 4 收口） |
| 4a | 5.1、1.5 | workspace 编译绿 + 内置槽位跑新内核（沙箱回合往返可验） |
| 4b | 1.3、5.2–5.5 | claude 桥停放 + 命名迁移 + agent 目录收敛，根 crate / webui 单测绿 |
| 5 | 6.1–6.3 | 桩剧本补齐、套件迁移后 e2e / 验收绿 |
| 6 | 7.1–7.5、8.1–8.3 | spec 校验绿 + 全量门禁绿（8.3 由 operator 手跑） |

理由：删 pi、停放 claude 桥、停放 v1 内核都会让消费侧（根 crate 的 `src/run.rs` / `src/spawn_env.rs` / `src/agent_backend.rs`、webui 的 agent 表单）失去依赖，必须与对应的接线改造同棒落地；真正机械的 `crates/` 归一单独成棒，保持后续 diff 可读。

## 1. 机械搬迁与停放

- [x] 1.1 `crates/` 归一：把仓库根的 `sebas-*` crate（11 个；`sebas-pi-embedded` 由 1.5 删除，故实际搬 10 个）`git mv` 进 `crates/`，同步 path 依赖与 workspace `members`；验证 `cargo check --workspace` 通过，且 `cargo tree -p libactor`、`cargo tree -p sebas-db` 仍不含 `sebas-*`（既有机械断言测试通过）
- [x] 1.2 停放 `xtask`（它写已删除的 `sebas-router`）到 `drafts/xtask/`：从 workspace `members` 移除并清理引用；验证 `cargo check --workspace` 通过、`git status` 显示为纯移动
- [x] 1.3 停放 claude 桥：`sebas-acp/src/claude/` 与 `vendor/cc-agent-sdk` 整包 `git mv` 到 `drafts/claude-bridge/`，并把消费侧接线拆到可编译（`src/spawn_env.rs` 的 posture 检测与 `src/run.rs` 调用点、`driver = "claude"` 的解析分支、`spawn_overrides` 的 claude 分支）；配方与表单形态的收敛留给 5.5。验证 `cargo check --workspace` 通过、`cargo tree` 不再出现 `cc-agent-sdk`
- [x] 1.4 停放旧内核：`crates/sebas-agent`（v1，含 `bench.rs`）整包 `git mv` 到 `drafts/sebas-agent-v1/` 作重写对照；验证 `drafts/sebas-agent-v1/` 不在 workspace `members` 内、`git status` 显示为纯移动
- [x] 1.5 删 pi：删 `vendor/pi_agent_rust`、`sebas-pi-embedded` 及其消费侧接线（`src/run.rs` 的 `EmbeddedPiDriver` 装配、内置 pi 槽位）、`[patch.crates-io]`、workspace `exclude` 与 MSRV/nightly pin；验证 `cargo check --workspace` 通过且 `cargo tree` 不再出现 `pi_agent_rust` / `asupersync`
- [x] 1.6 布局相关引用同步：AGENTS.md crate 表、`tasks.py`、`Dockerfile`、`config/config.toml.example` 中因搬迁而失效的**路径**（语义改写留给 7.4）；验证 `cargo test --workspace --no-run` 通过

## 2. `sebas-llm` 抽离

- [x] 2.1 建叶子 crate `crates/sebas-llm`：合并 `sebas-provider/src/anthropic_wire.rs` 与 `sebas-agent/src/llm/anthropic.rs`（`Message`/`ContentBlock`/`Usage`/`LlmRequest`/`LlmEvent`/`trait LlmClient`/`AnthropicClient`/SSE 解析/脚本化 fake）；验证新增的叶子断言测试通过（`cargo tree -p sebas-llm` 不含 `sebas-*`）且 wire 单测全绿
- [x] 2.2 `sebas-provider` 改为依赖 `sebas-llm`（目录、preset、探测、模型表、`fake-provider` 上游保留）；验证 `cargo test -p sebas-provider` 通过，且 `sebas fake-provider` 各 `test/<scenario>` 应答形状不变

## 3. 驱动词表归 `sebas-domain`

- [x] 3.1 `AcpEvent`/`AcpCommand` → `sebas-domain::driver::{DriverEvent, DriverCommand}`，`sebas-acp` 只依赖 domain 实现词表；验证 `cargo tree -p sebas-acp` 不含其它驱动 crate，且「协议类型不外泄」单测通过
- [x] 3.2 消费点改名（根 crate、webui、dispatch）并删除并行枚举；验证 `cargo check --workspace` 通过、决策词汇单一定义的单测通过

## 4. 新内核（pi 形状 + object style）

- [x] 4.1 `Agent`（有状态）+ `trait Tool` 六件套 + `trait AgentHooks` + `Arc<dyn Policy>` + `subscribe`/`prompt`/`abort`；用 `sebas-llm` 脚本化 fake 驱动；验证 `cargo test -p sebas-agent` 覆盖事件序与回合收尾
- [x] 4.2 策略门与审批：fail-closed、一次性升级重试、策略错误分离，以及四种控制面模式的映射（design D11：`ask` 全问、`edit` 放行 write/edit、`allow`/`auto` 不问，沙箱四档都在）；验证模式映射单测（ask 产审批、edit 只放行文件改写、allow/auto 零审批）
- [x] 4.3 bash 沙箱整文件移植 `policy/sandbox.rs`（不重写）并保留其单测；验证沙箱单测通过
- [x] 4.4 预算与取消：三重预算、取消安全、并发工具执行；验证 fake 驱动下的预算收尾与取消单测
- [x] 4.5 上下文管理与项目记忆注入（`AGENTS.md`/`CLAUDE.md`）；验证单测覆盖注入与裁剪
- [x] 4.6 移除网络工具面、多模态与 LSP（agent-core 的三条 REMOVED）；验证工具面只剩六件套且 `cargo test -p sebas-agent` 通过

## 5. 接线与命名迁移

- [x] 5.1 `SebasBackend` 接线：内核事件直接翻译成产品事件（不经驱动词表），多会话/转录落账/审批卡/排队仍留在根 crate；验证 webui session 相关单测与 `cargo test -p sebas` 通过
- [x] 5.2 命名迁移 `native` → `sebas`：kind slug、`execution_bodies` 键、`/api/agents` 内置条目、账本 `protocol` 值（读时兼容旧 `native`，历史行不回写）；验证 `grep -rn '"native"' src crates` 只剩兼容读路径，且账本读旧行的单测通过
- [x] 5.3 退休 driver 标签 fail-fast：`driver = "pi"` / `driver = "claude"` 在解析期 typed 拒绝并点名；验证配置解析单测
- [x] 5.4 内置槽位可达性只看 provider 注册表：空注册表 → 不可达，cause 指向 Settings → Models 且不暴露环境变量名；验证 `/api/summary` 与 agent 目录端点单测
- [x] 5.5 agent 目录与 Settings 收敛：内置 `sebas` 只读恒在、driver 形态仅 `opencode` + 自定义 ACP、安装配方仅 `opencode`、删除「配方运行时前置」机制；验证 agent-settings 相关单测与 `POST /api/agents` 行为

## 6. 套件桩迁移

- [x] 6.1 `fake-acp-agent` 补剧本：审批请求（单个与并行双请求同时待批）、`drip` 流式增量、`--slow-ms` 慢响应、拒绝 / 崩溃 / 不可达；验证每个剧本都有对应 e2e 或桩单测覆盖
- [ ] 6.2 删 `tests/bin/fake-claude.rs`，e2e / 验收 / GUI 装配改用 `fake-acp-agent` + `sebas fake-provider`；验证 `invoke testsuite-e2e`、`invoke testsuite-acceptance` 与 Playwright 套件通过
- [ ] 6.3 `invoke smoke-real` 配方同步（不再依赖真实 `claude` CLI）；验证哑凭据演练（fake-provider + fake-acp-agent）跑通配方自身逻辑

## 7. spec 同步与文档

- [x] 7.1 同步本 change 的 delta 到主 specs；验证 `openspec validate --specs` 全绿且 `openspec validate own-sebas-agent --strict` 通过
- [x] 7.2 三份规格退役：`pi-agent`、`claude-env-cover`、`agent-bench` 挪入 `openspec/drafts/specs/`（各加一行退役横幅）并写入 `openspec/drafts/README.md` 索引；验证三个目录从 `openspec/specs/` 消失、索引列出、`openspec validate --specs` 通过
- [x] 7.3 Purpose 改写（delta 无法承载 Purpose）：`acp-driver`（改为通用 ACP 驱动）、`agent-driver`（去 claude / `cc-agent-sdk` / `AcpEvent`）、`permission-flow`（去 PreToolUse hook）、`local-usage-capture`（去 native）、`provider-management`（去 spawn 期 env 翻译）、`agent-settings`（内置条目改称 `sebas`）；验证 `openspec validate --specs` 通过且六个 Purpose 段 grep 无退役词
- [x] 7.4 文档同步：AGENTS.md crate 表与沙箱菜谱（fake-claude → fake-acp-agent、删 pi 段落）、`config/config.toml.example`（去 `[acp.agents.pi]` / `claude`、种子 `opencode`、`default` 缺省）；验证示例配置可解析且启动不探测任何第三方二进制
- [x] 7.5 退役词全量清扫（7.2 复核时发现，7.1 之后做）：现行规格里仍引用已退役能力的条款 SHALL 按现行产品行为改写或退役——`cli-service`「Subcommand tree」与 `single-process-workbench`「Removed subcommands are rejected with a pointer」仍要求已不存在的 `agent-bench` 子命令；`provider-management`「Off mode resolution」、`acp-model-selection`「Model selection survives into the session lifecycle」、`acp-driver`「Provider-driven environment injection」仍引用 `claude-env-cover` 的模型 cover env / `--model` argv。缺 delta 的能力（`single-process-workbench`、`provider-management`）SHALL 在本 change 补 delta 目录并同步；另补 `shared-domain-layer`「Single canonical definition per shared domain concept」的 MODIFIED delta（消费者清单里的 `native bridge` 改为内置 `sebas` 体）；验证 `openspec validate own-sebas-agent --strict` 与 `openspec validate --specs` 全绿，且 `openspec/specs/` 下 grep 不再出现 `pi-agent`、`claude-env-cover`、`agent-bench`、`driver = "pi"`、`driver = "claude"`

## 8. 验收

- [ ] 8.1 全量门禁：`cargo test --workspace`、`invoke testsuite-e2e`、`invoke testsuite-acceptance`、前端 `pnpm test`；验证全绿（已知 flake 先对号再判缺陷）
- [x] 8.2 沙箱联调：按 AGENTS.md 沙箱菜谱起单进程工作台（非 9797 端口、`SEBAS_HOME`/`HOME` 钉进一次性目录），跑 fake-provider 回合与 ACP 桩回合；验证 `/health`、`/api/summary`、会话往返 Done，结束后清理沙箱目录
- [ ] 8.3 真实环境冒烟仍由 operator 手跑（`invoke smoke-real`），agent 不执行；验证入口在无凭据时非零退出并给出设置指引
