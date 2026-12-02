## MODIFIED Requirements

### Requirement: HTTP route surface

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
the agent management cluster `GET /api/agents` (the built-in native kernel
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

#### Scenario: agents catalog lists configured agents and native

- **WHEN** the browser requests `GET /api/agents`
- **THEN** the response lists one entry for the native kernel (`id =
  "native"`) plus one entry per agents-store row (`id` = the store row id —
  config-seeded or UI-created, `display` = its display name), each with
  `reachable`, an optional `cause` when unreachable, and an optional
  `version`; no `driver` or backend-implementation field appears in the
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

### Requirement: 降级与错误表现

The WebUI frontend SHALL surface a visible global indicator when its live
connection to the server (`/ws`) is lost, and SHALL clear that indicator and
refresh visible view data automatically when the connection is restored
(the existing refetch hook). Data requests that fail at the network level
(server process down, DNS/connection failure) SHALL be distinguishable from
server-side business errors (4xx/5xx with a backend error body) so views can
react appropriately. List-style views (dashboard, project rail, sessions)
SHALL render an inline failure state with a retry affordance instead of a
blank panel when their initial data load fails.

#### Scenario: ws 断线显示全局横幅

- **WHEN** the `/ws` connection drops
- **THEN** a global connection banner is visible in the app shell, and the
  existing exponential-backoff reconnect keeps running

#### Scenario: 重连恢复后横幅消失并刷新数据

- **WHEN** the `/ws` connection is re-established
- **THEN** the banner disappears and the visible views refetch their data
  (the existing `sebas:refetch` behavior)

#### Scenario: 网络级失败可区分于业务错误

- **WHEN** a data request fails without an HTTP response (server process is
  down, connection refused)
- **THEN** the frontend error is a recognizable network-unreachable error
  rather than a backend-`ApiError` with business semantics

#### Scenario: 列表加载失败显示内联重试态

- **WHEN** the initial data load of the dashboard, project rail, or sessions
  view fails
- **THEN** the view renders an inline failure state with a retry affordance
  instead of an empty or silently stale panel

#### Scenario: summary 轮询失败等同 core 不可达

- **WHEN** an `/api/summary` request fails on the on-demand read path
- **THEN** the submit gate is unaffected — the failure surfaces inline (with
  retry), and no reachability state disables or enables submissions

### Requirement: Local-only binding

The workbench SHALL default to a loopback bind (`127.0.0.1:9797`). The bind
address SHALL stay configurable through `service.webui.host`; binding a
non-loopback address is permitted and SHALL log a warning that the address
has no access control (see「非 loopback bind 与开关联动」). No route
requires authentication.

#### Scenario: default loopback bind

- **WHEN** the configuration sets no `service.webui.host`
- **THEN** the workbench binds `127.0.0.1:9797`

#### Scenario: non-loopback refused without auth

- **WHEN** the configuration sets `service.webui.host = "0.0.0.0"`
- **THEN** nothing is refused — the bind proceeds without any login
  precondition, every route is served without login, and the startup log
  warns that the address has no access control

### Requirement: 非 loopback bind 与开关联动

当 `service.webui.host` 非 loopback 时，工作台 SHALL 照常绑定并启动，SHALL 在
启动日志中输出一条警告：该地址上没有任何访问控制（无登录、无角色）。绑定
SHALL NOT 以登录开关或用户库状态为前置条件——此类前置已随多用户登录移除。

#### Scenario: 开关关闭拒绝公网 bind

- **WHEN** 配置带有遗留的登录开关值（如 `auth = false`）且 `host = "0.0.0.0"`
- **THEN** 不再有任何拒绝——登录开关已随多用户登录移除，绑定照常完成并输出
  「该地址无访问控制」警告；遗留键启动时告警忽略

#### Scenario: 开关打开但零用户拒绝公网 bind

- **WHEN** 用户库零用户（或仍留有旧用户）且 `host = "0.0.0.0"`
- **THEN** 用户库不参与绑定判定，绑定照常完成；本阶段无登录，也不存在环境变量
  凭据引导

#### Scenario: 开关打开且凭据存在允许公网 bind

- **WHEN** 配置设置 `host = "0.0.0.0"`
- **THEN** 绑定正常完成，日志输出「该地址无访问控制」警告（而非「已启用登录鉴权」）

### Requirement: Mutation posture

State-changing workbench API mutations SHALL be POST-only (non-POST gets 405)
and guarded by an origin check: empty origin or loopback origin (`127.0.0.1`,
`localhost`, `::1`) passes; a non-loopback origin is rejected with 403.
Provider management mutation routes under `/api/providers*` follow the same
posture: POST-only with the same origin check, applying to the provider store
in-process. In the shipped UI, browser buttons post with a loopback origin,
which is the operative mutation guard.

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

- **WHEN** a mutation POST arrives with a loopback origin
- **THEN** it is processed with no additional gate — no control plane, login,
  or role check exists in this phase

### Requirement: Router-free API surface and IPC-only server edge

The WebUI's HTTP API surface SHALL NOT expose a model-gateway (router)
concept: no route namespace or endpoint named after the router, and no
WebUI-originated network connection to any router process. The session core
and the WebUI run in one process, so the server side has no IPC edge:
session, provider, and defaults data flows read and write the state store
in-process. LLM inference traffic SHALL NOT transit the WebUI; agent drivers
reach upstream providers directly in the provider mode in effect.

#### Scenario: retired router namespace is gone

- **WHEN** any request hits a `/router/api/*` path or `GET /api/router`
- **THEN** the response is 404, and no such route is registered

#### Scenario: provider change propagates without a WebUI-to-router call

- **WHEN** the operator renames a provider through the WebUI provider surface
- **THEN** the mutation commits to the state store in-process and takes
  effect immediately; no HTTP call from the WebUI to any separate process
  occurs

#### Scenario: reload trigger has no WebUI surface

- **WHEN** the operator wants a gateway configuration change to take effect
  immediately
- **THEN** no WebUI endpoint exists for that purpose — the router concept is
  retired, and provider changes take effect through the in-process store

### Requirement: Session dashboard and focus semantics

The cross-project session list SHALL render one row per known session (encoded key, operator label or first-message preview, session id, status slug, relative last-active), active-first, and SHALL be reachable from the workbench rather than from primary navigation. The session list SHALL exclude archived sessions — those are served by `GET /api/archive`. Selecting a session in the rail, opening its `/sessions/{key}` deep link, or posting `/switch` SHALL focus that session in place — a display pointer only that never changes message routing — and `switch` returns the redirect target or 404 for an unknown key. There SHALL be no separate per-session detail surface: the workbench renders the focused session. Switching the displayed project SHALL NOT alter the focused session pointer. The rail's current-session marker SHALL be derived from the focused-session pointer, not from the browser location.

会话选择 SHALL 反映到 URL：聚焦任一会话时地址 SHALL 更新为其 `/sessions/{key}` 形式（history pushState，不引发页面跳转）；无焦点（新建态）时地址回落 `/`。带会话地址刷新/重开 SHALL 恢复对该会话的焦点（会话已不存在时按未知键如实降级）。rail 标记仍由焦点指针派生，不因 URL 直接改写。

The focused-session pointer SHALL be the single source of truth for the workbench composer's follow-up vs creation mode: with a focused session the composer targets that session; without one the composer is in creation mode. Any path that focuses a session (switch endpoint, deep-link visit, placeholder creation) SHALL leave the composer able to submit a follow-up message to that session without further operator action.

`GET /api/summary` SHALL NOT embed the focused session's full transcript; conversation content SHALL be fetched via the per-session detail endpoint with an incremental cursor. The dashboard SHALL rate-limit and dispatch refetches: lightweight events (session metadata, presence) refresh lists, turn content events update only the focused conversation via its cursor — an operator's browser SHALL NOT issue a full refetch storm (multi-request × whole-transcript responses) per streamed frame.

前端 SHALL 在会话重建或工作台进程重启后作废本地增量游标：当快照响应携带的世代/起始位置与本地游标矛盾（本地游标大于服务端当前日志长度，或会话标识世代变化）时，客户端 SHALL 丢弃本地游标与缓冲、重取全量快照，不得因陈旧游标永久拒收增量。

对话视图 SHALL 在回合进行中自动跟随流式输出：当操作者已聚焦该会话并处于贴底跟随状态时，新到内容 SHALL 持续滚动可见；未读缝的显隐 SHALL NOT 重建整个对话 DOM（既有条目的展开态 SHALL 保留）。流式期间渲染 SHALL NOT 对未变化的历史条目做整块重解析——正文增量 SHALL 以增量方式合并进当前条目。

会话列表页（`/sessions`）在 1280px 宽视口 SHALL 完整可用：卡片栅格 SHALL 换行收纳或提供横向滚动，任何卡片的操作入口（如 Focus/Close）SHALL 可达，SHALL NOT 出现被视口裁剪且不可滚动回收的列。

#### Scenario: focus is cosmetic

- **WHEN** the user focuses session B in the WebUI while session A is active
- **THEN** subsequent submissions still route to their own sessions per the
  session mapping, unchanged

#### Scenario: switch unknown key

- **WHEN** `/api/sessions/{key}/switch` posts a key not in the map
- **THEN** the response is 404

#### Scenario: rail selection focuses in place

- **WHEN** the operator selects a session in the rail
- **THEN** that session becomes focused, the workbench renders its conversation in place, and the operator is not navigated to a separate detail page

#### Scenario: selection writes the session URL

- **WHEN** the operator selects a session in the rail（或经任意聚焦路径）
- **THEN** 地址栏更新为该会话的 `/sessions/{key}`，页面不发生跳转重载

#### Scenario: reload keeps focus from URL

- **WHEN** the operator reloads the page while the address carries `/sessions/{key}`
- **THEN** 该会话恢复为焦点会话；地址指向未知会话时工作台如实降级（空焦新建态或未知提示），不白屏

#### Scenario: project switch leaves focus alone

- **WHEN** the operator switches the displayed project
- **THEN** the focused session pointer is unchanged

#### Scenario: archive hides session from list

- **WHEN** a session is archived
- **THEN** it is no longer returned by `GET /api/sessions` and appears only in the `GET /api/archive` response

#### Scenario: focusing enables immediate follow-up

- **WHEN** a session becomes focused through any supported path
- **THEN** the workbench composer's next submission is delivered to that session as a follow-up message

#### Scenario: summary stays small while transcript is large

- **WHEN** the focused session has a multi-megabyte transcript and a turn is streaming
- **THEN** `GET /api/summary` responses remain in the kilobyte range; conversation content flows only through the session detail endpoint with the cursor

#### Scenario: streamed frame does not trigger full refetch

- **WHEN** a `turn.append` frame arrives
- **THEN** the dashboard updates the focused conversation from the frame (or a cursor-limited detail fetch), without re-fetching projects, sessions, and the full summary

#### Scenario: stale cursor after core restart converges

- **WHEN** the workbench process restarts and the rebuilt session log assigns positions from zero while the browser holds an old high-water cursor
- **THEN** the browser detects the contradiction, resets its cursor, refetches the full snapshot, and subsequent increments apply normally

#### Scenario: auto-scroll follows streaming at the bottom

- **WHEN** the operator is focused and pinned to the bottom while output streams
- **THEN** new content stays in view without manual scrolling

#### Scenario: seam toggle preserves DOM state

- **WHEN** the unread seam appears or disappears during streaming
- **THEN** previously rendered entries are not rebuilt from scratch and expanded thinking/tool items keep their open state

#### Scenario: sessions grid stays usable at 1280

- **WHEN** 1280px 宽视口打开会话列表页且卡片不少于三张
- **THEN** 栅格换行或可横向滚动，任一卡片的 Focus/Close 等操作完整可达，无被裁剪且不可达的列

### Requirement: Web session close

`POST /api/sessions/{key}/close` SHALL kill the ACP child when the mapping
is active, drop the mapping, clear the session's permission allowlist, and
clear the focused-session pointer if it pointed at the closed session.
Dormant mappings drop without a kill. Unknown keys return 404. For an active
session the workbench asks for confirmation inline (the rail row's overflow
menu) before sending the close; the close endpoint itself performs no
server-side confirmation.

#### Scenario: close active session

- **WHEN** the user confirms closing an active session from the workbench
- **THEN** the child process is terminated, the mapping is removed, and the
  permission allowlist for that session is cleared

#### Scenario: close unknown

- **WHEN** the close endpoint is called with an unknown key
- **THEN** the response is 404 and nothing is mutated

### Requirement: Session backend seam

The WebUI SHALL access sessions through a backend abstraction rather than a
concrete dispatch handle, so route tests can drive the surface through a fake
backend. The WebUI crate SHALL NOT depend on the sebas binary crate to obtain
the backend; the binary crate SHALL supply the single in-process
implementation at startup. **补充**：approval_answer 与 set_session_model SHALL
端到端走 fake-claude 沙箱验证（happy-path + typed-rejection 路径）；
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

#### Scenario: startup-failure banner via fake-claude sandbox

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

- **WHEN** 同一审批流程在单进程沙箱重复执行（fake-claude 触发 gated tool call
  → review-card → answer → acp 子进程继续）
- **THEN** allow / deny 各一条旅程全绿（分离部署形态已不存在，无双拓扑对照）

#### Scenario: approval_answer end-to-end (allow path)

- **WHEN** fake-claude 触发 gated tool call（触发词 "perm"）、后端将审批请求呈现为 webui review-card、操作员点 allow
- **THEN** webui POST `/api/permissions/{rid}/answer` with allow；审批应答送达 acp 子进程；子进程以 allowed 工具结果呈现；transcript 完成（acp 回合 Done）

#### Scenario: approval_answer end-to-end (deny path)

- **WHEN** fake-claude 触发 gated tool call、操作员点 deny
- **THEN** webui POST `/api/permissions/{rid}/answer` with deny；审批应答送达 acp 子进程；子进程以 denied 工具结果呈现；回合 Done

#### Scenario: approval_answer rejects unknown request_id

- **WHEN** webui POST `/api/permissions/{rid}/answer` with `rid` 不存在
- **THEN** 后端回 4xx typed rejection（`UnknownRequestId` 或同类）；前端不渲染成功状态

#### Scenario: set_session_model happy-path via webui

- **WHEN** 沙箱 fake-claude 启动带 `configOptions.model` 多 model、用户 POST `/api/sessions/{key}/model` with `{model_id: "<另一 model>"}`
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

### Requirement: WebUI bind failure exit code

When the HTTP listener cannot bind to the configured address, the workbench
process SHALL print the cause on stderr and exit with a non-zero status. It
SHALL NOT reserve a distinct exit code for bind failures and SHALL NOT write
any state for a supervisor to consume.

#### Scenario: port already occupied

- **WHEN** the configured address is already bound by another process
- **THEN** the process exits non-zero and stderr names the address or port

#### Scenario: recovery via restart

- **WHEN** the blocking process exits and the operator starts `sebas` again
- **THEN** the bind succeeds and the workbench serves normally

#### Scenario: non-bind crash is not degraded

- **WHEN** the process exits non-zero for a cause other than bind failure
  (for example the sebas home cannot be initialised)
- **THEN** the cause is printed on stderr; no component distinguishes exit
  codes and no supervisor state is written

### Requirement: Honest session rejection causes

会话创建/驱动被拒时呈现给操作员的原因 SHALL 指名目标执行体与真实原因（如
native 缺 provider 凭据），SHALL NOT 以笼统的「不可达」字样掩盖执行体侧的
具体拒绝。单进程形态下不存在跨进程的核心通道，呈现文案 SHALL NOT 使用
「核心不可达 / 通道断开」类别。

#### Scenario: native 缺凭据的拒绝不再误报核心不可达

- **WHEN** native 执行体未配置 provider 凭据，客户端以 `agent: "native"`
  请求创建会话
- **THEN** 拒绝文案指名 native 执行体与缺凭据原因，且不包含「不可达」字样

#### Scenario: 通道断开仍呈现不可达

- **WHEN** 目标执行体无法承载会话（如 agent 定义缺失或启动失败）
- **THEN** 拒绝文案指名该执行体与真实原因；SHALL NOT 出现「核心不可达 /
  通道断开」类别——本阶段不存在跨进程通道

### Requirement: 设置弹窗分区与缺省首项

设置弹窗 SHALL 暴露分区导航，分区 SHALL 按下列顺序排列：`Generic` → `Appearance` →（组间分隔线）`Models` → `Agents` →（弹性留白 + 组间分隔线，压底）`Env Vars` · `About`。打开弹窗时缺省聚焦 `Generic` 分区；用户上次停留分区 SHALL 在新会话首次打开时被记住（localStorage），之后打开仍按记忆回到上次分区；记忆中的值若已不存在于分区表（如旧值 `settings`），SHALL 回退到缺省分区。

导航项 SHALL 提供足够的点击目标与选中可见性：行高约 36px、字号不低于 0.875rem、整行 hover 反馈、当前项以左侧 accent 竖条标示。

`Generic` 分区 SHALL 收敛为纯通用可配置项分区，不再承载环境变量表；在语言切换等偏好落地前，主区 SHALL 呈现说明占位文案（指明偏好项后续提供）。

`Agents` 分区 SHALL 承载 agent 目录管理（见 agent-settings 能力）：builtIn `native` 行只读恒在，其余条目可增删改；创建/编辑表单提供 `claude` / `opencode` / 自定义 ACP 三种驱动形态，保存后免重启生效。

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
- **THEN** 主区列出 builtIn `native` 行（只读）与全部 agent 条目（可编辑、可删除），并提供新建入口（`claude` / `opencode` / 自定义 ACP 三种驱动形态）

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

### Requirement: 会话创建携带 mode

`POST /api/sessions` SHALL 接受 `mode` 字段，词汇为 `ask / edit / allow / auto`。创建对话框预填 `ask` 并在 wire 上无条件发送 mode 字段——不存在"缺省 = 省略字段"的空路径；协议层仍容忍缺省/null（按 `ask` 以外的执行体默认处理），但 WebUI 自身的创建路径恒发送显式值。未知词汇 SHALL 返回 400 指出非法值，SHALL NOT 静默降级为默认。`mode` 与 `agent`/`model` 一样在创建时记入会话映射；0-turn 占位会话 SHALL 记住请求的 mode，并在首条消息触发 spawn 时应用。

#### Scenario: 创建会话带 mode=allow

- **WHEN** 客户端 `POST /api/sessions` 携带 `{"agent":"claude","prompt":"...","mode":"allow"}`
- **THEN** 会话以 mode=allow 建立，后续快照可见请求的 mode

#### Scenario: 未知 mode 如实拒绝

- **WHEN** 客户端 `POST /api/sessions` 携带 `"mode":"plan"`
- **THEN** 返回 400 并指出 mode 非法，不创建会话

#### Scenario: 占位会话记住 mode

- **WHEN** 不带 prompt 创建会话且携带 `mode=edit`
- **THEN** 建立 0-turn 占位，不 spawn 子进程；首条消息到达时以 edit 的语义 spawn

### Requirement: 会话中途切换 mode

WebUI SHALL 暴露 `POST /api/sessions/{key}/mode`（请求体 `{"mode": "<ask|edit|allow|auto>"}`，同创建词汇与校验）。切换 SHALL 沿会话放置路径送达执行体（claude 会话经 driver 运行时权限模式切换）。执行体接受与否 SHALL 经事件流反馈：接受后会话快照的 mode 更新；拒绝或执行体做不到时 SHALL 产生非致命错误事件（UI 显示错误、mode 保持原值），SHALL NOT 终止会话。

#### Scenario: 本机会话切换成功

- **WHEN** 对运行中的本机 claude 会话 POST `/api/sessions/{key}/mode` with `{"mode":"allow"}`
- **THEN** driver 收到运行时权限模式切换并回 `ModeChanged`；快照 mode 更新为 allow

#### Scenario: 执行体拒绝切换不致命

- **WHEN** 切换请求被执行体拒绝（如 agent 不支持该模式）
- **THEN** 会话收到一条非致命错误事件（UI 可见），快照 mode 保持原值，会话继续可用

### Requirement: 会话 mode 在 dashboard 可见可切

会话 dashboard SHALL 展示当前会话的 mode，切换入口 SHALL 位于输入框底沿左端，与模型芯片、提交按钮同一工具条，提交后走中途切换端点。会话头部 SHALL NOT 渲染 mode 切换控件。

mode 切换下拉（含创建对话框的 mode 下拉）SHALL 支持连续指针交互：选择一项后，再次以鼠标点击 SHALL 重新展开选项列表（组件的展开态视觉与实际行为 SHALL 一致），无需刷新页面或改用键盘。

#### Scenario: composer 创建表单的 mode 选择

- **WHEN** 操作者在创建对话框展开表单
- **THEN** 表单提供 mode 下拉，缺省项为「agent 默认」（不发送 mode 字段）

#### Scenario: 会话头部切换 mode

- **WHEN** 操作者在输入框底沿的 mode 下拉选择另一个 mode
- **THEN** 前端提交 `POST /api/sessions/{key}/mode`；成功后下拉显示的 mode 更新，失败显示非致命错误且保持原显示

#### Scenario: 下拉可再次展开

- **WHEN** 操作者从 mode 下拉选择一项后，再次以鼠标点击该下拉
- **THEN** 选项列表重新展开；且下拉的展开指示（箭头方向）与列表实际显隐一致

### Requirement: SessionBackend seam 承载 mode

`SessionBackend` 的 spawn / placeholder / 切换方法 SHALL 携带 mode 维度（与 agent/model 同构）：进程内后端把 mode 交给执行体映射。 seam 的默认实现对 mode 的降级 SHALL 如实（不支持 mode 的后端不假装生效）。

#### Scenario: 分离部署 wire 携带 mode

- **WHEN** 创建会话携带 mode
- **THEN** 进程内后端把该 mode 原样交给执行体映射，无需任何跨进程 wire 翻译
  （分离部署形态已不存在）

#### Scenario: 不支持 mode 的执行体如实回报

- **WHEN** mode 发给无法生效它的执行体（如 native 内核、未声明 mode 能力的通用 ACP agent）
- **THEN** 创建成功但该执行体不声称 mode 生效；能回报 effective 的位置如实回报空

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
- **THEN** 请求照常服务——本阶段无鉴权门，仅受请求来源护栏（Host / 同源）约束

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
闭。既有「与服务器的连接已断开」横幅 SHALL 收编为本层的持续 warn 驻留横幅，
旧实现 SHALL 移除。通知层与 settings 弹窗等浮层叠放时 SHALL 保持在上；窄屏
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

- **WHEN** `/ws` 连接断开
- **THEN** 一律按持续 warn 驻留横幅呈现——不存在鉴权拒绝型断开的特殊档位
  （本阶段无鉴权）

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

### Requirement: About 分区的 toolchain 探测

The About section SHALL attempt to detect the Rust toolchain version and
display the result. When detection fails or the toolchain is absent, the
field SHALL state an explicit unavailable reason (for example「未安装」or
「探测失败」) instead of a bare「未知」placeholder, so the operator can
distinguish「没装」from「没探测到」. The remainder of the About fields
(version, uptime, default agent, provider count) keep their
current behavior; richer build segments remain owned by the
`add-about-build-info` change.

#### Scenario: toolchain 存在时显示版本

- **WHEN** the runtime has a detectable Rust toolchain and the operator
  opens About
- **THEN** the toolchain field shows the detected version

#### Scenario: toolchain 缺失时显示明确原因

- **WHEN** detection fails or no toolchain is installed
- **THEN** the field names the cause explicitly instead of showing「未知」

## REMOVED Requirements

### Requirement: Standalone core-client semantics

**Reason**: 独立 webui 进程与 core 会话通道（unix socket + secret）随单进程化移除，不再存在「standalone 与 in-process 两条后端路径」的区分。

**Migration**: 唯一的进程内后端由「Session backend seam」承载；会话数据与变更同进程直接生效，浏览器是唯一客户端。

### Requirement: Admin actions via control plane

**Reason**: watchdog 控制面（control RPC、control secret）与 `/api/admin/*` 管理代理面随看门狗一并移出产品。

**Migration**: 进程重启、升级等运维动作由操作者在命令行执行；无任何管理代理路由（`/api/admin/*` 返回 404）。

### Requirement: Watchdog lifecycle ownership

**Reason**: 看门狗监督随单进程化移除；webui 不再是被拉起、被监督的子进程，而是工作台进程自身的一部分。

**Migration**: `sebas`（无子命令）即工作台进程；端口冲突表现为绑定失败的非零退出（见「WebUI bind failure exit code」与 single-process-workbench 的启动失败语义）。

### Requirement: Supervisor Degraded state

**Reason**: 无监督器即无服务状态机；`ServiceState`/`Degraded` 随看门狗移出产品。

**Migration**: 无——进程失败即非零退出，由操作者重新启动。

### Requirement: 全局核心可达性横幅

**Reason**: 跨进程「核心可达性」随 core 会话通道移除；单进程形态下唯一可能的断连是浏览器到工作台进程的 HTTP/WS 连接，不再有需要 fatal 锁定遮罩的核心失联档位。

**Migration**: WS 连接断开由通知层的持续 warn 驻留横幅与「降级与错误表现」的全局连接指示呈现，恢复后横幅消失并触发数据刷新；无锁定遮罩、无可达性分档文案。

### Requirement: Services 分区与 router 状态归属

**Reason**: 受管服务分区（watchdog 子进程表与 enable/disable/restart 动作）与 router 运行状态呈现随看门狗与模型网关移出产品。

**Migration**: 设置弹窗不再有 Services 分区；进程由操作者在命令行管理；Models 分区只承载 provider 管理。

### Requirement: 鉴权开关（auth）与首启用户引导

**Reason**: 多用户登录与角色整体移出产品；本阶段不存在鉴权门、首启引导与用户库门禁语义。

**Migration**: 无登录页、无首启设置、无 `/api/auth/*` 路由；遗留 `auth` 配置键启动时告警并忽略（见 single-process-workbench「Retired configuration is tolerated」）。

### Requirement: 多用户登录形态

**Reason**: 登录形态是多用户登录能力的一部分，随该能力整体移出产品。

**Migration**: 无登录路由与登录页；`/api/auth/*` 返回 404，工作台直接呈现仪表盘。

### Requirement: 项目注册降级如实提示

**Reason**: 其触发前置「状态库经核心通道不可达」随通道移除而不存在——单进程形态下状态库就在本进程内，库不可用即启动失败；本地文件注册表降级路径随之失效。

**Migration**: 项目注册直写进程内 projects 库；启动期库不可用按 single-process-workbench 的 plain-exit 语义退出；运行期注册失败以类型化错误就地呈现。

## ADDED Requirements

### Requirement: Host header must be an IP literal or localhost

Every HTTP request the workbench serves — including the WebSocket upgrade —
SHALL be answered with 403 unless the request's `Host` header names an IP
literal or `localhost` (any port allowed). This request-source guard backs
the no-login posture against DNS rebinding. The WebSocket upgrade SHALL
additionally apply the same-origin rule: it is served only when the `Origin`
header's authority equals the `Host` header's authority, or the `Origin` host
is a loopback address. Both checks apply regardless of the configured bind
address.

#### Scenario: rebound host name is rejected

- **WHEN** a request carries `Host: attacker.example`
- **THEN** the response is 403 and the request is not processed further

#### Scenario: loopback browser session is served

- **WHEN** a browser at `http://127.0.0.1:9797` loads the workbench and opens
  its WebSocket
- **THEN** the page is served and the `/ws` upgrade succeeds (Host is an IP
  literal; Origin authority equals Host authority)

#### Scenario: Vite dev proxy origin is served

- **WHEN** the frontend is developed behind the Vite dev proxy (request Host
  `127.0.0.1:5273`, Origin `http://127.0.0.1:5273`)
- **THEN** requests and the WebSocket upgrade are served

#### Scenario: LAN address is served

- **WHEN** the workbench is bound to a LAN address and a request carries
  `Host: 192.168.1.5:9797`
- **THEN** the request is served — any IP-literal host is accepted (the
  non-loopback bind logs its no-access-control warning at startup)

#### Scenario: foreign-origin WebSocket upgrade is rejected

- **WHEN** a WebSocket upgrade carries `Origin: http://evil.example` while
  `Host` is `127.0.0.1:9797`
- **THEN** the upgrade is answered with 403
