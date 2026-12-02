# QA 验收环境（sebas）

一键验收：`python qa/run.py`（`--keep` 保留现场、`--skip-image` 复用上次镜像快跑）。
报告落 `qa/reports/<run>/report.md`，**run.py 的退出码就是结论**，CI 可直接复用。

目标是上线级验收：本环境通过即视为可上线；命中豁免清单的基线降为「通过 · 须人工裁决」。

## 验收流程（七层，对应 skill 的三层模型）

| # | 层 | 命令（真源） | 说明 |
|---|---|---|---|
| 1 | 构建·产物镜像 | `docker build -f Dockerfile -t qa-sebas:qa .` 再 `docker build -f qa/env/Dockerfile -t qa-sebas:qa-deps .` | 前者与生产**同一构建管线**（release `sebas` + 内建前端 dist）；后者只在它之上加一层 `git`（bd init 的硬依赖）。无容器引擎时降级 `cargo build --release --locked --bin sebas` 并标注 |
| 2 | 集成·后端 | `cargo build --bin sebas --bin fake-claude` · `cargo build -p sebas-node --bin sebas-node` · `cargo test --workspace --no-fail-fast` | 与 `.github/workflows/ci.yml` 的 test job 同款 |
| 3 | 集成·前端单测 | `pnpm install --frozen-lockfile`（缺 node_modules 时）· `pnpm test` | 与 CI 的 frontend job 同款（vitest） |
| 4 | e2e·进程级旅程 | `cargo build` · `cargo test --test testsuite_e2e_test -- --ignored` | 真 `sebas` 进程 + fake-claude，场景沙箱落 `/tmp` |
| 5 | e2e·验收旅程 | `cargo test --test testsuite_acceptance_test -- --ignored` | 旅程级：看板全生命周期 + 人/agent 认领竞速 |
| 6 | e2e·GUI | `pnpm --dir tests/testsuite-webui exec playwright test --config playwright.react.config.ts` | 真实浏览器打生产入口 `/`；config 自带沙箱（9893）+ Vite（5290） |
| 7 | 产物冒烟 | `qa/env/smoke.py` | 对**已发布形态**：起镜像 → `/health` → 登录 → 注册项目 → 任务面 → 内建前端 |

构建层断路（产物都没有，后面不用跑）；环境探活两轮不健康硬停；用例级失败跑完该层再汇总。

### 环境方式

`qa/env/compose.yaml` **派生自生产定义**（`Dockerfile` + `debian:stable-slim` 运行时基座），
只换 qa 参数：命名空间 / 端口 / 卷 / `SEBAS_HOME` / 配置 / 登录引导。

生产镜像的 CMD 是 `core --config`（WebUI 由 watchdog/AppImage 拉起），容器内没有 watchdog，
因此 compose 显式 `core --webui --webui-host 0.0.0.0`；非 loopback bind 触发安全门，
所以 `auth = true` + `.env.qa` 的 `SEBAS_WEBUI_USER/PASSWORD` 首启引导 root（幂等）。

任务中心的两项外部依赖在容器里这样补齐（招牌功能必须能在产物冒烟里打到）：

- `bd`（beads ≥ 1.3.4）：`qa/env/compose.bd.yaml` 叠加层只读挂入宿主已有二进制；
  宿主没有则不加叠加层，冒烟按「bd 不可用」标注跳过（任务链路另由第 4/5/6 层覆盖）。
- `git`：`bd init` 的硬依赖（缺 git 时 `bd init` 直接报
  `failed to initialize git repository: executable file not found in $PATH`）。
  runtime 镜像（`debian:stable-slim` + ca-certificates/tzdata）没有 git——宿主部署
  天然有，容器部署没有。`qa/env/Dockerfile` 因此派生 `qa-sebas:qa-deps` = 生产镜像 +
  `git` 一个 apt 层：只补这一项外部依赖，产物本体仍是生产同管线产出的镜像（它是
  `FROM` 基座，不是重建）。
- **agent 桩**：core 启动期要求至少一个可达 agent（`default_kind` 探测链：显式
  `default` → 单 agent → `pi` → `claude`），零 agent 直接启动失败——镜像里没有真实
  agent CLI（与生产一致）。`qa/env/stub-agent.sh` 只读 bind-mount 到
  `/usr/local/bin/qa-stub-agent`（与 bd 同样处理，不烘进镜像），`config.toml.qa`
  显式登记它；本地降级路径由 run.py 复制同一份文件。桩只满足启动校验，任何 spawn
  都非零退出如实失败；产物冒烟不跑会话回合。

### 同构度声明（绿灯的分量）

- 第 1/7 层：**生产镜像本体**（同一 Dockerfile、同一 release 二进制、内建 dist）；
  冒烟跑 `qa-sebas:qa-deps` = 生产镜像 + `git`（见上），增量只有这一个 apt 层。
- 第 2/3 层：与 CI 完全同款命令。
- 第 4/5/6 层：**debug 二进制 + Vite dev 源**（既有套件的装配），不是 release 产物——
  功能覆盖面最广，但不是发布形态。发布形态由第 7 层守住，两侧合起来才算完整。
- 第 7 层不跑会话回合：runtime 镜像不带 agent CLI（与生产一致），会话链路由 4/5/6 层覆盖。

## 覆盖清单（功能 → 旅程 → 用例，持续维护）

| 能力 | 旅程 | 用例位置 | 状态 |
|---|---|---|---|
| 会话生命周期 | 建会话 → 发消息 → 收终态 → 关闭 | `testsuite_e2e_test` + `react-*.spec.ts` | ✅ |
| 内置 PI 槽位（进程内 embedded） | 建会话 → 工具环 → 终文本 / 模型面 / 模型切换 / 桥与内存凭据边界 | `testsuite_e2e_test`（`builtin_pi_agent`、`mode_and_model`、`streaming_and_transcript`）+ `testsuite_acceptance_test::builtin_pi_slot_completes_a_turn_journey` + `pi_driver_integration_test` / `pi_bridge_e2e_test` | ✅ |
| agent 工具环与审批 | tool_use / perm / 并行审批卡 | `testsuite_e2e_test` + `react-*.spec.ts` | ✅ |
| 项目注册与 workspace 边界 | 注册 / 列出 / 越界拒绝 / 深链 | `testsuite_e2e_test` + `server.rs` 单测 + GUI | ✅ |
| 任务中心看板 | 建任务 → 认领 → 开会话 → 自动进评审 → 关闭 | `testsuite_acceptance_test::task_board_lifecycle_and_claim_race_journey` + `react-task-center.spec.ts` | ✅ |
| 任务认领竞速 | 人类 HTTP vs `bd --actor` 并发 claim → 409 点名赢家 | 同上（acceptance） | ✅ |
| 任务事件实时推送 | 后端变更 → 看板亚秒刷新（WS） | `react-task-center.spec.ts` | ✅ |
| 多用户鉴权 / RBAC | 登录 / 角色 / 首启建户 | Playwright `auth` / `auth-setup` / `react-auth` / `react-setup` | ✅ |
| 产物发布形态 | 镜像启动 / health / 登录 / 注册项目 / 任务面 | `qa/env/smoke.py` | ✅ |
| 技能管理面（读） | `GET /api/skills` 扫沙箱仓 | `smoke.py` + 单测 | ⚠️ 写路径（add/remove/sync）无旅程 |
| 远端执行节点 | 节点配对 / 重连 / 远端会话 | `testsuite_e2e_test`（`remote_node`，**已知预存 flake**） | ⚠️ GUI 面未走查 |
| 用量落库 | `usage.db` 记录与查询 | 单测 + `fake-provider` 集成 | ⚠️ 无旅程级断言 |

已知缺口由 `qa/run.py` 的 `KNOWN_GAPS` 同步进报告，两处不漂移。

## 环境边界（隔离纪律）

- 一切资源进 `qa-sebas` 命名空间：容器 / 卷（`qa-sebas-home`、`qa-sebas-work`）/ 网络
  （`qa-sebas_qa-net`）都带前缀；`down -v` 全清除。
- 端口：`9890`（产物本体的 webui）。GUI 装配自带 `9893`（沙箱）与 `5290`（Vite），
  由 `playwright.react.config.ts` 的 webServer 管理，run.py 只做占用预检。
- 凭据只来自 `qa/env/.env.qa`（本地占位值）；绝不读 `.env` / `.env.production`；
  不碰操作员真实实例（端口 9797、真实 `~/.sebas`、provider 凭据）。
- 项目目录：容器内 `/work`（独立卷）；进程级/验收旅程自带 `/tmp/sebas-*` 一次性目录
  （`bd init` 会向上发现祖先 `.beads`，所以绝不在仓库 checkout 内 init）。
- `bd` 全局状态（`~/.beads`、`~/.config/bd`、`~/.dolt`）由既有套件钉进各自沙箱。

## 运行期目录与提交边界

- `qa/reports/<run>/` 归档（report.md + logs）；`qa/.run/` 工作区（框架原始输出、
  `last-run.json`），每次运行清空只留最近一次——两者**仅作本地历史，不进版本库**，
  由目录内嵌 `.gitignore` 忽略（run.py 每次自动补齐 keeper，不动仓库根 `.gitignore`）。
- 提交：`run.py` / `lib/` / `env/`（`.env.qa` 只放占位值）/ 本 README；忽略：`reports/`、`.run/`。

## 排查现场

```bash
python qa/run.py --keep          # 保留产物容器不拆
docker compose -p qa-sebas -f qa/env/compose.yaml ps
docker compose -p qa-sebas -f qa/env/compose.yaml logs -f app
docker compose -p qa-sebas -f qa/env/compose.yaml down -v     # 手动拆除（务必 -v）
```

- 产物冒烟失败：先看 `qa/reports/<run>/logs/产物冒烟.log`（每条 check 的 HTTP 状态）。
  任务面报 `beads 初始化失败: bd 命令超时` 时，先确认宿主 `bd init` 手动耗时——首次访问
  任务面会跑一次 `bd init`（`DEFAULT_TIMEOUT` 10s）；机器被构建负载压住时可能擦线，
  属环境负载而非产品缺陷，清负载后重跑即可。
- 构建上下文：`.dockerignore` 排除全部 `target*` 变体与 qa 运行期目录。曾漏排
  `target-qa/`，构建上下文 7.9GB（传输 5 分钟）；现在是 45MB 量级。
- 第 1 层卡在 `Updating crates.io index` / apt 下载停滞：受限网络里 docker daemon
  只给 build 注入 `socks5h://` 代理（cargo 不认），容器又优先解析到不可达的 IPv6。
  用 `QA_BUILD_NETWORK=host QA_BUILD_PROXY=http://127.0.0.1:<端口> python qa/run.py`
  让构建步骤走宿主网络并经 http 代理取依赖（报告记一条环境事件；产物不受影响）。
- GUI 层失败：Playwright 原始产物（trace/截图）在 `qa/.run/playwright/`，失败场景目录
  打印在 `logs/e2e·GUI.log`（`TESTSUITE_KEEP=1` 可留住）。
- **已知间歇**（实测数据在 `run.py` 的 `KNOWN_FLAKES`，报告每条都会带上）：
  - GUI 任务中心用例 1（新项目首次认领）：整套 25 例跑到第 22 例时偶发 >20s 呈现超时
    （3 轮整套 1 次；单跑 3 轮全绿）。诱因是首个任务面访问要懒初始化 `bd init` +
    `config set`，高负载下与看板首拉抢时序。
  - 进程级 e2e 的 webui 端口绑定偶发 `Address already in use`（先取空闲端口再 spawn 的
    TOCTOU，4 轮 1 次），重跑即过。
  - 两条都会翻转结论：先确认是不是它们，别直接记产品缺陷。
- 首次跑要全量构建镜像（10 分钟量级）；同源码再跑命中层缓存，几秒完成。
- 环境腐化（端口被占、镜像拉不动）属运行时问题：清理后重跑，不改产品代码。

## 工具（vendor 自 qa-test skill 单文件 `qa_tool.py`；`qa_tool.py scaffold --refresh-libs` 更新）

`qa/lib/qa_tool.py`：check / probe / port-free / wait / leftovers / report / scaffold。
`run.py` 直接 import 其中的 `wait_healthy` / `leftovers` / `render_report` / `git_baseline`，
脱离 skill 独立复跑。
