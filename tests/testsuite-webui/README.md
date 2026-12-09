# sebas webui browser-e2e（Playwright）

浏览器级旅程套件：真实 chromium 驱动单进程 workbench（`sebas -c <config> --host
--port`，web UI 进程内，主装配不配 auth（免登录）、无独立 router / watchdog），
被测后端是 `invoke testsuite-webui-server`（tasks.py）装配的一次性沙箱
（fake-acp-agent / fake-provider 桩；四个 agent id 保留，启动定义统一
`driver = "acp"` + `command`）。鉴权三套装配（auth / react-auth / token）见下表。
绝不触碰真实 `~/.sebas` 与端口 9797。

## 一键运行

```bash
invoke testsuite-webui                  # 构建（dist 自动重建）→ 主套件 → 清理
invoke testsuite-webui --case native    # native 场景模型装配（端口 9894）
invoke testsuite-webui --case react     # React 入口装配（端口 9893 + Vite 5290）
invoke testsuite-webui --case dead-core # 唯一进程被 SIGKILL 的降级装配（端口 9895）
invoke testsuite-webui --case first-paint  # 仅单个旅程 spec
invoke testsuite-webui --case auth       # rbac 装配（端口 9898 + Vite 5286）
invoke testsuite-webui --case react-auth # React 入口 + rbac（9892 + Vite 5289）
invoke testsuite-webui --case token      # token 模式（9891，后端直出、无 Vite）
invoke testsuite-webui-sandbox          # 人工 GUI 沙箱（端口 9879，前台）
invoke testsuite-webui-sandbox --fake   # 同上 + 进程内 fake provider（内置内核可达，无假上游进程）
```

直接跑（仓库根）：

```bash
cargo build -p sebas -p sebas-acp --bin sebas --bin fake-acp-agent
pnpm install --dir tests/testsuite-webui
pnpm --dir tests/testsuite-webui exec playwright install chromium
pnpm --dir tests/testsuite-webui exec playwright test
```

## 装配

| 装配 | 端口 | 配置 | 姿态 |
|---|---|---|---|
| 主套件 | 9899 | `playwright.config.ts` | 单进程 workbench + fake-acp-agent；Vite 5294 代理 |
| native | 9894 | `playwright.native.config.ts` | `TESTSUITE_NATIVE=1`，native 内核指向 fake-provider 上游，场景模型 `test/*` |
| React | 9893 | `playwright.react.config.ts` | 生产入口 `/`（Vite 5290），`testMatch` = `react-.*.spec.ts` |
| dead-core | 9895 | `playwright.dead-core.config.ts` | `TESTSUITE_ALLOW_CORE_DEATH=1`，用例 SIGKILL 唯一进程并断言 SPA 诚实降级 |
| auth | 9898 | `playwright.auth.config.ts` | `[service.webui] auth = "rbac"`，harness 预置 root（`sebas auth add`）；Vite 5286 |
| react-auth | 9892 | `playwright.react-auth.config.ts` | 生产入口 `/` + `auth = "rbac"`；Vite 5289 |
| token | 9891 | `playwright.token.config.ts` | `auth = "token"` + `SEBAS_WEBUI_TOKEN`；后端直出、无 Vite |
| 人工沙箱 | 9879 | `invoke testsuite-webui-sandbox` | 前台可交互的同一装配（变体见 tasks.py） |

鉴权三套装配的六个 spec 由 `playwright.config.ts` / `playwright.react.config.ts`
的 `testIgnore` 排除，默认链不收；`auth-off.spec.ts`（auth 未配 = 直达）留在默认链。

页面对象在 `tests/helpers/pages/`（React 入口以 `react.ts` 为主），只用角色 /
可访问名称 / 稳定 `data-testid`；AntD Select 的离屏 `role=option` 镜像与两字
中文按钮的访问名空格由该文件集中适配。

## 旅程与账本

树形账本，与 `tests/acceptance/COVERAGE.md` 的 `testsuite-webui-browser` 一节
同源：大功能 = spec 顶层 `test.describe`（对应 requirement），子功能 = 二层
`test.describe`，锚点格式 `<requirement>「<scenario>」`。

| 旅程域 | spec 文件 | 覆盖 |
|---|---|---|
| 首屏 / 免登录直达 | `first-paint.spec.ts`、`auth-off.spec.ts` | 首屏结构、诚实 reachability、内置 `sebas` 槽位的配置面说明、无门禁直达 |
| 会话往返与转录 | `session-roundtrip.spec.ts`、`conversation.spec.ts`、`dialog.spec.ts`、`streaming.spec.ts`、`conversation-streaming.spec.ts` | 首回合、重载恢复、多轮连续、输入守卫、流式聚合与实时增量 |
| 错误与零输出 | `errors.spec.ts`、`empty-turn-notice.spec.ts`、`error-toast.spec.ts` | refuse / crash / spawn 失败、零输出 notice、toast 寿命 |
| 审批卡片 | `permission.spec.ts`、`approval-restore.spec.ts`、`approval-reconcile.spec.ts`、`parallel-permissions.spec.ts`、`parallel-approval-routing.spec.ts` | 拒绝 / 单次允许 / 会话级允许、读模型恢复、相位对账、并行卡片独立路由 |
| 停止与提交反馈 | `stop-settle.spec.ts`、`stop-reachability.spec.ts`、`submit-ack.spec.ts`、`submit-control.spec.ts`、`core-freeze-pending-ack.spec.ts` | 停止条目与审批释放、停止控件可达、提交回执时限、SIGSTOP 挂起窗口 |
| 项目管理 | `projects.spec.ts`、`add-scope-reason.spec.ts`、`project-focus-reconcile.spec.ts`、`folder-picker-mkdir.spec.ts` | 增删 / 越界拒绝 / 排序与分支 / 焦点调和 / 目录选择器建目录 |
| 会话治理 | `session-mgmt.spec.ts`、`sessions.spec.ts`、`archive-restore.spec.ts`、`archive-identity.spec.ts`、`session-label.spec.ts`、`row-menu-a11y.spec.ts` | 关闭 / 归档 / 恢复 / 身份保留 / 行重命名 / 行菜单 a11y |
| rail 与未读 | `rail-expand.spec.ts`、`rail-focus.spec.ts`、`unread-badge.spec.ts`、`unread-seam.spec.ts`、`session-usage.spec.ts` | 展开持久、聚焦即时、未读徽标与接缝、会话级用量 |
| 布局与交互 | `layout.spec.ts`、`pending-stack.spec.ts`、`mode.spec.ts`、`slash-commands.spec.ts`、`tool-call-fold.spec.ts`、`thinking-process-fold.spec.ts` | 拖拽分割、待执行栈、权限模式、斜杠命令面板、工具 / thinking 折叠 |
| 设置面 | `settings.spec.ts`、`models.spec.ts`、`agents.spec.ts`、`agents-slots.spec.ts`、`skills.spec.ts` | 通用 / 外观 / 模型 / Agent / 技能 / 环境变量 / 关于；provider 与 agent 目录 CRUD |
| 用量视图 | `usage.spec.ts` | `/usage` 折线、粒度切换、诚实空态 |
| React 入口 | `react-workbench.spec.ts`、`react-responsive-a11y.spec.ts`、`react-task-center.spec.ts` | 生产入口的工作台 / 浮窗设置 / 响应式与 a11y / 任务中心看板 |
| 进程形态 | `singleprocess-dead-core.spec.ts` | 唯一进程死亡：ws-down 横幅、rail 不可达、提交 NetworkError 内显 |
| QA 回归 | `qa-round*.spec.ts` | 历轮缺陷留痕与布局回归（native 两条归 native 装配） |
| 鉴权（rbac / token） | `auth.spec.ts`、`users-admin.spec.ts`、`qa-round14-rbac.spec.ts`、`qa-round7-ws-auth.spec.ts`、`react-auth.spec.ts`、`token.spec.ts` | 未认证门与 `/api/auth/me`、登录 / 登出与限速、用户管理面、角色执法（浏览器半边）、WS 鉴权、React 深链登录、token 换 cookie 与 Bearer 呈递 |

> 焦点敏感旅程的等待纪律：detail 读取（GET /api/sessions/{key}）即设服务端
> 焦点（api.rs「Reading the detail focuses this session」）——点击聚焦之后再轮
> 询被观测会话的详情会把焦点偷回去，被测语义失真。聚焦敏感段一律走
> `waitListStatus`（列表轮询无焦点副作用）。

> 进程形态旅程以 harness 拉起的唯一 workbench 进程为手柄：`tests/helpers/coreproc.ts`
> 的 SIGSTOP / SIGCONT / SIGKILL。SIGSTOP 是「上游挂起」（TCP 在、HTTP+WS
> 同停，客户端只能以等待回执指示兜底）；SIGKILL 是「服务死亡」（断连只能靠
> SPA 自感）。死亡旅程独占 `playwright.dead-core.config.ts`（端口 9895，
> `TESTSUITE_ALLOW_CORE_DEATH=1` 让 harness 不因子进程死亡抢跑清场；进程一死
> 同 config 其余用例全部失联，故不重试、不与主套件混跑）。

> `streaming.spec.ts` 保留**聚合口径**（chunk 合并成一气泡、回合结束收敛；
> 服务端 API 为主 oracle）；`conversation-streaming.spec.ts` 承担**实时口径**
> （回合进行中 DOM 已有增量正文），局部 `retries: 0`、零固定 sleep。

> `qa-round7-transcript-layout.spec.ts` 固定 1280×720 视口（「scrollWidth 不
> 超视口」需要确定性宽度）；agent 侧富 markdown（宽表格 + 长行代码块 + CJK
> 长句）由 fake-acp-agent 触发词 `table` 提供。

> `qa-round8-native.spec.ts` 跑 native 装配（端口 9894）；影子队列用例的
> 「回合进行中」窗口按时间构造（`test/long` 的 SSE 滴流 ≈1.9s + 内核首启
> 开销）。`qa-round8-transcript-scroll.spec.ts` 固定 1180×560 矮视口放大
> 「内容溢出」的确定性，未读尾段用 `table` 触发词避开几何坑。

## 调试开关

| 开关 | 作用 |
|---|---|
| `TESTSUITE_KEEP=1 invoke testsuite-webui` | 通过后也保留沙箱现场（排障）|
| `TESTSUITE_REUSE=1` | 复用上一次保留的沙箱（配合 TESTSUITE_KEEP）|
| `TESTSUITE_PORT=<port>` | 覆盖沙箱端口（默认 9899；native 9894、react 9893、dead-core 9895 由各自配置显式传入）|

任一用例失败时，keep-on-fail reporter 会把沙箱目录保留下来并在输出里打印路径
（含后端日志 `core.log`），供复现。

## WS 帧形态（add-ws-rpc-protocol 起）

`/ws` 上的事件以 RPC 封套投递：`Notification{method, params}`，`method` 即原
事件 type（`turn.append`、`session.updated` 等），原载荷整体在 `params` 下、
字段名逐字保真；裸 `{type, ...}` 帧已退役。断言实时事件的新用例请匹配
`v["method"]` 并从 `v["params"]` 取字段（进程级参照
`tests/testsuite_e2e_test.rs` 的 `turn_appends_stream_over_ws`，集成参照
`sebas-webui/tests/ws_test.rs`）。协议往返可用内置 `ping` 方法自证。

## core 可达性推送（add-core-reachability-ws-push 起）

前端不再 5s 轮询 `/api/summary` 取可达性：app-shell 在 WS 连接建立/重连时发
`core.reachability.get` 取当前态，此后随 `core.reachability` 翻转通知即时
更新（横幅与 composer 提交门同源）。涉及横幅/提交门断言的新用例请直接驱动
沙箱唯一的 workbench 进程起停（翻转即达，无需等轮询窗）；集成级参照
`sebas-webui/tests/ws_test.rs` 的 FlipBackend 用例。

## 平台适配

Linux（含 headless CI/云端）为主；Windows（Git Bash/msys）尽力而为：
脚本内 `cygpath -m` 转换 config 路径、`.exe` 后缀探测、短沙箱目录名
（named pipe 256 字符上限）、`.gitattributes` 强制 `*.sh eol=lf`。
