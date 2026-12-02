# lean-workbench-phase1 — 实现日志

> 操作者用记录，不属于 OpenSpec 工件（不参与 `openspec validate`）。仅追加。

## 1.1 基线（leg 1）

- 工作区：`/data/workbench/repos-ai/sebas-lean`（worktree，分支 `feat/lean`）
- 基线提交：`c670f653d073f00313f9d34ccac540541a64dc55`（`Merge branch 'fix/task-center-gaps'`）
- 命令：`cargo check --workspace`
- 结果：通过（exit 0），`Finished dev profile [optimized] target(s) in 58.06s`
- 未处理告警（与本次减去工作无关，保持原样）：
  - `warning: unused dependency tokio-stream`（`sebas-webui/Cargo.toml:35`）
- 归档前规格校验基线：`openspec validate --all --strict` → `81 passed, 0 failed (81 items)`

## 1.2 归档旧变更（按 created 升序）

| # | 变更 | created | 结果 | 归档目录 |
|---|------|---------|------|----------|
| 1 | add-tag-release-pipeline | 2026-09-16 | 已归档 | `2026-12-02-add-tag-release-pipeline` |
| 2 | close-acceptance-blind-spots | 2026-09-21 | 已归档 | `2026-12-02-close-acceptance-blind-spots` |
| 3 | fix-parallel-approval-routing | 2026-09-30 | 已归档 | `2026-12-02-fix-parallel-approval-routing` |
| 4 | fix-webui-qa-round3 | 2026-09-30 | 已归档 | `2026-12-02-fix-webui-qa-round3` |
| 5 | gate-agent-directory-writes | 2026-09-30 | 已归档 | `2026-12-02-gate-agent-directory-writes` |
| 6 | webui-i18n-sweep | 2026-09-30 | 已归档 | `2026-12-02-webui-i18n-sweep` |
| 7 | add-webui-round7-gaps | 2026-10-01 | 已归档 | `2026-12-02-add-webui-round7-gaps` |
| 8 | fix-webui-qa-round6 | 2026-10-01 | 已归档（修场景） | `2026-12-02-fix-webui-qa-round6` |
| 9 | fix-webui-qa-round7 | 2026-10-01 | 已归档 | `2026-12-02-fix-webui-qa-round7` |
| 10 | fix-webui-qa-round8 | 2026-10-02 | 已归档 | `2026-12-02-fix-webui-qa-round8` |
| 11 | fix-webui-qa-round10 | 2026-10-03 | 已归档（修场景） | `2026-12-02-fix-webui-qa-round10` |
| 12 | fix-webui-qa-round9 | 2026-10-03 | 已归档 | `2026-12-02-fix-webui-qa-round9` |
| 13 | fix-webui-qa-round11 | 2026-10-04 | 已归档（修场景） | `2026-12-02-fix-webui-qa-round11` |
| 14 | fix-webui-qa-round12 | 2026-10-04 | 已归档 | `2026-12-02-fix-webui-qa-round12` |
| 15 | fix-webui-qa-round13 | 2026-10-04 | 已归档（修场景） | `2026-12-02-fix-webui-qa-round13` |
| 16 | fix-webui-qa-round14 | 2026-10-05 | 已归档（修场景） | `2026-12-02-fix-webui-qa-round14` |
| 17 | add-local-usage-statistics | 2026-10-08 | 已归档（修场景） | `2026-12-02-add-local-usage-statistics` |
| 18 | add-agent-auto-install | 2026-10-09 | 已归档 | `2026-12-02-add-agent-auto-install` |
| 19 | add-pi-driver | 2026-10-09 | 已归档 | `2026-12-02-add-pi-driver` |
| 20 | fold-tool-calls-into-process-tree | 2026-10-09 | 已归档（修场景） | `2026-12-02-fold-tool-calls-into-process-tree` |
| 21 | add-pi-install-recipe | 2026-10-10 | 已归档 | `2026-12-02-add-pi-install-recipe` |
| 22 | add-claude-model-slots | 2026-10-12 | **阻塞** | — |
| 23 | make-pi-the-builtin-agent | 2026-10-12 | 已归档（修场景） | `2026-12-02-make-pi-the-builtin-agent` |
| 24 | make-pi-ride-sebas-provider | 2026-10-13 | **阻塞** | — |
| 25 | redesign-webui-with-react-antd | 2026-11-06 | 已归档 | `2026-12-02-redesign-webui-with-react-antd` |
| 26 | agent-task-center | 2026-11-24 | 已归档 | `2026-12-02-agent-task-center` |

统计：**24 已归档 / 2 阻塞**。

### 1.2.1 为通过归档而补写的场景（change + 场景 + 原因）

归档时前序 change 已向主规格合入场景，后序 change 的 MODIFIED 块整体替换需求，必须补回这些头部，否则 archive 拒绝。补写内容为该 change 自身的有效实现文本；未改动的通用场景沿用主规格原文。

- fix-webui-qa-round6 / agent-workbench「Workbench renders the focused session as a conversation」：补 `text never wears a process chip`、`thinking fold is titled and distinguishable`（round3 已引入，round6 的替换块遗漏）。
- fold-tool-calls-into-process-tree / agent-workbench 同需求：补 `text never wears a process chip`、`thinking fold is titled and distinguishable`（round3 引入）、`thinking 折叠组展开显示实际内容`（round6 引入）。
- fix-webui-qa-round10 / acp-model-selection「Model change via session/set_config_option」：补 `拒绝后回合不留挂起`、`无虚假操作者中断条目`（round7 引入）。
- fix-webui-qa-round11 / usage-statistics「WebUI usage view」：补 `summary cards follow the selected window`、`controls stay inside the container`（round3 引入）。
- fix-webui-qa-round13 / usage-statistics「WebUI usage view」：补上述两条（round3）+ `rightmost axis label fully visible`（round11 引入）。
- fix-webui-qa-round14 / webui-user-management「RBAC 角色与权限执法」：补 `viewer 不能写 agent 目录`、`member 不能写 agent 目录`、`admin 可写 agent 目录`、`无权限入口在 UI 隐藏`（gate-agent-directory-writes 引入）。
- add-local-usage-statistics / usage-statistics「WebUI usage view」：补 `summary cards follow the selected window`、`controls stay inside the container`（round3）、`rightmost axis label fully visible`（round11）、`相邻刻度不重复`、`纯 ACP 流量窗口呈现无数据空态`（round13）。
- make-pi-the-builtin-agent / agent-workbench「Execution-body availability is stated, not discovered」：补 `native cause names the core env condition`（round13 引入）；/ pi-agent「credentials are pi-managed」：补 `inherited env reaches pi`（add-pi-driver 引入）。
- add-claude-model-slots / agent-settings「Agents are managed from the Settings modal」：补 `create a pi agent from the form`（add-pi-driver 引入）。该 change 随后仍因 ADDED 冲突阻塞（见下）。

### 1.2.2 阻塞的变更（未归档，未强推）

1. **add-claude-model-slots** — `openspec archive add-claude-model-slots --yes`：
   ```
   claude-env-cover ADDED failed for header "### Requirement: Override beats inherited values" - already exists
   Aborted. No files were changed.
   ```
   原因：该需求已由更早的归档 change `2026-09-10-acp-claude-model-env-cover` 合入主规格，本 change 仍以 ADDED 声明，属重复声明（非场景遗漏）。`openspec validate` 不报此错，仅 archive 拒绝。
   建议处置：把该 ADDED 块改为 MODIFIED（正文与主规格一致），或在确认主规格已完整表达后删除该重复 ADDED 块，再重新归档。

2. **make-pi-ride-sebas-provider** — `openspec archive make-pi-ride-sebas-provider --yes`：
   ```
   pi-agent MODIFIED failed for header "### Requirement: pi is fed by sebas via a bridge file in sebas's own directory" - not found
   Aborted. No files were changed.
   ```
   原因：该需求从未进入主规格 `pi-agent`；同日创建的 `make-pi-the-builtin-agent` 采用「sebas 注入 provider env 给 pi」的设计并改写了 `credentials are pi-managed`，与「bridge 文件」设计相冲突，本 change 被取代（改名/无迁移路径）。属非场景遗漏，未强推。
   建议处置：操作者裁决两个设计取哪一个；若取 env 注入，本 change 可整体作废；若要保留 bridge 设计，需先以 ADDED 引入该需求。

### 1.2.3 未完成任务清单（按 change，供操作者判断）

- add-tag-release-pipeline（13/14）：
  - `5.3` 验收 GitHub Release（draft 未 publish，匿名 API/下载不可见；待 publish 后补 sha256sum -c 与完整四件下载核验）
- close-acceptance-blind-spots（26/27）：
  - `8.3` 僵尸 spawning 顺带核对（operator 实例下次重启后核对，不碰实例）
- fix-webui-qa-round3（13/14）：
  - `3.1` 全量 `cargo test` + 前端单测 + 既有 Playwright 套件不回归
- webui-i18n-sweep（7/8）：
  - `3.3` 全量回归：前端单测 + 既有 Playwright 套件（英文文案选择器逐条核对）
- add-webui-round7-gaps（9/10）：
  - `4.2` `invoke testsuite-e2e` + 相关浏览器旅程绿；`openspec validate add-webui-round7-gaps` 通过
- fix-webui-qa-round7（12/13）：
  - `5.2` `invoke testsuite-e2e` + 相关浏览器旅程绿；`openspec validate fix-webui-qa-round7` 通过
- fix-webui-qa-round8（25/26）：
  - `9.2` 按第八轮 QA 同款沙箱（`TESTSUITE_NATIVE=1`）逐条浏览器复测
- redesign-webui-with-react-antd（26/29）：
  - `4.4` 会话内统一待办、独立并行审批与排队操作；ACP 与 native 审批旅程分别通过
  - `4.5` WS 重连、去重/乱序、游标恢复、空回合、错误与子进程死亡呈现；断线恢复及 ACP/native 流式旅程通过
  - `5.5` 隔离沙箱执行 `pnpm test`、`tsc --noEmit`、`pnpm build`、`cargo build`、`invoke testsuite-webui` 与 SPA fallback 验证

## 1.3 本 change 重新校验

- `openspec validate lean-workbench-phase1 --strict` 起初报 4 处「omits scenario(s)」，按「一期真相（单进程、无 router/watchdog/nodes/login/feishu）」补写场景头部：
  - agent-skills「Webui is a viewing and removal window, not an editor」：补 `viewer cannot delete a skill`、`member cannot delete a skill`、`viewer sees no sync affordance`、`viewer cannot trigger projection`（正文改写为「本阶段无登录与角色」）。
  - agent-workbench「Execution-body availability is stated, not discovered」：补 `native cause names the core env condition`（正文改写为「可用性源自 pi 二进制在场，不涉及 provider 凭据/env」）。
  - usage-statistics「Core usage proxy endpoint」：补 `source=local aggregates without the router`、`source=all merges both sources with per-source subtotals`、`source=all tolerates router absence`（正文改写为「本阶段无 source 参数、无第二数据源」）。
  - usage-statistics「WebUI usage view」：补 `source selector switches the aggregation`、`partial data notice under source=all`（改写为「无来源切换/无局部数据警示」）、`summary cards follow the selected window`、`controls stay inside the container`、`rightmost axis label fully visible`、`相邻刻度不重复`、`纯 ACP 流量窗口呈现无数据空态`（改写为「本地账本含 ACP 回合，故有数据」）。
  - webui-ws-rpc「鉴权与连接姿态不变」：补 `登录前无重试噪音`（改写为「本阶段无鉴权，无 401 重试噪音」）。
- 结果：`Change 'lean-workbench-phase1' is valid`（exit 0）。

## 1.4 二期规格移入草稿

- 19 个能力目录整体 `git mv` 至 `openspec/drafts/specs/<cap>/spec.md`（全部为 tracked 文件）：
  auth-cli、deployment、execution-node、feishu-bridge、feishu-cards、feishu-option、feishu-reactions、im-service、node-session-channel、replay-debug、router-admin-api、router-auth-rate-limit、router-core、router-metrics、router-model-aliases、watchdog、webui-user-management、core-session-channel、ipc-protocol-home。
- 每份顶部加一行：`> 二期草稿（moved out of the phase-one product by lean-workbench-phase1）. Not part of the current CLI validation surface.`
- 新建 `openspec/drafts/README.md`：一段说明 + 19 行能力/路径索引。
- 校验：
  - `openspec/specs/` 不再包含上述 19 个目录（剩余 40 个目录）。
  - `openspec/drafts/specs/` 恰有 19 个目录，README 索引 19 行。
  - `openspec validate lean-workbench-phase1 --strict` → valid。

## 1.5 最终校验

- `openspec validate --all --strict` → `44 passed, 0 failed (44 items)`（exit 0）。
- 活动 change：`lean-workbench-phase1`（本 change）与两个阻塞项 `add-claude-model-slots`、`make-pi-ride-sebas-provider`（见 1.2.2）。

## 2.1 二期 crate 与通道看门狗删除（leg 2，任务 4.3–4.6）

- 工作区：`/data/workbench/repos-ai/sebas-lean`（worktree，分支 `feat/lean`）。
- 删除 workspace 成员与目录：`sebas-router`、`sebas-feishu`、`sebas-im`、`sebas-node`、`sebas-node-link`、`sebas-ipc`、`sebas-startup`。
- 删除根命令模块：`src/watchdog/`（含全部子模块）、`src/watchdog.rs`、`src/core_channel/`、`src/ipc.rs`、`src/startup_failure.rs`、`src/node_link/`、`src/node_link_cmd.rs`、`src/im_cmd.rs`、`src/feishu_cmd.rs`、`src/record.rs`、`src/replay.rs`、`src/router_admin.rs`、`src/router_cmd.rs`、`src/service.rs`、`src/update.rs`、`src/upgrade.rs`、`src/ws_loop.rs`、`src/webui_cmd.rs`（其中 `init_tracing_for_im` 唯一使用者已删除）。`src/upgrade.rs` 的 About 构建信息下沉为新 `src/build_info.rs`（`BUILD_TIME`/`GIT_BRANCH`/`GIT_HASH`）。
- `Cargo.toml`：members 收缩为保留的 11 个 crate；移除 `sebas-im`、`sebas-ipc`、`sebas-feishu`、`sebas-router`、`sebas-startup`、`sebas-node-link`、`openlark`、`cc-agent-sdk`、`getrandom` 与 dev-dep `sebas-node`；保留 `[patch.crates-io] cc-agent-sdk`。
- `src/run.rs` 收敛为单进程装配：读配置 → tracing → 状态库（settings.db + projects.db）→ provider/card 配置 → `SessionManager` + `DispatchHandle` + `DispatchNativeBridge` → 本地用量账本（`usage_local.db`）→ 出站泵（无 IM 呈现）→ `sebas_webui::run` → SIGINT/SIGTERM → `mgr.kill_all()`。没有通道服务、readiness 管道、supervisor、service-state 文件、节点注册表、secret 文件与 latch。启动失败 = stderr 一行 + 非零退出（无 75、无 `startup-failure:` 摘要）。
- 配置：`[router]`、`[watchdog.*]`、`[feishu]`、`[node_link]`、`[service.core] channel_path/secret_file`、`[service.webui] auth` 从 typed 结构删除；`Config.card` 改用 `sebas_dispatch::CardConfig`。`retired_config_keys()` 的一次性警告保留，旧配置照常解析。新增 `tests/config_env_test.rs` 子进程探针证明：退休段可解析、警告恰好一条、保留键照常生效；`SEBAS_LOG_LEVEL` 覆盖 TOML、空值不覆盖。
- `tests/legacy_home_untouched_test.rs`（任务 4.6）：预置合法 SQLite `usage.db`/`auth.db`、`services.json`、`nodes.json`、`core.secret`、真实 `run/core.sock`；启动 `sebas` → `/health` → `POST /api/projects` → SIGTERM；断言所有预置文件逐字节不变、旧 socket inode/类型不变、`run/` 无新增、三个二期状态文件未被重建。非 unix 整文件跳过。
- 删除的测试/示例（引用已删 crate 或旧子命令）：`tests/ipc_protocol_contract_test.rs`、`ipc_protocol_home_test.rs`、`node_link_e2e_test.rs`、`record_test.rs`、`replay_test.rs`、`state_channel_contract_test.rs`、`state_subscription_test.rs`、`testsuite_e2e_test.rs`、`upgrade_dev_test.rs`、`examples/form_smoke.rs`；`domain_layer_integration_test.rs` 删除 core-channel 帧级用例，`persistence_runtime_test.rs` 删除 user_store/共享配方用例，`domain_leaf_discipline_test.rs` 角色集收缩为保留 crate。
- 验证（全部通过）：
  - `cargo check --workspace --all-targets` → exit 0，零 warning。
  - `cargo clippy --workspace --all-targets -- -D warnings` → exit 0（顺带修掉 `src/cli.rs` 两处 doc/初始化 lint）。
  - `cargo test --workspace --no-fail-fast` → exit 0，119 个 target 全绿；`legacy_home_untouched` 1 passed。观察到的两次时序 flake（均单独重跑通过，与本 change 无关）：`full_e2e_test::slow_stream_exposes_full_fsm_via_debounced_pump`、`sebas-webui` lib 的 `archive::tests::cleanup_expired_removes_old_entries`（后者失败后其 ENV_LOCK 污染同文件用例，属级联）。
  - `git grep -n "sebas_router\|sebas_feishu\|sebas_im\|sebas_node\|sebas_ipc\|sebas_startup" -- Cargo.toml src sebas-*/src tests`：仅剩文档注释（`sebas-acp` 2 处、`sebas-channels` 1 处、`sebas-dispatch` 1 处、`sebas-domain` 2 处、`src/session_boot.rs` 1 处）与 `tests/support/mod.rs` 的 `sebas_node_bin`/`spawn_node` 遗留 harness（按 leg 分工不改 `tests/support`，交 5.1）。
  - `cargo tree -p sebas-webui | grep -E "sebas-(router|ipc|startup|node|feishu|im)"` → 空。
  - 沙箱冒烟：单 `sebas` 进程、`/health` 200、SIGTERM exit 0、`run/` 目录不存在；home 内只新增 `settings.db`/`projects.db`/`usage_local.db`（及 WAL），未生成 `services.json`/`nodes.json`/`core.secret`/`usage.db`。
- 偏差与交 leg 3：
  - 任务 4.4 的 dispatch 侧「channel card modules」未删除：`sebas-dispatch` 的 `cards.rs`/`cards_ui.rs`/`card_events.rs`/`card_state.rs` 仍被 `engine/inbound.rs`、出站 `Out` 变体引用，D7 要求事件模型不重构、仅保持不可达；已删除的是根侧 `ws_loop.rs`/`record.rs`/`replay.rs` 与 `SEBAS_TEST_SPAWN_SESSION` 钩子（随 `ws_loop` 消失）。`sebas-webui` golden wire 夹具未改动。
  - `tests/support/mod.rs` 仍保留 router/core/webui 双进程与 node harness（`spawn_core`/`spawn_router`/`spawn_node`/`enable_node_link`），`tests/testsuite_acceptance_test.rs` 的 `remote_node_*` 旅程为 `#[ignore]`；5.1/5.2/5.3 需按单进程重写并在 git 历史中取回本 leg 删除的 phase-1 断言。**leg 3 已收口**：`tests/support/mod.rs` 现在只拉一个 `sebas` 并等 `/health`，双进程/secret/node 助手已删除；acceptance/e2e 的 phase-1 旅程按单进程重写（phase-2 旅程整组删除），`remote_node_*` 不再存在。详见「5.1–5.6」小节。
  - `UsageQueryOutcome::RouterError` 公开变体保留但不再构造；历史 `source=all/router` 词表塌缩为本地账本（无 router 不可达态）。

## 3.4 前端设置面精简（leg 1）

- 工作区：`/data/workbench/repos-ai/sebas-lean`（worktree，分支 `feat/lean`）。
- `src/react/pages/SettingsPage.tsx`：删除 `services`（服务）、`users`（用户）、`aliases`（别名）三个分区及其面板组件、状态、事件处理、弹窗与角色谓词（`ServicesPanel`/`UsersPanel`/`AliasesPanel`，含强制停止服务弹窗、用户新建/重置密码/删除弹窗）；服务重启/停用/启用与用户重置密码等动作随面板一并消失。保留 `general` / `appearance` / `models` / `agents` / `skills` / `env` / `about`。
- `src/api/client.ts`：删除退休路由的调用函数与载体类型——`/api/auth/*`（`authMe`/`authLogin`/`authSetup`/`authLogout`、`AuthInfo`、登录跳转用的 `setUnauthorizedHandler`/`isAuthExempt`）、`/api/users*`（`usersList`/`usersCreate`/`usersSetPassword`/`usersSetRole`/`usersSetEnabled`/`usersDelete`、`UserRecord`）、`/api/admin/*`（`adminStatus`/`adminEvents`/`adminServices`/`adminEventsSafe`/`adminServicesSafe`/`adminUpdate`/`adminUpdateDryRun`/`adminUpdateDev`/`adminRollback`/`enableService`/`disableService`/`restartService`、`AdminStatus`/`AdminEvent`/`AdminService`/`AdminMutationResult`）、`/api/nodes`（`nodes`、`NodeInfo`/`NodesResponse`）、`/api/model-aliases*`（`aliasCreate`/`aliasUpdate`/`aliasDelete`）；通知豁免名单同步移除对应 path。`/api/providers` 读面的 `model_aliases` 段与 `ModelAliasEntry` **保留**——composer 模型选择面（`src/api/model-catalog.ts`）仍在消费，不属退休路由类型。
- `src/views/role-visibility.ts`：删除仅供已删分区使用的 `canManageUsers` / `canControlServices` 及测试行；`canManageAgents` / `canManageProviders` / `canManageSkills` / `canCreateSessions` 不动。Shell / WorkbenchHome / tasks 的 role 传参链路未改（out of scope）。
- 测试：`SettingsPage.test.tsx` 删除 ServicesPanel/UsersPanel 两组用例并更新分区清单断言；`client.test.ts` 删除 5 条 `disableService`(/api/admin) 用例；`role-visibility.test.ts` 收缩为保留谓词的逐格钉死。
- **与任务 3.4 文案的偏差**：任务列出的保留分区为 `Generic → Appearance → Models → Agents → Env Vars · About`，实现额外保留 **Skills**——`skills` 属一期能力（`/api/skills*` 仍在路由面），不是二期删除对象，故按同口径保留并纳入验收。
- 验证（在 `sebas-webui/frontend`）：
  - `pnpm test` → 49 个文件 / 418 个用例全绿。
  - `pnpm build` → vite build 成功（dist 产出，仅有既有的 chunk >500 kB 提示）。
  - `pnpm run typecheck:react` → 仅 3 条既有无关错误（`src/react/app/touch-targets.test.ts` 缺 `node:fs`/`node:path`/`node:url` 类型声明），已用 `git stash` 在 HEAD 复现同样的 3 条，与本任务无关。

## 5.7 二期跟进清单（交操作员裁决）

本期删除的子系统在 `bd` 里仍有未关闭事项；它们不阻塞一期，但需要随二期恢复时一并处理。以下为 `bd list --status open` 中触及 router / watchdog / node / auth / feishu 的条目（2026-12-02 快照）：

**router / 网关**
- `sebas-lva` [epic] Provider Router (gateway)：Anthropic/OpenAI 双协议面按模型名路由
- `sebas-1t4u` usage local 源错误被归类为 RouterUnreachable 误导（词汇已随 router 删除塌缩，恢复 router 时需重新定义）
- `sebas-iho` / `sebas-d4a` `ROUTER_SUBCOMMAND` 死常量与 Spawner argv 字面量
- `sebas-380n` 3 个 router 测试模板仍写已退休 `provider_overlay` 键
- `sebas-vm9p` `sebas-router rate_limit_test` 直连真实上游导致 5s 超时假失败
- `sebas-93ye` router 测试硬编码共享 `/tmp` SQLite 路径的并行锁冲突
- `sebas-cgix` router 独立进程的 channel secret 发现只认 env

**watchdog / 服务生命周期**
- `sebas-0mb` webui 默认启动、core(飞书)/gateway 默认停用，改由 WebUI 服务页控制（服务页已随一期删除，恢复时按新拓扑重做）
- `sebas-3gh` `enable-core-by-default` 规格同步未入库（feishu-option/watchdog/webui 三文件）

**远程节点**
- `sebas-bm42` `testsuite-e2e` 隐含前提 `sebas-node` 二进制未构建（一期已删除该二进制与相关旅程，此条应随二期重建旅程时关闭或重写）
- `sebas-l8gf` 节点侧 claude 不吃 `[acp.*]` models 覆盖
- `sebas-5x1` / `sebas-c2v` / `sebas-ilf` / `sebas-isf` / `sebas-jdu` / `sebas-wmq` 远程执行节点的落点表、多主控、原生内核承载、跨节点等价、升级编排、配对 UX（均为 add-remote-execution-node 遗留）

**多用户 / 鉴权**
- 一期删除 `auth-cli`、`webui-user-management`、`router-auth-rate-limit` 规格与全部代码；`openspec/drafts/specs/` 保留原文。相关 open issue 在本次快照中无独立条目（RBAC 闭环问题已随 `qa-round14-rbac` 用例删除）；恢复时先重建规格再立项。

**飞书 / IM**
- `sebas-033` 真实飞书端到端复测（权限/帮助/provider 卡按钮）
- `sebas-vw5.4` 动态 smoke test（真实飞书）
- `sebas-rw9w` / `sebas-2fx` permission 卡快照键序与元素顺序不稳定
- `sebas-ypni` 帮助卡 tab/命令按钮无功能却带按钮
- `sebas-0ht` / `sebas-7do` / `sebas-h0t` feishu-transport broker 化
- `sebas-hp9` 第二个通道适配器（mock/terminal）可插拔性验证

**设计遗留问题（需在后续 change 里裁决）**
- `.ansible/roles/sebas`：部署 role 仍调用已退休的 `sebas service --install/--uninstall`（现为隐藏拒绝桩），在单进程产品上不可用。二选一：改写为直接落 systemd unit（README 已给单进程 unit 样例），或随二期部署编排一起移出。
- router 旁路代码：`sebas-acp::ProviderResolution::Router` 变体与 `NativeAgentBackend` 的 `SEBAS_AGENT_ROUTER_URL` 分支仍在编译面（后者仅在显式注入 env 时可达，产品路径不会设置）。建议后续 change 删除，连带清理 `sebas-agent` 的 `AnthropicMessagesClient::router` 与 usage 面板的 `source=all/router` 口径（router 退场后只剩 local）。
- `reachability`：单进程下 `/api/summary.reachability.ok` 恒为 true（i.e. 进程存活即可达），当前保留是给 composer 门控与前端降级用的既有契约（任务 3.3 的验收要求）。后续可评估整体删除该字段与前端门控，需改 `webui` / `agent-workbench` / `session-lifecycle` 三份规格。
- `sebas-webui/src/sse.rs`：一期后已无 IM 消费方，但仍被编译；是删除还是保留给未来的推送面，留给后续 change 决定（若删除需同步 `webui-ws-rpc` 的传输表述）。

**其余一期外但仍 open 的邻近条目**（不属二期子系统，随各自 change 处理）：`sebas-i44y` WebUI 默认 provider/model 入口、`sebas-avph` AGENTS.md 沙箱菜谱过时键、`sebas-laz2` skills 断言硬编码 agent 清单、`sebas-a4t8` / `sebas-bnig` / `sebas-il7s` 浏览器套件既有 flaky。

## 5.1–5.6 测试装配、全量门禁与豁免（leg 3）

### 5.1–5.5 完成情况

- **5.1** `tests/support` 重写为单进程装配（起一个 `sebas`、轮询 `/health`），router/watchdog/standalone-webui/secret 助手删除；`sigterm_cleanup` 改为经 API 建会话并通过。
- **5.2** 七个 debug-router 相关文件改指 `sebas fake-provider`，`--debug` 启动旗标删除；进程级 e2e 78 例全绿且无 router 进程。
- **5.3** 二期旅程（detached 拓扑、错密钥拒绝、看门狗重启、节点模式、登录）从 e2e / acceptance / 浏览器套件删除；`TESTSUITE_AUTH`、`detached.ts` 及其助手移除；`tests/acceptance/COVERAGE.md` 同步。
- **5.4** `tasks.py`、`qa/run.py`、`qa/env/compose.yaml`、`Dockerfile`、CI workflow、`config/config.toml.example` 统一为单进程形态（`sebas -c … --host … --port …`），router/node/auth 构建步骤移除；`invoke testsuite-webui-sandbox` 起停干净（9879，登录免）。
- **5.5** `AGENTS.md`（沙箱菜谱、crate 表、移出说明）、README 特性表、`config.toml.example` 更新，并加二期草稿索引指针。菜谱实跑一次（2026-12-02，临时目录，已删）：
  - `target/debug/sebas -c config.toml`（bare，无子命令；bind 走 `[service.webui] host/port`）
  - `/health` → `ok`；`/api/summary.reachability.ok = true`
  - `POST /api/projects` 注册沙箱内项目 → `POST /api/sessions`（`agent = "claude"`，指向 `target/debug/fake-claude`）→ 回合转录落 `hello world`、`status_slug = done`
  - `SIGTERM` 收尾，退出码 0；沙箱目录整体删除，操作员 `~/.sebas` 零触碰。

### 5.6 全量门禁（2026-12-02，分支 `feat/lean`）

| 门禁 | 命令 | 结果 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | **豁免**（见下） |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | 通过（exit 0） |
| Rust 测试 | `cargo test --workspace --no-fail-fast` | 1736 passed / 91 ignored / 0 failed（127 suites） |
| 前端单测 | `pnpm test`（`sebas-webui/frontend`） | 418 passed（49 files） |
| 前端构建 | `pnpm build` | 通过（仅 chunk >500 kB 提示） |
| 进程级 e2e | `invoke testsuite-e2e` | 78 passed / 0 failed |
| 验收旅程 | `invoke testsuite-acceptance` | 8 passed / 0 failed |
| 浏览器链 | `invoke testsuite-webui`（main 9899 / native 9894 / dead-core 9895 / react 9893） | 198 passed / 6 skipped / 0 failed |

**豁免与口径**

- **`cargo fmt --check`**：rustfmt 1.11.0 下基线即不干净——104 个文件、668 处差异，与 `main` 同源（本分支未新增格式问题，改动过的两个 Rust 测试文件的差异均为改动前既有行）。CI 无 fmt 门禁，故按基线豁免；不借本期做全仓格式化（会污染 diff）。
- **Playwright native 分片（6 skipped）**：内置 native 槽位已改指嵌入式 pi，场景模型 `test/*` 与审批门控在 pi 上不存在（工具直跑），三个原生 spec 文件在 `main` 上同样为红。显式文件级 `test.skip` 并保留文件作为可见占位，恢复方案跟踪于 `bd` issue **sebas-fwet**（P2）。其余 198 例全部通过。
- **`qa/run.py` 第 1/7 层**：本机 `qa-sebas:qa` 镜像为 2026-11-27 旧产物（CMD 仍是已退休的 `core --config …`），本次镜像重建被中断（网络取依赖阶段），故第 1 层（产物镜像）与第 7 层（产物冒烟）未复验。第 2–6 层即上表的同一条宿主命令，已逐条直接跑绿（`cargo test` / `pnpm test` / e2e / acceptance / Playwright），结论不受影响；镜像层待有网络窗口时重跑。

### 本 leg 的产品修复与测试修复

- **产品修复**：0 轮占位会话（`Spawning { awaiting_first_prompt: true }`，`session_id()` 为 `None`）上的切模型此前 404。新增 `StateMap::set_pending_model`（仅对占位生效，同时写 `pending_model` / `current_model` 并落库），`session_backend::set_session_model` 在非活跃会话上回退到它；单测 `pending_model_only_applies_to_placeholders` 覆盖占位接受、非占位/休眠/未知拒绝。
- **测试修复**：
  - `pi_agent_kinds_e2e_test` / `pi_native_provider_recovery_test`：两个进程级用例仍 spawn 已退休的 `sebas core`（拒绝桩），改 bare 单进程 `sebas -c …`（前者用 `--host/--port` 避开并发端口，后者走 `[service.webui] host/port` 保留键并删掉退休的 `auth` 键）。
  - `testsuite-webui`：侧栏开合补 180ms fade 沉降（`openViaSidebar` 双 rAF + `getAnimations()` 轮询，`close()` 超时 10s）；dead-core 场景补 `/api/sessions/*/message` 的 502 代理过滤（与既有 `/api/providers/*/probe` 同口径）；`tasks.py` 钉 `BEADS_ACTOR=gui-test`；`agents-slots.spec.ts` 给 native/PI 行注册哑上游以保证可达；`react-task-center.spec.ts` 从 `page.b.url()` 取看板 origin，去掉硬编码 5290。

## 5.8–5.9 归档与交接

- `openspec validate --all --strict`：归档前 45/45，归档后 45/45。
- 归档时修正一处 delta 头部：`agent-driver` 的 MODIFIED 标题仍写「two implementations」，主规格已因 make-pi-the-builtin-agent 改为「three implementations」；按主规格更正后 `openspec archive` 成功。
- 归档落点：`openspec/changes/archive/2026-12-02-lean-workbench-phase1/`；变更统计 `+8 ~136 -38`。
- **未合并 `main`**：`feat/embed-pi-agent-runtime` 已先落地（main 当前 `83013c4`）。本分支收尾后按「rebase 到 main → `--no-ff` 合并」执行，合并动作留给操作员下令。
