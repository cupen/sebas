# Agent Instructions

This project uses **bd** (beads) for issue tracking. Run `bd prime` for full workflow context.

```bash
bd ready                # Find available work
bd show <id>            # View issue details
bd update <id> --claim  # Claim work atomically
bd close <id>           # Complete work
bd dolt push            # Push beads data to remote
```

> **Architecture in one line:** issues live in a local Dolt DB (`.beads/dolt/`);
> cross-machine sync is `bd dolt push/pull` over `refs/dolt/data` on your git
> remote — separate from `refs/heads/*`. `.beads/issues.jsonl` is a passive
> export, not the wire protocol. One-screen overview and anti-patterns (JSONL
> is not the source of truth; no `bd import` in normal operation; try the
> default sync before third-party Dolt hosting):
> [SYNC_CONCEPTS.md](https://github.com/gastownhall/beads/blob/main/docs/SYNC_CONCEPTS.md).

## Git Workflow

- New features go on `feat/*` branches, never directly on `main`.
- Commit messages follow
  [Conventional Commits](https://www.conventionalcommits.org/zh-hans/v1.0.0-beta.4/)
  and must be **one concise sentence** summarizing the change — no long-winded
  bodies or stacked detail clauses; details belong in issues/PRs, not commits.
  **标题硬上限**：主题行 ≤20 个字（汉字计），只概括一两件事；禁止 `——` 后接
  细节罗列、禁止堆叠从句（如「四级通知 + fatal 全锁……（change-name）」这类
  写法）。实在需要说明时才加正文：主题行后空行，编号列表 ≤3 条。示例对比：
  - ❌ `feat(webui): 分级通知层落地——四级通知 + fatal 全锁随推送可达性翻转，client 拦截器判级（add-xxx）`
  - ✅ `feat(webui): 四级通知层与 fatal 锁定`
- Merging a `feat/*` branch back to `main`:
  1. Rebase onto `main` first, then merge with `--no-ff`.
  2. Exception: few commits and no new feature → rebase onto `main` and
     fast-forward (no merge commit).

## Crate 速查表（持久层与共享层）

| Crate | 定位 |
|---|---|
| `sebas-domain` | 中立共享域层：跨角色域概念的唯一定义处（准入：≥2 个 crate 需要 + 角色中立）。 |
| `sebas-db` | **持久层 runtime**（唯一提供者）：连接配方（WAL + busy_timeout=5s + foreign_keys=ON）、schema 原语与启动同步、单写 actor（`StateWriter`/`StateHandle`）、泛型 `Record` trait。**域无关**：不知道任何域表/域类型；叶子 crate（`cargo tree -p sebas-db` 不得出现 sebas-*，机械断言在 `tests/persistence_runtime_test.rs`）。 |
| `sebas-models` | core 各表的 **ActiveRecord struct**（一表一 struct、一行一实例）+ 返回 struct 实例的域查询。依赖 `sebas-db`/`sebas-domain`；`sebas-node` 不依赖它（节点依赖图里没有 SQLite）。 |
| 根 crate `sebas_state` | 域接线：五表注册表（手写 DDL，`CREATE TABLE` 只允许在这里）、`DbStateEngine`（dispatch 端口实现）、`StateWriter` 域包装、PersistedState/CardConfig 存储胶水。 |
| `sebas-webui` / `sebas-router` | 各自的行 struct 按写入者归属：`User`/`UserRow`（auth.db）在 webui，`UsageRecord`（usage.db）在 router。 |
| `sebas-ipc` | **跨进程协议之家**：transport（`bind`/`connect`/`accept`/`split`）+ 各边界的 wire 类型与握手/framing 助手（`protocol` / `secret`）。准入：只可依赖中立叶子（`sebas-domain` / `sebas-channels`），**不得**含任何角色实现与域表名（机械断言在 `tests/ipc_protocol_home_test.rs`）。协议类型只允许有一份定义——角色要说话就依赖它。 |

准入规则（extract-sebas-db，spec `persistence-runtime`）：

1. **任何组件要开 SQLite，连接一律从 `sebas_db::conn` 取**，不得本地拼
   pragma；schema 同步/版本戳只用 `sebas_db::schema`，工作区内不允许第二份
   表 diff 或版本机制实现。
2. **标准 CRUD 零手写 SQL**：表 struct 挂 `#[derive(SchemaColumns,
   ActiveRecord)]`（生成 save/find/all/delete，复合主键生成 find_by/
   delete_by），定义在消费方 crate（core 表在 `sebas-models`）；非标准查询
   （排序、聚合、按非键列条件）可手写 SQL，但必须返回表 struct 实例或标量，
   禁止 `Map<String, Value>` 式无类型载体。
3. **模式统一、归属按写入者**：auth.db / usage.db 的模型不进
   `sebas-models`——同一个 trait + derive 在写入者 crate 内生成 impl；
   多表原子性经 `StateHandle::exec` 闭包（unit-of-work）表达。
4. **事务行为调用方自选**：settings.db / projects.db（single-state-dir 分层
   库）走单写线程 + 默认 deferred；
   auth.db 自持 `Mutex` + `sebas_db::conn::transaction_immediate`——共享层
   不替调用方改选，也不统一两库的版本机制（`schema_meta` 日期戳 vs
   `user_version`，统一已推迟）。

### 协议演进三规则（unify-ipc-protocol-home 6.3）

跨进程 wire 形状是**兼容面**，演进来回只有三条规则（spec
`ipc-protocol-home`「Forward compatibility rules are explicit and enforced」，
机械闸门是 `tests/ipc_protocol_contract_test.rs` 的 golden fixture）：

1. **新增字段必须带 serde 默认值**——对端不发也能读。要老的字节形状零变化
   就再加 `skip_serializing_if`（缺省值不上 wire）；不带默认值的新字段会让
   旧对端整帧解码失败。
2. **取 wire 值的枚举必须保留未知值路径**——`#[serde(other)] Unknown`
   （范例：`sebas-node-link` 的 `RejectCode`），未知取值被如实呈现而不是让
   整帧失败。清单与逐条口径见
   `openspec/changes/unify-ipc-protocol-home/audit-enum-unknown-paths.md`。
3. **删字段 / 改字段名 / 改枚举取值 = 破坏性变更**——必须在 change 里显式
   声明并说明对端的迁移路径，且**同 change 更新对应 fixture**；不得作为
   别的改动的副作用顺手发生。fixture 比对的是序列化字节 + 字段名集合，
   所以这类改动必红（1.2 / 4.3 / 5.1 各附过一次失败演示）。

## Frontend/Backend Integration Testing (联调)

Backend changes count as done only after verification against the real
frontend. Division of labor:

- **Frontend**: the operator runs `pnpm run dev` in `sebas-webui/frontend`
  (Vite on `127.0.0.1:5273`, strictPort); HMR auto-applies edits — never
  start/stop/reconfigure that server yourself. For your own verification use
  `pnpm run dev:sandbox` instead.
- **Backend**: build and run it yourself (`cargo build`), in a **sandbox**.

### Sandbox rules (never touch the operator's real instance)

The operator's real sebas (AppImage, port **9797**, real `~/.sebas` /
`~/.config/sebas` / provider credentials) is off-limits: never restart it,
bind its ports, read/copy its credentials, or point sandbox processes at its
files.

**WebUI sandbox shortcut**: `invoke testsuite-webui-sandbox` spins up a
throwaway webui on port 9879 with auth **disabled by default** (login-free GUI
testing); `invoke testsuite-webui-sandbox --auth` turns auth on with the test
account **admin / admin**, provisioned into the sandbox-local
`SEBAS_WEBUI_AUTH_DB` (add-webui-multiuser-rbac) via
`sebas auth add admin --password-stdin` — the first user in a
fresh user store defaults to the root role (`sebas auth` only warns on
passwords shorter than 8 chars; the interactive `--auth` login prompt is
username `admin` + password `admin`). Ctrl-C stops it and deletes the sandbox
dir. The same assembly serves
Playwright (`invoke testsuite-webui-server` on port 9899, 9898 with `TESTSUITE_AUTH=1`);
both live in tasks.py — the old `scripts/*sandbox*.sh` harnesses were removed
(their configs used stale keys the current binary rejects, e.g.
`[acp.claude]`, `[router] state_file`).

1. Keep every sandbox path under one throwaway dir (e.g. `/tmp/sebas-itest/`)
   and override **all** defaults that would fall back to the real `~/.sebas`:

   - config `-c` path (with `SEBAS_HOME` pinned the default resolves to
     `<SEBAS_HOME>/config.toml` — the recipe still passes `-c` explicitly to
     guard against a mis-pinned home), with
     `[media] download_dir`,
     `[acp.agents.<name>] sessions_dir` / `work_dir`,
     `[service.core] channel_path`, `[skills] dir` (defaults to the real
     `~/.agents/skills` — pin it or `GET /api/skills` scans the operator's
     real store; reading is already out of bounds), and `[service.webui]`
     host/port
     (port ≠ 9797, e.g. 9877) all set inside it — decide the auth posture
     explicitly: `auth = false` for login-free sandboxing, or keep the
     default-on switch and provision a user into a sandbox-local
     `SEBAS_WEBUI_AUTH_DB` (below). Left alone with zero users, a loopback
     webui stops at the first-run setup page (whoever hits it first creates
     root) and the user store would land in the real `~/.sebas`;
     (persist-session-map: `[dispatch] state_file` is **retired** — the
     session map lives in the state store's `projects.db`; a leftover
     `state_file` key is rejected as unknown at parse time)
   - `[workspace] root` pointing at the sandbox dir (node processes:
     `[node] workspace_root` or env `SEBAS_WORKSPACE_ROOT`). It is the single
     boundary for project register/list, session detail/message/switch, and
     browse-dirs; left unset it falls back to the process cwd with a startup
     warn, and sandbox journeys break in confusing ways;
   - env: **one home variable** (`SEBAS_HOME`, unify-sebas-home) pins every
     sebas-owned location — the layered databases `settings.db`
     (providers / model_aliases / settings) and `projects.db` (projects /
     session_map), plus `auth.db`, `archive.json`, `services.json`,
     `nodes.json`, the config default (`<SEBAS_HOME>/config.toml`),
     `core.secret`, the sockets (`run/core.sock`, `run/control.sock`), the
     media cache (`cache/downloads`), sebas-node state (`node/`) and watchdog
     upgrade data (`upgrade/`) all derive inside it.
     Per-file variables (`SEBAS_SETTINGS_DB`, `SEBAS_PROJECTS_DB`,
     `SEBAS_WEBUI_AUTH_DB`, `SEBAS_ROUTER_USAGE_DB`, `SEBAS_ARCHIVE_PATH`,
     `SEBAS_SERVICES_FILE`, `SEBAS_CORE_SOCKET`, `SEBAS_CONTROL_SOCKET`,
     `SEBAS_NODE_DIR`) are optional explicit
     overrides — no longer mandatory pins. `SEBAS_STATE_DIR` is now a
     **legacy alias** (still honored, startup warns; `SEBAS_HOME` wins when
     both are set) — pin `SEBAS_HOME`, not the alias. `SEBAS_STATE_DB` is **retired**:
     exporting it changes nothing (startup logs a warning if it is set).
     `SEBAS_PROJECTS_PATH` is **retired** too (migrate-project-registry): the
     project registry lives in `projects.db`, there is no `projects.json` any
     more, and exporting the variable changes nothing.
     Keep `HOME` pinned for paths
     still resolved via home (skills sync targets).
     Do **not** set `SEBAS_CORE_SECRET`: the core
     auto-arms (generates a key, writes it to `<config dir>/core.secret`,
     0600) and clients discover it from that file on every connect attempt —
     the env var is only for explicitly simulating a wrong-secret refusal.

   Provisioning a WebUI login user (only needed when `auth` stays on):
   either `sebas auth add <name> [--role root|admin|member|viewer]
   [--password-stdin|--password]` against the state-dir-derived
   `auth.db` (`SEBAS_WEBUI_AUTH_DB` overrides; first user defaults to root,
   later ones to member), or export `SEBAS_WEBUI_USER` + `SEBAS_WEBUI_PASSWORD`
   before starting the webui (bootstraps root at first start, idempotent on
   restart). Login is always username + password — the retired single-field
   token / JSON credentials file forms no longer exist.

2. Run the two halves exactly as the watchdog would:

   ```bash
   SEBAS_HOME=/tmp/sebas-itest \
     target/debug/sebas core -c /tmp/sebas-itest/config.toml         # core
   SEBAS_HOME=/tmp/sebas-itest \
     target/debug/sebas webui -c /tmp/sebas-itest/config.toml        # webui
   ```

   With `SEBAS_HOME` pinned, `-c` may be omitted (the config default resolves
   to `<SEBAS_HOME>/config.toml`) — but the recipe keeps the explicit `-c` to
   guard against a mis-pinned home.

3. Verify over HTTP on the sandbox port (`/health`, `/api/summary`,
   `/api/sessions`, `POST /api/sessions` + `/{key}/message`), and/or open
   `http://127.0.0.1:<sandbox-port>/` — `cargo build` bakes the current
   `frontend/dist` into the binary, so the sandbox serves the real UI.

4. Clean up: SIGTERM the core (graceful exit removes the channel socket —
   itself worth asserting; session_map 已逐变更落库、无关停 dump，转录/审批/
   usage 由 session-transcript-durability 的 checkpoint 承载), stop the webui
   and the standalone router process, delete the sandbox dir, and confirm the
   ports are free. 沙箱内驱动看门狗探针语义：每活会话每秒一条
   `set_permission_mode` 控制帧——属存活探测，fake-claude journal 会放大显示。

### services.json：越界点已修，仍是文件（single-state-dir D6 例外说明）

watchdog 的服务期望态覆盖层 `services.json` 此前硬编码 `~/.sebas/services.json`
（无 env、无配置键）——是「今天就无法被钉进沙箱」的越界点。single-state-dir
已把它收编进落点映射表（unify-sebas-home 后即 sebas home 映射表）：默认
`<SEBAS_HOME>/services.json` 派生，`SEBAS_SERVICES_FILE` 可显式覆盖——钉住
sebas home 即钉住它，漏钉风险消失。

它**仍是普通文件**、不进任何库：写入者是 watchdog 自己（ServiceSet 的终点是
watchdog 的 control RPC socket，core 不在路径上），而 `settings.db` 的写入者
是 core——并入即违反「一个文件一个写入者」，且会让监督者的记忆依赖被监督者
的心跳（core 挂掉时恰恰最需要记录 `router: off`）。它是操作员配置（与
config.toml 同类），watchdog 对它只做「启动时读、ServiceSet 时写」，不引入
持久层。**验证方式**：`src/watchdog/services.rs` 的
`pinned_lifecycle_never_touches_operator_home`（钉住 sebas home 跑完整覆盖层
生命周期，断言 fake 操作员主目录的清单与 mtime 逐项未变）+
`src/watchdog.rs` 的落点派生两条单测。

### Sandbox debug recipe (proven end-to-end, agent-runnable)

一键自动化：本菜谱已固化为进程级 e2e 套件——`invoke testsuite-e2e`（构建 + 跑
`tests/testsuite_e2e_test.rs`；单用例 `invoke testsuite-e2e --case <name>`）或
`cargo test --test testsuite_e2e_test -- --ignored`。验收套件（旅程级，覆盖面
见 `tests/acceptance/COVERAGE.md`）：`invoke testsuite-acceptance` 或
`cargo test --test testsuite_acceptance_test -- --ignored`。

`--debug` makes the router inject a built-in `test` provider that answers
itself (fixed text + echo, no upstream dial, downstream auth skipped), and
pointing `[acp.agents.claude] path` at the `tests/bin` fake-claude stub
(built by `cargo build`) lets ACP sessions complete full turns with zero real
credentials. Let `<SB>` be the throwaway dir (e.g. `/tmp/sebas-debug`).

fake-claude 桩的触发词面（`perm`/`parallel`/`drip`/`flood`/`stream`/`table`/
`crash`/`refuse` 等，按原文匹配）：`perm` 在 **bypassPermissions（Auto 档）**
按桩设计走直接执行分支——tool_result 后**没有**「perm turn finished」收尾正文
（stub 的 early return，非缺陷；O-B-01/fix-webui-qa-round10 6.2 核实结论）。
审批路径（ask/edit 档）才有环后正文；allow 与 auto 同为放行档（round2 M-C6），
无审批卡无环后正文。GUI 验收时 Auto 档 perm 回合以
「✓ perm done tool_result + Done 终态」为完整预期，勿把缺正文记为缺陷。

`--debug` 的 `test` provider 是一个**场景模型**：请求体的 `model` 决定应答形状
（`test/<scenario>`，未知场景回落到 bare `test` 的 echo），零凭据、零外呼、形状确定
——**工作台行为类验收默认用它**（extend-test-model-scenarios；进程级 journey 在
`tests/testsuite_e2e_test.rs`，native 浏览器装配见 `playwright.native.config.ts` +
`TESTSUITE_NATIVE=1`）：

| 模型 | 用途 | 确定性形状 |
|---|---|---|
| `test`（bare） | 既有冒烟/echo 面（路径零改动） | 固定文案 + 回显用户消息，usage 全零 |
| `test/text` | 纯正文回合（对话连续性、模型切换对照） | 单 text 块，echo = 最后一条用户消息原文 |
| `test/long` | 流式背压/增量呈现/流式中取消 | 固定长文（>1000 字符），按 32 字符窗口滴流下发 |
| `test/thinking` | thinking 呈现形态 | thinking 块（带 signature）+ 正文，块序 thinking → text |
| `test/tool-use` | 单工具环（权限 → 执行 → tool_result → 终文本） | 首个声明工具的 tool_use（input = `mkdir -p .sebas-probe`）→ 终文本 |
| `test/tools-parallel` | 并行审批卡片各自独立 | 一回合发出全部声明工具的 tool_use（input 各异） |
| `test/full` | 混排块序（thinking + 正文 + tool_use） | thinking → text → tool_use；终文本轮不带 thinking |
| `test/empty` | 零输出回合通知路径 | 零 content 块、`end_turn`，usage 全零 |
| `test/error` | 失败呈现 + 会话可用性 | HTTP 5xx + `api_error`（OpenAI 家族为对应错误形状），native 不重试 |

场景名的另一侧是 **native 内核**（`SEBAS_AGENT_ROUTER_URL` 指 debug router +
`SEBAS_AGENT_MODEL=test/<scenario>`），真实 claude-code 也能吃同一套场景
（`test/tool-use` journey 3.11 实测）。

需要「可拨的真上游」来压透传链路时，用 `sebas fake-provider --listen
127.0.0.1:0 --journal <SB>/fake-journal.jsonl`（独立子命令，与 debug `test`
provider 是两回事：test 在 router 内部自答、从不经过拨号路径）。它只服务
Anthropic `/v1/messages`，bind 后 stdout 打 `fake-provider listening
addr=127.0.0.1:<port>`，router 侧用自定义 provider（`[provider.fake]` 哑 key +
`base_url_anthropic` 指向它）零改动接入；报文与 `[provider.*]` 用法无关，照抄
即可。journal 逐行 NDJSON 记 method/path/headers/body，透传断言（上游 key 注入、
下游 key 与 hop-by-hop 不泄漏）全部离线读它完成。**journal 明文记 header——只应
指向 dummy key 的 fake 上游，绝不可把生产凭据指过去。** 内置规则可零剧本驱动标准
工具环（带 tools 无 tool_result → tool_use；有 tool_result → 终文本），fake 秒回
也让限流用例确定性复现。

**pi agent 沙箱配方（add-pi-driver；embed-pi-agent-runtime 修订）**：pi 是第三个
一等 driver（`driver = "pi"`），**在 core 进程内运行**（embedded，无
`pi --mode rpc` 子进程，无需 Node/npm/pi 安装）。每个会话一条命名线程
（`pi-session-<routing_id>`）+ 自有 asupersync runtime，panic 由 `catch_unwind`
收口在该会话，不拖垮 core。

- **协议语义级（默认，零外部依赖）**：`sebas-pi-embedded/tests/embedded_driver_test.rs`
  用 `EmbeddedPiDriver` + `sebas fake-provider` 跑建会话/回合/取消/切模型/恢复/
  看门狗探针/无权限等旅程；`tests/pi_driver_integration_test.rs` 经
  `SessionManager` 生产 seam 覆盖同样语义。不需要任何外部二进制。
- **进程级旅程**：`testsuite_e2e_test.rs` / `testsuite_acceptance_test.rs` 的 pi
  旅程不再装配 fake pi 桩——起 `sebas fake-provider`，经 BFF
  `POST /api/providers`（`protocol = "anthropic"`、哑 key、`base_url_anthropic`
  指 fake 的 `addr`）登记 provider，再建 `agent = "native"` 会话；回合由 fake
  内置规则驱动（带 tools 无 tool_result → tool_use；有 → 终文本）。
- **凭据边界（embed-pi-agent-runtime D4）**：sebas 在**自己的**目录
  `<SEBAS_HOME>/pi-agent/` 写 `models.json` 桥，只含 provider 级 `baseUrl`
  （激活 pi 内置模型目录，**不写 `apiKey`**）。密钥真值经会话创建期的内存
  `AuthStorage` 注入驱动，**不落盘、不进进程 env、不进 argv**，`auth.json`
  永不创建。`PI_CODING_AGENT_DIR` / `${SEBAS_PI_KEY_n}` 均已退役：pi 全局目录
  由 `WorkspaceTrustGuard::global_dir` 钉在 `PiAgentDir`，**绝不触碰操作员
  `~/.pi`**（沙箱仍应钉 `SEBAS_HOME` 与 `HOME`）。`pi-agent/` 随 `SEBAS_HOME`
  派生，目录缺失时 core 启动/下次 spawn 重建。
- **可达性**：只看 provider 注册表（`settings.db` providers ∪ `[router]` 段）——
  至少一个 provider 能解析出 endpoint + key 即可达；空注册表 → 不可达，cause
  指向 Settings → Models（不提安装、二进制或 env 变量名）。
- **detached 可达性**：`sebas run` 的独立 webui 经 core 会话通道的
  `StateSnapshot { domain: "agents" }` 载荷读 `execution_bodies`（逐体可达性），
  native 行据此如实呈现——不再落 trait 默认 `None` 而恒置灰。
- **v1 无权限**：pi 无内置权限系统，工具在会话线程内直跑；`SetMode` 返回非终态
  「不支持」（不产生审批卡）——看门狗周期探针因此被容忍，GUI 验收勿记为缺陷。

1. `mkdir -p` every dir the config references — `work_dir` must **exist on
   disk before any ACP session spawns** — then write `<SB>/config.toml`:

   ```toml
   [feishu]
   enabled = false

   # fix-webui-qa-defects 8.1：现行 agent 配置形态 = `[acp] default` +
   # `[acp.agents.<name>]`（driver 标签）。旧的 `[acp.claude]` 段已被
   # deny_unknown_fields 在解析期拒绝。场景参数用键值形式（`--flag value`）——
   # 位置参数（如 `args = ["thinking"]`）无法到达子进程 argv，解析期直接报错。
   [acp]
   default = "claude"

   [acp.agents.claude]
   driver = "claude"
   path = "<repo>/target/debug/fake-claude.exe"   # no .exe suffix on unix
   sessions_dir = "<SB>/claude-sessions"
   work_dir = "<SB>/work"
   # args = ["--scenario", "thinking"]            # 键值形式示例
   # add-claude-model-slots：claude 模型档位映射（可选；旧裸数组
   # `models = ["opus","sonnet"]` 形态解析期报错并点名 models 键）。四档
   # fable/opus/sonnet/haiku 从模型目录（provider 模型 + router 别名同权）
   # 各选一个 id，default 点名默认档；spawn 时注入 ANTHROPIC_MODEL +
   # 各启用档 ANTHROPIC_DEFAULT_*_MODEL + CLAUDE_CODE_SUBAGENT_MODEL（最弱
   # 启用档）。也可在 Settings → Agents 齿轮表单配置。
   # [acp.agents.claude.models]
   # opus = "deepseek-v4-pro"
   # sonnet = "deepseek-v4-flash"
   # default = "sonnet"

   # add-agent-settings-and-session-titles：`[acp.agents.*]` 只是**种子源**——
   # core 启动时把条目幂等导入状态库 agents 表（同 id 已存在则 Settings 管理的
   # store 行赢）。agent 目录的增删改走 WebUI Settings → Agents（免重启生效），
   # 不写回 config；沙箱里 store 行随 SEBAS_HOME 落 settings.db，删沙箱
   # 目录即全清。

   # persist-session-map：`[dispatch] state_file` 已退休——会话映射落
   # 状态库（projects.db 的 session_map 表，随 SEBAS_HOME 派生），
   # 残留该键会在解析期以未知键报错。

   [media]
   download_dir = "<SB>/downloads"

   # add-workspace-root：沙箱钉根。项目注册/列表、会话面与 browse-dirs 的
   # 唯一边界收敛在 <SB> 内；不配会回退进程 cwd 并打启动 warn。
   [workspace]
   root = "<SB>"

   # add-agent-skills：skill 仓钉进沙箱。缺省 ~/.agents/skills 经 expand_tilde
   # （Known Folder，不吃 HOME env）展开到操作员真实仓——不钉，GET /api/skills
   # 就会扫真实仓（只读也是越界）。sync 的 backend 落点（~/.claude/skills）另
   # 经 HOME env 解析，跑 sync 的沙箱要把 HOME 也钉进 <SB>。
   [skills]
   dir = "<SB>/agents-skills"

   [service.core]
   channel_path = "<SB>/core-channel.sock"

   [service.webui]
   enabled = false          # bare core owns the webui via --webui-port
   auth = false             # 登录免了：零用户 + 默认开的 auth 会停在首启
                            # 设置页——沙箱内要么显式关，要么把用户库
                            # （sebas home 下的 auth.db，SEBAS_WEBUI_AUTH_DB 可
                            # 覆盖）建上户（sebas auth add / env 引导）

   # [router] / [provider.*] 都是可选段——纯会话核心不写它们也能启动。
   # --debug 下省略 [provider.*] 也行：内置 test provider 在 parse 之后注入，
   # 自答自话、不拨上游。
   [provider.anthropic]
   api_key = "sk-sandbox-dummy"

   [router]
   # `provider_overlay` 已退休（retire-legacy-state-json 3.5）——router 不再读
   # 任何 provider overlay 文件，写这个键不再有任何效果（provider 变更经
   # core state channel 下发）。
   # persist-router-usage：用量落 router 自有的 SQLite 库（默认 sebas home 下的
   # usage.db，SEBAS_ROUTER_USAGE_DB 可覆盖）。旧的 `usage_file`（NDJSON）键
   # 已删除——残留会以未知键报错。保留期双闸（默认 30 天 / 20 万行，后台
   # 每小时清理）见 config/config.toml.example。
   usage_db = "<SB>/usage.db"
   ```

2. Start the two processes（unify-router-process-shape：router 只以独立进程
   `sebas router --config <path> [--debug]` 运行，core 旗标里没有 router）
   with no `SEBAS_CORE_SECRET` — auto-arm writes the generated key to
   `<SB>/core.secret` and clients discover it. unify-sebas-home 起 env
   只需 `SEBAS_HOME` 一个（两库 settings.db / projects.db 与
   auth.db / archive.json / services.json / nodes.json、config 缺省、
   `run/` socket、`cache/downloads`、`node/`、`upgrade/` 全部由它派生；
   `[service.core] channel_path` 显式钉进 `<SB>` 的写法照旧可用）：

   ```bash
   cargo build
   SEBAS_HOME="<SB>" \
     target/debug/sebas core -c "<SB>/config.toml" \
     --webui --webui-port 9877 > "<SB>/core.log" 2>&1
   SEBAS_HOME="<SB>" \
     target/debug/sebas router -c "<SB>/config.toml" \
     --debug > "<SB>/router.log" 2>&1 &
   ```

   Router 地址来自独立进程日志：读 `<SB>/router.log` 里的
   `sebas router listening addr=127.0.0.1:<port>`（想钉固定端口就在 config
   的 `[router] listen` 配一个；默认 `127.0.0.1:8787` 是固定值，别与操作员
   实例的托管 router 相撞）。

3. Verify:
   - `GET /health` → `ok`; `/api/summary` → `reachability.ok = true` and
     `execution_bodies` shows acp `ok: true` (`native` stays `ok: false` in
     the sandbox — it needs `SEBAS_AGENT_PROVIDER_API_KEY`; report that
     honestly, don't fix).
   - router `POST /v1/messages` with `{"model":"test",…}` → 200
     `msg_test_debug`; the namespace form `test/<anything>` routes there too.
   - round-trip: `POST /api/sessions` with `{"prompt":"hello","backend":"acp"}`
     (the real request shape — `{"channel","message"}` is silently
     deserialized into an empty placeholder session), then
     `GET /api/sessions/<encoded_key>` → fake-claude's "hello world", status
     Done.
   - Windows Git Bash curl gotcha: non-ASCII text in `-d '…'` is sent as GBK,
     the router's JSON parse fails, and the request dies with a misleading
     502 `no_route` **even though routing is fine** (check `/admin/stats`:
     `routes: 1` means the debug route is present). Use ASCII payloads or
     `-d @file.json` (UTF-8).
   - 用量记录落 `usage.db`（不是 jsonl）；直接查库核对：

     ```bash
     sqlite3 "<SB>/usage.db" \
       "SELECT ts, provider, model, status, input_tokens, output_tokens \
          FROM usage_records ORDER BY id DESC LIMIT 10"
     ```

4. Clean up per rule 4 — every artifact (incl. the state DB) lives inside
   `<SB>`, so deleting the dir is complete.

### What a sandbox can and cannot verify

Verifiable: route surface; channel/socket lifecycle (present while running,
removed on graceful exit); webui↔core connect/reconnect (`reachability` in
`/api/summary` flips `ok`/`cause`); spawn/message round-trips; typed
rejections; wrong-secret refusal (set `SEBAS_CORE_SECRET` explicitly on one
side only). With the fake-claude stub as the ACP agent,
a full session turn completes end-to-end — against synthetic answers, not a
real model. **Not** verifiable without the operator's provider credentials: a
REAL ACP child completing a turn — without the stub, sessions spawn then the
child dies honestly; that is not a channel failure. Report such limits
explicitly instead of marking the task done.

### 真实环境冒烟（operator 手跑，agent 禁触）

沙箱零真实凭据，「真实部署可用」由这一入口负责：`invoke smoke-real`
（close-acceptance-blind-spots，spec「真实环境冒烟入口」）。在真实凭据下对真实
上游完成一次基本回合（注册项目 → 创建会话 → 发消息 → 非错误应答），随路打印
env posture 结论。

- **定位与红线**：operator 手跑。**不进 CI，不由 agent 自动运行**；agent 没有
  真实凭据也不该找——入口凭据缺失即拒绝（非零退出 + 设置指引，不启动任何进程）。
  绝不读取或复制运行实例（`~/.sebas`）的凭据与状态文件。
- **凭据**（二选一，只经环境进入）：A. shell 导出 `ANTHROPIC_AUTH_TOKEN`
  （或 `ANTHROPIC_API_KEY`，可选 `ANTHROPIC_BASE_URL` 指网关）；B.
  `SEBAS_SMOKE_PROVIDER_JSON` 指向一份**专用** provider JSON
  （`{"base_url_anthropic": "https://…", "api_key": "sk-…"}`
  或 `{"api_key_env": "变量名"}`）——指向真实 `~/.sebas` 之下会被拒绝。
- **拓扑**：AGENTS.md 沙箱菜谱的最简单进程形态——单进程 bare core
  （`--webui --webui-port 9877`）+ 真实 `claude` CLI（PATH 查找）。全部
  自有落点（config、dispatch、media、acp、workspace、skills、channel、
  `SEBAS_HOME`）钉进一次性目录
  `sebas-smoke-*`，跑完即毁（`--keep` 留现场调试）。
  不起独立 router：凭据走继承 env（provider 模式 Off），router 不在回合路径
  上，省掉真实凭据落盘。
- **用法**：预置凭据后 `invoke smoke-real`（`--timeout 120` 单回合轮询上限，
  `--keep` 保留现场）；退出码 0 = 通过，非 0 = 拒绝或回合失败。
- **agent 注意**：允许做的是**哑凭据演练**（`sebas fake-provider` 做上游 +
  PATH 垫 `claude` → `fake-claude`），验证配方自身逻辑；面向真实上游的那一次
  必须由 operator 亲手跑。

## QA 验收（qa/，一键）

上线级 e2e 验收环境：`python qa/run.py`（`--keep` 留现场、`--skip-image` 快跑复用镜像）。
退出码即结论，CI 可直接复用；报告落 `qa/reports/<run>/report.md`。结论三态：
**通过 / 通过·须人工裁决（命中豁免，如 schema 迁移）/ 不通过**。

七层（对应 skill 的构建/集成/e2e 三层）：产物镜像（生产 Dockerfile 同管线）→ 后端
`cargo test --workspace` → 前端 `pnpm test` → 进程级旅程 → 验收旅程 → GUI（Playwright
react 装配）→ 产物冒烟（起镜像打 `/health`/登录/注册项目/任务面）。

- **隔离**：命名空间 `qa-sebas`（容器/卷/网络），端口 9890（GUI 装配自带 9893 + 5290 由
  其 webServer 管），凭据只来自 `qa/env/.env.qa`（占位值）；`down -v` 全清。容器内
  `SEBAS_HOME=/root/.sebas-qa`（独立卷），项目目录在 `/work` 卷内。
- **派生而非手搓**：`qa/env/compose.yaml` 派生自生产 `Dockerfile`；`qa/env/Dockerfile`
  只加一个 `git` 层（`bd init` 的硬依赖——runtime 镜像没有 git，容器部署下任务中心
  因此不可用，宿主部署天然有）。`bd` 经 `compose.bd.yaml`、**桩 agent**
  （`qa/env/stub-agent.sh`，只满足 core 启动期的「至少一个可达 agent」校验，spawn 如实
  失败）经 compose 只读挂入——两者都不烘进镜像，产物本体 = 生产同管线镜像。
- **受限网络**：第 1 层在容器内取依赖，daemon 注入的 `socks5h://` 代理 cargo 不认、容器
  又优先解析到不可达的 IPv6 时会静默挂起；用
  `QA_BUILD_NETWORK=host QA_BUILD_PROXY=http://127.0.0.1:<port> python qa/run.py`
  解锁（报告记环境事件，产物不变）。
- **同构度边界**：第 4/5/6 层是 debug 二进制 + Vite 源（既有套件装配），发布形态
  由第 1/7 层守住；产物冒烟不跑会话回合（镜像不带 agent CLI，与生产一致）。
- **覆盖清单**（功能 → 旅程 → 用例）在 `qa/README.md`，每次验收顺手补缺口；已知缺口
  （`KNOWN_GAPS`）与已知间歇（`KNOWN_FLAKES`：GUI 新项目首次认领超时、e2e webui 端口
  TOCTOU）都由 `qa/run.py` 同步进报告——失败时先对号再判缺陷。
- 验收期**不改产品代码**：产品失败如实报告交裁决；环境问题（端口/构建上下文/依赖）
  可就地修并记入报告「环境事件」。

## Skills 仓与 sync（add-agent-skills）

- 仓即文件系统：`[skills] dir`（缺省 `~/.agents/skills`），一 skill 一目录 +
  `SKILL.md` frontmatter。webui Settings → Skills 只是查看与移除的窗口，
  创建/修改走 CLI、git 或社区工具，之后点 Refresh。
- CLI 四动词：`sebas skills list | add <src> | remove <name> | sync`（`-c`
  全局）。`add` 三形态分派：本地目录 / git URL（http(s)、git@、.git 后缀）/
  其余交 `npx skills add`（vercel-labs/skills，落点由它自行决定，不经仓）。
- `sync` 投影语义：方言表本期只有 claude/codex（`~/.claude/skills`、
  `~/.codex/skills`），其余 configured backend 如实报 no placement。仓内条目
  镜像进落点（同名**仓 wins** 覆盖）；落点里名外条目是私产，只计数不动；
  上次投影过、仓里已删的条目随 sync 删除（名册 = 落点里的
  `.sebas-projection.json`，丢了退化为只投影不删除，下轮自愈）。
- **webui 删除只删仓**：backend 里的副本要等下一次 sync 才清理——确认弹窗
  与 CLI 输出都会说明这点。
- gemini 与 opencode 均已实证有 agentskills 同构的 skills 目录（gemini 还把
  `.agents/skills` 当别名发现；opencode 全局发现路径就含 `~/.agents/skills`）
  ——本期方言表不加行，加行留给后续 change（design.md「方言矩阵调研」）。

## Task center（agent-task-center）

项目任务中心 = beads 做存储与协作引擎 + sebas 做薄封装（HTTP API + WS 推送
+ WebUI 看板）。**sebas 不重实现** beads 的 claim / lease / journal / comment：
任务就是项目目录 `.beads/` 里的 issue，状态机 = beads 原生 `open →
in_progress → closed` + `in-review` 标签（`in_review` 不是 status）。

### 外部依赖：`bd` CLI ≥ 1.3.4

- 二进制发现：`SEBAS_BD_BIN` 显式覆盖优先，缺省走 `PATH` 上的 `bd`
  （已验证 `bd 1.3.4`，embedded Dolt 后端，无需 dolt 服务器）。
- 装法（任选）：`CGO_ENABLED=0 go install -tags gms_pure_go
  github.com/steveyegge/beads/cmd/bd@latest`（≥ 1.3.4；module path 是
  `steveyegge/beads`，不是 GitHub 仓库 host `gastownhall/beads`——后者
  `go install` 会报 module path 冲突）或发行包；装完 `bd --version` 自检。
- `bd` 不在 PATH 时：任务面板内联显示安装指引（`bd_not_installed` 503），
  其余 WebUI 面不受影响——不 panic、不假装空列表。
- 总开关：`[service.webui] task_center_enabled = true`（默认 true；关闭时
  任务面 503 并点名该键）。见 `config/config.toml.example`。
- spike 结论与坑（`bd events tail <N>` 位置参数被静默忽略、journal 是
  per-replica、`bd -C` 要求已是 workspace）：`openspec/changes/agent-task-center/spike-report.md`。

### 沙箱菜谱补充（任务中心特有）

1. **项目目录必须在仓库之外。** `bd init` 会**向上发现**祖先 `.beads`：
   在 checkout 内（如 `target/tests/...`）init 会撞到操作员真实的 sebas
   仓库库并中止，随后每条 `bd -C` 都写进**操作员真实库**（11.3 的红线）。
   进程级任务中心旅程因此把项目目录放在 `/tmp/sebas-task-center-*`
   一次性目录，并把 core/webui 的 `SEBAS_WORKSPACE_ROOT` 指过去；`SEBAS_HOME` /
   `HOME` 仍由沙箱钉住，bd 全局状态（`~/.beads`、`~/.config/bd`、`~/.dolt`）
   不出沙箱。
2. **actor 钉定**：`BEADS_ACTOR=<name>` 决定 bd 的默认 actor（沙箱里钉成
   固定人名，claim 的 assignee 断言才确定）；agent 侧用独立
   `bd --actor <kind> …` 进程，竞速才真实。
3. 一键入口：
   - 进程级 e2e：`invoke testsuite-e2e --case task_center`（或
     `cargo test --test testsuite_e2e_test task_center -- --ignored`）——
     项目注册 → 面板首访（惰性 init）→ 建任务 → 认领 → 从任务开会话 →
     fake-claude 回合 → 关闭会话 → 自动进评审 → reviewer 关闭。
   - 验收旅程：`invoke testsuite-acceptance --case task_board`——完整看板
     生命周期 + 人/agent 双主体认领竞速（输家 409 点名赢家）。
   - 两条都用 fake-claude 桩，零真实凭据；`bd` 缺失时用例以明确 panic 报错。

### 手动沙箱冒烟（人跑一遍完整旅程）

```bash
invoke testsuite-webui-sandbox --auth     # 端口 9879，登录 admin / admin
```

注册一个沙箱内项目 → 打开 Tasks 标签（首次访问自动 `bd init`）→ 新建任务
→ 认领 → 从任务详情「Start a session for this task」→ 发一条消息
（fake-claude 应答）→ 关闭会话 → 看板应自动把任务挪到 In review →
以 reviewer 身份 Mark done → 任务落 Done / Cancelled 区。全程看板更新应
亚秒（spec：p95 ≤ 500ms，300ms 轮询）。Ctrl-C 停止并清理沙箱目录。

### Troubleshooting

- **`bd events tail` 报 schema drift / 无法解析的行**：CLI 版本与 DB 的
  journal schema 不匹配（升级或降级 `bd` 之后）。面板上点 **Refresh tasks**
  （`POST /api/projects/{id}/tasks/refresh`）做一次全量 `bd list` 重载，
  轮询循环按新 schema 继续；bug 面（不是版本漂移）再报 issue。
- **`bd dolt pull` 之后任务缺失/陈旧**：journal 是 per-replica 的，远端
  mutation 不在本机 journal 里。点 **Refresh tasks** 重新基线（全量重载 +
  把事件游标钉到 journal 当前 head），这也是 spec「Cross-machine sync
  requires re-baseline」的唯一入口。
- **`bd` 不在 PATH**：面板内联显示安装指引（503 `bd_not_installed` + `bd`
  stderr 原文）；装好后重开任务面板即可，无需重启 sebas。
- **认领 409**：不是错误——beads 的原子 claim 单赢家，响应体 `holder`
  点名持有者；`release` 后回公开队列。
- **沙箱隔离自检**：任务中心旅程全部把项目目录钉在 `/tmp/sebas-task-center-*`，
  真实 `~/.sebas` 与操作员 `bd` 数据零触碰（repo 的 `.beads` mtime 不变）。

## Non-Interactive Shell Commands

`cp`, `mv`, and `rm` may be aliased to `-i` (interactive) mode on some
systems, hanging the agent on a y/n prompt. **Always use non-interactive
forms:**

```bash
cp -f source dest           # NOT: cp source dest
mv -f source dest           # NOT: mv source dest
rm -f file                  # NOT: rm file
rm -rf directory            # NOT: rm -r directory
cp -rf source dest          # NOT: cp -r source dest
```

Other commands that may prompt: `scp` / `ssh` → `-o BatchMode=yes`;
`apt-get` → `-y`; `brew` → `HOMEBREW_NO_AUTO_UPDATE=1`.

<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:970c3bf2 -->
## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- Use `bd` for ALL task tracking — do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd remember` for persistent knowledge — do NOT use MEMORY.md files

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/SYNC_CONCEPTS.md for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:
   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   bd dolt push
   git push
   git status
   ```
5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**
- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.
<!-- END BEADS INTEGRATION -->

<!-- BEGIN BEADS CODEX SETUP: generated by bd setup codex -->
## Beads Issue Tracker

Use Beads (`bd`) for durable task tracking in repositories that include it. Use the `beads` skill at `.agents/skills/beads/SKILL.md` (project install) or `~/.agents/skills/beads/SKILL.md` (global install) for Beads workflow guidance, then use the `bd` CLI for issue operations.

### Quick Reference

```bash
bd ready                # Find available work
bd show <id>            # View issue details
bd update <id> --claim  # Claim work
bd close <id>           # Complete work
bd prime                # Refresh Beads context
```

### Rules

- Use `bd` for all task tracking; do not create markdown TODO lists.
- Run `bd prime` when Beads context is missing or stale. Codex 0.129.0+ can load Beads context automatically through native hooks; use `/hooks` to inspect or toggle them.
- Keep persistent project memory in Beads via `bd remember`; do not create ad hoc memory files.

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/SYNC_CONCEPTS.md for details and anti-patterns.
<!-- END BEADS CODEX SETUP -->


<!-- rtk-instructions v2 -->
# RTK (Rust Token Killer) - Token-Optimized Commands

## Golden Rule

**Always prefix commands with `rtk`**. If RTK has a dedicated filter, it uses it. If not, it passes through unchanged. This means RTK is always safe to use.

**Important**: Even in command chains with `&&`, use `rtk`:
```bash
# ❌ Wrong
git add . && git commit -m "msg" && git push

# ✅ Correct
rtk git add . && rtk git commit -m "msg" && rtk git push
```

## RTK Commands by Workflow

### Build & Compile (80-90% savings)
```bash
rtk cargo build         # Cargo build output
rtk cargo check         # Cargo check output
rtk cargo clippy        # Clippy warnings grouped by file (80%)
rtk tsc                 # TypeScript errors grouped by file/code (83%)
rtk lint                # ESLint/Biome violations grouped (84%)
rtk prettier --check    # Files needing format only (70%)
rtk next build          # Next.js build with route metrics (87%)
```

### Test (60-99% savings)
```bash
rtk cargo test          # Cargo test failures only (90%)
rtk go test             # Go test failures only (90%)
rtk jest                # Jest failures only (99.5%)
rtk vitest              # Vitest failures only (99.5%)
rtk playwright test     # Playwright failures only (94%)
rtk pytest              # Python test failures only (90%)
rtk rake test           # Ruby test failures only (90%)
rtk rspec               # RSpec test failures only (60%)
rtk test <cmd>          # Generic test wrapper - failures only
```

### Git (59-80% savings)
```bash
rtk git status          # Compact status
rtk git log             # Compact log (works with all git flags)
rtk git diff            # Compact diff (80%)
rtk git show            # Compact show (80%)
rtk git add             # Ultra-compact confirmations (59%)
rtk git commit          # Ultra-compact confirmations (59%)
rtk git push            # Ultra-compact confirmations
rtk git pull            # Ultra-compact confirmations
rtk git branch          # Compact branch list
rtk git fetch           # Compact fetch
rtk git stash           # Compact stash
rtk git worktree        # Compact worktree
```

Note: Git passthrough works for ALL subcommands, even those not explicitly listed.

### GitHub (26-87% savings)
```bash
rtk gh pr view <num>    # Compact PR view (87%)
rtk gh pr checks        # Compact PR checks (79%)
rtk gh run list         # Compact workflow runs (82%)
rtk gh issue list       # Compact issue list (80%)
rtk gh api              # Compact API responses (26%)
```

### JavaScript/TypeScript Tooling (70-90% savings)
```bash
rtk pnpm list           # Compact dependency tree (70%)
rtk pnpm outdated       # Compact outdated packages (80%)
rtk pnpm install        # Compact install output (90%)
rtk npm run <script>    # Compact npm script output
rtk npx <cmd>           # Compact npx command output
rtk prisma              # Prisma without ASCII art (88%)
rtk uv run <cmd>        # Compact uv project command output
```

### Files & Search (60-75% savings)
```bash
rtk ls <path>           # Tree format, compact (65%)
rtk read <file>         # Code reading with filtering (60%)
rtk grep <pattern>      # Search grouped by file (75%). Format flags (-c, -l, -L, -o, -Z) run raw.
rtk find <pattern>      # Find grouped by directory (70%)
```

### Analysis & Debug (70-90% savings)
```bash
rtk err <cmd>           # Filter errors only from any command
rtk log <file>          # Deduplicated logs with counts
rtk json <file>         # JSON structure without values
rtk deps                # Dependency overview
rtk env                 # Environment variables compact
rtk summary <cmd>       # Smart summary of command output
rtk diff                # Ultra-compact diffs
```

### Infrastructure (85% savings)
```bash
rtk docker ps           # Compact container list
rtk docker images       # Compact image list
rtk docker logs <c>     # Deduplicated logs
rtk kubectl get         # Compact resource list
rtk kubectl logs        # Deduplicated pod logs
```

### Network (65-70% savings)
```bash
rtk curl <url>          # Compact HTTP responses (70%)
rtk wget <url>          # Compact download output (65%)
```

### Meta Commands
```bash
rtk gain                # View token savings statistics
rtk gain --history      # View command history with savings
rtk discover            # Analyze Claude Code sessions for missed RTK usage
rtk proxy <cmd>         # Run command without filtering (for debugging)
rtk init                # Add RTK instructions to CLAUDE.md
rtk init --global       # Add RTK to ~/.claude/CLAUDE.md
```

## Token Savings Overview

| Category | Commands | Typical Savings |
|----------|----------|-----------------|
| Tests | vitest, playwright, cargo test | 90-99% |
| Build | next, tsc, lint, prettier | 70-87% |
| Git | status, log, diff, add, commit | 59-80% |
| GitHub | gh pr, gh run, gh issue | 26-87% |
| Package Managers | pnpm, npm, npx | 70-90% |
| Files | ls, read, grep, find | 60-75% |
| Infrastructure | docker, kubectl | 85% |
| Network | curl, wget | 65-70% |

Overall average: **60-90% token reduction** on common development operations.
<!-- /rtk-instructions -->
