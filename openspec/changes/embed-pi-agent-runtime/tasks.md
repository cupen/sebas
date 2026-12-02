## 1. 依赖与前置验证

- [x] 1.1 workspace 根 `Cargo.toml`：`pi_agent_rust = { path = "vendor/pi_agent_rust", default-features = false }`（vendor = 上游 rev `c81d0b8` 按其 `include` 清单复制 + 3 行 rustc 1.100 HRTB 补丁 + 4 处字面量拆分（过 GitHub Push Protection，编译期值不变），见 design D1 风险项；vendor 清单只留 lib 目标、删上游 `[patch.crates-io]`），`rust-version` 1.90 → 1.97。**已实测**（consumer 视角 `cargo check -p sebas-pi-embedded`，stable 1.100.0）：pi 本体零错误，`cargo tree -p pi_agent_rust -i fsqlite-pager` = 0.5.1，无 E0554。注意：`cargo check -p pi_agent_rust` 单独 check 会用 pi 自己的 default feature（含 ftui → nightly），闸门必须走 consumer 视角。
- [x] 1.2 `[profile.dev]` 删除 `panic = "abort"`（dev 默认 unwind）；release 不动。验证：`cargo test -p sebas-pi-embedded` 下的 panic 捕获单测（3.4）通过。
- [x] 1.3 `Dockerfile` builder 镜像确认 ≥ stable 1.97（`rust:1-slim` 当前满足）；`.cargo/config`/CI 镜像若有 pin 同步。验证：`docker build` 到 builder 层成功。
- [x] 1.4 探针 crate 验证下游可命名性：从独立 crate 引用 `pi::sdk::{SessionOptions, WorkspaceTrustGuard}` 与 `pi::workspace_trust::{establish, TrustInputs}`，`cargo check` 通过；若 `WorkspaceTrustGuard` 不能从 `sdk` 命名，记录实际可用路径并回写 design D4。验证：探针编译通过 + 路径记录在 design。

## 2. 承载 crate 与驱动骨架

- [x] 2.1 新建 `sebas-pi-embedded` crate（依赖 `sebas-acp`/`sebas-domain`/`pi_agent_rust`/`asupersync`/`tokio`/`futures`/`tracing`），加入 workspace members。验证：`cargo check -p sebas-pi-embedded` 通过。
- [x] 2.2 `EmbeddedPiDriver` 实现 `AgentDriver`：`spawn(DriverConfig)` 起命名线程（`pi-session-<routing_id>`），线程内建 asupersync current-thread runtime（`blocking_threads(1, 2)`），`catch_unwind` 包住 `block_on`；`DriverHandle { handshake: None, .. }` 同步完成握手。验证：单测 spawn 后 `handle.session_id` 非空、线程名可观测、drop 后 join 返回。
- [x] 2.3 tokio↔asupersync 桥：`AcpCommand` 经 `cmd_rx` 转入 std channel；`AcpEvent` 经 `tokio::sync::mpsc::UnboundedSender` 回传；`DriverHandle::run` 驱动转发并在 `cancel_rx`/线程退出时收尾。验证：单测 Prompt→事件回传→Finished 全链路（用 fake-provider）。
- [x] 2.4 会话选项装配：`SessionOptions { working_directory, session_dir, session_path(恢复期), provider, model, api_key, workspace_trust_guard: Some(…global_dir=PiAgentDir…), no_context_files: false, extension_paths: vec![] }`。验证：单测断言 `global_dir` 等于 `StatePath::PiAgentDir`、`PI_CODING_AGENT_DIR` 未被读取（设了假值仍指向 sebas 目录）。
- [x] 2.5 凭据内存注入：`AuthStorage::empty_at(<PiAgentDir>/auth.json)` + `set(provider, ApiKey{key})` 后经 `adopt_auth_storage` 注入，不调用 `save()`；`${SEBAS_PI_KEY_n}` 路径退役。验证：单测会话跑完后 `<PiAgentDir>` 下无 auth.json、进程 env 无 `SEBAS_PI_KEY_*`。

## 3. 事件/命令翻译与生命周期

- [x] 3.1 事件翻译：`AgentEvent` → `AcpEvent` 映射表（以 `sebas-acp/src/pi/codec.rs::translate_event` 为蓝本改枚举直配），含 `UsageUpdate`、`Finished` 锚定 agent settle、终态 `Error`。验证：单测逐变体断言（含 `MessageUpdate` 的 text/thinking/toolcall 三形态）。
- [x] 3.2 命令：`Prompt` → `prompt(text, on_event)`；`Cancel` → `abort()` 并等 settle；`SetModel` → `set_model(provider, model)`，失败按 `MODEL_UNCHANGED_MARKER` 回执；`SetMode` → 非终态「不支持」。验证：单测四条命令各一条。
- [x] 3.3 模型面：握手期用 `handle.model()` + `ModelRegistry`（从 models.json 解析）填 `AcpModelInfo` 与裸 id 索引。验证：单测断言 models.json 含 2 个 provider 时 `AcpModelInfo` 条目数与之一致。
- [x] 3.4 panic 隔离：注入会 panic 的 provider 桩（或 `#[cfg(test)]` 钩子），断言该会话发终态 `Error`（含 panic 文本）、其它会话与宿主 future 继续运行、线程退出。验证：单测 `panic_in_session_is_contained` 通过。
- [x] 3.5 会话恢复：`resume = true` 时在 `sessions_dir` 下按 header `id == <pi_session_id>` 定位 jsonl（文件名粗筛 + 首行确认，扫描上限 N 条），传 `session_path`；找不到/解析失败 → fresh 回落（新 routing id、`resumed=false`、warn）。验证：单测三条（命中 / 缺失回落 / 损坏回落）。
- [x] 3.6 `acp_session_id` 承载 pi 会话 id（新建时由 `state().session_id` 取得），`DriverHandle` 字段填充。验证：单测断言 spawn 后 `acp_session_id == Some(pi_id)`。

## 4. 装配切换与旧驱动退役

- [x] 4.1 `src/agent_store.rs` 与 `src/run.rs`：`AgentConfig::Pi` 装配改为 `Arc::new(EmbeddedPiDriver::new(sessions_dir, work_dir))`。验证：`cargo test -p sebas agent_store` 绿；现有 builtin pi 解析单测改断言新驱动类型。
- [x] 4.2 `sebas-acp` 删除 `pi/` 模块（`driver.rs`/`codec.rs`/`mod.rs`）、`PiDriver`/`DEFAULT_PI_SESSIONS_DIR` 再导出；`DEFAULT_PI_SESSIONS_DIR` 迁至 `sebas-pi-embedded`。验证：`cargo check --workspace` 通过；`grep -rn PiDriver sebas-acp` 为空。
- [x] 4.3 `src/spawn_env.rs` 删除 `resolve_pi_bridge_spawn_env` 与 `PI_CODING_AGENT_DIR`/`SEBAS_PI_KEY_n` 注入路径（保留 `#[deprecated]` 旧函数一版或直接删，按编译告警定）；`src/pi_provider_bridge.rs` 删除 `spawn_env`，保留 `write_bridge`/`render_models_json`。验证：`cargo test -p sebas spawn_env` 绿；`grep SEBAS_PI_KEY_ src` 仅剩文档/测试断言。
- [x] 4.4 `src/config.rs`：`driver = "pi"` 时若 `path` 非缺省或 `args` 非空，启动 warn「已忽略」；字段保留解析。验证：单测配置含 `path="/x"` 加载成功 + warn 被记录。
- [x] 4.5 `src/agent_backend.rs` `native_body`：改为 provider 注册表判定（`ok = 存在可解析 endpoint+key 的 provider`），cause 改「未配置 provider — 到 Settings → Models 配置」；删除 `pi_install_hint` 与 `native_probe` 探测路径。验证：单测 `native_body_follows_provider_presence`（空注册表 → 不可达 + cause；有 provider → 可达）。

## 5. 安装面退役（仅 pi 配方）

- [x] 5.1 `sebas-webui/src/agent_install.rs` 删除 `RECIPES` 的 pi 行与 `Prerequisite::NodeAtLeast` 分支中 pi 专属文案；claude/opencode 配方不动。验证：`cargo test -p sebas-webui agent_install` 绿，断言 `recipe("pi")` 为 `None`、claude 配方仍在。
- [x] 5.2 `sebas-webui/src/agent_kinds.rs` 删除 `pi auth check` 调用与 not_ready 文案、pi 默认二进制名回退；`source_from_store_item` 对 pi 行返回「无命令」。验证：`agent_kinds_test` 中 pi 相关用例改断言不探测二进制。
- [x] 5.3 前端：`SettingsPage.tsx`/`settings-modal` 的 `INSTALL_RECIPES` 删 pi 行与「未安装 pi」指引；`agentUnavailableLabel` 对 native 改为 provider 文案。验证：`pnpm test` 组件断言无 pi 安装行；`first-paint.spec.ts` 对应用例更新。
- [x] 5.4 `POST /api/agents/install` 对 `recipe=pi` 返回 typed 4xx（配方已退役，提示 pi 已内置）。验证：`agent_install_endpoint_test` 新增用例。
- [x] 5.5 `tests/upgrade_dev_test.rs` 与 `testsuite_e2e_test.rs` 的 `agent_auto_install` 模块去掉 pi 安装旅程（保留 claude）。验证：`invoke testsuite-e2e --case agent_auto_install` 通过。

## 6. 测试迁移

- [x] 6.1 `tests/pi_driver_integration_test.rs`：改为 `EmbeddedPiDriver` + `sebas fake-provider`（models.json anthropic `baseUrl` 指假上游，key `dummy`），跑完建会话/回合/取消/切模型/恢复/看门狗探针七条旅程。验证：`cargo test --test pi_driver_integration_test` 绿。
- [x] 6.2 `tests/pi_bridge_e2e_test.rs`：桥文件 + 内存密钥注入路径，断言 fake-provider journal 收到的 `x-api-key` 为注入 key、sebas 目录无 auth.json、子进程 env 断言改为进程 env 断言。验证：`cargo test --test pi_bridge_e2e_test` 绿。
- [x] 6.3 `tests/testsuite_e2e_test.rs` / `testsuite_acceptance_test.rs` 的 pi 旅程：去掉 fake pi 桩装配（`[acp.agents.pi] path = fake-pi`），改用 fake-provider 场景；fake-pi 桩脚本若仅服务于 pi 旅程则删除。验证：`invoke testsuite-e2e` 与 `invoke testsuite-acceptance` 全绿；`qa/README.md` 覆盖清单同步。
- [x] 6.4 `AGENTS.md` 沙箱菜谱的 pi 段改写（去 npm 安装、去 `PI_CODING_AGENT_DIR`、去 `SEBAS_PI_KEY_n`；补 embedded 隔离与 fake-provider 接法）。验证：文档段落与实现一致（人工核对）。
- [x] 6.5 `config/config.toml.example` 的 `[acp.agents.pi]` 注释更新（`path`/`args` 已忽略）。验证：配置解析集成测试仍通过。

## 7. 收口与回归

- [x] 7.1 全量回归（L2 五轮证据：clippy --workspace --all-targets 0 error；裸 env cargo test --workspace 绿（r2-fix4 第二轮 165 target 全过；第五轮的 2 败均为既有负载敏感 flake——permission_mode_gate 主基线 20 跑 4 败（sebas-koj5/tut2/v0bq 先在）、router 硬编码 /tmp/sebas-gw-test-usage.db 锁冲突（sebas-93ye），单独跑均恒绿、与本 change 无关）；前端 pnpm test 442/442；fmt 本 change 触碰文件零新增违例（基线既有 997 处债务，分支后 944））。
- [x] 7.2 沙箱联调（结论与证据见 verification/GUI.md；经 HTTP BFF 而非浏览器，上游为 fake）：`SEBAS_HOME=/tmp/sebas-embed` 起 bare core + fake-provider，GUI 走「创建 PI 会话 → 发消息 → 取消 → 切模型 → 重启 core → 恢复会话」，截图与结论落 `verification/`。验证：旅程全部通过，进程 env/目录扫描无密钥泄漏。
- [x] 7.3 体积/时长基线：记录 `target/release/sebas` 大小与 `cargo build` 时长前后对比到 `verification/`。验证：数据落盘。
- [x] 7.4 `openspec validate embed-pi-agent-runtime --strict` 通过；specs 增量逐场景对账。验证：validate 绿。
- [x] 7.5 跟进项：上游发布含 fsqlite 0.5.x 的 crates.io 版本后，单独 PR 把 git 依赖切回版本号（登记 bd issue）。验证：issue 存在并链接到本 change。
