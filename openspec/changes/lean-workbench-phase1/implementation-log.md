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
