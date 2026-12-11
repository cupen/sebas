# Agent Instructions

This project uses **bd** (beads) for issue tracking. Run `bd prime` for full workflow context.

本文所有 `invoke …` 入口需要 `invoke` 在 PATH 上（`pipx install invoke` / `pip install invoke` / 系统包）——与 `make` 同级，不是项目依赖。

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

## Crate 速查表（单进程工作台）

| Crate | 定位 |
|---|---|
| `sebas-domain` | 中立共享域层：跨角色域概念的唯一定义处（准入：≥2 个 crate 需要 + 角色中立）；驱动词表 `driver::{DriverEvent, DriverCommand}` 也在这里。 |
| `libactor`（`crates/libactor`） | **core 的通用执行库**（唯一提供者）：`Actor`/`ActorRef`/`ActorCell`（命名线程 + 有界 mailbox + 单命令枚举 + 类型化回复）与 `ActorPool`（N 个同构 worker，轮询 / 按 key 分片 / 扇出；并行度 = worker 数）。无 `sebas-` 前缀的叶子 crate（`cargo tree -p libactor` 不得出现 sebas-*），任何组件都可复用；`sebas-db` 的单写库写者是首个实现。**不替代 tokio**：I/O 并发仍走 tokio，这里只提供串行所有权与可预测并行。 |
| `sebas-db` | **持久层 runtime**（唯一提供者）：连接配方（WAL + busy_timeout=5s + foreign_keys=ON）、schema 原语与启动同步、基于 `libactor` 的单写 actor（`StateWriter`/`StateHandle`）、泛型 `Record` trait。**域无关**：不知道任何域表/域类型；叶子 crate（`cargo tree -p sebas-db` 不得出现 sebas-*，机械断言在 `tests/persistence_runtime_test.rs`）。 |
| `sebas-models` | core 各表的 **ActiveRecord struct**（一表一 struct、一行一实例）+ 返回 struct 实例的域查询。依赖 `sebas-db`/`sebas-domain`。 |
| 根 crate `sebas_state` | 域接线：五表注册表（core 五表的手写 DDL 只在这里；webui 自有库 `auth.db` 的 DDL 归其写入者 crate `sebas-webui/src/auth_repo.rs`）、`DbStateEngine`（dispatch 端口实现）、`StateWriter` 域包装、PersistedState/CardConfig 存储胶水。 |
| `sebas-llm` | **叶子 crate**（`cargo tree -p sebas-llm` 不得出现 `sebas-*`）：Anthropic / OpenAI wire、`Message`/`ContentBlock`/`Usage`/`LlmRequest`/`LlmEvent`、`trait LlmClient`、SSE 解析与脚本化 fake。 |
| `sebas-provider` | provider 条目契约（`base_url` / `api_key` / `models` 三必填字段 + 可选 `model_facts`，唯一校验处）与探测（清单抓取 + 单模型检查 `check_model`）；`test/<scenario>` 场景模型与 `sebas fake-provider`（`--listen` / `--journal` / `--scenario`）都在这里（wire 已归 `sebas-llm`）。前端模型目录与本地用量之外，provider 真值只有状态库注册表。 |
| `sebas-webui` | 浏览器唯一客户端：React 前端 + JSON HTTP API + WebSocket。鉴权按 `[service.webui] auth` 模式串可选：缺省/`""` 不开（Host 护栏 + WS 同源）、`"rbac"` 多账户四角色 + 密码（`auth.db` 归本 crate：`auth_repo.rs` + `user_store.rs`）、`"token"` 单 token 视为 root；行 struct 按写入者归属。 |
| `sebas-acp` | 通用 ACP 会话驱动（agent-client-protocol v1 over stdio，任何 ACP CLI 都能接）；`claude` 桥已停放到 `drafts/claude-bridge/`。 |
| `sebas-dispatch` | 会话调度与状态（`DispatchHandle`、会话表、用量账本写入者）。 |
| `sebas-agent` | 内置 `sebas` 内核（pi 形状 + object style）：`Agent`（有状态）+ `trait Tool` 六件套 + `trait AgentHooks` + `Arc<dyn Policy>`、四种控制面模式、bash 沙箱；v1 内核停放在 `drafts/sebas-agent-v1/`。 |
| `sebas-channels` | 中立通道适配器抽象（本期无 IM 实现；保留类型给 drafts 恢复用）。 |
| `sebas-schema-derive` | 编译期 schema 提取：Row struct 即建表事实源。 |

停放区 `drafts/`（与 `src/`、`crates/` 平级，不在 workspace `members` 内）：`claude-bridge/`（Claude CLI 桥）、`sebas-agent-v1/`（v1 内核）、`xtask/`。恢复时先挪回再接线，别把草稿当现行实现。

准入规则（extract-sebas-db，spec `persistence-runtime`）：

1. **任何组件要开 SQLite，连接一律从 `sebas_db::conn` 取**，不得本地拼
   pragma；schema 同步/版本戳只用 `sebas_db::schema`，工作区内不允许第二份
   表 diff 或版本机制实现。
2. **标准 CRUD 零手写 SQL**：表 struct 挂 `#[derive(SchemaColumns,
   ActiveRecord)]`（生成 save/find/all/delete，复合主键生成 find_by/
   delete_by），定义在消费方 crate（core 表在 `sebas-models`）；非标准查询
   （排序、聚合、按非键列条件）可手写 SQL，但必须返回表 struct 实例或标量，
   禁止 `Map<String, Value>` 式无类型载体。
3. **模式统一、归属按写入者**：各库的行 struct 定义在写入者 crate（usage
   账本在根 crate 的 `usage_local`，webui 的 store 行在 `sebas-webui`），
   不集中塞 `sebas-models`；多表原子性经 `StateHandle::exec` 闭包
   （unit-of-work）表达。
4. **事务行为调用方自选**：settings.db / projects.db（single-state-dir 分层
   库）走单写线程 + 默认 deferred。`auth.db`（仅 `[service.webui] auth =
   "rbac"` 时存在）由 webui crate 自有连接持有（单 `Connection` + `Mutex`），
   不经 `StateWriter` 单写 actor。
5. **actor 执行模型的唯一定义处是 `libactor`**：需要「单线程所有者 + 有界
   mailbox + 类型化回复」或同构并行池（`ActorPool`）的组件依赖 `libactor`，
   不得再手写线程/mpsc/oneshot 循环；`sebas-db` 只是把数据库写者实现成
   `Actor`，不复制执行模型。

### 二期移出与草稿索引

router / watchdog（自更新与监督）/ 远程节点 / 飞书 IM /
跨进程通道与 IPC 协议面均属二期，已整体移出产品：对应子命令是隐藏拒绝桩，
进程拓扑只有一个 `sebas`。多用户登录与 RBAC 已按 `restore-webui-auth` 抬回为
可选模式（`sebas auth` 子命令与 `[service.webui] auth` 模式串）。规格原样保存在
`openspec/drafts/`（索引：[README](openspec/drafts/README.md)），恢复时先从
`drafts/specs/` 移回 `openspec/specs/` 再写增量 change，别把草稿当现行规格。
跟进项（bd issue id 与两个待裁决设计问题）见
`openspec/changes/archive/2026-12-02-lean-workbench-phase1/implementation-log.md` 的 5.7 节。

## Frontend/Backend Integration Testing (联调)

Backend changes count as done only after verification against the real
frontend. Division of labor:

- **Frontend**: the operator runs `pnpm run dev` in `crates/sebas-webui/frontend`
  (Vite on `127.0.0.1:5273`, strictPort); HMR auto-applies edits — never
  start/stop/reconfigure that server yourself. For your own verification use
  `pnpm run dev:sandbox` instead.
- **Backend**: build and run it yourself (`cargo build`), in a **sandbox**.

### Sandbox rules (never touch the operator's real instance)

The operator's real sebas (AppImage, port **9797**, real `~/.sebas` /
`~/.config/sebas` / provider credentials) is off-limits: never restart it,
bind its ports, read/copy its credentials, or point sandbox processes at its
files.

**WebUI sandbox shortcut**: `invoke testsuite-webui-sandbox` starts a
throwaway single-process workbench on port **9879** (sandbox-local
`SEBAS_HOME`/`HOME`, no auth mode configured — the harness leaves `auth` unset).
`--native` selects the native assembly; Ctrl-C stops it and deletes the
sandbox dir. The same harness serves Playwright (`invoke
testsuite-webui-server`, main suite 9899 / native 9894 / react 9893 /
dead-core 9895); all of it lives in tasks.py.

1. Keep every sandbox path under one throwaway dir (e.g. `/tmp/sebas-itest/`)
   and override **all** defaults that would fall back to the real `~/.sebas`:

   - config `-c` path (with `SEBAS_HOME` pinned the default resolves to
     `<SEBAS_HOME>/config.toml`), with `[media] download_dir`, `[skills] dir`
     (defaults to the real `~/.agents/skills` — pin it or `GET /api/skills`
     scans the operator's real store; reading is already out of bounds), and
     `[service.webui] host/port` (port ≠ 9797, e.g. 9877) all set inside it.
     `[acp.agents.<name>]` accepts exactly `driver`, `command` (argv 数组),
     `startup_timeout_secs`, `idle_kill_secs`, `display` — `path` / `args` /
     `sessions_dir` / `work_dir` are gone, and `driver = "claude"` /
     `driver = "pi"` are **rejected at parse** with a message naming the tag.
     `[dispatch] state_file` is retired: the session map lives in the state
     store's `projects.db`; a leftover key is rejected at parse time.
   - `[workspace] root` pointing at the sandbox dir (env
     `SEBAS_WORKSPACE_ROOT` overrides). It is the single boundary for project
     register/list, session detail/message/switch, and browse-dirs; left unset
     it falls back to the process cwd with a startup warn.
   - env: **one home variable** (`SEBAS_HOME`) pins every sebas-owned location
     — the layered databases `settings.db` (providers / agents / settings) and
     `projects.db` (projects / session_map), plus `archive.json`, the config
     default (`<SEBAS_HOME>/config.toml`), the media cache
     (`cache/downloads`) and `usage_local.db`. Per-file variables
     (`SEBAS_SETTINGS_DB`, `SEBAS_PROJECTS_DB`, `SEBAS_ARCHIVE_PATH`) are
     optional explicit overrides — not mandatory pins. `SEBAS_STATE_DIR` is a
     **legacy alias** (still honored, startup warns; `SEBAS_HOME` wins when
     both are set). Retired: `SEBAS_STATE_DB`, `SEBAS_PROJECTS_PATH`,
     `SEBAS_CORE_SECRET` (there is no core channel or secret any more) —
     exporting them changes nothing.
     Keep `HOME` pinned too (skills sync targets resolve through home).

   What a sandbox must NOT configure: `[router]`, `[watchdog.*]`, `[feishu]`,
   `[node_link]`, `[service.core]` — all retired. Parsing still succeeds but
   every ignored key is named in one startup warning; delete them for silence.
   Two `[service.webui]` keys are **not** tolerated but rejected at parse
   (non-zero exit, message names the legal values): `enabled` (deleted — the
   web UI is always on) and an `auth` value that is not a mode string
   (`""` / `"rbac"` / `"token"`). A sandbox that wants a login gate sets
   `auth = "rbac"` plus `SEBAS_WEBUI_AUTH_DB` (and `sebas auth add <name>` or
   `SEBAS_WEBUI_USER` / `SEBAS_WEBUI_PASSWORD`), or `auth = "token"` plus
   `SEBAS_WEBUI_TOKEN`; with no auth mode a non-loopback `--host` needs
   `--allow-non-loopback-bind` (or `[service.webui] allow_non_loopback_bind`).

2. Run the workbench the way packaging does — one process, no subcommands:

   ```bash
   cargo build
   SEBAS_HOME=/tmp/sebas-itest \
     target/debug/sebas -c /tmp/sebas-itest/config.toml \
     --host 127.0.0.1 --port 9877 > /tmp/sebas-itest/sebas.log 2>&1 &
   ```

   With `SEBAS_HOME` pinned, `-c` may be omitted (the config default resolves
   to `<SEBAS_HOME>/config.toml`) — the recipe keeps the explicit `-c` to
   guard against a mis-pinned home. Default bind is `127.0.0.1:9797`; always
   pass `--port` in a sandbox.

   `sebas run` is the same entry point in subcommand form (one process, no
   supervisor): `sebas run -c <path> --host … --port …` is equivalent, and the
   flags are accepted on either side of `run` (the one after `run` wins). The
   other former subcommands (`core`, `webui`, `router`, `ctl`, …) stay refused.

   `sebas shell` is a **client** of that running workbench, never a second boot
   form: it drives only the HTTP JSON API (verbs: `status` / `about` / `env` /
   `whoami` / `new` / `message` / `watch` / `approvals` / `projects` / `fs` /
   `sessions` / `archive` / `usage` / `providers` / `agents` / `skills` /
   `tasks`), and **never** starts, stops or supervises a workbench, opens a
   state database, or writes a file. Address discovery is four levels:
   `--url` > `SEBAS_SHELL_URL` > `-c` config `[service.webui] host/port` >
   `127.0.0.1:9797` (the host must be an IP literal or `localhost`). Auth
   follows the workbench mode: `SEBAS_WEBUI_TOKEN` for `token`, or
   `SEBAS_SHELL_USER` / `SEBAS_SHELL_PASSWORD` (or `--user` +
   `--password-stdin`, password never in argv) for `rbac` — one login per
   process. Exit codes: 0 success / 1 rejected-or-failed / 2 usage / 3 parked
   on an approval / 4 unreachable / 5 auth / 6 wait timeout.

3. Verify over HTTP on the sandbox port (`/health`, `/api/summary`,
   `/api/sessions`, `POST /api/sessions` + `/{key}/message`), and/or open
   `http://127.0.0.1:<sandbox-port>/` — `cargo build` bakes the current
   `frontend/dist` into the binary, so the sandbox serves the real UI.

4. Clean up: SIGTERM the workbench, delete the sandbox dir, confirm the port
   is free. Every artifact (state DBs, logs, sessions, usage ledger) lives
   inside `<SB>`, so deleting the dir is complete.

`GET /api/summary` carries a `reachability` block (the core-connection
indicator, same word list the UI banner uses); `execution_bodies` is an
**array** of `{name, ok, cause}` objects reporting per-body availability,
where `name` is `"acp"` or `"sebas"` and `cause` is `null` when the body is
available. The `sebas` body is `ok: false` until a provider is registered —
report that honestly. The `acp` body is `ok: false` while the agent catalogue
(config seeds ∪ live store rows, built-in `sebas` excluded) is empty — an
individual agent's missing binary is still reported per row by `/api/agents`
(`reachable: false`).

### Sandbox debug recipe (proven end-to-end, agent-runnable)

一键自动化：本菜谱已固化为进程级 e2e 套件——`invoke testsuite-e2e`（构建 + 跑
`tests/testsuite_e2e_test.rs`；单用例 `invoke testsuite-e2e --case <name>`）或
`cargo test --test testsuite_e2e_test -- --ignored`。验收套件（旅程级，覆盖面
见 `tests/acceptance/COVERAGE.md`）：`invoke testsuite-acceptance` 或
`cargo test --test testsuite_acceptance_test -- --ignored`。

两个零凭据插件让沙箱跑完整回合：

- **`fake-acp-agent` 桩**（`crates/sebas-acp/tests/bin/fake-acp-agent.rs`；
  `cargo build -p sebas-acp --bin fake-acp-agent` 产出
  `target/debug/fake-acp-agent`）：把 `[acp.agents.<name>]` 的
  `driver = "acp"` + `command` 指向它，ACP 会话即可完成完整回合，应答是合成
  文案。剧本由**触发词**驱动（prompt 按非字母数字边界切 token，任一 token 命中
  即触发）：`perm`（单审批）、`parallel`（两个审批同时在飞）、`drip` / `stream`
  （增量帧）、`flood`（1200 帧）、`table`（单帧富 markdown）、`hang` / `stall`
  （只有 `session/cancel` 或 stall 看门狗能收）、`refuse`（非终态，会话仍可用）、
  `crash`（一帧后子进程崩死 → 终态错误，会话转 dormant）。无触发词时按
  `--scenario` 应答（`load-ok` 默认 / `unavailable` / `load-fails` / `empty` /
  `thinking` / `slow` / `tool-loop` / `unreachable`），默认回复
  `echo:<session_id>`。**注意 token 匹配会传染**：后续消息里只要含触发词就会再
  触发（例如取消后的跟进消息写 `after hang` 会再次挂住）。完整契约（flag 与
  journal 行形状）见该文件顶部的文档注释——改剧本前先读它。
- **`sebas fake-provider`**（`sebas-provider` 内的独立子命令）：真听
  Anthropic `/v1/messages` 的假上游，bind 后 stdout 打 `fake-provider
  listening addr=127.0.0.1:<port>`。把 provider 经 BFF
  `POST /api/providers`（哑 key、`base_url` 指该 addr、`models` 带至少一个
  模型 id）登记进状态库，`agent = "sebas"`（内置内核）会话就能跑真实回合
  路径。内置规则零剧本驱动标准工具环（带 tools 无 tool_result →
  tool_use；有 → 终文本），秒回也让限流场景确定性复现。
  `--journal <path>` 逐行 NDJSON 记 method/path/headers/body，透传断言（key
  注入、hop-by-hop 不泄漏）全部离线读它完成。**journal 明文记 header——只应
  指向 dummy key 的 fake 上游，绝不可把生产凭据指过去。**
- **进程内 fake provider（零进程 / 零端口 / 零凭据）**：不需要 journal 或
  `--scenario` 剧本时用它代替上面的假上游——应答形状逐字同源（同一张场景表 +
  同一套内置工具环规则），只是传输换成内存帧，解析仍走真实 SSE 链。两种激活面：
  - provider 级：`POST /api/providers` 登记 `{"name":"fake","base_url":"fake://"}`
    ——**无端点、无 `api_key`** 即可解析，内置内核立即可达（无需重启）。
    `models` 可选：声明则按模型面走场景模型；不声明则默认模型落非场景 id
    `fake-provider` → 内置工具环规则（与既有「故意不登记模型面」的 e2e 形状一致）。
  - model 级：任意 provider 上把模型名写成 `fake` / `fake/<scenario>`，该回合走
    进程内 fake（`test/*` **不**拦截——真实 provider 上仍照常出网并如实失败）。
  - 探测面：fake 行没有上游，`POST /api/providers/{name}/probe` 直接回九个场景
    模型清单，零网络。fake 行不产 auto-title（标题路径需要 HTTP 端点）。
  - 人工沙箱：`invoke testsuite-webui-sandbox --fake`（或 `TESTSUITE_FAKE=1`）起
    一个内置内核可达、只有工作台一个进程的验收沙箱（与 `--native` 同时给出时以
    `--fake` 为准）。
  - 边界：Settings → Models 表单可以直接建 fake 行（Base URL 填 `fake://`、API Key
    留空）；`config.toml` 的 `[provider.*]` 只是表单种子、不喂内核。
  - 抓取入口：模型区标题旁的「从 URL 抓取模型」——编辑态打已存行
    （`POST /api/providers/{name}/probe`，不按角色执法），新建态打未落库草稿
    （`POST /api/providers/probe-draft`，只带表单里的端点与明文 key，调用者自带
    端点等于任意拨号，故挂 `settings.manage`）。两者都**不落库**，失败回净化原因
    且不动草稿。

场景模型（`test/<scenario>`）住在 `sebas-provider`：请求体的 `model` 决定应答
形状，未知场景回落到 bare `test` 的 echo，零凭据、零外呼、形状确定——
**工作台行为类验收默认用它**（载体是上面的进程内 fake 或 `sebas fake-provider`
独立上游；native 浏览器装配见 `playwright.native.config.ts`
+ `TESTSUITE_NATIVE=1`；进程级 journey 在 `tests/testsuite_e2e_test.rs`）：

| 模型 | 用途 | 确定性形状 |
|---|---|---|
| `test`（bare） | 冒烟/echo 面 | 固定文案 + 回显用户消息，usage 全零 |
| `test/text` | 纯正文回合（对话连续性、模型切换对照） | 单 text 块，echo = 最后一条用户消息原文 |
| `test/long` | 流式背压/增量呈现/流式中取消 | 固定长文（>1000 字符），按 32 字符窗口滴流下发 |
| `test/thinking` | thinking 呈现形态 | thinking 块（带 signature）+ 正文，块序 thinking → text |
| `test/tool-use` | 单工具环（权限 → 执行 → tool_result → 终文本） | 首个声明工具的 tool_use（input = `mkdir -p .sebas-probe`）→ 终文本 |
| `test/tools-parallel` | 并行审批卡片各自独立 | 一回合发出全部声明工具的 tool_use（input 各异） |
| `test/full` | 混排块序（thinking + 正文 + tool_use） | thinking → text → tool_use；终文本轮不带 thinking |
| `test/empty` | 零输出回合通知路径 | 零 content 块、`end_turn`，usage 全零 |
| `test/error` | 失败呈现 + 会话可用性 | HTTP 5xx + `api_error`（OpenAI 家族为对应错误形状），内置内核不重试 |

**内置 `sebas` 内核的沙箱要点**（own-sebas-agent 4b）：

- **可达性只看 provider 注册表**（`settings.db` providers）：至少一个 provider
  能解析出 `base_url`（+ 可选 key）与模型面（或声明 `base_url = "fake://"` 的
  进程内 fake——见上）即可达；
  空注册表 → `/api/summary` 的 `sebas` body
  `ok: false`、`POST /api/sessions` 409，cause 指向 Settings → Models（不提
  安装、二进制或 env 变量名）。**注册后无需重启**：provider 槽位是活的，
  下一条请求即可用。
- **凭据只走内存**：解析出的 key 经 `ResolvedProvider::llm_client` 注入内核，
  不进子进程 env、不进 argv（产品里已没有需要 provider env 的子进程）。
  已知限制：key 本身**明文**存在状态库 `settings.db`（库文件 0600、状态目录
  0700，整库备份同样收紧）——加密落盘未做。
- **权限四档**：`ask` 全问、`edit` 只放行文件改写、`allow` / `auto` 不问；非法
  档位 400 并点名合法词汇。

1. `mkdir -p` every dir the config references (`[media] download_dir`,
   `[skills] dir`, `[workspace] root`) then write `<SB>/config.toml`. The
   canonical, fully commented example lives at
   `config/config.toml.example`; a minimal sandbox config is:

   ```toml
   [acp]
   default = "sebas"                     # 内置内核；ACP 桩只是可选的第二个 agent

   [acp.agents.fakeacp]
   driver = "acp"
   command = ["<repo>/target/debug/fake-acp-agent", "--journal", "<SB>/journal.jsonl"]
   # 另一个剧本 agent（例：thinking 形状）：
   # [acp.agents.fakethinking]
   # driver = "acp"
   # command = ["<repo>/target/debug/fake-acp-agent", "--scenario", "thinking"]

   [media]
   download_dir = "<SB>/downloads"

   [workspace]
   root = "<SB>"

   [skills]
   dir = "<SB>/agents-skills"

   [service.webui]
   host = "127.0.0.1"
   port = 9877

   [provider.sandbox]            # optional; seeds the Settings → Models form
   base_url = "https://api.anthropic.com"
   api_key = "sk-sandbox-dummy"
   models = ["claude-sonnet-4-5"]
   ```

   `[acp.agents.*]` is only a **seed** source: startup imports entries into
   the state database agents table (an existing store row wins). Add/remove/
   edit agents in Settings → Agents; changes take effect without a restart and
   are never written back to config.

2. Start ONE process (see recipe step 2 above). There is no second process,
   no router, no secret file, no control socket.

3. Verify:
   - `GET /health` → `ok`; `/api/summary` → `execution_bodies` 有 `acp` 与
     `sebas` 两个 body（`sebas` 在无 provider 时如实 `ok: false`）。
   - ACP 桩回合：先 `POST /api/projects`（`{"path":"<SB>/work"}`）拿
     `project_id`，再 `POST /api/sessions`
     `{"project_id":"<id>","agent":"fakeacp","prompt":"hello"}` →
     `GET /api/sessions/<encoded_key>` 里出现 `echo:<session_id>`、终态 Done。
     **`agent` 必填（agent id 或 `"sebas"`）、`project_id` 必填；旧 `backend`
     字段被显式拒绝（400）**。未知 agent id 不是 400：会话照建，随后转
     `spawn-failed` 并在转录里点名该 id。
   - 内置内核回合：`sebas fake-provider --listen 127.0.0.1:0` 起假上游，经
     `POST /api/providers` 登记后 `agent = "sebas"` 建会话（**无需重启**）。
   - 用量记录落 SQLite（`usage_local.db`，不是 jsonl）；直接查库核对：

     ```bash
     sqlite3 "<SB>/usage_local.db" \
       "SELECT ts, provider, model, status, input_tokens, output_tokens \
          FROM local_usage_records ORDER BY id DESC LIMIT 10"
     ```

4. Clean up per rule 4.

### What a sandbox can and cannot verify

Verifiable: the single-process boot path; HTTP surface; spawn/message
round-trips; typed rejections; provider registration and the fake-provider
passthrough (`--journal`); built-in `sebas` kernel turns, approvals, mode/model
switching and cancellation against the fake upstream; `GET /api/summary`
execution-body status. With `fake-acp-agent` as an ACP agent, a full session
turn completes end-to-end — against synthetic answers, not a real model.
**Not** verifiable without the operator's provider credentials: a REAL ACP
child completing a turn — without the stub, sessions spawn then the child dies
honestly; that is not a wiring failure. Report such limits explicitly instead
of marking the task done.

### 真实环境冒烟（operator 手跑，agent 禁触）

沙箱零真实凭据，「真实部署可用」由这一入口负责：`invoke smoke-real`
（close-acceptance-blind-spots，spec「真实环境冒烟入口」）。在真实凭据下对真实
上游完成一次基本回合（注册 provider → 注册项目 → 创建会话 → 发消息 → 非错误
应答）。回合跑在**内置 `sebas` 内核**上。

- **定位与红线**：operator 手跑。**不进 CI，不由 agent 自动运行**；agent 没有
  真实凭据也不该找——入口凭据缺失即拒绝（非零退出 + 设置指引，不启动任何进程）。
  绝不读取或复制运行实例（`~/.sebas`）的凭据与状态文件。
- **凭据**（二选一）：A. shell 导出 `ANTHROPIC_AUTH_TOKEN`（或
  `ANTHROPIC_API_KEY`）+ `ANTHROPIC_MODEL`（provider 行必须带模型面），可选
  `ANTHROPIC_BASE_URL` 指网关（缺省官方 `https://api.anthropic.com`）；B.
  `SEBAS_SMOKE_PROVIDER_JSON` 指向一份**专用** provider JSON
  （`{"base_url": "https://…", "api_key": "sk-…", "models": ["…"]}`）——指向
  真实 `~/.sebas` 之下会被拒绝。两份都只作为**取值来源**：冒烟经
  `POST /api/providers` 把它们登记成状态库里的 provider 行，**不再**把
  `ANTHROPIC_*` 继承给工作台进程。
- **拓扑**：单进程工作台——一个 `sebas -c … --host 127.0.0.1 --port 9877`
  进程，**没有** claude CLI，也没有任何第二个进程。`config.toml` 不写 `[acp]`
  段：`acp.default` 缺省回退内置 `sebas` 内核（进程内、不探测第三方二进制）。
  全部自有落点（config、settings.db、projects.db、media、workspace、skills、
  `SEBAS_HOME` 与 `HOME`）钉进一次性目录 `sebas-smoke-*`，跑完即毁（`--keep`
  留现场调试）。
- **凭据落盘点（诚实说明）**：内置内核只读状态库 provider 注册表，所以密钥会
  **写进一次性 `settings.db`**，随目录删除而消失。它不是「只经环境、不落盘」——
  只有那个临时目录是唯一的落盘点，真实 `~/.sebas` 不受影响。
- **用法**：预置凭据后 `invoke smoke-real`（`--timeout 120` 单回合轮询上限，
  `--keep` 保留现场）；退出码 0 = 通过，非 0 = 拒绝或回合失败。
- **agent 注意**：允许做的是**哑凭据演练**——起 `sebas fake-provider
  --listen 127.0.0.1:0`，把它的 `http://127.0.0.1:<port>` 写进一份位于
  `~/.sebas` 之外的 provider JSON（`api_key` 用假值、`models` 给一个模型 id），
  再 `SEBAS_SMOKE_PROVIDER_JSON=<该 JSON> invoke smoke-real`。这验证的是配方
  自身逻辑（登记、建会话、收尾）；面向真实上游的那一次必须由 operator 亲手跑。

## QA 验收（qa/，一键）

> **目录已删除（2026-12-07）**：`qa/` 整体移除（12 个追踪文件 + 5 次历史报告）。
> 本节原样保留为**重建配方**——重建前不要按此执行。现行验收走 `invoke testsuite-*`
> 与 `tests/acceptance/COVERAGE.md`；`qa-acceptance` skill 不依赖 `qa/` 路径。

上线级 e2e 验收环境：`python qa/run.py`（`--keep` 留现场、`--skip-image` 快跑复用镜像）。
退出码即结论，CI 可直接复用；报告落 `qa/reports/<run>/report.md`。结论三态：
**通过 / 通过·须人工裁决（命中豁免，如 schema 迁移）/ 不通过**。

七层（对应 skill 的构建/集成/e2e 三层）：产物镜像（生产 Dockerfile 同管线）→ 后端
`cargo test --workspace` → 前端 `pnpm test` → 进程级旅程 → 验收旅程 → GUI（Playwright
react 装配）→ 产物冒烟（起镜像打 `/health`/注册项目/任务面，镜像默认不配 auth 模式）。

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
  per-replica、`bd -C` 要求已是 workspace）：
  `openspec/changes/archive/2026-12-02-agent-task-center/spike-report.md`。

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
   `bd --actor <kind> …` 进程，竞速才真实。**auth 模式会改写这条**：
   `auth = "rbac"` 时工作台把浏览器调用者的会话用户名作为
   `bd --actor <username>` 下发，并按 issue 的 `reviewer` 元数据执法 close
   （调用者名字落在 agent 目录里却不是该任务的 reviewer → 403，`bd close`
   一次都不调；人类恒放行），assignee / reviewer 词表并入已注册用户名；
   `auth` 未配置与 `"token"` 模式没有用户名，close 不做身份裁决（与无登录期
   完全一致）。
3. 一键入口：
   - 进程级 e2e：`invoke testsuite-e2e --case task_center`（或
     `cargo test --test testsuite_e2e_test task_center -- --ignored`）——
     项目注册 → 面板首访（惰性 init）→ 建任务 → 认领 → 从任务开会话 →
     fake-acp-agent 回合 → 关闭会话 → 自动进评审 → reviewer 关闭。
   - 验收旅程：`invoke testsuite-acceptance --case task_board`——完整看板
     生命周期 + 人/agent 双主体认领竞速（输家 409 点名赢家）。
   - 两条都用 fake-acp-agent 桩，零真实凭据；`bd` 缺失时用例以明确 panic 报错。

### 手动沙箱冒烟（人跑一遍完整旅程）

```bash
invoke testsuite-webui-sandbox           # 端口 9879，auth 未配置（单进程工作台）
```

注册一个沙箱内项目 → 打开 Tasks 标签（首次访问自动 `bd init`）→ 新建任务
→ 认领 → 从任务详情「Start a session for this task」→ 发一条消息
（fake-acp-agent 应答）→ 关闭会话 → 看板应自动把任务挪到 In review →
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
