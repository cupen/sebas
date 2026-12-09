# webui Specification

## Purpose
Defines the local web workbench: its HTTP route surface, the local-only
security baseline (loopback binding, request-source guards, mutation
guards), the optional authentication modes selected by `[service.webui] auth`
(none, multi-user roles, single token) together with the non-loopback bind
gate, the session dashboard and its focus/close semantics, and the
in-process backend seam to the session core.

## Requirements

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

### Requirement: Archive persistence

The archive registry SHALL persist to its own file, separate from the project registry and the core state store. Each entry SHALL record the session key, the original project path, the session label, the archive timestamp, and the retention deadline.

The archive file's location SHALL resolve in the following priority order: an explicit `SEBAS_ARCHIVE_PATH` override; otherwise `archive.json` in the sebas state directory (`SEBAS_HOME`, with `SEBAS_STATE_DIR` honored as a legacy alias and `~/.sebas` as the default), so that deployments which pin the state directory — sandboxes in particular — pin the archive with it. The legacy default (`archive.json` directly under the home `.sebas` directory) SHALL be honored as a migration source only: when the resolved location holds no archive file and the legacy location does, the WebUI SHALL move the legacy file to the resolved location at startup; when the move fails, the WebUI SHALL warn and continue reading from the legacy location rather than silently starting empty. A migration SHALL be announced through the WebUI's notification channel.

#### Scenario: archive survives restart

- **WHEN** the WebUI process is restarted after sessions were archived
- **THEN** the same archived sessions are listed

#### Scenario: archive expiry clean on startup

- **WHEN** the WebUI starts and an archived session has passed its retention deadline
- **THEN** that entry is removed from the archive file and the session is no longer listed

#### Scenario: pinned state directory pins the archive

- **WHEN** the WebUI runs with `SEBAS_HOME` pinned inside a sandbox directory and no `SEBAS_ARCHIVE_PATH` is set
- **THEN** the archive file is read and written inside that same sandbox directory, and no path under the real home directory is read or written

#### Scenario: explicit override wins

- **WHEN** `SEBAS_ARCHIVE_PATH` is set
- **THEN** that exact file is used regardless of the state directory

#### Scenario: legacy archive migrates forward

- **WHEN** the WebUI starts with no archive file at the resolved location and a legacy archive file exists under the home `.sebas` directory
- **THEN** the legacy file is moved to the resolved location, its entries are listed as before, and a notification announces the migration

#### Scenario: failed migration degrades read-only rather than empty

- **WHEN** the legacy move fails at startup
- **THEN** the WebUI warns, continues to serve the legacy entries, and does not start an empty archive over them

### Requirement: Focused session termination is reflected consistently

When a session the operator is focused on is terminated and removed by the
backend — child process crash, dispatch reaping, or any other removal — the
focused view SHALL leave the Working state in the same update cycle: it SHALL
NOT continue rendering a live session with an active stop control once the
backend no longer knows the session. The termination SHALL be announced
through the notification channel with the session label and the observed
cause (for a child crash, at minimum that the agent process exited
unexpectedly), and the transcript already received SHALL remain viewable. The
rail, the focused view, and the backend session list SHALL agree on the
session's existence.

#### Scenario: child crash ends the Working state

- **WHEN** the focused session's agent child crashes after emitting partial
  output and the backend removes the session
- **THEN** the focused view stops presenting Working and its stop control, a
  notification names the crashed session, the received transcript stays
  readable, and the rail no longer lists the session

#### Scenario: rail and focused view agree with the backend

- **WHEN** a session is removed by the backend for any reason
- **THEN** within the same update cycle the rail drops the row and a focused
  view of that session either closes or presents the read-only remnant — it
  never shows a live state the backend does not confirm

### Requirement: Configurable archive retention

The WebUI config SHALL support an `archive_retention_days` field under the `[service.webui]` section (the WebUI 配置的现唯一归属地；无独立 `[webui]` 顶层节), with a default of 30 days. The expiry check SHALL run at WebUI startup and on every `GET /api/archive` or `GET /api/sessions` request.

#### Scenario: default retention

- **WHEN** no `archive_retention_days` is set in the config
- **THEN** the default retention of 30 days applies

#### Scenario: custom retention

- **WHEN** `[service.webui] archive_retention_days = 60` is set
- **THEN** archived sessions are retained for 60 days

### Requirement: Provider management page

The WebUI settings SHALL provide a provider management page backed by the
core-owned provider store (see `provider-management`), reached through the
WebUI's `/api/providers` surface. It SHALL support: listing providers with
name, preset-or-custom mark, base URL slots, key-configured state, kernel
availability, and each model entry's capability tags; creating a provider
either from a preset or as custom; editing an existing provider; and deleting
a provider. Fetching a provider's official model list is specified separately
by the `Fetch models from the provider's official base URL` requirement, not
here.

The editor SHALL be one form whose field set follows the preset selection.
With a preset selected it SHALL offer the instance name (defaulting to the
preset name), the API key, and the default model only; it SHALL NOT render
a base URL input, the model entries, or a protocol input. Without a preset
it SHALL offer the instance name, the API key, one base URL input, the model
entries, the default model, and — behind an Advanced disclosure collapsed by
default — `api_key_env`. That single base URL SHALL be the Anthropic Messages
endpoint the built-in kernel dials, and it SHALL be stored as
`base_url_anthropic`; the two OpenAI base URL slots SHALL NOT be user inputs,
and a save SHALL leave their stored values unchanged. The editor SHALL offer
at most one base URL per provider: a second protocol surface requires a second
provider row. The model rename map
SHALL NOT be a user input, and a save SHALL leave it as stored. The editor
SHALL NOT offer a protocol input.

The model list SHALL be a dynamic form: one row per entry the operator may
add to and remove from freely, each entry carrying an id and its capability
tags (`text` implicit, with `vision`, `audio`, and `video` selectable). The
list SHALL be editable for custom providers; a preset-derived provider's
editor SHALL NOT offer it. The Models block SHALL carry the fetch action that
reads the model list from the editor's base URL.

The default model control SHALL offer the editor's current model entries (the
preset's code-table entries for a preset-derived provider) plus a free-text
value; an empty value SHALL mean the first model entry.

The editor and every store-backed provider row SHALL report whether the
built-in `sebas` kernel can resolve that provider, naming the missing piece.
A `config.toml` seed row is a read-only projection that carries no credential
state, so it carries no such report. This report SHALL NOT block saving.

The editor SHALL render a control that stores a provider with
`protocol = "fake"` only while the workbench reports the fake entry as enabled
(see `fake-provider-upstream`).

Secret inputs SHALL never be pre-filled, and an empty secret submit SHALL
preserve the stored key. Mutations SHALL surface their errors (duplicate,
validation, unavailable) in the page. Choosing an option inside any select
control of the provider editor SHALL NOT close the editor. A submit SHALL be
rejected only for a missing or duplicate instance name.

#### Scenario: preset-derived provider shows read-only URLs

- **WHEN** the user opens provider `glm` (preset-derived) for editing
- **THEN** the editor offers the instance name, the API key, and the default
  model only; neither the base URL slots nor the model entries are rendered,
  while the provider row keeps showing the preset's code-owned URLs read-only

#### Scenario: create from preset

- **WHEN** the user creates a provider from preset `glm` entering an API key
  and a default model
- **THEN** the create request carries the preset selection, the key, and the
  default model, but no base URL fields and no model entries, and the provider
  appears in the list

#### Scenario: custom provider full editing

- **WHEN** the user creates a custom provider filling the single base URL
- **THEN** the create succeeds and the edit form exposes that same single base
  URL input for later adjustment

#### Scenario: probe from the page

- **WHEN** the user runs a fetch on a provider with a usable base URL
- **THEN** the page shows the returned model ids without leaving the page

#### Scenario: delete reflects immediately

- **WHEN** the user deletes provider `alpha` from the page
- **THEN** the provider disappears from the list without a page reload

#### Scenario: preset instance name defaults without input

- **WHEN** the user creates from preset `glm` without opening the Advanced
  disclosure
- **THEN** the provider is stored under the name `glm`, and renaming it is
  the only path to a second instance of the same preset

#### Scenario: custom provider minimal input

- **WHEN** the user creates a custom provider entering only an instance name
- **THEN** the create succeeds with warnings about the missing endpoint and
  credential, without the operator opening the Advanced disclosure

#### Scenario: advanced section collapsed by default

- **WHEN** the custom provider editor opens, in create or edit mode
- **THEN** `api_key_env` is behind a collapsed disclosure and is not submitted
  as a user-entered value unless the operator opens it, and a preset-derived
  editor offers no `api_key_env` input at all

#### Scenario: openai slots are preserved and not offered

- **WHEN** the user saves a custom provider that stores OpenAI base URL slots
- **THEN** those slots keep their stored values and the editor offers no input
  for them

#### Scenario: multiple model entries with capability tags

- **WHEN** the user adds several model entries to a custom provider and marks
  one as `vision`
- **THEN** the list preserves order, that entry carries `vision` alongside
  the implicit `text`, and the others carry `text` alone

#### Scenario: model list is editable for a custom provider

- **WHEN** the user adds a model entry to a custom provider
- **THEN** the entry is stored on that provider without altering any preset's
  code-table data

#### Scenario: model list is editable for a preset-derived provider

- **WHEN** an API client adds a model entry to a preset-derived provider
- **THEN** the entry is stored on that provider without altering the preset's
  code-table data, and the settings editor keeps offering no model-list input
  for that provider

#### Scenario: preset-derived model list stays as stored

- **WHEN** the user saves a preset-derived provider after changing only its
  default model
- **THEN** the provider's stored model list is unchanged

#### Scenario: one base URL per provider

- **WHEN** the operator opens the custom provider editor
- **THEN** exactly one base URL input is rendered, and adding a second protocol
  surface means creating a second provider row

#### Scenario: kernel availability is reported

- **WHEN** a custom provider has no Anthropic base URL
- **THEN** the editor and the provider row both report that the built-in
  kernel cannot resolve it, naming the missing endpoint, and the provider can
  still be saved

#### Scenario: selecting an option does not close the editor

- **WHEN** the user picks a preset, a default model, or a capability tag
  inside the provider editor
- **THEN** the editor stays open and the chosen value is retained

#### Scenario: secret is preserved on empty submit

- **WHEN** the user edits a provider and submits with the API key field left
  empty
- **THEN** the stored key is unchanged and no key material was rendered

### Requirement: web_spawn 失败的立即内显
webui 在为会话派生 acp 子进程（web_spawn）时 SHALL 把 spawn failure 立即 inline 到 transcript 作为可读错误事件，**不**延后到后续 Removed 事件或会话状态变更。错误事件 SHALL 包含失败原因（exit code / stderr 末行 / spawn error message）与时间戳；transcript SHALL 在新子进程的未成功期间持续呈现该错误而不被后续成功 turn 隐式覆盖。Removed 事件仍可作为次要信号补充，但 SHALL NOT 作为 spawn failure 的首次呈现路径。

#### Scenario: spawn failure surfaces immediately in transcript

- **WHEN** webui 为某会话派生 acp 子进程失败（exit code 非零或 spawn 系统调用失败）
- **THEN** transcript SHALL 立即出现一条错误事件，含失败原因；会话状态 SHALL 标记为 spawn-failed（而非仍按 placeholder/empty 假装存在）

#### Scenario: repeated failure does not silently retry

- **WHEN** 同一会话连续 web_spawn 失败 2 次以上
- **THEN** transcript SHALL 累计呈现失败计数与最近一次原因，**不**静默重试；操作员 SHALL 在 UI 上明确看到 spawn 已失败

#### Scenario: spawn success after prior failure clears error

- **WHEN** 一次失败的 spawn 之后用户重试并成功派生
- **THEN** 新 turn 正常进入 transcript；之前的 spawn-failed 错误事件保留为历史（不删除），但会话状态恢复为非 spawn-failed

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

### Requirement: Directory listing omits system directories

`GET /api/fs/browse-dirs` SHALL NOT list child directories that resolve onto the built-in system-directory denylist. The filter is a coarse UX filter for the picker tree; authoritative enforcement remains at project registration. Non-denylisted entries SHALL be unaffected, and the round-trip contract (an echoed `path` is accepted verbatim as a later request) SHALL continue to hold.

#### Scenario: denylisted child is not listed

- **WHEN** a directory listing would contain a child directory that resolves onto the built-in denylist (for example browsing a workspace root of `/`, which contains `/usr` and `/etc`)
- **THEN** those children are absent from the response entries

#### Scenario: other entries and the round-trip are unaffected

- **WHEN** a directory listing contains only non-denylisted subdirectories
- **THEN** all of them are listed as before, and joining a child name onto the echoed `path` resolves to that child on a subsequent request

### Requirement: Project registration rejects system directories

Local project registration (`POST /api/projects`) SHALL reject a submitted path that resolves onto a built-in system directory with a 400 error naming the submitted path (never the server-resolved form), and no project SHALL be created. The comparison SHALL run on the resolved real path — so `..` segments, path aliases, and symlinks pointing at a denylisted directory are caught — and SHALL be an exact match on the directory itself: a subdirectory of a denylisted directory remains registrable subject to the workspace-root containment rules. On Windows the comparison SHALL be case-insensitive, and drive roots (`C:\`, `D:\`, …) SHALL be matched by pattern rather than enumeration. The built-in denylist SHALL cover, on Unix: `/`, `/bin`, `/sbin`, `/boot`, `/dev`, `/etc`, `/lib`, `/lib32`, `/lib64`, `/libx32`, `/proc`, `/sys`, `/usr`, `/var`, `/run`, `/root`, `/home`, `/tmp` — and deliberately not `/opt`, `/srv`, `/mnt`, `/media`; on Windows: drive roots, `C:\Windows`, `C:\Program Files`, `C:\Program Files (x86)`, `C:\ProgramData`, `C:\Users`, `System Volume Information`, and `$Recycle.Bin`. The denylist is built-in and fixed; no configuration can extend or trim it. Both sides of the comparison SHALL be resolved before matching, so platform directory aliases (for example macOS `/tmp` → `/private/tmp`) hit the list. The denylist judgement SHALL run after the workspace-root containment judgement, which keeps its existing precedence and error.

#### Scenario: system directory itself is rejected

- **WHEN** the workspace root is `/` and `POST /api/projects` is called with path `/usr`
- **THEN** the response is 400 naming `/usr` as a system directory, and no project is registered

#### Scenario: a subdirectory of a denylisted directory stays registrable

- **WHEN** the workspace root is `/` and `POST /api/projects` is called with path `/home/user/code`
- **THEN** the project registers as before — only the denylisted directory itself is refused

#### Scenario: alias and traversal resolve before the comparison

- **WHEN** a submitted path reaches a denylisted directory through `..` segments, a filesystem alias, or a symlink inside the workspace root
- **THEN** the registration is rejected exactly as if the system directory had been named directly

#### Scenario: Windows comparison is case-insensitive and covers drive roots

- **WHEN** on Windows `POST /api/projects` is called with `c:\WINDOWS` or with a drive root such as `D:\`
- **THEN** the response is 400 naming the submitted path, and no project is registered

#### Scenario: out-of-scope precedence is unchanged

- **WHEN** a submitted path lies outside the workspace root and also happens to be a system directory
- **THEN** the out-of-scope rejection is returned — the containment judgement keeps precedence

### Requirement: Workspace root resolving onto a system directory warns at startup

When the resolved workspace root is itself a built-in system directory, the assembling process SHALL log a startup warning naming the resolved root and SHALL start normally — the registration denylist is the safety net, so a too-wide root degrades to denylist-enforced operation rather than misbehaving silently.

#### Scenario: root at a system directory starts with a warning

- **WHEN** the workspace root resolves to `/` (or another built-in system directory) and the WebUI assembles
- **THEN** a warning naming the resolved root is logged at startup, and the server starts and serves normally

### Requirement: Creation-time model applies to ACP sessions

The `model` field of `POST /api/sessions` SHALL be honored for ACP-backend sessions: when present, the backend SHALL deliver it to the spawned ACP child as the session's model configuration before the first prompt runs, so the first turn already uses the chosen model. For agents that expose no model configuration surface, the field SHALL remain a silent no-op (the session uses its default model and no model UI is shown), consistent with existing behavior. A model id the agent rejects SHALL surface as a typed error on the session rather than a silent fallback.

#### Scenario: chosen model applies from the first turn

- **WHEN** the operator creates an ACP session with a `model` the agent supports
- **THEN** the session's first turn runs with that model, and the session's `current_model` afterwards reflects it

#### Scenario: agent without a model surface ignores the field

- **WHEN** the operator creates an ACP session with a `model` against an agent that exposes no model configuration
- **THEN** the session spawns with the agent's default model and no error is raised

#### Scenario: rejected model is a typed error

- **WHEN** the operator creates an ACP session with a `model` the agent rejects
- **THEN** the session surfaces a typed rejection and does not silently fall back to the default model

### Requirement: Fetch models from the provider's official base URL

The WebUI provider surface SHALL offer a fetch action that retrieves the model ids the
provider's official base URL currently serves. The action SHALL live inside the
provider editor, next to the Models block heading — the provider row SHALL NOT carry
a fetch button. It SHALL read the model list from the editor's single base URL
(`{base_url}/v1/models`) and be available while creating as well as while editing:
while creating it dials the editor's unsaved base URL with the editor's unsaved
plain-text API key, and in edit mode it dials the stored provider row (its stored
slots and resolved key), so an unsaved URL edit applies to the fetch only after a
save. It SHALL be offered for preset-derived providers as a connectivity check —
while creating, only when the preset's code-table Anthropic URL exists. It
SHALL be hidden when the provider has no usable base URL; an in-process fake row
has no upstream but keeps the fetch entry, which answers from the scenario
catalogue. Only some vendors serve that
endpoint, so a fetch failure SHALL leave the editor's model list untouched and report
the sanitized reason; a failure SHALL NOT be presented as an empty successful list.
Fetching SHALL persist nothing by itself: the returned ids replace the editor's in-memory model
list wholesale (deduplicated by id; an existing entry whose id also appears in the
fetched list keeps its manually assigned capability tags), and the replacement reaches
the stored provider only through the editor's normal save. For a preset-derived
provider, whose editor exposes no model list, the fetch SHALL report the upstream model
count and SHALL NOT modify any list.

#### Scenario: fetch lists the official model ids

- **WHEN** the operator opens the provider editor and runs fetch on a provider whose
  base URL serves a model list
- **THEN** the returned ids replace the editor's in-memory model list, and the
  provider's stored data is unchanged until the operator saves the editor

#### Scenario: fetch lists the official model ids into the editor

- **WHEN** the operator opens the provider editor and runs fetch on a provider whose
  base URL serves model ids `m1`, `m2`
- **THEN** the editor's model list is replaced by `m1`, `m2`, and the provider's
  stored data is unchanged until the operator saves the editor

#### Scenario: fetch dials the editor base URL

- **WHEN** the operator runs fetch on a custom provider whose base URL is `https://x`
- **THEN** the workbench issues a single GET to `https://x/v1/models` carrying the
  provider's resolved key

#### Scenario: fetch before the provider is stored

- **WHEN** the operator runs fetch from the create editor for a provider that is not
  yet stored
- **THEN** the editor's model list is replaced by the returned ids and no provider is
  written

#### Scenario: picking a fetched model edits the list

- **WHEN** a fetch returns model ids and the operator saves the editor
- **THEN** the fetched ids join the provider's stored model list through the ordinary
  editor save, each with the implicit text capability and no invented parameters

#### Scenario: picking tags is preserved for surviving ids

- **WHEN** the editor lists model `m1` tagged `vision` and a fetch returns `m1`, `m2`
- **THEN** after the replacement `m1` still carries its `vision` tag and `m2` starts
  with no capability tags beyond the implicit text capability

#### Scenario: preset-derived fetch is a connectivity check

- **WHEN** the operator runs fetch on a preset-derived provider
- **THEN** the editor reports the upstream model count, no model list changes, and the
  provider's stored data is unchanged

#### Scenario: cancelling the editor discards the fetch

- **WHEN** the operator runs fetch and then closes the editor without saving
- **THEN** the provider's stored model list is unchanged

#### Scenario: no base URL means no fetch entry

- **WHEN** a provider has no usable base URL
- **THEN** the editor renders no fetch action for it

#### Scenario: failure is reported honestly

- **WHEN** the upstream fetch fails
- **THEN** the editor's model list keeps its prior content and the surface shows the
  sanitized reason, not an empty list presented as success

#### Scenario: edit-mode fetch dials the stored row

- **WHEN** the operator edits a stored provider, changes its base URL without
  saving, and runs fetch
- **THEN** the workbench probes the stored row — its stored slots and resolved
  key — and the edited URL applies to the fetch only after a save

#### Scenario: fake row keeps its fetch entry

- **WHEN** the editor's fake control is enabled, so the draft has no base URL
- **THEN** the fetch entry stays available and answers from the scenario model
  catalogue without any upstream request

### Requirement: Session payload carries the conversation

The session payloads the workbench reads — `GET /api/sessions/{key}` and the
focused session in `GET /api/summary` — SHALL carry the session's conversation as
one ordered entry sequence. Each entry SHALL state its monotonic `position`, its
`kind` (a submission by the operator, or content produced by the agent), its
`element_type`, its content, and its timestamp. Submission entries SHALL be part
of that sequence. The former single `user_prompt` field and the agent-output-only
`body` field SHALL be retired: a client SHALL NOT have to reconstruct the
operator's turns from a separate field, nor infer turn boundaries from timestamps.
A session with no entries SHALL render an honest empty state rather than a failed
payload.

`GET /api/sessions/{key}` SHALL accept an optional `entries_after` query
parameter: when present, the payload's `entries` SHALL contain only entries
whose `position` is greater than the given value, while the rest of the
payload (status, model face, project binding) stays complete; an absent
parameter SHALL keep the full-sequence behavior; a non-numeric value SHALL
be rejected with 400 rather than silently treated as a full fetch. Position
semantics SHALL guarantee incremental-fetch correctness: within a live
session,
positions SHALL be gapless (assigned contiguously from the log length) and
append-only (an appended entry is never rewritten or removed while the
session exists) — so a fetch from `entries_after=N` returns exactly the
entries a client holding position N has not seen.

#### Scenario: both sides of the conversation are in the payload

- **WHEN** the browser requests a session in which the operator submitted messages across several turns
- **THEN** the payload carries one ordered entry sequence containing both the submissions and the agent's output, each entry stating kind and element_type

#### Scenario: retired fields are gone

- **WHEN** a session payload is returned
- **THEN** it carries no single-prompt field and no agent-output-only list, and the conversation is available only as the ordered entry sequence

#### Scenario: empty session is not an error

- **WHEN** a session has no transcript entries yet
- **THEN** the payload returns an empty entry sequence with a success status

#### Scenario: incremental fetch returns only newer entries

- **WHEN** the browser requests the session with `entries_after=5` and the
  transcript holds positions 0..9
- **THEN** `entries` contains exactly positions 6..9 (ordered), and the
  payload's non-entry fields stay complete

#### Scenario: absent parameter keeps full sequence

- **WHEN** the browser requests the session without `entries_after`
- **THEN** `entries` contains the full sequence from position 0 (current
  behavior)

#### Scenario: invalid parameter is a typed rejection

- **WHEN** the browser requests the session with `entries_after=abc`
- **THEN** the response is 400 with an error message, not a silent full
  fetch

#### Scenario: positions are gapless and append-only

- **WHEN** entries are appended to a live session's transcript
- **THEN** each new entry's position equals the transcript length before
  the append (no gaps, no reuse), and previously appended entries keep
  their position and content unchanged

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

- **WHEN** mode 发给无法生效它的执行体（如 sebas 内核、未声明 mode 能力的通用 ACP agent）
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

### Requirement: 项目注册与移除后的焦点一致性

Registering a new project, removing a project, or switching the displayed
project in the rail SHALL reconcile the focused-session view with the rail's
new state: if the currently focused session belongs to a project that was
removed (or is no longer displayed), the workbench SHALL drop to the
session-less empty state for the newly displayed project instead of
continuing to render the stale session's conversation. The main panel SHALL
NOT display a session whose project is absent from the rail while the rail
shows a different project as current. The stale view MAY be restored by
explicit operator action (selecting the session again where still
available), never by inertia.

#### Scenario: 注册新项目后主面板不残留旧会话

- **WHEN** the operator focuses a session of project A, then registers
  project B (the rail switches the displayed project to B)
- **THEN** the workbench shows project B's empty state instead of project
  A's focused conversation

#### Scenario: 移除项目后主面板不残留

- **WHEN** the operator removes the project that owns the currently focused
  session
- **THEN** the workbench drops to the session-less empty state (or the newly
  displayed project's state), never a lingering view of the removed
  project's session

### Requirement: 关键操作回执

Successful state-changing operator actions with no other visible effect
SHALL produce a transient info-level acknowledgement through the
notification layer, so the operator can confirm the action landed. At
minimum this covers: archiving a session, restoring a session, registering
a project, removing a project, renaming a session, and creating a session.
Actions whose success is already visible in place (the rail row updates,
the dialog closes on a visible new row) MAY keep the row update as the sole
receipt; actions whose effect lands elsewhere or is otherwise easy to miss
SHALL get the toast. The acknowledgement SHALL follow the existing
notification-layer levels and stack rules.

#### Scenario: 归档成功有回执

- **WHEN** the operator confirms archiving a session
- **THEN** a transient info acknowledgement naming the action appears (in
  addition to the rail's History group updating)

#### Scenario: 项目移除成功有回执

- **WHEN** a project removal is confirmed and applied
- **THEN** a transient info acknowledgement appears; a rejected removal
  surfaces its typed failure instead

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

### Requirement: Models 页 provider 来源可解释

The Settings→Models page SHALL make the two provider sources legible:
providers managed in the store AND providers seeded from `config.toml`
SHALL both be visible, with each row indicating its source (store-managed
vs config-seeded). A config-seeded provider SHALL NOT silently vanish from
the page while it governs session behavior; if config-seeded entries are
read-only in the page, the page SHALL say so. The New-session model catalog
and the Models page SHALL present a consistent picture of what providers
exist.

#### Scenario: config 来源的 provider 可见

- **WHEN** `config.toml` seeds a provider and the operator opens the Models
  page
- **THEN** that provider appears in the list marked as config-sourced, and
  the page indicates whether it is editable in place

#### Scenario: 创建对话框与 Models 页一致

- **WHEN** the New-session dialog's provider/model catalog is shown
  alongside the Models page
- **THEN** both surfaces reflect the same set of providers (or the Models
  page explains the difference)

### Requirement: Transcript ingest stays responsive under burst

单回合摄入突发转写条目（数百条量级）SHALL 不长时间阻塞主线程——不出现秒级以上的交互/快照冻结；渲染层可采用摘要或虚拟化，但摄入完成后完整转写 SHALL 保持可滚动、可读。

#### Scenario: flood turn stays interactive

- **WHEN** 一个回合连续投递约 1200 个条目
- **THEN** 摄入期间页面保持可交互（无多秒级冻结），摄入完成后转写完整且可滚动

### Requirement: Settings surface detail corrections

设置面的细节行 SHALL 如实、可读地呈现：About 的 Rust toolchain 行 SHALL 呈现探测值；配置了最低版本界限时 SHALL 一并呈现，未配置时 SHALL NOT 渲染悬空的界限标签（不得出现有标签无值的行）；Env Vars 表格在常规宽度下 SHALL 保持每列可读（不得一词一行挤压、长值不得贴面板边缘）；Add-project 弹窗的目录列表、分隔符与相邻区块 SHALL 在任意滚动位置保持清晰间距。

#### Scenario: toolchain row shows its bound

- **WHEN** 操作员打开 Settings → About
- **THEN** Rust toolchain 行显示探测到的工具链版本；若配置了要求的最低版本则同 show 其界限，未配置则不出现悬空界限标签

#### Scenario: env vars table readable

- **WHEN** Env Vars 表格渲染含长值的行
- **THEN** 各列保持可读，无一词一行换行、无边缘贴碰

#### Scenario: add-project modal spacing

- **WHEN** 目录列表滚动到最后一行
- **THEN** 分隔符与相邻区块之间仍保持清晰间距，不与列表底边拥挤

### Requirement: Workbench operational polish

工作台运营细节 SHALL 保持可信：会话行的 last active 计时 SHALL 持续更新（不冻结在创建值）；多条 toast SHALL 依次堆叠而不相互重叠遮盖；同名/同 id 的 agent 或场景重复创建 SHALL 有可见提示；工作台模型 chip SHALL 如实呈现会话生效模型及其来源（fake/测试模型不冒充真实模型名）。

#### Scenario: last active keeps ticking

- **WHEN** 会话列表展示超过一分钟
- **THEN** 行内 last active 计时随时间更新，不冻结

#### Scenario: toasts stack visibly

- **WHEN** 短时间内连续触发多条操作反馈
- **THEN** toast 依次堆叠呈现，任一条不被其它条遮挡致不可读

#### Scenario: duplicate creation warns

- **WHEN** 操作员以已存在的 id 创建 agent
- **THEN** UI 给出可见的重名提示，不静默产生歧义条目

### Requirement: Probe errors stay legible

provider 编辑面内的探测/抓取失败反馈 SHALL 完整可读：长错误文本 SHALL 换行或在可展开区域呈现，SHALL NOT 被表单右缘单行裁切至不可读。错误反馈不得要求操作者借助 devtools 才能看到失败原因。

#### Scenario: long probe failure is fully readable

- **WHEN** 操作者对一个指向不可达地址的 provider 执行探测且失败返回长错误文本
- **THEN** 错误文本完整呈现（换行或展开），不因容器宽度被截断

### Requirement: 界面文案语言一致性

工作台界面以中文为基准语言。用户可见文案——确认框与对话框（标题、正文、按钮）、Settings 分区名与标题、表格表头、输入占位符、空态文案、统计行、title/tooltips、通知——SHALL 使用中文；SHALL NOT 出现同位面的中英混排（如全中文确认框夹一段英文正文、中文界面切占位符后变英文）。品牌名、产品 id（agent/模型/命令/协议字段名）与技术术语的英文形态不在此列。前端拼装的错误前缀 SHALL 与后端消息语言一致（不添加英文前缀）。

浏览器原生表单校验气泡 SHALL 以中文呈现校验消息（novalidate + 自定义消息或等价机制），SHALL NOT 弹出浏览器缺省英文气泡。

#### Scenario: 确认框整段中文

- **WHEN** 操作者触发任一确认类操作（Close 会话、删除 provider/skill、归档、移除项目等）
- **THEN** 确认框的标题、正文、按钮全部为中文，无英文段落

#### Scenario: 常驻界面文案中文

- **WHEN** 操作者浏览侧栏、Settings 各分区、Env Vars 表、usage 视图与新建会话对话框
- **THEN** 分区名、标题、表头、占位符、统计行均为中文（品牌/id/技术术语除外）

#### Scenario: 原生校验气泡中文

- **WHEN** 操作者在 setup 或其它表单提交缺填字段
- **THEN** 校验提示以中文呈现，不出现 "Please fill out this field." 类浏览器缺省英文气泡

#### Scenario: 错误前缀不混排

- **WHEN** 前端展示一条后端错误消息（如权限不足）
- **THEN** 呈现文本不含英文 "Error:" 类前缀，与后端消息语言一致

#### Scenario: 文案快照防回归

- **WHEN** 文案改动破坏 zh 基准一致性（快照断言失败）
- **THEN** 前端单测在 CI 报红，阻止混排回归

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

### Requirement: Session creation rejections are surfaced

When `POST /api/sessions` (or the follow-up focus/navigation it triggers) is
rejected with a typed rejection, the webui SHALL present that rejection's
operator-facing message at the point of action. The presentation SHALL reuse
the backend's message text (e.g. 「会话数已达上限 32」 for a capacity
rejection) so the operator learns the actual cause, and the UI SHALL NOT
navigate to a session URL that was never created (no phantom deep link).

#### Scenario: capacity rejection is shown at the point of action

- **WHEN** the dispatch engine is at capacity and the operator submits the
  creation dialog
- **THEN** the webui presents the typed rejection message (会话数已达上限 N)
  as a notice on the creation surface, and the browser stays on the workbench
  instead of navigating to a non-existent session

#### Scenario: no phantom session URL

- **WHEN** a session creation request fails for any typed reason
- **THEN** no `/sessions/<key>` URL for the failed creation is pushed into the
  history, and revisiting the workbench shows no ghost entry for it

### Requirement: Model aliases are first-class in model selection surfaces

The composer's model menu and the creation dialog's model selector SHALL
include model alias short names from the alias store alongside provider
catalog models, so the operator can pick a model by its alias without free
text entry. Alias entries SHALL be visually distinguishable from provider
catalog entries (source marker), and selecting one SHALL submit the alias
name as the model value. The alias editor's target-provider dropdown SHALL
list providers from the store and the config.toml seed entries; seed-only
entries SHALL be marked and SHALL NOT be selectable as creation targets —
the stated reason is that an alias can only bind a store provider (the state
store's aliases table enforces this by foreign key). When no store provider
exists at all, the dropdown SHALL state why no target is selectable instead
of being silently inert.

#### Scenario: alias appears in the composer model menu

- **WHEN** an alias `my-claude` exists and the operator opens the focused
  session's model menu
- **THEN** `my-claude` is offered as a choice with a source marker, selecting
  it sends `my-claude` as the model value, and the session's model display
  reflects the selection

#### Scenario: alias appears in the creation dialog

- **WHEN** the operator opens the creation dialog's model selector
- **THEN** alias short names are offered alongside provider catalog models

#### Scenario: alias editor lists seed providers as marked, non-target rows

- **WHEN** the operator opens the alias editor's target-provider dropdown and
  a provider exists only as a config.toml seed entry (not a store row)
- **THEN** that provider is listed with a config-seed marker but is disabled
  as a creation target with the stated reason (别名只能绑定 store provider)

#### Scenario: alias editor empty state explained

- **WHEN** no provider exists in store or seed entries and the operator opens
  the alias editor
- **THEN** the target-provider control is disabled with a stated reason
  (no provider configured yet), not silently inert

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

### Requirement: Draft probe route

The WebUI SHALL serve `POST /api/providers/probe-draft` from the workbench process: it
probes an endpoint and credential supplied in the request body, returns the model ids,
and persists nothing. The request body SHALL carry the endpoint, an optional
plain-text key, and an optional protocol; the route SHALL authenticate only with that
plain-text key and SHALL NOT resolve any environment variable named by the client.
The route SHALL be POST-only under the same origin check as the
other provider mutations, SHALL be ungated like `POST /api/providers/{name}/probe`,
SHALL never echo key material, and SHALL report a sanitized reason on failure.

#### Scenario: draft probe answers without storing

- **WHEN** a client posts an Anthropic base URL and a key to the draft probe route
- **THEN** the response lists the upstream model ids and no provider field is written

#### Scenario: draft probe is post-only and origin-checked

- **WHEN** a GET hits the draft probe route, or a POST carries a non-loopback origin
- **THEN** the response is 405 for the GET and 403 for the foreign origin

#### Scenario: draft probe failure is sanitized

- **WHEN** the upstream the draft probe dials is unreachable
- **THEN** the response carries the sanitized reason and no key material

#### Scenario: draft probe without a key

- **WHEN** the request body carries no key
- **THEN** the upstream request carries no authorization header

#### Scenario: draft probe never resolves a client-named environment variable

- **WHEN** a client posts a base URL together with an `api_key_env` name to the
  draft probe route
- **THEN** the upstream request carries no authorization header derived from that
  name, and no value from the workbench process environment leaves the workbench
