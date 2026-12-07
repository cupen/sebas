## REMOVED Requirements

### Requirement: HTTP route surface

**Reason**: 内置执行体改名 `native` → `sebas` 后，agent 目录 scenario `agents catalog lists configured agents and native` 随之改名，按工具规则改名必须退役旧标题。

**Migration**: 由新要求「HTTP route surface and agent catalog」整体接替；路由面、退役端点与 workspace root 约束原样保留。

### Requirement: Honest session rejection causes

**Reason**: 内置执行体改名 `native` → `sebas` 后，scenario `native 缺凭据的拒绝不再误报核心不可达` 随之改名。

**Migration**: 由新要求「Session rejection causes are stated honestly」整体接替；指名执行体与真实原因、禁用「核心不可达 / 通道断开」类别的语义不变。

### Requirement: 不可用 agent 的禁用提示如实

**Reason**: 内置执行体改名 `native` → `sebas` 后，两条 scenario（`native 禁用提示指向真实启用条件`、`配置 provider 不改变 native 可用性`）随之改名。

**Migration**: 由新要求「不可用 agent 的禁用提示如实且指向启用条件」整体接替；禁用提示如实指向真实启用条件的语义不变。

### Requirement: Session backend seam

**Reason**: 该要求的「补充」段与多条 scenario 以 `fake-claude` 沙箱为端到端载体（含 scenario 名 `startup-failure banner via fake-claude sandbox`），而 `claude` 桥随 `sebas-acp/src/claude/` 与 `tests/bin/fake-claude.rs` 整体退役，产品与套件的 ACP 桩统一为可编程的 `fake-acp-agent`（`crates/sebas-acp/Cargo.toml:29-30` 注册的二进制，源码 `crates/sebas-acp/tests/bin/fake-acp-agent.rs`）。scenario 名点名的退役桩使旧标题无法原样保留。

**Migration**: 由新增的「Session backend seam is a swappable abstraction」整体接替；seam 抽象、启动失败语义、审批与模型切换的端到端路径原样保留，仅把 `fake-claude` 载体换为 `fake-acp-agent` 桩。

## ADDED Requirements

### Requirement: HTTP route surface and agent catalog

The WebUI SHALL serve `GET /` as the SPA shell for the project workbench and
`GET /assets/*` for its built styles, scripts, and fonts. Any other
browser-facing GET (for example `/sessions/{key}`) resolves through the SPA
fallback, and the retired IA-v1 paths `/settings`, `/gateway`, and `/about`
canonicalise to `/` — those surfaces live in the Settings modal now. The JSON
API SHALL serve: `GET /api/sessions` and `POST /api/sessions` (create, with
optional `prompt` field and a required `agent` field naming the target
agent), `GET /api/sessions/{key}`, `POST /api/sessions/{key}/message`,
`POST /api/sessions/{key}/cancel` (interrupt the session's in-flight turn),
`POST /api/sessions/{key}/close`,
`POST /api/sessions/{key}/switch`,
`POST /api/sessions/{key}/pending/{pending_id}/remove` (remove a
not-yet-started submission), `POST /api/sessions/{key}/pending/{pending_id}/move`
(reorder a not-yet-started submission within its own disposition group; body
`to_index`), `GET /api/summary`, `POST /api/permissions/{request_id}/answer`,
`GET /api/about`, `POST /api/sessions/{key}/model`
(mid-session model switch), `POST /api/sessions/{key}/mode` (mid-session
permission-mode switch), `POST /api/sessions/{key}/activate` (start the
child in the background for a placeholder/dormant session), `GET
/api/sessions/{key}/approvals` (approval read model for restoring pending
review cards), `POST /api/sessions/{key}/label` (set the operator label),
the agent management cluster `GET /api/agents` (the built-in sebas kernel
plus every agents-store row — config-seeded or UI-created — with id, display
name, reachability, optional cause and version), `POST /api/agents` (create),
`PUT /api/agents/{id}` (update), `DELETE /api/agents/{id}` (delete), and
`POST /api/agents/install` (body `{recipe}`; one-click npm installation of a
known agent recipe into the sebas-private prefix under the sebas home, per
the agent-settings capability — same mutation origin posture as the other
agent mutations),
the skills surface `GET/POST /api/skills` (store listing; sync trigger) and
`GET/DELETE /api/skills/{name}`, `GET /api/provider-presets` (read-only preset
table), the project APIs `GET /api/projects` and `POST
/api/projects` (register), `POST /api/projects/reorder`, `POST
/api/projects/{id}/remove`, `GET /api/projects/{id}/branch`, `GET
/api/fs/browse-dirs` (lazy directory listing for the folder picker, scoped to
the workspace root — the listing starts at the workspace root, and an
explicit `root` query parameter is honoured only inside it), `POST
/api/sessions/{key}/archive` (archive a session), `POST
/api/sessions/{key}/restore` (restore an archived session), `GET /api/archive`
(list archived sessions with expiry info), `GET /api/archive/{key}` (one
archived session's snapshot), and `GET /ws` (WebSocket session
stream). Project and session mutations are POST-only and carry the same
posture as the existing session APIs. The provider management cluster under
`/api/*` (`GET/POST /api/providers`, `PUT/DELETE /api/providers/{name}`,
`POST /api/providers/{name}/probe`, `GET /api/provider-defaults`) SHALL be
fulfilled by the WebUI backend from the provider store in-process, never by
proxying a separate gateway process; the agent management cluster SHALL
likewise be fulfilled from the agents store in-process. The retired
`/router/api/*` namespace (including `POST /router/api/reload`), the retired
`GET /api/router` endpoint, and the retired login, user, node, alias, admin,
and settings endpoints (`/api/auth/*`, `/api/users*`, `/api/model-aliases*`,
`GET /api/nodes`, `/api/admin/*`, `GET /api/settings`) SHALL NOT be served.
A provider mutation that cannot be applied surfaces its typed rejection; no
route serves a stale snapshot of the provider data. `GET
/health` returns the literal `ok`. All browser assets the UI needs to render
— styles, fonts, Web Awesome, markdown rendering, and syntax highlighting —
are self-hosted under `/assets/*`; the UI SHALL NOT depend on an external CDN
at render time. Navigation SHALL only link to routes this surface serves.

The WebUI SHALL enforce the workspace root (per the `workspace-root`
capability) on every project-directory surface: local project registration
SHALL accept only paths inside the workspace root; the project list SHALL
omit local projects outside it; and viewing or opening a session bound to a
local project outside it SHALL be rejected. Housekeeping writes on such
sessions (close, archive) SHALL remain available so out-of-scope sessions can
be cleaned up. A legacy `[watchdog.webui] allowed_roots` key SHALL be
ignored.

`GET /api/fs/browse-dirs` SHALL honour a path round-trip contract: the `path`
echoed in a listing response SHALL be accepted verbatim as the `path` of a
subsequent request for that same directory, and request paths that mix `/`
and `\` separators SHALL resolve to the same directory. The echoed path SHALL
NOT carry a Windows verbatim (`\\?\`) prefix.

Projects SHALL be identified on the wire by a stable `project_id`
(`proj-<12hex>`, deterministically derived from the canonicalised path), not
by the raw path string; the path itself SHALL NOT appear in session or
project API request/response bodies as an identifier, though it may be
included as display metadata.

The session payloads the workbench observes — the focused session in `GET
/api/summary` and `GET /api/sessions/{key}` — SHALL carry the session's
pending submissions in delivery order, each with its stable id, text,
position, disposition (`staging` | `turn`) and priority flag.

#### Scenario: dashboard route

- **WHEN** a browser requests `/`
- **THEN** the SPA workbench renders, listing registered projects in the
  project rail, the History (archive) group, and the selected project's
  sessions

#### Scenario: session deep link still resolves

- **WHEN** a bookmarked `/sessions/{key}` is requested
- **THEN** the SPA fallback serves the shell and the client router renders
  the session's detail rather than 404, so links made before this change keep
  working

#### Scenario: admin cluster requires adapter

- **WHEN** any request hits `/api/admin/*`
- **THEN** the response is 404 — the admin cluster no longer exists, so
  there is no adapter state to report

#### Scenario: router data reflects live state

- **WHEN** a provider is renamed through the provider management surface and
  the browser then requests `GET /api/providers`
- **THEN** the response lists the new provider name without a restart

#### Scenario: router mutations unavailable without secret

- **WHEN** a provider mutation POST cannot be fulfilled by the provider store
  (for example a duplicate or invalid value)
- **THEN** the response is a typed rejection and no success is reported

#### Scenario: retired router surface is gone

- **WHEN** any request hits `/router/api/*`, `GET /api/router`, `/api/admin/*`,
  `/api/auth/*`, `/api/users*`, `/api/model-aliases*`, `GET /api/nodes`, or
  `GET /api/settings`
- **THEN** the response is 404

#### Scenario: agents catalog lists configured agents and sebas

- **WHEN** the browser requests `GET /api/agents`
- **THEN** the response lists one entry for the sebas kernel (`id =
  "sebas"`) plus one entry per agents-store row (`id` = the store row id —
  config-seeded or UI-created, `display` = its display name), each with
  `reachable`, an optional `cause` when unreachable, and an optional
  `version`; a store-row entry additionally carries its stored launch
  definition under the `driver_raw`, `display_raw`, `path_raw`, `args`,
  `work_dir`, `sessions_dir`, and `models` keys (each key present only when
  the stored row sets it) so the edit form can prefill stored values, and no
  probe-surface `driver` or backend-implementation field appears in the
  payload

#### Scenario: agents CRUD mutations reach the store

- **WHEN** the browser creates, updates, or deletes an agent through
  `POST /api/agents`, `PUT /api/agents/{id}`, or `DELETE /api/agents/{id}`
- **THEN** the mutation commits to the agents store and a subsequent
  `GET /api/agents` reflects it without a restart

#### Scenario: agent install endpoint runs the recipe installer

- **WHEN** `POST /api/agents/install` carries a known `recipe` with a
  loopback origin
- **THEN** the WebUI backend performs the npm installation into the
  sebas-private prefix and the response reports the final binary path plus
  whether a catalog row was created; an unknown recipe, a missing npm, or a
  concurrent install of the same recipe is a typed 4xx/409 failure

#### Scenario: create session requires an explicit agent

- **WHEN** `POST /api/sessions` is called without an `agent` field, or with a
  legacy `backend` value (`"acp"`, `"acp:<slug>"`, or null)
- **THEN** the request is rejected with 400 naming the `agent` field as
  required, and no session is created

#### Scenario: project id is the wire identifier

- **WHEN** a session is created with `project_id = "proj-abc123def456"` and
  later listed
- **THEN** the session and project payloads reference the project by that
  `project_id`, not by the raw directory path

#### Scenario: agent defaults read and set

- **WHEN** the browser requests `GET /api/agent-defaults` or `PUT
  /api/agent-defaults`
- **THEN** the response is 404 — this endpoint no longer exists. Default
  provider and model are managed through the provider management surface
  (`/api/providers`, `/api/provider-defaults`), and the default agent is
  remembered per project, not through a global agent-defaults endpoint.

#### Scenario: no external asset fetch

- **WHEN** any page is rendered
- **THEN** every stylesheet, script, and font it requests resolves under
  `/assets/*` and no request targets an external host

#### Scenario: navigation targets exist

- **WHEN** every navigation link in the rendered shell is requested
- **THEN** each resolves to a route served by this surface, including SPA
  client routes resolved through the fallback

#### Scenario: browse-dirs defaults to the server work directory

- **WHEN** `GET /api/fs/browse-dirs` is called with no `root` parameter
- **THEN** the listing is rooted at the workspace root (which replaces the
  former work-directory start) and the response `path` echoes its canonical
  form

#### Scenario: browse-dirs path round-trips on expand

- **WHEN** the `path` echoed by a directory listing is sent back unchanged as
  the `path` of a request for one of its subdirectories (client-side join of
  the echoed parent and a child name)
- **THEN** the response is 200 with that subdirectory's entries, including on
  Windows where canonicalised paths would otherwise carry a `\\?\` prefix

#### Scenario: directory browser rejects parent escape

- **WHEN** `GET /api/fs/browse-dirs?path=/etc&root=/home/user` is called
- **AND** the path resolves outside the scoped root
- **THEN** the response is 400 with an error message

#### Scenario: archive endpoint exists

- **WHEN** `POST /api/sessions/{key}/archive` is called
- **THEN** the session is archived, moved from the active session list, and
  the response confirms the action

#### Scenario: archive list endpoint

- **WHEN** `GET /api/archive` is called
- **THEN** the response lists all archived sessions with their original
  project, archive timestamp, and expiry

#### Scenario: browse-dirs rejects a root outside the allowed list

- **WHEN** the workspace root is `/home/op/work`
- **AND** `GET /api/fs/browse-dirs` is called with `root=/etc`
- **THEN** the response is 400 with an out-of-scope error, and no directory
  content outside the workspace root is disclosed

#### Scenario: browse-dirs accepts an allowed root

- **WHEN** a request carries the workspace root itself, or a subpath of it,
  as the explicit `root` (or as `path`)
- **THEN** the listing succeeds for that scope

#### Scenario: unconfigured allowed_roots preserves current behavior

- **WHEN** neither `SEBAS_WORKSPACE_ROOT` nor the config entry provides a
  workspace root
- **THEN** the process working directory becomes the root and a startup
  warning recommends explicit configuration — the former "no constraint when
  unconfigured" behavior is replaced by an always-present boundary

#### Scenario: project registration rejects a path outside allowed roots

- **WHEN** `POST /api/projects` is called with a body path that resolves
  outside the workspace root
- **THEN** the response is 400 with an out-of-scope error and the project is
  not registered

#### Scenario: project registration accepts a path inside allowed roots

- **WHEN** `POST /api/projects` is called with a path inside the workspace
  root
- **THEN** the project registers as before

#### Scenario: project registration without allowed_roots is unchanged

- **WHEN** the config still carries a legacy `[watchdog.webui] allowed_roots`
  key
- **THEN** the key is ignored at parse time and registration is governed
  solely by the workspace root — the whitelist mechanism no longer exists

#### Scenario: out-of-root project is hidden from the project list

- **WHEN** a project registered before the workspace root was tightened
  resolves outside the workspace root
- **AND** the browser requests `GET /api/projects`
- **THEN** that project is not listed

#### Scenario: opening a session of an out-of-root project is rejected

- **WHEN** a session is bound to a local project directory outside the
  workspace root
- **AND** the browser requests the session detail, sends it a message, or
  switches to it
- **THEN** the response is a 4xx out-of-scope rejection, and no spawn or turn
  is started

#### Scenario: housekeeping on an out-of-root session stays available

- **WHEN** a session is bound to a local project directory outside the
  workspace root
- **AND** the browser closes or archives that session
- **THEN** the request succeeds so the out-of-scope session can be cleaned up

#### Scenario: pending submissions ride in the session payload

- **WHEN** the browser requests a session payload while submissions are
  staged during spawn or queued behind a running turn
- **THEN** the payload lists them in delivery order with id, text, position,
  disposition and priority

#### Scenario: pending submission removal and reorder are served

- **WHEN** `POST /api/sessions/{key}/pending/{pending_id}/remove` or
  `.../move` is called for a submission that has not started
- **THEN** the request succeeds and a subsequent session payload reflects the
  new pending list

#### Scenario: managing a started submission is a typed rejection

- **WHEN** either pending endpoint is called for a submission whose turn
  already started
- **THEN** the response is a 4xx typed rejection stating that it is already
  running, and the in-flight turn is unaffected

#### Scenario: queue overflow is a visible rejection

- **WHEN** `POST /api/sessions/{key}/message` is called while the session's
  spawn-window staging queue is at its cap
- **THEN** the response is a 4xx rejection naming the cap, and the response
  does not report the submission as accepted

#### Scenario: cancel forwards to the core channel

- **WHEN** `POST /api/sessions/{key}/cancel` is called for an existing
  session with a turn in flight
- **THEN** the cancel is applied in-process to that session's turn and the
  outcome is returned

#### Scenario: cancel without the core is honest

- **WHEN** `POST /api/sessions/{key}/cancel` is called for an unknown key
- **THEN** the response is 404 and no success is reported

### Requirement: Session rejection causes are stated honestly

会话创建/驱动被拒时呈现给操作员的原因 SHALL 指名目标执行体与真实原因（如
sebas 缺 provider 凭据），SHALL NOT 以笼统的「不可达」字样掩盖执行体侧的
具体拒绝。单进程形态下不存在跨进程的核心通道，呈现文案 SHALL NOT 使用
「核心不可达 / 通道断开」类别。

#### Scenario: sebas 缺凭据的拒绝不再误报核心不可达

- **WHEN** sebas 执行体未配置 provider 凭据，客户端以 `agent: "sebas"`
  请求创建会话
- **THEN** 拒绝文案指名 sebas 执行体与缺凭据原因，且不包含「不可达」字样

#### Scenario: 通道断开仍呈现不可达

- **WHEN** 目标执行体无法承载会话（如 agent 定义缺失或启动失败）
- **THEN** 拒绝文案指名该执行体与真实原因；SHALL NOT 出现「核心不可达 /
  通道断开」类别——本阶段不存在跨进程通道

### Requirement: 不可用 agent 的禁用提示如实且指向启用条件

会话创建对话框对不可用 agent 的禁用选项 SHALL 如实呈现不可用原因与启用条件。sebas 内核不可用时，提示 SHALL 指向真实启用条件——provider 注册表中至少一个 provider 能解析出 endpoint 与凭据（到「设置 → 模型」配置）——并 SHALL NOT 引导操作者到对启用无效的界面，也 SHALL NOT 在默认可见文案中暴露环境变量名等实现标识（此类标识只可出现在 tooltip 或帮助链接中）。其它 agent 的不可用提示（如启动定义缺失指向「设置 → Agent」）不受本要求影响，按既有口径保留。

#### Scenario: sebas 禁用提示指向 provider 注册表

- **WHEN** sebas 内核因 provider 注册表为空而不可用（`/api/summary` 的 execution_bodies 中 sebas `ok=false`）
- **THEN** 新建会话对话框中 sebas 选项的禁用提示指向「设置 → 模型」配置 provider
- **AND** 提示中不出现环境变量名等实现标识

#### Scenario: 配置 provider 后 sebas 可用性随之变化

- **WHEN** 操作者在「设置 → 模型」添加一个能解析出 endpoint 与凭据的 provider
- **THEN** sebas 选项的可用性随之点亮（无需重启进程），禁用提示不再出现

### Requirement: Session backend seam is a swappable abstraction

The WebUI SHALL access sessions through a backend abstraction rather than a
concrete dispatch handle, so route tests can drive the surface through a fake
backend. The WebUI crate SHALL NOT depend on the sebas binary crate to obtain
the backend; the binary crate SHALL supply the single in-process
implementation at startup. **补充**：approval_answer 与 set_session_model SHALL
端到端走 `fake-acp-agent` 沙箱验证（happy-path + typed-rejection 路径）；
approval_answer 流程 SHALL 经真实审批路径（acp gated tool call → webui
review-card → POST `/api/permissions/{rid}/answer` → acp 子进程以 allow/deny
语义继续）。

#### Scenario: WebUI is testable without a core

- **WHEN** the WebUI's route tests run
- **THEN** they drive routes through a fake backend, with no ACP child and no
  network

#### Scenario: no backend leaks into templates

- **WHEN** a page is rendered
- **THEN** which backend is in use is not visible in the markup

#### Scenario: startup-failure banner via the ACP stub sandbox

- **WHEN** the workbench process fails at startup (for example a bad
  configuration)
- **THEN** it exits non-zero with the cause on stderr; there is no banner, no
  startup-error latch file, and no `reachability.kind` to report

#### Scenario: runtime disconnect banner distinguishes from startup failure

- **WHEN** the browser's `/ws` connection drops while the workbench process
  keeps running
- **THEN** the loss is presented as the notification layer's persistent
  connection-lost warn banner; there is no separate
  startup-failure/disconnect banner taxonomy

#### Scenario: approval_answer end-to-end (detached topology)

- **WHEN** 同一审批流程在单进程沙箱重复执行（`fake-acp-agent` 触发 gated tool call
  → review-card → answer → acp 子进程继续）
- **THEN** allow / deny 各一条旅程全绿（分离部署形态已不存在，无双拓扑对照）

#### Scenario: approval_answer end-to-end (allow path)

- **WHEN** `fake-acp-agent` 触发 gated tool call（触发词 "perm"）、后端将审批请求呈现为 webui review-card、操作员点 allow
- **THEN** webui POST `/api/permissions/{rid}/answer` with allow；审批应答送达 acp 子进程；子进程以 allowed 工具结果呈现；transcript 完成（acp 回合 Done）

#### Scenario: approval_answer end-to-end (deny path)

- **WHEN** `fake-acp-agent` 触发 gated tool call、操作员点 deny
- **THEN** webui POST `/api/permissions/{rid}/answer` with deny；审批应答送达 acp 子进程；子进程以 denied 工具结果呈现；回合 Done

#### Scenario: approval_answer rejects unknown request_id

- **WHEN** webui POST `/api/permissions/{rid}/answer` with `rid` 不存在
- **THEN** 后端回 4xx typed rejection（`UnknownRequestId` 或同类）；前端不渲染成功状态

#### Scenario: set_session_model happy-path via webui

- **WHEN** 沙箱 `fake-acp-agent` 启动带 `configOptions.model` 多 model、用户 POST `/api/sessions/{key}/model` with `{model_id: "<另一 model>"}`
- **THEN** 后端将模型切换送达 acp 子进程；子进程回 `ModelChanged` 事件；webui snapshot 同步 `current_model`；前端 UI 显示新 model selected

#### Scenario: set_session_model rejects unknown model

- **WHEN** 用户 POST `/api/sessions/{key}/model` with `{model_id: "<不存在的 model>"}`
- **THEN** 后端送达切换请求；acp 子进程回 `Error`（typed rejection）；webui 端呈现内联错误；session state 不变

#### Scenario: cross_uid rejection covers live process

- **WHEN** a request arrives whose `Host` header is not an IP literal or
  `localhost`
- **THEN** the response is 403 and the request does not enter route
  processing (the request-source guard replaces the former socket peer-uid
  check)

#### Scenario: backend push renders faithfully

- **WHEN** backend 推送 spawn-failure 事件
- **THEN** 前端立即渲染该事件为 transcript 内显错误，不等待 Removed 事件；会话状态 SHALL 在 backend 推送 Removed 之前已经标记为 spawn-failed

## MODIFIED Requirements

### Requirement: 设置弹窗分区与缺省首项

设置弹窗 SHALL 暴露分区导航，分区 SHALL 按下列顺序排列：`Generic` → `Appearance` →（组间分隔线）`Models` → `Agents` →（弹性留白 + 组间分隔线，压底）`Env Vars` · `About`。打开弹窗时缺省聚焦 `Generic` 分区；用户上次停留分区 SHALL 在新会话首次打开时被记住（localStorage），之后打开仍按记忆回到上次分区；记忆中的值若已不存在于分区表（如旧值 `settings`），SHALL 回退到缺省分区。

导航项 SHALL 提供足够的点击目标与选中可见性：行高约 36px、字号不低于 0.875rem、整行 hover 反馈、当前项以左侧 accent 竖条标示。

`Generic` 分区 SHALL 收敛为纯通用可配置项分区，不再承载环境变量表；在语言切换等偏好落地前，主区 SHALL 呈现说明占位文案（指明偏好项后续提供）。

`Agents` 分区 SHALL 承载 agent 目录管理（见 agent-settings 能力）：builtIn `sebas` 行只读恒在，其余条目可增删改；创建/编辑表单提供 `opencode` / 自定义 ACP 两种驱动形态，保存后免重启生效。

`Env Vars` 分区 SHALL 承载环境变量只读表（数据来自 `GET /api/env`，见「环境变量只读展示」），与 `About` 同属底部只读参考组。

`About` 分区 SHALL 分两段呈现：INSTANCE 段在上（工作区根目录 + 复制按钮、当前 default agent kind——读自运行时数据而非写死字面量；不呈现 default provider/model 行——创建预选不再依赖配置默认，见 agent-workbench「Model selector offers the backend catalog before any session」），BUILD 段在下（`/api/about` 的运行时构建信息——`build_time` / `git_branch` / `git_hash` 字段）。BUILD 段 SHALL 在版本 chip 之下依次呈现构建时间行与 Git 信息行：构建时间行以 UTC 口径呈现（`YYYY-MM-DD HH:mm` 分钟精度，附 UTC 标注）；Git 信息行独立一行，以 `分支名@短hash` 形态呈现。构建信息在编译期不可得（无 git 环境）时 SHALL 以 `unknown` 如实呈现，SHALL NOT 隐藏对应行。

原 `Settings` 总览分区移除，其维护动作「全部进程重启」与「重置 Settings」SHALL 一并移除；单进程形态不提供任何进程重启入口（进程生命周期由操作者在命令行管理）。

#### Scenario: 缺省聚焦 Generic 分区

- **WHEN** 操作员从侧栏底部打开设置弹窗，且无历史记忆
- **THEN** 弹窗打开后左导航高亮 `Generic`，主区渲染 `Generic` 分区内容（占位文案）

#### Scenario: 历史记忆恢复上次分区

- **WHEN** 操作员上次停留在 `Models` 后关闭弹窗，再打开
- **THEN** 弹窗缺省聚焦 `Models` 分区

#### Scenario: 缺省聚焦 Settings 分区

- **WHEN** localStorage 记忆值为 `settings`（本变更前的合法分区名，`Settings` 总览分区已由 `Generic` 接替）
- **THEN** 左导航高亮 `Generic` 而非报错或空白

#### Scenario: 分区顺序与底部只读组

- **WHEN** 设置弹窗渲染左导航
- **THEN** 分区按 `Generic → Appearance → Models → Agents → Env Vars · About` 排列，`Appearance` 与 `Models` 之间有组间分隔线；`Env Vars` 与 `About` 通过弹性留白压在导航底部、上方有分隔线，与功能区视觉分离

#### Scenario: 分区顺序与 About 压底

- **WHEN** 设置弹窗渲染左导航
- **THEN** 功能分区按 `Generic → Appearance → Models → Agents` 排列，`About` 与 `Env Vars` 同处底部只读组、整体通过弹性留白压底且上方有分隔线

#### Scenario: 聚焦 Agents 分区

- **WHEN** 操作员聚焦 `Agents` 分区
- **THEN** 主区列出 builtIn `sebas` 行（只读）与全部 agent 条目（可编辑、可删除），并提供新建入口（`opencode` / 自定义 ACP 两种驱动形态）

#### Scenario: Settings 分区总览

- **WHEN** 聚焦 `About` 分区
- **THEN** 主区先呈现 INSTANCE 段——工作区根目录（路径 + 复制按钮）、default agent kind（只读，取真实运行时值），后呈现 BUILD 段（版本 chip、构建时间行、Git 信息行）；INSTANCE 段不含 default provider/model 行

#### Scenario: Generic 分区不再有环境变量表

- **WHEN** 聚焦 `Generic` 分区
- **THEN** 主区呈现偏好占位文案，环境变量只读表不再出现在该分区

#### Scenario: 环境变量表移居 Env Vars 分区

- **WHEN** 聚焦 `Env Vars` 分区
- **THEN** 主区渲染环境变量只读表（名字、解释、按分类展示的值），数据来自 `GET /api/env`

#### Scenario: About 分区承载实例信息

- **WHEN** 聚焦 `About` 分区
- **THEN** 主区先呈现 INSTANCE 段（工作区根目录 + 复制按钮、default agent kind 只读真实值），后呈现 BUILD 段（版本 chip、构建时间行、Git 信息行）

#### Scenario: About 不再呈现 default provider/model

- **WHEN** 操作员聚焦 `About` 分区，无论当前是否配置了默认 provider/model
- **THEN** INSTANCE 段不渲染 default provider/model 行，也不渲染跳转 Models 分区的对应链接

#### Scenario: 高危动作二次确认

- **WHEN** 设置弹窗任意分区渲染
- **THEN** 不存在「全部进程重启」与「重置 Settings」入口——原高危动作已随 `Settings` 总览分区删除，确认对话框随之消失；单进程形态不提供任何进程重启入口

#### Scenario: BUILD 段呈现构建时间与 Git 信息

- **WHEN** 操作员聚焦 `About` 分区，`/api/about` 返回 `build_time` / `git_branch` / `git_hash`
- **THEN** BUILD 段在版本 chip 之下呈现构建时间行（`YYYY-MM-DD HH:mm`，附 UTC 标注）与独立一行的 Git 信息（`分支名@短hash`）

#### Scenario: 构建信息缺失时如实呈现 unknown

- **WHEN** 二进制编译环境无 git 可用，构建信息字段为 `unknown`
- **THEN** BUILD 段照实显示 `unknown`，对应行不隐藏、不报错

### Requirement: SessionBackend seam 承载 mode

`SessionBackend` 的 spawn / placeholder / 切换方法 SHALL 携带 mode 维度（与 agent/model 同构）：进程内后端把 mode 交给执行体映射。 seam 的默认实现对 mode 的降级 SHALL 如实（不支持 mode 的后端不假装生效）。

#### Scenario: 分离部署 wire 携带 mode

- **WHEN** 创建会话携带 mode
- **THEN** 进程内后端把该 mode 原样交给执行体映射，无需任何跨进程 wire 翻译
  （分离部署形态已不存在）

#### Scenario: 不支持 mode 的执行体如实回报

- **WHEN** mode 发给无法生效它的执行体（如 sebas 内核、未声明 mode 能力的通用 ACP agent）
- **THEN** 创建成功但该执行体不声称 mode 生效；能回报 effective 的位置如实回报空
