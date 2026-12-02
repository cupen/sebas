## Context

动机见 proposal.md。与本设计相关的现状：

- **拓扑**：`sebas run`（看门狗）派生 `core` / `webui` / `router` / `im` 四个子进程，另有手动起的 `sebas-node`。进程间三条本地通道：control RPC（→ 看门狗）、core session channel（`run/core.sock` → core）、readiness 管道（core → 看门狗）。webui 有两种进程形态：内嵌（`core --webui`，进程内直调）与独立进程（经 core channel）。
- **无飞书的内嵌形态已是受支持、有测试的配置**：`core --webui` 且 `[feishu] enabled = false` 时，引擎的聊天向输出被 `src/dispatch.rs::dispatch_out_without_feishu` 丢弃。本次收敛到的正是这个形态，所以主体工作是删除「其它模式」，而不是重写引擎。
- **router crate 不只是网关**：`sebas-router/src/` 里住着工作台与测试依赖的东西——`models.rs`（模型目录 `ModelEntry`）、`config.rs` 的预设表与 `[provider.*]` 定义、`probe.rs`（模型探测）、`fake_provider.rs`（`sebas fake-provider` 假上游，1042 行）、`test_provider.rs`（`--debug` 的 `test/<scenario>` 场景模型，1348 行）、`usage.rs::RetentionPolicy`（本地用量账本复用）、`usage_query.rs`。dispatch（`state_store.rs`、`engine/provider_card.rs`）、webui（`routes.rs`）与根 crate 都从 router 取这些符号。
- **debug router 是测试基础设施**：`testsuite_e2e_test.rs` 与 6 个 Playwright 文件靠 `sebas router --debug` 的内置 test provider 驱动 native / pi 会话。
- **规格漂移**：主规格落后现实约 25 个「已完成未归档」的 change；`add-pi-driver` 还在 MODIFIED 块里改了需求头文字（归档会找不到头）。本次的增量以每条需求的最新有效文本为基线，头部沿用主规格措辞。
- **并行分支**：`feat/embed-pi-agent-runtime` 正在另一检出区实现进程内 pi，会改 `Cargo.toml`、`run.rs`、`agent_store.rs`、`agent_backend.rs`（`native_body`）、`config.rs`、`session_boot.rs`、`spawn_env.rs`、`pi_provider_bridge.rs` 与 `sebas-acp/src/pi/`。两条线最后合并。
- **QA 容器部署绑 `0.0.0.0`**（`qa/env/compose.yaml` 经 `--webui-host 0.0.0.0`），webui 现有同源检查在 `sebas-webui/src/server.rs::cross_origin_rejection`，但没有 Host 头校验。

## Goals / Non-Goals

**Goals:**

- 一条 `sebas` 命令起一个进程；浏览器是唯一客户端，HTTP + WS 是唯一通信路径。
- 七个 crate 整块删除；根 crate 的看门狗、通道、节点链路与各子命令模块整块删除。
- 删除后工作台行为面不变：会话、转录、审批、取消、模型切换、恢复、任务、skills、provider 设置、本地用量。
- 旧数据零迁移；旧配置可加载。
- 与 embed-pi 的改动文件重叠最小。

**Non-Goals:**

- 不改会话引擎的事件模型与 `Out` 词表：引擎的聊天入站路径（`engine/inbound.rs`）与聊天向 `Out` 变体在本次保留为不可达的死代码，换核时清理。
- 不折叠 `SessionBackend` trait（只剩一个实现，留到换核时处理）。
- 不改任何 wire 形状，删除二期字段除外。
- 不清理 `sebas-channels` crate 里的入站事件 / 出站呈现 / 适配器注册表代码（规格层面移除，代码留到换核）。
- 不处理二期相关的 bd issue，只列清单。

## Decisions

### D1：单进程 = 现有内嵌形态，入口为无子命令的 `sebas`

CLI 的 `Cmd` 改为 `Option<Cmd>`：`None` 走 `run::run_workbench`（即今天的 `run_core` + 内嵌 webui 路径），顶层旗标 `-c/--config`、`--host`、`--port`（默认 `127.0.0.1:9797`，与今天的 `--webui-host/--webui-port` 同值）。`--webui` 与 `--no-webui` 随 `core` 子命令消失：webui 恒开，没有 webui 的 core 没有任何客户端。

备选「保留 `core` 子命令并默认带 webui」：一件事两种做法，否决。备选「把独立 webui 定为唯一形态」：与单进程目标矛盾，否决。

### D2：已删子命令保留隐藏桩，打印指引后非零退出

clap 对未知子命令只有通用报错；规格要求点名能力并指向 `sebas`。为 16 个已删子命令保留不补全的隐藏变体（`hide = true`），处理函数只打印一行并 `exit(1)`，约 30 行代码。

备选「直接删除，靠 clap 通用报错」：对从 `sebas run` 升级上来的操作者不友好，否决。

### D3：无登录；Host 护栏 + 现有同源检查；非回环绑定打警告

删除 `sebas-webui` 的 `auth.rs`、`admin_auth.rs`、`rbac.rs`、`user_store.rs` 与根 crate 的 `auth_cmd.rs`。新增一层请求中间件：`Host` 头的 host 必须是 IP 字面量或 `localhost`（允许端口），否则 403；WebSocket 升级继续走现有的同源检查。绑定非回环地址时启动打一条警告「当前无访问控制」。Vite 开发代理不受影响：`vite.config.ts` 的代理 `changeOrigin: false`，到后端时 `Host: 127.0.0.1:5273`、Origin 同源。

备选「保留单用户登录」：二期才回来，且是操作者明确移出的范围，否决。备选「静态令牌」：引入新的认证机制，超出减法范围，否决。备选「拒绝绑定非回环地址」：QA 容器必须绑 `0.0.0.0`，否决。

### D4：router 先迁走再拆——新 crate `sebas-provider`，纯类型下沉 `sebas-domain`

`sebas-provider` 收：`models.rs`、预设表与 `[provider.*]` 配置定义、`probe.rs`、`fake_provider.rs`、`test_provider.rs`（连同它依赖的 `agent_loop.rs` 片段）。`sebas-domain` 收：`usage::RetentionPolicy`（纯结构体）与 `usage_query`（参数解析与粒度枚举，无 I/O）。`sebas-dispatch` 与 `sebas-webui` 改从这两处取符号，随后删除 `sebas-router`。

备选「把这些塞进 `sebas-dispatch`」：webui 为取 `ModelEntry` 背上整个引擎，且 HTTP 假上游不该住在引擎 crate，否决。备选「保留 router crate 但不开服务器」：1.2 万行网关代码留在树里，否决。

### D5：provider 模式只留 Off / Direct

删除 `ProviderMode::Router`、`RouterConfig` 与 `[router]` 段的解析、`SEBAS_AGENT_ROUTER_*`、`SEBAS_ROUTER_CONFIG/LISTEN`。`src/spawn_env.rs` 的 router 分支（约 50 处引用）与 `src/provider.rs`、`sebas-dispatch/src/provider_state.rs`、`state_store.rs` 的 router 相关分支一并删除。用量只剩本地账本 `usage_local.db`（保留策略已在 `[usage_local]` 键族，无需新配置）。

### D6：场景模型并入 `sebas fake-provider`，`--debug` 旗标删除

`test/<scenario>` 的语义不变（形状表见 `fake-provider-upstream` 增量规格），由独立假上游提供。7 个依赖 debug router 的测试文件改为在沙箱里起 `sebas fake-provider` 并把 native / pi 的上游指过去。

备选「在工作台进程内起一个 debug HTTP 服务」：重新引入一个服务器和一个端口，否决。

### D7：legacy 内核与 `sebas-channels` 本次不动

内核路径（`sebas-agent`、`NativeAgentBackend`、`native_dispatch_bridge`）与 embed-pi 在 `agent_backend.rs` 重叠，属于约定不碰的一侧；飞书删除后它已不可达，换核时清理。`ChannelKey` 仍是会话寻址原语，前端 wire 契约依赖它。与之相对，纯飞书耦合的 `src/ws_loop.rs`、`record.rs`、`replay.rs` 与 `SEBAS_TEST_SPAWN_SESSION` 测试钩子直接删除。

### D8：webui 后端只留进程内实现

`InProcessBackend` 成为 `SessionBackend` 的唯一实现；`CoreChannelBackend`、`src/core_channel/`、`src/ipc.rs`、`sebas-ipc`、`sebas-startup`、`src/startup_failure.rs` 删除。`/api/summary` 的 `reachability` 字段保留以维持 wire 兼容，进程内恒为 `ok`；前端「核心不可达」横幅继续由 WS 断线驱动，文案改为连接中断语义。启动失败 = stderr 一行 + 非零退出，不再有 75 退出码约定与闩锁文件。

### D9：二期规格移入草稿，混写规格以有效文本为基线写增量

19 份整份属于二期的规格原样搬到 `openspec/drafts/specs/<cap>/spec.md`，每份顶部加一行「二期草稿，移出于 lean-workbench-phase1」，并建 `openspec/drafts/README.md` 索引。混写规格的增量：头部沿用主规格措辞，正文以「主规格 + 未归档增量按创建时间叠加」的最新有效文本为基线（规划期工具 `/tmp/sebas-lean-tools/effreq.py`）。混写规格的 Purpose 段直接改主规格文件（OpenSpec 忽略增量里的 Purpose）。

归档顺序：先按创建时间归档已完成的旧 change，再归档本 change。因归档才进入主规格、且涉及二期的需求（别名、角色、鉴权、节点、router）由本 change 的收尾任务补写增量（清单来自规划期复核）。

备选「留在原处加 `status: draft` 标记」：目录里看起来仍是现行规格，spec-go 的子代理会误读，否决。备选「对 19 份规格写 REMOVED 增量」：归档后文件仍在、内容清空，达不到「原样保存」的目的，否决。

### D10：测试基座改为单进程装配

根 `tests/support` 只保留「起一个 `sebas` + 等 `/health`」的装配，删除 router / 看门狗 / 独立 webui / 密钥相关助手；二期相关的测试文件与 e2e 单文件里的相关旅程删除（删除前复核是否夹带一期断言）；Playwright 的鉴权与 detached 助手删除（`tests/testsuite-webui/tests/helpers/detached.ts`、`TESTSUITE_AUTH`）；`sigterm_cleanup` 改为经 API 建会话再发 SIGTERM。QA：`compose.yaml` 的启动命令改为 `sebas -c … --host 0.0.0.0 --port …`，`qa/run.py` 去掉鉴权文件清单；CI 去掉 `sebas-node` 的构建步骤。

### D11：配置容忍与数据不动

`src/config.rs` 增加一次性扫描：`[router]`、`[watchdog.*]`、`[feishu]`、`[service.router]`、`[service.core]` 的通道与密钥键、节点链路设置、`[service.webui] auth`——命中即打一条点名各键的警告并忽略（仓库已有同类原始 TOML 扫描先例）。`usage.db`、`auth.db`、`services.json`、`nodes.json`、`core.secret`、`run/*.sock` 不读不写不删。

### D12：分支与合并

在 `../sebas-lean`（`feat/lean`，基于 `main`）开发；与 `feat/embed-pi-agent-runtime` 并行，两边都完成后合并。预计冲突区：`Cargo.toml` 的 members 与依赖、`src/run.rs` 的装配行、`src/agent_backend.rs` 的 native 侧、`src/config.rs` 的 pi 键、`src/session_boot.rs` 与 `src/spawn_env.rs` 的 provider 模式区域、`AGENTS.md`、测试基座。合并规则：lean 的删除为准，embed-pi 的驱动改动在其上重新落位。

## Risks / Trade-offs

- [删除的涟漪超出预估，碰到引擎内部] → 按 crate 逐个删除，每步以 `cargo check --workspace` 为闸；遇到需要改引擎事件模型才能通过的涟漪就停下汇报，不在本 change 里重构。
- [与 embed-pi 的合并冲突] → D7 与 D12 的避让规则；`spawn_env.rs` 两边改的是相邻但不同的分支（pi 桥 vs router 模式）。
- [主规格陈旧，增量在归档时对不上] → D9 的有效文本基线与归档顺序；归档时再跑一次 `openspec validate`，红了先修再继续。
- [fake-provider 覆盖不了 debug router 曾提供的行为] → `test_provider.rs` 整体迁移；那 7 个改指向的测试文件就是验收。
- [操作者的真实实例以 `sebas run` + systemd 运行] → 迁移说明：改 `ExecStart` 为 `sebas -c <config>`；systemd 自身承担崩溃重启，替代看门狗的那一项职能。
- [容器部署无访问控制] → 启动警告 + Host 护栏；远程访问与多用户在二期。
- [删除的测试文件里夹带一期断言] → 删除前逐文件复核，一期断言迁到保留的套件。
- [二期相关的 bd issue 仍然开放] → 不自动处理，实现结束后列清单交操作者裁决。

## Migration Plan

1. 操作者：停掉 `sebas run`（子进程随之停止）；改用 `sebas -c <config>`；systemd 单元把 `ExecStart` 改为 `sebas`。旧配置里的二期段会被告警忽略。
2. 数据：settings / projects / usage_local 三库原样可用；其余文件留在盘上。
3. 回滚 = revert 本 change 的合并提交，无数据迁移。
4. 规格归档顺序见 D9。

## Open Questions

- `reachability` 字段是否在换核时从 wire 上拿掉（本次保留以避免前端改动）。
- `sebas-webui/src/sse.rs`（已无路由与消费者）是否顺手删除——它不在二期范围内，实现者按死代码处理即可。
