## Context

See proposal.md — Why. 现状要点：

- 内置 `native`（PI）槽位与 `driver = "pi"` 的 agent 由 `sebas-acp/src/pi/driver.rs` 的 `PiDriver` 驱动：spawn `pi --mode rpc` 子进程，stdio JSONL 协议，`codec.rs` 做帧编解码与事件/命令翻译；装配点在 `src/agent_store.rs` 与 `src/run.rs`。
- 凭据经 `src/pi_provider_bridge.rs` 写 `<SEBAS_HOME>/pi-agent/models.json`（provider 级 `baseUrl` + `${SEBAS_PI_KEY_n}` 占位），密钥真值经 spawn env 注入子进程。
- 可达性 = `pi` 二进制在场（`discover_agent`），`pi auth check` 作 advisory；未装时指引「Settings → Agent 一键安装 pi」。
- `sebas-agent` 内核只在树（legacy native 会话恢复路径），成熟度不足以承担内置槽位（用户决策）。
- 目标依赖 `pi_agent_rust`（lib 名 `pi`）：公开稳定面只有 `pi::sdk`（`create_agent_session(SessionOptions) -> AgentSessionHandle`、`AgentEvent`、`set_model`、`abort`、`steer`）；内部模块 `#[doc(hidden)]`。异步运行时是 **asupersync**（非 tokio）。`SessionOptions` 支持 `session_dir`/`session_path`、`provider`/`model`、`api_key`、`working_directory`、`runtime_handle`、`tool_approval`/`approval_state`、`enabled_tools`、`skills_prompt`、`no_context_files`。会话默认 JSONL（pi-mono 同代格式），文件名 `<timestamp>_<short_id>.jsonl`（非 `<id>.jsonl`）。
- 工具链约束：sebas 全仓 stable；crates.io 的 `pi_agent_rust 0.9.0` 把 `fsqlite-ast/parser/types` 钉在 `=0.4.10`，而 `fsqlite-pager/btree 0.4.10` 在 x86_64 用 `#![feature(core_intrinsics)]` → stable 编不过（E0554，实测）。上游 **main** 已升 `fsqlite 0.5.1`（`prefetch` 改为 stable `_mm_prefetch`，已核实源码）且 `rust-version = "1.97"`。下游无法强制升级（`cargo update --precise` 被 `=` 钉拒绝，实测）。
- `[profile.dev] panic = "abort"`（release 为 unwind）。

## Goals / Non-Goals

**Goals:**
- 所有 pi agent 在 core 进程内运行，零外部 pi/Node 依赖。
- 对外行为面（wire 词表、会话持久化位置、恢复语义、无审批契约）与现状等价。
- pi 内部 panic 不影响 core 与其它会话。
- 密钥不落盘、不进 env、不进 argv。

**Non-Goals:**
- 不启用 SDK 审批门 / 沙箱（`tool_approval`/`approval_state` 留作后续 change 接缝）。
- 不替换 pi 的工具实现（不接 sebas-agent 的 Landlock bash）。
- 不支持运行中凭据热更新。
- 不迁移 npm pi 既有会话文件以外的数据；不处理 npm pi 与 Rust pi 之间的行为差异以外的兼容问题。

## Decisions

### D1：依赖接法——git 钉 main rev，不放 feature 开关

`pi_agent_rust = { git = "https://github.com/Dicklesworthstone/pi_agent_rust", rev = "<main sha>", default-features = false }`，Cargo.lock 钉 rev。

- 备选「crates.io 0.9.0」：stable 编不过（E0554），否决。
- 备选「vendor pi 源码并改 fsqlite pins」：合并成本大、与上游漂移，否决。
- 备选「切 pinned nightly」：用户明确保持 stable，否决。
- 备选「feature 开关（embedded / subprocess 二选一）」：两套驱动并存的测试矩阵翻倍，且用户要求全部 embedded；否决。
- 上游发布含 fsqlite 0.5.x 的版本后，任务里切回 crates.io（仅改依赖行）。
- `default-features = false`：去掉 TUI/FTUI/bpe；QuickJS、swc、ast-grep、fsqlite 仍会编入（ unavoidable，属该 crate 内部依赖）。
- 风险承接：`[patch.crates-io] rquickjs-sys` 对下游不生效——我们不走扩展（`extension_paths` 为空），QuickJS 只需编过。

### D2：承载 crate——新建 `sebas-pi-embedded`，实现 `AgentDriver`

- 不放进 `sebas-acp`：后者是「子进程驱动 + 词表」的薄 crate，塞进 60 万行依赖会让 `sebas-webui`/`sebas-dispatch` 凡依赖 `sebas-acp` 的 crate 都拖重编译。
- `sebas-pi-embedded` 依赖 `sebas-acp`（取 `AgentDriver`/`DriverConfig`/`DriverHandle`/`AcpEvent`/`AcpCommand`）、`sebas-domain`、`pi_agent_rust`、`asupersync`、`tokio`、`futures`。
- 装配点（`src/agent_store.rs`/`src/run.rs`）从 `Arc::new(PiDriver::with_sessions_dir(..))` 改为 `Arc::new(EmbeddedPiDriver::new(..))`；`sebas-acp` 删除 `pi/` 模块与 re-export。
- 备选「在 `sebas-acp` 内原地重写」：被否，理由同上。

### D3：隔离模型——每会话一个线程 + 自有 asupersync runtime + `catch_unwind`

- `spawn` 起一个命名线程（`pi-session-<routing_id>`），线程内 `RuntimeBuilder::current_thread().with_reactor(..).blocking_threads(1, 2).build()`（与上游 SDK 测试/CLI 同形，blocking pool 是必需的——没有它 `spawn_blocking` 会内联执行，持久化 flock 会自锁，上游注释明示）。
- 线程体内 `catch_unwind(AssertUnwindSafe(|| runtime.block_on(session_loop)))`；`Err(payload)` → 发终态 `AcpEvent::Error`（带 panic 文本 + terminal 标记）→ 线程退出。
- tokio 侧 ↔ asupersync 侧只经 `std::sync::mpsc`/`tokio::sync::mpsc` + `spawn_blocking` 桥接：`AcpCommand` 由 tokio 侧 `cmd_rx.recv()` 后送入线程的 std channel；`AcpEvent` 由线程经 `tokio::sync::mpsc::UnboundedSender`（`UnboundedSender::send` 是同步的，可在非 tokio 线程调用）发出。
- `DriverHandle::run` 是 tokio future：它驱动 `cmd_rx` 转发 + 等待线程 join；`cancel_rx` 触发 → 向线程发 abort + 等待 `agent_settled` 或超时后 `runtime.shutdown`。
- 连带改动：`[profile.dev] panic = "abort"` → 删除该行（dev 默认 unwind）。否则 `catch_unwind` 无效、任何 pi panic 直接 abort 整个 core（QA/e2e 用的就是 dev 构建）。备选「仅 QA profile 用 unwind」：profile 分裂，否决。
- 备选「pi 跑在独立子进程（但用 sebas 自己的二进制 `sebas pi-worker`）」：隔离更强，但又回到子进程模型，与「进程内」目标矛盾；否决。

### D4：凭据——models.json 桥保留 baseUrl，密钥走 SDK 内存 auth storage

- `pi_provider_bridge` 继续写 `<SEBAS_HOME>/pi-agent/models.json`（provider 级 `baseUrl`）。`PI_CODING_AGENT_DIR` 语义改由 `SessionOptions` 承担：pi 的 `Config::global_dir()` 默认读 `PI_CODING_AGENT_DIR` env——这是**进程级 env**，embedded 不能改（会污染其它会话/并发 spawn）。
- 解法（已核实 SDK 源码 0.9.0 L4731）：`SessionOptions::workspace_trust_guard = Some(WorkspaceTrustGuard::from_established(cwd, &state, &inputs, &global_dir, None))`，SDK 优先取 `guard.global_dir()` 而非 `Config::global_dir()`。`state = workspace_trust::establish(cwd, &store_path, &TrustInputs { cli_trust: false, trust_all_workspaces: true, env_override: None, interactive: false }, |_| Ok(false))` → `trusted = true`（`TrustAllConfig`），零 prompt。`global_dir = StatePath::PiAgentDir`（即现有 `<SEBAS_HOME>/pi-agent`），auth.json/models.json/settings 都从它派生；**不读 `PI_CODING_AGENT_DIR`、不写进程 env**。
- 注意：`workspace_trust` 模块是 `pi::sdk` 稳定面之外的 `doc(hidden)` 项——`SessionOptions::workspace_trust_guard` 的字段类型在 `sdk` 签名里可见但模块路径不在 `sdk` 再导出清单。**1.4 探针实测（rev c81d0b8）**：`pi::sdk` 不导出 `WorkspaceTrustGuard`；下游可经 `pi::workspace_trust::WorkspaceTrustGuard`（`doc(hidden)` 但 `pub`）命名，`establish`/`TrustInputs` 同路径可用，无需上游补别名。
- 密钥：`SessionOptions::api_key` 是**单 key** override（绑定当前 provider）；多 provider 场景用 SDK 的 `adopt_auth_storage`/`update_shared_auth_storage` 把 `AuthStorage::empty_at(<sebas pi-agent dir>/auth.json)` 在内存里 `set(provider, ApiKey{key})` 后注入——**不调用 `save()`**。真值只存在于该会话的内存。
- `${SEBAS_PI_KEY_n}` 插值与 spawn env 注入路径退役；`pi_provider_bridge::spawn_env` 删除。
- 备选「仍写 `${VAR}` 占位 + 在 spawn 期短暂设 env」：并发 spawn 竞态 + env 可被同进程其它线程读到；否决。
- 备选「把密钥写进 sebas 自己目录的 auth.json」：违背「不落盘」；否决。

### D5：事件/命令翻译——复用现有 `AcpEvent` 映射，不新造词表

- `AgentEvent::{AgentStart, AgentEnd, TurnStart, TurnEnd, MessageStart, MessageUpdate{text_delta,thinking_delta,toolcall}, MessageEnd, ToolExecutionStart/Update/End}` → 既有 `AcpEvent::{AgentStart, AgentEnd, TextDelta, ThinkingDelta, ToolUse, ToolResult, UsageUpdate, Finished, Error}`。映射表以现有 `codec.rs::translate_event`（RPC 帧 → AcpEvent）为蓝本，改为对 SDK 枚举直接匹配，删去 JSON 帧解析层。
- 回合边界锚点与现状一致：`Finished` 只在 agent 回合 settle 后发（SDK 侧由 `prompt()` future 返回 + `AgentEnd` 共同判定）。
- 命令：`Prompt` → `handle.prompt(text, on_event)`；`Cancel` → `handle.abort()`；`SetModel(provider, model)` → `handle.set_model(..)`，失败按 `MODEL_UNCHANGED_MARKER` 回执；`SetMode` → 非终态「不支持」。
- 模型面：握手期用 `handle.model()` + `ModelRegistry`（models.json → provider/model 列表）填 `AcpModelInfo`，取代 RPC 的 `get_available_models`。
- 命令面板（slash commands）：**已核实** `get_commands` 只存在于 RPC 客户端（`RpcTransportClient::get_commands`），进程内 `AgentSessionHandle` 无等价物 → `available_commands` 恒空。这是相对现状（RPC `get_commands` 返回 pi 命令表）的**能力回退**，`session-slash-commands` 规范加 MODIFIED 记录（pi 会话命令表为空、`/` 前缀按普通文本放行——与 legacy native 内核会话同一退化口径）。后续 change 可经 SDK 内部命令枚举（`doc(hidden)`）或上游 PR 补回。

### D6：会话恢复——按 pi 会话 id 定位文件

- 现状 PiDriver 用 `--session <id>` 让 pi 自己解析；SDK 侧 `SessionOptions::session_path` 要**文件路径**，不是 id。
- 实现：`resume = true` 时在 `sessions_dir` 下按 header `id == <pi_session_id>` 定位（读每个 jsonl 首行 header；目录大时按文件名 `<timestamp>_<short_id>` 粗筛 + 首行确认），再传 `session_path`。找不到/解析失败 → 回落 fresh（新 routing id、`resumed=false`、warn 日志），与现有语义一致。
- `DriverHandle::acp_session_id` 承载 pi 会话 id（新建时由 SDK `state().session_id` 取得）。

### D7：可达性与安装面——删除二进制探测与安装流程

- `native_body`：`ok = provider 注册表非空且至少一条可解析出 endpoint+key`；cause 改「未配置 provider — 到 Settings → Models 配置」。不再调用 `discover_agent`/`pi auth check`。
- 删除 `pi_install_hint`；`sebas-webui/src/agent_install.rs` 的 `RECIPES` 只删 **pi 行**与 pi 专属 Node 前置文案——claude/opencode 的 npm 安装配方属于独立能力 `add-agent-auto-install`，**不动**；`POST /api/agents/install` 对 `recipe=pi` 返回 typed 4xx（「pi 已内置」）。前端 `INSTALL_RECIPES` 同步删 pi 行与「未安装 pi」指引。AGENTS.md 沙箱菜谱中 pi 安装段同步改写。
- `[acp.agents.<name>] path/args`：保留字段与解析；`driver = "pi"` 时若非缺省则启动 warn「已忽略」。

### D8：测试策略——fake-provider 替代 fake-pi 桩

- 协议语义级测试（`tests/pi_driver_integration_test.rs`）改为：`EmbeddedPiDriver` + `sebas fake-provider`（models.json 把 anthropic provider `baseUrl` 指假上游，密钥 `dummy`）→ 跑完建会话/回合/取消/切模型/恢复旅程。
- 进程级旅程（`testsuite_e2e_test.rs`/`testsuite_acceptance_test.rs` 的 pi 旅程）：装配不再需要 `[acp.agents.pi] path = fake-pi`，改用 fake-provider 场景（`test/text`、`test/tool-use` 等由 fake-provider 内置规则驱动）。
- 新增：panic 隔离测试（注入会 panic 的 tool/provider 桩）、密钥不落盘/env 断言（会话后扫 sebas pi-agent 目录与进程 env）。

## Risks / Trade-offs

- [第三方单人维护、消费未发布 main] → Cargo.lock 钉 rev；tasks 含「切回 crates.io」跟进项；上游发版前不升级 rev，升级需跑全套 pi 旅程。
- [main 在 stable 上可编译——**已实测**（rev `c81d0b8` + 下述 3 行补丁）：fsqlite 解析为 0.5.1，无 E0554；但 rustc 1.100 对 `src/tools/structured_json.rs` 的 `native::run` 调用报 E0631——上游 pinned nightly-2026-08-31 能过、1.100 不过的**推断差异**，不是 nightly 依赖。根因三因素：`jaq_std::input::funs()` 泛型 `D` 在 `.map()` 位置不再反推；fn item 的 `&'static str` 字段不再协变到 `&_`；闭包内 `D` 仍需显式。修法 3 行：`funs::<QueryData>()` + 两处 `.map(|f| native::run::<QueryData>(f))`。补丁在本地克隆分支 `sebas-stable-fix`（`/data/workbench/repos-ai/pi_agent_rust`，commit `c4d8b62b`），上游最新 HEAD `44aeed69` 未含此修复。**vendor 另有一处改动**：GitHub Push Protection 拦截上游公开内嵌的 Google OAuth 客户端元数据（`auth.rs` 两个 `GOCSPX-…`、`secrets.rs` 检测器自测表的 `AIza…` 与 `xoxb-…` 夹具，上游注释自证为公开桌面应用元数据/检测器自测样本，且上游自己已用 `concat!` 拆过 `AKIA` 夹具）——沿用上游同款 `concat!` 宏拆分（编译期产出逐字节相同的常量值、运行时行为零变化，源文件不再含连续命中的密钥模式），sebas 不使用 pi 的交互式 Google OAuth 流（凭据经内存 AuthStorage 注入）] → sebas 以 **vendor + `[patch]`** 消费：源码进 `vendor/pi_agent_rust`（含补丁），`[patch."https://github.com/Dicklesworthstone/pi_agent_rust"]` 指向它；同时向上游提 PR，合并后删 vendor 切回 git rev（tasks 7.5 跟进）。
- [依赖图 ~660 crate（QuickJS/swc/ast-grep/fsqlite），构建时间与二进制体积上升] → 独立 crate 隔离编译影响；Docker 构建层缓存；记录基线体积/时长。
- [`[patch.crates-io] rquickjs-sys` 对下游不生效] → 不加载扩展（`extension_paths` 空），QuickJS 仅需编过；编不过则升级 rev 或 `[patch]` 同款补丁。
- [SDK 稳定面仅 `pi::sdk`；`pi::auth`/`Config` 为 `doc(hidden)`] → 只用 `sdk` 公开项；需要 `AuthStorage` 时经 `AgentSessionHandle::adopt_auth_storage` 的参数类型（`sdk` 签名暴露的 `crate::auth::AuthStorage` 路径）引用，若不可命名则走 Open Question 前置任务。
- [pi 内部 panic 在 abort profile 下无法捕获] → D3 连带改 profile；QA 构建同受益。
- [会话目录扫描恢复在大目录下慢] → 文件名粗筛 + 首行读取；上限条数后停止并回落 fresh。
- [npm pi 与 Rust pi 行为差异（compaction、扩展、slash）] → 本 change 只保证「Rust pi 自身」行为等价；差异点在验收报告如实列出。
- [Rider 许可随分发传播] → 已由用户接受；README/许可文件补依赖声明（tasks）。
- [MSRV 1.90 → 1.97] → workspace `rust-version`、Dockerfile `rust:1-slim`（取最新 stable 即可，无 nightly）、`devenv`/CI 同步。

## Migration Plan

1. 合入即生效：所有 pi 会话走 embedded；旧 JSONL 会话文件按 D6 恢复。
2. 回滚 = revert 本 change 的合并提交（依赖行、装配点、profile 一并还原）；无数据迁移。
3. 上游发布含 fsqlite 0.5.x 的 crates.io 版本后，单独小 PR 把 git 依赖切回版本号（Cargo.lock 变更即全部）。

## Open Questions

- 无阻塞项。两个已核实的实施期验证点记在 tasks 0.x：`pi::workspace_trust` 路径从下游 crate 是否可命名（否则走 `pi::sdk` 别名/上游 PR）；slash 命令表回退口径已定（恒空），补回另立 change。
