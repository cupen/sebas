## Why

内置 `native`（PI）槽位与所有 `driver = "pi"` 的 agent 目前都靠 spawn 外部 `pi --mode rpc` 子进程（Node ≥22.19，npm 安装）。sebas 自身是单二进制产品，却为内置 agent 背上了一条 Node 工具链依赖；事件/取消/模型切换也都隔着一层 stdio JSONL 往返。`pi_agent_rust`（pi-mono 的 Rust 移植，lib 名 `pi`，稳定面 `pi::sdk`）已能在进程内跑完整 pi 会话，使内置 pi 真正成为 sebas 二进制的一部分。

## What Changes

- 新增 embedded pi 执行体：经 `pi::sdk::create_agent_session` 在 core 进程内建会话/跑回合，`AgentEvent` 翻译为既有 `AcpEvent`/`AcpCommand` 词表（复用 `PiDriver` 现有翻译层的事件形状）。
- **BREAKING**：所有 `driver = "pi"` 的 agent 都走 embedded；子进程 `PiDriver` + JSONL codec 删除。`[acp.agents.<name>]` 的 `path`/`args` 键保留可解析但被忽略（启动 warn）。
- **BREAKING**：删除「一键安装 pi」与 `pi auth check` 探测；内置槽位恒在，可达性 = provider 已配置且凭据可解析。
- 凭据：`<SEBAS_HOME>/pi-agent/models.json` 桥继续提供 provider 级 `baseUrl`；密钥经 SDK 内存 auth storage 按 provider 注入——**不落盘、不改进程级 env**（取代 `${SEBAS_PI_KEY_n}` 子进程 env 插值）。
- 隔离：每个 embedded 会话跑在独立线程的自有 asupersync runtime 上，`catch_unwind` 兜底——pi 内部 panic 只让该会话终态失败，core 不退出。`[profile.dev] panic` 由 `abort` 改为 `unwind`（release 本就是 unwind）。
- 会话持久化沿用 pi 的 JSONL 格式与 `[acp.agents.<name>] sessions_dir`；恢复按 pi 会话 id 定位文件，被拒时诚实回落新会话（现有语义不变）。
- 工具/审批：**不启用** SDK 审批门，保持 pi v1「无权限系统」契约；工具用 pi 自带实现（不替换为 sebas-agent 的沙箱工具）。
- `sebas-agent` 内核**保留在树**（成熟度尚不足以承担内置槽位；legacy native 会话恢复路径不动）。

## Capabilities

### New Capabilities

- `pi-embedded-runtime`: 进程内 pi 执行体的生命周期（线程/runtime 所有权、panic 隔离、凭据注入、会话恢复、事件/命令翻译）与可达性判定。

### Modified Capabilities

- `agent-driver`: `AgentDriver` 实现清单从「Claude / 通用 ACP / 子进程 pi」改为「Claude / 通用 ACP / embedded pi」；pi 行不再 spawn 子进程，`path`/`args` 被忽略。
- `agent-workbench`: 内置槽位可达性从「pi 二进制在场」改为「provider 已配置」；安装指引移除；`driver` 仍不出现在 wire。

## Impact

- 依赖：`pi_agent_rust`（git 钉 main rev，crates.io 0.9.0 的 fsqlite 0.4.10 依赖需 nightly；上游 main 已升 fsqlite 0.5.1）+ `asupersync` runtime；workspace MSRV 1.90 → 1.97；`[profile.dev] panic = "unwind"`。许可 MIT + OpenAI/Anthropic Rider 随分发传播。
- 代码：`sebas-acp/src/pi/`（driver/codec 重写为 embedded）、新增 embedded 承载 crate（如 `sebas-pi-embedded`）、`src/agent_store.rs`/`src/run.rs` 装配点、`src/pi_provider_bridge.rs`（密钥注入路径改内存）、`src/spawn_env.rs`（`${SEBAS_PI_KEY_n}` 路径退役）、`src/agent_backend.rs`（`native_body` 判定）、`src/config.rs`（`path`/`args` 忽略 warn）。
- 前端：删除 Settings → Agents 的「安装 pi」入口与未安装指引文案；内置行徽标不变。
- 测试：`tests/pi_driver_integration_test.rs`、`tests/pi_bridge_e2e_test.rs`、`tests/testsuite_e2e_test.rs` / `testsuite_acceptance_test.rs` 的 fake pi 桩旅程改为 `sebas fake-provider` + models.json 指假上游；新增 panic 隔离与凭据不落盘断言。

## Non-goals

- 不启用 pi 工具审批门 / 沙箱（另立 change；SDK 已有 `tool_approval`/`approval_state` 接缝）。
- 不删除 `sebas-agent` crate 与 `agent-core` 规范。
- 不实现 provider 凭据运行中热更新（会话建立期语义不变）。
- 不代写 pi 的 `auth.json`，不触碰操作员 `~/.pi`。
- 不迁移 npm pi 的既有会话文件格式差异之外的任何数据。
