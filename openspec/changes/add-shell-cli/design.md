# Design

## Context

动机见 proposal.md。当前事实（`main@7f0ccfe7`）：

- 工作台是单进程，`sebas` / 无子命令启动；HTTP JSON API 与 `/ws` 都挂在同一个监听上。请求来源护栏要求 `Host` 是 IP 字面量或 `localhost`、且不带 `Origin`——CLI 天然满足。
- 根 crate 已依赖 reqwest（rustls + json）、serde_json、clap、tokio、urlencoding；`tokio-tungstenite` 只是 dev 依赖；锁文件里没有 TUI crate。保留子命令的先例是 `src/<name>_cmd.rs` + `src/cli.rs` 薄壳 + `src/main.rs` 分派。
- 鉴权三态：无 / `token`（`SEBAS_WEBUI_TOKEN`，Bearer）/ `rbac`（`POST /api/auth/login` 换 `sebas_webui_session` cookie，登录限速 5 次 / 30s 按来源 IP）。`GET /api/auth/me` 恒 200 并报告模式。
- `GET /api/sessions/{key}` 成功即 `set_focus`（显示指针，不改路由），支持 `entries_after` 增量游标；`turn_engaged` 只在为真时上 wire；审批读模型在 `GET /api/sessions/{key}/approvals`，答题在 `POST /api/permissions/{request_id}/answer`（`allow_once` / `allow_session` / `deny`）。
- 权限四档 `ask|edit|allow|auto` 只有内置 `sebas` 内核全实现；通用 ACP 驱动报 `SetMode` 不支持（bd `sebas-san`，未关）。

## Goals / Non-Goals

**Goals**：一个可脚本组合的控制面，复用既有 HTTP 契约；零新依赖、零新端点（除 `focus` 查询参数）；输出与退出码稳定到可以写进脚本。

**Non-Goals**：交互式 TUI；进程生命周期；写面外扩（provider / agent / skills / users / settings）；`/ws` 订阅；凭据文件或跨进程会话缓存。

## Decisions

### D1 脚本化动词，不做交互层

只有动词，没有 TUI / REPL / 确认框。组名 `shell` 下的 `status` 是本组自己的只读动词，不复活顶层已退休的 `status` 桩。

备选：交互式 TUI——否决（不可脚本化、需新依赖、终端兼容面）。

### D2 纯 HTTP 客户端，不碰状态库

只打运行中工作台的 JSON API；不开 SQLite、不读 `settings.db` / `projects.db`、不在 sebas home 或工作区写任何文件。

备选：直连数据库——否决（绕过单写 actor 与中央权限表，把 schema 归属撕成两处）。

### D3 `sebas shell` 子命令，不做独立 `sebas-cli`

实现在根 crate `src/shell_cmd.rs`，`src/cli.rs` 加 `Cmd::Shell`，`src/main.rs` 分派。零新依赖。

备选：独立二进制——否决（双产物分发与版本漂移；且要重复一份 config 解析与鉴权知识）。

### D4 轮询，不接 `/ws`

`--wait` 与 `watch` 轮 `GET /api/sessions/{key}?entries_after=N` 加 `GET /api/sessions/{key}/approvals`，间隔 300ms（与产品自身轮询同频），`--timeout` 兜底。

备选：`/ws` 订阅——否决（要把 tokio-tungstenite 提为非 dev 依赖、token 模式只能走 `?token=`、还要处理 resync 与滞后丢帧；收益只是更低延迟）。

### D5 读详情恒带 `focus=0`

服务端唯一改动：`SessionDetailQuery` 加 `focus`，仅字面量 `0` 抑制 `set_focus`，其余非空值 400；缺省行为不变。CLI 的每次详情读都带 `focus=0`；建会话仍按服务端既有行为聚焦。

### D6 审批不替操作者答题

`--wait` 遇到泊车审批 → stderr 打印 request_id / tool_name / args，退出 3。阻塞原语是 `watch --until done`；答题是显式动词 `approvals answer`。

### D7 会话寻址

位置参数接受 encoded key、bare reference、ACP session_id（全或唯一前缀），经 `GET /api/sessions` 解析；歧义退出 2 并列候选；未知退出 1；`--focused` 取聚焦会话。

### D8 地址发现与不可达

`--url` > `SEBAS_SHELL_URL` > `-c` 配置的 `[service.webui] host/port` > `127.0.0.1:9797`。Host 非 IP 字面量 / `localhost` 时本地先拒（退出 2），不给服务端 403 留谜面。连接失败退出 4，**绝不**自动拉起工作台。

### D9 鉴权跟随模式

无 auth 不带凭据；token 模式发 `Authorization: Bearer`（env `SEBAS_WEBUI_TOKEN`）；rbac 模式每进程登录一次、cookie 只留内存。401/403 退出 5，并查 `GET /api/auth/me` 点名模式与所需 env。口令只走 `SEBAS_SHELL_PASSWORD` 或 `--password-stdin`，不进 argv。

每进程只登一次是硬约束：登录限速 5 次 / 30s，脚本循环调用会撞 429。

### D10 输出与退出码

数据 stdout、诊断 stderr；`--json` 逐字透传服务端 JSON。退出码：0 成功 / 1 失败或被拒 / 2 用法 / 3 待审批 / 4 不可达 / 5 鉴权 / 6 超时。服务端类型化拒绝逐字打印，不翻译、不包装成空结果。

### D11 项目解析与自动注册

`--project <id|path>` > 当前目录的最近已注册祖先（仅 loopback 目标）> 自动注册当前目录**本身**（不是 git root）。服务端闸（workspace root、系统目录、存在、是目录）的 400 原样透出。`--no-register` 退出自动注册；非 loopback 目标必须显式 `--project <id>`（远端工作台上本地 cwd 无意义）。注册与复用都在 stderr 打一行（项目名 + 路径 + 是否新注册）。

显式 `--project <path>` 未注册时同样走注册（`--no-register` 下退出 2）；非 loopback 目标只接受**已注册的 id**，给路径退出 2（远端工作台上的路径与本机 cwd 无关）。任务动词（`tasks *`）**不做自动注册**——一次任务查询不该写项目注册表：只认 `--project` 或最近已注册祖先，都不中则退出 2。

备选：注册 git root——否决（需求是「当前目录就是 project」）；静默注册——否决（写状态库要有可见性）。

### D12 agent 默认链

`--agent` > 项目行 `default_agent` > `/api/about.default_agent_kind`；对 `GET /api/agents` 校验，未知 id 退出 2 并点名目录里的 id，目录请求失败只 warn。

### D13 缺省 `--mode auto`，显式上 wire

`new` 与 `sessions create` 不带 `--mode` 时在请求体里**显式**写 `mode: "auto"`——产品缺省是 `ask`，`auto` 永不作产品缺省，所以不能靠服务端缺省。只有内置 `sebas` 内核四档全实现（静态 deny、风险分级、bash 沙箱仍在）；通用 ACP 不认模式（bd `sebas-san`），`--wait` 仍可能退出 3，`--help` 写明这一点，`--mode ask` 拿回闸门。`message` 永不碰 mode。

### D14 动词名与形状

`new "<prompt>"|-`（不叫 `send`）：建会话并发首条消息；不带 `--wait` 只打 bare reference，`--json` 打服务端 create 响应，`-` 读 stdin。`sessions create` 与 `new` 共享参数与默认；`sessions` 组只放子命令，缺子命令是 clap 用法错误而不是 prompt。

### D15 协调：与未提交的 `run` 改动重叠

主工作区 `feat/fake-provider-e2e` 有未提交改动，把 `run` 从退休桩抬成真实子命令，落在 `src/cli.rs` / `src/main.rs` / `tests/cli_refusal_test.rs` 与 `cli-service`、`single-process-workbench` 的同两句。本 change 的 delta 按 `main@7f0ccfe7` 写；两份 delta 的 MODIFIED 块是整块替换，谁后归档谁重套。代码侧重叠是机械的（各加一个枚举变体与分派臂）。

## Risks / Trade-offs

- `auto` 缺省在通用 ACP agent 上不生效 → `--help` 说明 + `--wait` 退出 3 提示 + bd `sebas-san` 跟进。
- 轮询有 300ms 级延迟 → 与产品同频；`--timeout`（缺省 600s）兜底，退出 6 可区分。
- rbac 脚本循环调用会反复登录并撞限速 → 每进程只登一次 + 文档说明；跨进程会话缓存留作后续。
- 自动注册会写状态库 → stderr 一行 + `--no-register`。
- 老服务端不认 `focus=0` → serde 忽略未知查询键，退化为「读详情会聚焦」，不影响正确性。

## Migration Plan

无数据迁移、无配置迁移。纯新增子命令 + 一个向后兼容的查询参数。回滚 = 删 `src/shell_cmd.rs` 与接线、去掉 `SessionDetailQuery.focus`；老客户端不带参数，行为不变。

## Open Questions

无。`auto` 在通用 ACP 上的失效已由 bd `sebas-san` 承接，不改变本 change 的规格与任务拆分。
