## MODIFIED Requirements

### Requirement: Local-only binding

The workbench SHALL default to a loopback bind (`127.0.0.1:9797`). The bind
address SHALL stay configurable through `service.webui.host`; a non-loopback
address SHALL be refused unless auth is configured or the operator opts in
explicitly (see「非 loopback bind 需要 auth 或显式放行」). Routes require a
session only when auth is configured. The no-access-control startup warning
SHALL appear only for an opt-in bind without auth.

#### Scenario: default loopback bind

- **WHEN** the configuration sets no `service.webui.host`
- **THEN** the workbench binds `127.0.0.1:9797`

#### Scenario: non-loopback refused without auth

- **WHEN** the configuration sets `service.webui.host = "0.0.0.0"`, auth is not
  configured, and no explicit opt-in is given
- **THEN** the process refuses to start — one stderr line names the gate and
  the exit status is non-zero; no listener is bound and no route is served

#### Scenario: non-loopback allowed with auth configured

- **WHEN** the configuration sets `service.webui.host = "0.0.0.0"` and auth is
  configured
- **THEN** the bind proceeds, and every route except the ungated static
  surface and `GET /health` requires a session

#### Scenario: non-loopback allowed by explicit opt-in

- **WHEN** the configuration sets `service.webui.host = "0.0.0.0"`, auth is not
  configured, and the explicit opt-in is given
- **THEN** the bind proceeds, every route is served without login, and the
  startup log warns that the address has no access control

### Requirement: Mutation posture

State-changing workbench API mutations SHALL be POST-only (non-POST gets 405)
and guarded by an origin check: empty origin or loopback origin (`127.0.0.1`,
`localhost`, `::1`) passes; a non-loopback origin is rejected with 403.
Provider management mutation routes under `/api/providers*` follow the same
posture: POST-only with the same origin check, applying to the provider store
in-process. In the shipped UI, browser buttons post with a loopback origin,
which is the operative mutation guard. When auth is configured, a mutation
SHALL also require a session and the permission its route declares; with auth
off no such gate applies.

#### Scenario: post-only

- **WHEN** a GET hits `POST /api/sessions/{key}/close`
- **THEN** the response is 405

#### Scenario: foreign origin rejected

- **WHEN** a mutation POST carries `Origin: https://evil.example`
- **THEN** the response is 403

#### Scenario: router mutation is post-only and origin-checked

- **WHEN** a GET hits `/api/providers` or a provider mutation POST carries a
  non-loopback origin
- **THEN** the response is 405 (GET) or 403 (foreign origin)

#### Scenario: control plane needs only the workbench session

- **WHEN** a mutation POST arrives with a loopback origin and auth is not
  configured
- **THEN** it is processed with no additional gate — no control plane, login,
  or role check applies

#### Scenario: mutation requires session and permission when auth is configured

- **WHEN** auth is configured and a mutation POST arrives
- **THEN** an unauthenticated request is answered 401, and an authenticated
  request whose role lacks the permission the route declares is answered 403

### Requirement: 环境变量只读展示（/api/env）

WebUI SHALL 提供只读端点 `GET /api/env`：读取**工作台进程自身**的环境变量，返回**策划过**的变量清单（每项含名字、人读解释、按分类的值展示）。策划清单之外的环境变量（内部管道、测试专用）SHALL NOT 出现在响应中。清单分类与展示语义：

- **非敏感**（路径与开关，如 `SEBAS_HOME`、`SEBAS_WORKSPACE_ROOT`、`SEBAS_LOG_LEVEL`、`SEBAS_HANG_TIMEOUT_SECS`）：已设置显示实际值；未设置标注「未设置（用默认）」且解释里写明默认值。
- **敏感**（凭据类，如 `SEBAS_AGENT_PROVIDER_API_KEY`）：SHALL 只显示「已设置 / 未设置」，**值本身 SHALL NOT 出现在响应里**（遮蔽在服务端完成）。

前端 `Env Vars` 分区 SHALL 消费该端点渲染只读表；端点失败时分区 SHALL 如实呈现错误状态而非空白或编造数据。

#### Scenario: 非敏感变量显示实际值或默认标注

- **WHEN** `GET /api/env` 返回且 `SEBAS_HOME` 已设置
- **THEN** 该项显示实际路径值；`SEBAS_LOG_LEVEL` 未设置时该项显示「未设置（用默认）」且解释含默认值

#### Scenario: 敏感值永不出现在响应

- **WHEN** `SEBAS_AGENT_PROVIDER_API_KEY` 已设置且操作员请求 `GET /api/env`
- **THEN** 响应中该项只标「已设置」，任何字段都不含其值明文

#### Scenario: 内部与测试变量不列

- **WHEN** 工作台进程环境中存在内部管道或测试专用变量（如 `SEBAS_TEST_SPAWN_SESSION`）
- **THEN** 它们不出现在 `/api/env` 响应与 Env Vars 分区表中

#### Scenario: 端点经既有鉴权

- **WHEN** 任意客户端请求 `GET /api/env`
- **THEN** 鉴权未配置时请求照常服务，仅受请求来源护栏（Host / 同源）约束；鉴权已
  配置时须携带有效会话，否则 401

#### Scenario: 端点失败如实呈现

- **WHEN** `GET /api/env` 请求失败（非 200）
- **THEN** Env Vars 分区呈现明确的错误提示，不渲染编造或空表假象

### Requirement: 分级通知层

WebUI SHALL 提供唯一的视口级顶部居中通知层，按四级呈现全局通知：info（蓝色瞬
时 toast，数秒自动消失）、warn（琥珀色：瞬时来源用自动消失 toast，持续状态用
驻留横幅）、error（红色瞬时 toast，默认 8 秒自动消失；调用点显式指定驻留
（duration=0）时仍为驻留条、须操作者手动关闭）、fatal（驻留横幅 + 锁定遮罩，
用于应用整体不可用的持续故障）。判级 SHALL 由前端按影响面裁定——应用瘫痪 =
fatal、单个视图 / 能力不可用 = error、单个操作失败且可立即重试 = warn、无损
状态提示 = info；HTTP 状态码只是信号、不直接定级。API 客户端 SHALL 对未豁免
的请求失败自动按级弹出（操作失败类 → warn），而有内联错误呈现的表单调用点与
带重试的列表加载 SHALL 豁免统一拦截、维持内联呈现。动作回执之外，回合事件 SHALL
同样接入该层：当聚焦中的会话以外有会话的回合完成或失败时，通知层 SHALL 弹出一条
info 级通知指明该会话（完成）或 error 级通知指明该失败，使操作者停留在其它页面
时也能感知后台回合的终点；聚焦中的会话其回合终点由转录本身呈现，SHALL NOT 重复
弹通知；回合终点通知按瞬时条语义呈现（不驻留、不引入新通道）。回合终点通知 SHALL
由 `/ws` 推送的全局会话事件流（会话状态 / 回合终点事件）驱动，SHALL NOT 依赖前
台对该会话的轮询、订阅或聚焦历史——本标签页从未聚焦过的会话其回合终点同样触发
通知。通知层 SHALL 满足：瞬时 toast 栈上限三条、超出挤掉最旧瞬时条（显式
驻留条不参与挤占；error 默认条按瞬时条参与挤占）；同一文案在去重窗口内 SHALL
NOT 重复弹出；info / warn / error toast 可提前手动关闭；fatal 横幅不可手动关
闭。既有「与服务器的连接已断开」横幅 SHALL 收编为本层的持续 warn 驻留横幅
（鉴权已配置时因鉴权被拒的 `/ws` 断开除外——那类断开不亮该横幅），旧实现
SHALL 移除。通知层与 settings 弹窗等浮层叠放时 SHALL 保持在上；窄屏
SHALL 退化为全宽贴顶。

#### Scenario: 四级形态可辨识

- **WHEN** info / warn / error / fatal 各级通知呈现
- **THEN** 四级在配色上可区分（info 蓝、warn 琥珀、error 红、fatal 红 + 锁定遮罩），且颜色不是唯一的信息通道（附图标与文案）

#### Scenario: API 操作失败自动弹 warn

- **WHEN** 一个未豁免的 API 调用因网络失败或服务端错误而失败（如保存请求超时）
- **THEN** 通知层弹出 warn 级失败提示并自动消失，该调用点无需自行处理全局呈现

#### Scenario: 内联错误点不双弹

- **WHEN** composer 提交、settings 保存或列表初始加载等有内联错误呈现的调用点失败
- **THEN** 错误维持内联呈现，通知层不重复弹出同一失败

#### Scenario: error 默认自动消失且参与挤占

- **WHEN** 视图 / 能力级故障由视图显式上报为 error 级通知，且未显式指定驻留
- **THEN** 该通知默认 8 秒自动消失，并作为瞬时条参与三条栈上限的挤占（持续型
  故障由 fatal 横幅槽位承载，不依赖 error toast 驻留）

#### Scenario: 驻留 error 须手动关闭

- **WHEN** 调用点显式以 duration=0 上报 error 级通知（要求驻留）
- **THEN** 该通知不自动消失、不参与瞬时栈挤占，操作者手动关闭后即移除

#### Scenario: 栈上限与去重

- **WHEN** 瞬时通知超过三条，或同一文案在去重窗口内重复触发
- **THEN** 超出时挤掉最旧的瞬时条，重复文案不产生第二条

#### Scenario: WS 断线收编为持续 warn 驻留横幅

- **WHEN** `/ws` 连接断开
- **THEN** 持续 warn 驻留横幅出现在通知层（旧 app-shell 横幅不再渲染），既有指数退避重连继续；重连成功后横幅消失并触发既有 `sebas:refetch` 刷新

#### Scenario: 鉴权拒绝型断开不亮断连横幅

- **WHEN** 鉴权已配置且 `/ws` 升级被鉴权拒绝（或既有连接因会话失效被关闭）
- **THEN** 该断开按鉴权拒绝档处理：SHALL NOT 亮持续 warn 断连横幅，客户端进入静默
  等待态直到重新登录
- **AND** 鉴权未配置时不存在鉴权拒绝型断开——任何 `/ws` 断开一律按持续 warn 驻留
  横幅呈现

#### Scenario: 非聚焦会话回合完成通知

- **WHEN** 操作者停留在历史页（或另一会话）时会话 A 的回合完成
- **THEN** 通知层弹出一条 info 通知指明会话 A 的回合已完成

#### Scenario: 非聚焦会话回合失败通知

- **WHEN** 操作者停留在其它页面时会话 B 的回合失败
- **THEN** 通知层弹出一条 error 通知指明会话 B 的回合失败

#### Scenario: 聚焦会话不重复通知

- **WHEN** 操作者正聚焦会话 A 且其回合完成
- **THEN** 转录呈现回合终点，通知层不额外弹出完成通知

#### Scenario: 通知不依赖会话在本标签页被打开过

- **WHEN** 会话 C 由另一标签页（或另一客户端）创建并发起回合
- **AND** 当前标签页从打开起就停留在历史页、从未聚焦会话 C
- **WHEN** 会话 C 的回合完成
- **THEN** 当前标签页的通知层同样弹出一条 info 通知指明会话 C 的回合已完成

### Requirement: WS 连接跟随认证态

SPA SHALL NOT 在未认证状态下发起 `/ws` 连接：登录页与登出后的任意页面 SHALL
保持无 WS 连接（或不重试的静默单次尝试），SHALL NOT 出现秒级重连循环；`/ws`
因认证失效被服务端拒绝或关闭后，客户端 SHALL NOT 自动重连，直到登录成功后再
建立连接。登录成功后的连接建立、断线重连与「核心已连接」指示器的既有语义不变。
鉴权未配置时连接姿态不变：应用启动即建连。token 模式下尚未换得会话 cookie 的
客户端 SHALL NOT 打开 `/ws`。

#### Scenario: 登录页无 WS 重连风暴

- **WHEN** 浏览器停留在登录页（或登出后的任意页）超过一分钟
- **THEN** console 不出现周期性的 WS 连接失败错误（至多一条静默的未连说明）

#### Scenario: 登出即断开

- **WHEN** 已登录用户登出
- **THEN** 现有 `/ws` 连接关闭，且不再自动重连

#### Scenario: 登录后建连自愈

- **WHEN** 用户在登录页完成登录
- **THEN** SPA 建立 `/ws` 连接，「核心已连接」指示器按既有语义亮起

#### Scenario: 认证失效不重连

- **WHEN** 服务端在会话过期后拒绝 `/ws` 升级
- **THEN** 客户端放弃重试并回到登录墙，不以错误刷屏的方式反复升级

#### Scenario: 鉴权未配置时启动即建连

- **WHEN** 鉴权未配置（auth 缺省或 `""`）且应用启动
- **THEN** SPA 立即建立 `/ws` 连接，不等待任何登录步骤

#### Scenario: token 模式无 cookie 不建连

- **WHEN** 客户端处于 token 模式且尚未经 `/?token=` 换得会话 cookie
- **THEN** SPA 不发起 `/ws` 升级，换得 cookie 后才建连

### Requirement: Sessions overview page honors role visibility

The `/sessions` overview page SHALL derive the current role from `GET
/api/auth/me` and apply the same role→visibility mapping as the workbench
rail: entry points whose permission the current role lacks — session
creation, per-session focus/close and other write actions — SHALL be hidden
(or clearly disabled with the reason) for roles without `sessions.write`, and
any action the backend rejects SHALL surface an explicit permission-denied
presentation. Error banners on the page SHALL distinguish 「无权限」（a rejected
action） from 「加载失败」（a failed read）. With auth off there is no role and
nothing is hidden.

#### Scenario: viewer sees no write entries on /sessions

- **WHEN** a viewer opens the `/sessions` overview page
- **THEN** the creation form and per-session write action buttons are not
  offered, while the read-only listing renders normally

#### Scenario: rejected action presents permission denial

- **WHEN** a viewer triggers an action that the backend rejects with 403
- **THEN** the webui presents an explicit permission-denied notice naming the
  role restriction, instead of failing silently

#### Scenario: banner semantics distinguish denial from failure

- **WHEN** a write action is rejected by permission versus a read request
  fails
- **THEN** the former shows 无权限 wording and the latter shows 加载失败
  wording; a permission denial SHALL NOT replace the whole listing with a
  load-failure banner

#### Scenario: no role hides nothing when auth is off

- **WHEN** auth is not configured and the page opens
- **THEN** `GET /api/auth/me` reports no role, and the creation form and
  per-session write actions are offered as usual

### Requirement: Host header must be an IP literal or localhost

Every HTTP request the workbench serves — including the WebSocket upgrade —
SHALL be answered with 403 unless the request's `Host` header names an IP
literal or `localhost` (any port allowed). This request-source guard defends
against DNS rebinding and is not access control: when auth is configured, the
session and permission gates apply in addition to it. The WebSocket upgrade
SHALL additionally apply the same-origin rule: it is served only when the
`Origin` header's authority equals the `Host` header's authority, or the
`Origin` host is a loopback address. Both checks apply regardless of the
configured bind address.

#### Scenario: rebound host name is rejected

- **WHEN** a request carries `Host: attacker.example`
- **THEN** the response is 403 and the request is not processed further

#### Scenario: loopback browser session is served

- **WHEN** a browser at `http://127.0.0.1:9797` loads the workbench and opens
  its WebSocket
- **THEN** the guard passes (Host is an IP literal; Origin authority equals Host
  authority) and the page is served in every auth mode
- **AND** the `/ws` upgrade succeeds when auth is off or the request carries a
  valid session, and is refused when auth is configured and no session is
  presented

#### Scenario: Vite dev proxy origin is served

- **WHEN** the frontend is developed behind the Vite dev proxy (request Host
  `127.0.0.1:5273`, Origin `http://127.0.0.1:5273`)
- **THEN** the guard passes, and the requests and the WebSocket upgrade are
  served subject to the auth mode in effect (no session required when auth is
  off; a valid session required when it is on)

#### Scenario: LAN address is served

- **WHEN** the workbench is bound to a LAN address and a request carries
  `Host: 192.168.1.5:9797`
- **THEN** the guard passes — any IP-literal host is accepted — and the request
  is served subject to the auth mode in effect (the no-access-control startup
  warning appears only when the bind was allowed by explicit opt-in without
  auth)

#### Scenario: foreign-origin WebSocket upgrade is rejected

- **WHEN** a WebSocket upgrade carries `Origin: http://evil.example` while
  `Host` is `127.0.0.1:9797`
- **THEN** the upgrade is answered with 403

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
`GET /api/router` endpoint, and the retired node, alias, admin, and settings
endpoints (`/api/model-aliases*`, `GET /api/nodes`, `/api/admin/*`,
`GET /api/settings`) SHALL NOT be served. The authentication endpoints
`POST /api/auth/login`, `GET /api/auth/me` and `POST /api/auth/logout` are
served again — `GET /api/auth/me` in every auth mode, login and logout in
`rbac` mode — and the root-only user-management surface `/api/users*` SHALL be
served in `rbac` mode only; `token` mode SHALL NOT register it. Their contracts
are declared by this capability's auth requirements and by
`webui-user-management`.
<!-- note: 决策未规定 auth 关闭 / token 模式下 login、logout 是否注册；此处按「auth 关闭行为与今日一致」取未注册（404），token 模式因无用户库同样不注册；`GET /api/auth/me` 例外，恒 200 且报告模式 -->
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
  `/api/model-aliases*`, `GET /api/nodes`, or `GET /api/settings`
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

## ADDED Requirements

### Requirement: 非 loopback bind 需要 auth 或显式放行

当 `service.webui.host` 非 loopback 时，工作台 SHALL 先判定是否放行：鉴权已配置
（`auth = "rbac"` 且用户库至少一个启用用户，或 `auth = "token"` 且 token 存在）
时 SHALL 照常绑定；否则必须给出显式放行——`[service.webui]
allow_non_loopback_bind = true` 或 CLI flag `--allow-non-loopback-bind`——才
SHALL 绑定，并在启动日志输出一条「该地址无访问控制」警告。两者皆无时进程 SHALL
拒绝启动：stderr 只输出一行原因、以非零退出，不打印就绪信息、不写闩锁文件、不
保留专用退出码。该判定 SHALL 在绑定前执行一次，并在 `TcpListener::bind` 之后对
`listener.local_addr()` 再断言一次。

#### Scenario: 鉴权已配置允许公网 bind

- **WHEN** 配置设置 `host = "0.0.0.0"` 且 `auth = "rbac"`（用户库至少一个启用
  用户）或 `auth = "token"`（token 存在）
- **THEN** 绑定正常完成，除静态资源与 `GET /health` 外的路由要求会话；不输出
  「该地址无访问控制」警告

#### Scenario: 显式放行允许公网 bind

- **WHEN** 配置设置 `host = "0.0.0.0"`、鉴权未配置，且给出
  `allow_non_loopback_bind = true` 或 `--allow-non-loopback-bind`
- **THEN** 绑定正常完成，全部路由免登录服务，日志输出「该地址无访问控制」警告

#### Scenario: 无鉴权且无放行拒绝启动

- **WHEN** 配置设置 `host = "0.0.0.0"`、鉴权未配置，且未给出任何显式放行
- **THEN** 进程拒绝启动：stderr 只有一行说明原因，退出码非零；不绑定监听、不
  打印就绪信息、不写闩锁文件，也没有专用退出码

#### Scenario: 绑定后复核实际监听地址

- **WHEN** 配置声明 loopback，但 `TcpListener::bind` 之后
  `listener.local_addr()` 落在非 loopback 地址
- **THEN** 复核判定不通过，进程拒绝启动（非零退出），不开始服务

#### Scenario: 零用户 rbac 不构成放行

- **WHEN** 配置设置 `host = "0.0.0.0"` 且 `auth = "rbac"`，但用户库零启用用户
- **THEN** 该状态不构成放行；`rbac` 零用户本身即拒绝启动（见「鉴权模式由配置
  选择」），显式放行也不改变这一点

### Requirement: 鉴权模式由配置选择

`[service.webui] auth` SHALL 是模式字符串，仅接受 `""`（或缺省，即鉴权关闭：
全部路由免登录、无 cookie、无角色）、`"rbac"` 与 `"token"`。`[service.webui]
enabled` 键 SHALL NOT 存在；非字符串的 `auth`（含布尔 `true` / `false`）与未知
模式词 SHALL 在解析期被拒（非零退出，点名该键与合法词汇）。`"rbac"` 另需用户库
至少一个启用用户，否则 SHALL 拒绝启动。

#### Scenario: auth 缺省即关闭鉴权

- **WHEN** 配置未写 `[service.webui] auth` 或写 `auth = ""`
- **THEN** 每个路由（`/api/*`、`/ws`、静态资源）免登录服务，不下发会话 cookie，
  也不存在角色

#### Scenario: 遗留 enabled 键被拒

- **WHEN** 配置仍带 `[service.webui] enabled`（任意值）
- **THEN** 解析期拒绝：进程以非零退出，错误点名该键，不绑定监听

#### Scenario: 布尔 auth 被拒

- **WHEN** 配置写 `auth = true` 或 `auth = false`
- **THEN** 解析期拒绝：进程以非零退出，错误点名 `auth` 键与合法词汇（`""` /
  `"rbac"` / `"token"`）

#### Scenario: 未知模式词被拒

- **WHEN** 配置写 `auth = "basic"`（或任何非 `""` / `"rbac"` / `"token"` 的词）
- **THEN** 解析期拒绝：进程以非零退出，错误点名 `auth` 键与合法词汇

#### Scenario: rbac 零用户拒绝启动

- **WHEN** `auth = "rbac"` 且用户库零启用用户
- **THEN** 进程拒绝启动（非零退出），stderr 点名 `sebas auth add <name>` 与
  `SEBAS_WEBUI_USER` / `SEBAS_WEBUI_PASSWORD`

<!-- note: 决策未单列 RBAC 模式要求；rbac 的角色/权限矩阵、cookie 与登录限速语义仍由 webui-user-management 声明，零用户拒绝启动这一启动期行为钉在本要求 -->

### Requirement: Token 模式

`auth = "token"` 时工作台 SHALL 只从环境变量 `SEBAS_WEBUI_TOKEN` 取单个 token，
SHALL NOT 接受配置文件或命令行给出的 token。API 请求 SHALL 接受
`Authorization: Bearer <token>`，`/ws` 升级 SHALL 接受 `?token=<token>`，浏览器
SHALL 能以 `GET /?token=<token>` 一次性换得 HttpOnly 会话 cookie。有效 token
SHALL 视为 `root` 角色（拥有全部权限）。token 模式 SHALL NOT 使用用户库，SHALL
NOT 注册 `/api/users*`；token 缺失或为空 SHALL 拒绝启动；比较 SHALL 为常量时间。

#### Scenario: Bearer token 按 root 身份服务

- **WHEN** 请求带 `Authorization: Bearer <SEBAS_WEBUI_TOKEN>` 访问 `/api/*`
- **THEN** 请求被服务，身份视为 `root`（全部权限），不读用户库

#### Scenario: 缺 token 拒绝启动

- **WHEN** `auth = "token"` 且 `SEBAS_WEBUI_TOKEN` 未设置或为空
- **THEN** 进程拒绝启动（非零退出），stderr 点名该环境变量

#### Scenario: 错误 token 被拒且比较为常量时间

- **WHEN** Bearer 头或 `?token=` 的值与 `SEBAS_WEBUI_TOKEN` 不符（含前缀相同
  的值）
- **THEN** 请求被拒（401），比较按常量时间进行，不因前缀匹配或时序差异放行

#### Scenario: ws 接受 query token

- **WHEN** `/ws` 升级带 `?token=<SEBAS_WEBUI_TOKEN>` 且值正确
- **THEN** 升级成功并按 `root` 身份服务事件流

#### Scenario: 浏览器一次性换得 cookie

- **WHEN** 浏览器请求一次 `GET /?token=<SEBAS_WEBUI_TOKEN>`
- **THEN** 响应下发 HttpOnly 会话 cookie，此后请求凭该 cookie 通行，SHALL NOT
  要求后续请求再带 `?token=`

#### Scenario: token 模式无用户库与用户管理面

- **WHEN** `auth = "token"`
- **THEN** 不创建也不读用户库，`/api/users*` 未注册（404），`GET /api/auth/me`
  报告模式为 token 且身份为 `root`

<!-- note: 「一次性换 cookie」按「换发一次、此后凭 cookie 通行」理解，token 本身不因此作废 -->

### Requirement: 登录、登出与身份端点

工作台 SHALL 在 `rbac` 模式下提供 `POST /api/auth/login` 与
`POST /api/auth/logout`，并在每种鉴权模式下提供 `GET /api/auth/me`。login
SHALL 只接受 `{"username","password"}`：缺字段 SHALL 400；未知用户、密码错误与
被禁用账户 SHALL 得到同一条 401 文案；同一来源 IP 30 秒内超过 5 次尝试 SHALL
429，成功 SHALL 下发 `sebas_webui_session` cookie（HttpOnly、SameSite=Lax、24
小时不活动过期）。`GET /api/auth/me` SHALL 恒 200 并报告 `mode`（`off` / `rbac` /
`token`）、`authenticated`、`username`（可空）与 `role`（可空）。logout SHALL 使
会话失效并清除该 cookie。

#### Scenario: login 成功下发会话 cookie

- **WHEN** `rbac` 模式下以有效用户名与密码调用 `POST /api/auth/login`
- **THEN** 响应 200 并下发 `sebas_webui_session` cookie（HttpOnly、
  SameSite=Lax），后续请求凭该 cookie 认证

#### Scenario: login 缺字段 400

- **WHEN** login 请求体缺 `username` 或 `password`
- **THEN** 响应 400，不建立会话

#### Scenario: 凭据错误统一 401

- **WHEN** 用户名不存在、密码错误，或账户已被禁用
- **THEN** 三种情形都返回 401 且文案完全相同，不泄露用户是否存在

#### Scenario: 登录限速 429

- **WHEN** 同一来源 IP 在 30 秒内发起第 6 次登录尝试
- **THEN** 响应 429，该次尝试不校验凭据也不建立会话

#### Scenario: me 恒 200 报告身份

- **WHEN** 任意客户端（已认证或未认证）请求 `GET /api/auth/me`
- **THEN** 响应 200，含模式、`authenticated`、`username` 与 `role`；未认证时
  `authenticated` 为 false，SHALL NOT 返回 401

#### Scenario: logout 失效会话并清 cookie

- **WHEN** 已登录会话调用 `POST /api/auth/logout`
- **THEN** 该会话立即失效（后续带原 cookie 的请求 401），响应清除
  `sebas_webui_session` cookie

#### Scenario: 无用户库的模式不提供密码登录

- **WHEN** 鉴权未配置，或处于 token 模式（无用户库）
- **THEN** `POST /api/auth/login` 与 `POST /api/auth/logout` 未注册（404）；
  `GET /api/auth/me` 仍恒 200 并报告模式与 `authenticated`

### Requirement: 静态资源与健康检查不受鉴权门约束

SPA fallback（含 `GET /` 与任意浏览器 GET 路径）、`/assets/*` 静态资源与
`GET /health` SHALL 在每种鉴权模式下都免会话服务，未认证的登录页因此能加载；
SHALL NOT 因缺会话或权限对这些路径返回 401 / 403。该豁免 SHALL NOT 延伸到
`/api/*` 数据面与 `/ws` 升级——鉴权已配置时它们照常要求会话。

#### Scenario: 未认证可加载登录页

- **WHEN** 鉴权已配置且浏览器未认证时请求 `GET /`、`/assets/*` 与任意 SPA
  客户端路由
- **THEN** 全部照常服务（200），不返回 401 / 403

#### Scenario: health 恒可达

- **WHEN** 任意客户端请求 `GET /health`
- **THEN** 返回字面量 `ok`，与鉴权模式及会话状态无关

#### Scenario: 豁免不延伸到数据面

- **WHEN** 鉴权已配置且未认证的客户端请求 `/api/sessions` 或发起 `/ws` 升级
- **THEN** 响应 401——静态豁免不覆盖数据面与事件流

## REMOVED Requirements

### Requirement: 非 loopback bind 与开关联动

**Reason**: 该要求钉的是 `add-webui-auth-switch` 引入的布尔 `auth` 开关与 `AuthHandle::disabled()` 耦合——非 loopback bind 曾以登录开关与用户库状态为前置，并要求「照常绑定 + 无访问控制警告」。本 change 把 `[service.webui] auth` 改为模式字符串（`""` / `"rbac"` / `"token"`），布尔值在解析期即被拒，开关联动不再存在；用户库也重新参与放行判定。

**Migration**: 由新要求「非 loopback bind 需要 auth 或显式放行」整体接替：非 loopback bind 需鉴权已配置（`rbac` 至少一个启用用户，或 `token` 模式 token 存在）或显式放行（`[service.webui] allow_non_loopback_bind = true` 或 CLI flag `--allow-non-loopback-bind`），否则进程拒绝启动；「该地址无访问控制」警告只在无鉴权的显式放行下输出。
