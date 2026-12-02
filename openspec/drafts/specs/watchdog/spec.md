> 二期草稿（moved out of the phase-one product by lean-workbench-phase1）. Not part of the current CLI validation surface.

# watchdog Specification

## Purpose
Defines the watchdog daemon (entry command `sebas run`): supervision of its
managed child services (core, webui, router, im), safe
execution of upgrades and rollbacks, the authenticated control RPC surface,
the dangerous-action confirmation flow, the in-memory event timeline, service
lifecycle, and bare-core degraded mode.

## Requirements

### Requirement: Core child supervision
The watchdog SHALL spawn the core as `current_exe() core --config <path>` — the same binary, core subcommand, and the watchdog's own config — with piped stdin/stdout (stderr inherited into the watchdog's own stream), `kill_on_drop`, and env `SEBAS_IPC=1` plus a per-instance `SEBAS_CONTROL_SECRET`. The core signals readiness over the pipe; a child exit is classified and the watchdog loops to respawn after a fixed 1000 ms delay. **修改**：spawn failures (missing binary, no stdio) 在 N 次（默认 3，可由 `[watchdog] max_spawn_failures` 配置）连续失败后 SHALL 进入 `failed-startup` 终态——该 service 状态置 `failed-startup`、watchdog 进程 SHALL 以 EX_TEMPFAIL (75) 退出、`sebas ctl status` SHALL 报告失败原因摘要（最近一次 stderr line + 失败计数）。N 次以内 SHALL 按固定 5 s 退避（`SPAWN_RETRY_DELAY`）重试，但每次失败 SHALL 写入结构化错误日志（含失败原因摘要）且 SHALL 经既有上报通道（systemd unit 状态、`sebas ctl status`）让触发者即时可见。Stopping the core uses SIGTERM with a 5 s grace period, then SIGKILL。**新增**：core 在 ready 之前退出（非 75 退出码；75 走 Degraded 而非计数器）同样计入 `failed-startup` 终态计数器；新二进制 ready-after-rollback 后再启动失败不计入本计数器（按 New-binary auto-rollback 既有规约处理）。

#### Scenario: core exit respawns

- **WHEN** the core child exits without an upgrade having just completed
- **THEN** the watchdog restarts it after 1 s and the crash counter increments

#### Scenario: spawn failure retries up to limit then terminates watchdog

- **WHEN** spawning the core child fails N 次连续失败（默认 3）
- **THEN** 该 service 状态置 `failed-startup`、watchdog 以退出码 75 终止、`sebas ctl status` 报告失败原因摘要（最近一次 stderr line + 失败计数）

#### Scenario: spawn failure within limit still logged

- **WHEN** spawning fails but未达 N 次上限
- **THEN** watchdog SHALL 写结构化错误日志（含 stderr 摘要）、按固定 5 s 退避（`SPAWN_RETRY_DELAY`）重试、触发者经 `sebas ctl status` SHALL 看到上次失败时间与原因

#### Scenario: spawn failure retries

- **WHEN** spawning the core child fails
- **THEN** the watchdog logs the error, waits, and retries — the watchdog
  process itself stays alive until N 次连续失败再终止

#### Scenario: early-fatal exit counts toward startup-failure limit

- **WHEN** core 在 ready 之前以非 75 退出码退出（pipe 协议只承载 readiness；early-fatal 无 pipe 错误行，失败经退出码 + `SEBAS_STARTUP_ERROR_FILE` 分类）
- **THEN** 该退出 SHALL 计入 `failed-startup` 终态计数器，与 spawn failure 同等待遇

### Requirement: Crash backoff

The crash counter SHALL apply per managed service (core, webui, router, im),
each with an independent counter that resets when that service's previous
crash was more than 1 h ago. Restarts proceed while the service's crash
count is at or below the maximum (3); once exceeded, the watchdog sleeps
30 s, resets that service's counter, and keeps looping — the watchdog never
exits due to a crashing child.

#### Scenario: crash limit cycling

- **WHEN** the core crashes a 4th time within the window
- **THEN** the watchdog sleeps 30 s, resets the core's counter, and
  continues supervising

#### Scenario: independent per-service counters

- **WHEN** the webui child crashes twice and the core child crashes once
  within the window
- **THEN** the core's crash count is 1 (not 3), and both services are
  restarted per their own counters

### Requirement: New-binary auto-rollback
When an upgrade (non-dry-run, non-rollback) just completed and the freshly started core exits BEFORE reporting ready, the watchdog SHALL classify the exit as new-binary-not-ready and automatically roll back to the previous version — without counting the exit against the crash counter. **修改**：If no rollback backup exists or the rollback itself fails, the watchdog **SHALL** 进入 `failed-startup` 终态、watchdog 进程以 EX_TEMPFAIL (75) 退出、`sebas ctl status` SHALL 报告失败原因摘要（"rollback failed: <原因>"）——不再 silently continue。**新增**：rollback 触发本身 SHALL 写入结构化日志（包含前/后二进制路径），触发者经 `sebas ctl events` SHALL 看到「rollback 触发」事件。

#### Scenario: unready binary rolled back

- **WHEN** an upgraded core exits before its ready handshake
- **THEN** the watchdog rolls the `current` symlink back to the stored previous version and respawns

#### Scenario: rollback failure terminates watchdog

- **WHEN** auto-rollback finds no backup, or rollback command itself fails
- **THEN** watchdog 进入 `failed-startup` 终态、以 EX_TEMPFAIL (75) 退出、`sebas ctl status` 报告失败原因摘要

#### Scenario: rollback failure tolerated

- **WHEN** auto-rollback finds no backup
- **THEN** the watchdog logs the failure and SHALL NOT silently continue — it SHALL enter `failed-startup` 终态并以 75 退出

#### Scenario: rollback event is logged

- **WHEN** watchdog 触发 auto-rollback
- **THEN** 写入结构化日志含前/后二进制路径与触发原因；`sebas ctl events` SHALL 看到「rollback 触发」事件

### Requirement: Control RPC transport and authentication

The control plane SHALL speak JSON-Lines over a Unix domain socket at
`<SEBAS_HOME>/run/control.sock` (the sebas home's run directory),
mode 0600, one task per accepted stream. Every envelope SHALL carry
`version` (must be 1), a `secret` matching the watchdog's per-instance
startup secret, and an `actor` of either `Cli { uid }` or
`Feishu { open_id, chat_id }` — a `System` actor cannot be forged on the
wire. Wrong or missing secret → `unauthorized`; wrong version →
`unsupported_version`. The secret is generated at startup
(`{pid}-{timestamp}`) and never persisted, so restarting the watchdog
invalidates outstanding clients.

#### Scenario: wrong secret rejected

- **WHEN** a request envelope carries a secret that does not match the
  watchdog's instance secret
- **THEN** the response is `Rejected { code: "unauthorized" }`

#### Scenario: system actor unforgeable

- **WHEN** a client sends an envelope whose actor field claims `system`
- **THEN** deserialization rejects it before any handler runs

#### Scenario: endpoint follows the sebas home

- **WHEN** `SEBAS_HOME` is pinned and the watchdog starts with no explicit
  socket override
- **THEN** the control socket is created at `<SEBAS_HOME>/run/control.sock`
- **AND** no path under `XDG_RUNTIME_DIR` or a per-uid temporary directory
  is consulted

### Requirement: Control request surface

The RPC SHALL serve: `Status`, `EventsSince`, `Update`, `Rollback`,
`RestartCore`, `ServiceStatus`, `ServiceStatusFor`, `ServiceSet`,
`ServiceRestart`, `Confirm`, and `Cancel`. `ServiceSet` and
`ServiceRestart` SHALL act on the managed services (webui, router, im) as
specified in the Service lifecycle requirement. For the core service,
`ServiceSet` and `ServiceRestart` SHALL be rejected for every actor with an
actionable error pointing to `RestartCore`（enable-core-by-default：core 恒启动，
无启停入口——config 层与 `services.json` 覆盖层同样被忽略，webui 服务页对 core
仅提供 restart）.
`Confirm` and `Cancel` SHALL be accepted only from a Feishu actor with a
`chat_id`; any other actor gets `unauthorized`.

#### Scenario: service set accepted

- **WHEN** a client sends `ServiceSet { service: "webui", desired: "off" }`
- **THEN** the response is `Accepted` and the WebUI child stops

#### Scenario: service set on core rejected

- **WHEN** any actor sends `ServiceSet { service: "core", desired: "off" }`
- **THEN** the response is `Rejected` with an actionable message pointing
  to `RestartCore` (core 恒启动：lifecycle supervised, no enable path)

#### Scenario: cli cannot confirm

- **WHEN** a `Cli` actor sends `Confirm { token }`
- **THEN** the response is `Rejected { code: "unauthorized" }`

### Requirement: Upgrade execution

Upgrades SHALL run in a managed subprocess (`sebas update --config <path>`
re-exec) with a mode-dependent timeout — dev builds (local
`cargo build --release`) default 1800 s, release downloads default 600 s,
both floored at 1 s; on timeout the subprocess is stopped SIGTERM → 5 s →
SIGKILL. The release path: acquire the upgrade lock, check the latest GitHub
release (no newer version → report up-to-date, no restart), optionally
dry-run (validate only, no install), download with SHA256 checksum
verification, then install — copy into `versions/v<ver>/`, back up the
previous binary to `rollback/`, flip the `current` symlink. Only a
successful non-dry-run upgrade requests a core restart; a failed upgrade
never restarts the core and settles its operation as failed; a panicking
runner is caught, settles failed, and releases the lock.

#### Scenario: distinct timeouts per mode

- **WHEN** a dev upgrade runs with default config
- **THEN** its subprocess timeout (1800 s) is far above the release timeout
  (600 s); the 5 s retry-delay config value is never used as a timeout

#### Scenario: up-to-date short-circuit

- **WHEN** the latest release equals the running version
- **THEN** the operation completes without download, install, or restart

#### Scenario: failed upgrade no restart

- **WHEN** the download step fails
- **THEN** the operation settles failed, the upgrade lock is released, and
  the core child keeps running

### Requirement: Rollback execution

Rollback SHALL re-point the `current` symlink to the stored
`versions/rollback/sebas` binary (backing up the current binary first).
With no stored backup, rollback is an error. Dry-run rollback prints the
would-be action without locking or writing. A rollback never marks the
subsequent child exit as new-binary-not-ready.

#### Scenario: rollback restores previous

- **WHEN** a rollback runs with a stored backup
- **THEN** `current` resolves to the previous version's binary and the
  pre-rollback binary is preserved in the temp backup during the swap

#### Scenario: no backup errors

- **WHEN** rollback runs with no `rollback/sebas` present
- **THEN** the operation fails with a no-rollback-version error

### Requirement: Event timeline

The watchdog SHALL keep an in-memory event timeline (bounded at 200 events,
oldest evicted) recording per-operation lifecycle events — Started,
Progress, Done, Error, Canceled, TimedOut — each with a monotonic sequence
number, timestamp, operation id, kind, and public message. `EventsSince`
returns all events with a sequence number greater than the cursor. The
timeline is not durable across restarts and is not an audit log.

#### Scenario: bounded retention

- **WHEN** more than 200 events are recorded
- **THEN** the oldest events are evicted and `EventsSince { seq: 1 }` no
  longer returns them

#### Scenario: cursor polling

- **WHEN** a client polls `EventsSince { seq: 42 }`
- **THEN** it receives exactly the events with sequence numbers > 42

### Requirement: Dangerous-action confirmation

Update, rollback, and restart-core submitted by a Feishu actor (with
`chat_id`) SHALL return a pending confirmation carrying an opaque
single-use token, the action, a human message, and a 300 s expiry; the
action executes only after a matching `Confirm` redeems the token (same
actor, same channel, same params). A Feishu actor without `chat_id` gets
`confirmation_required`. `Cli` and local actors execute directly without
confirmation. `Cancel` redeems the token so it can no longer be confirmed
and records a Canceled event. Concurrent redemption attempts yield exactly
one execution.

#### Scenario: feishu update requires confirm

- **WHEN** a Feishu actor submits `Update`
- **THEN** the response is a pending confirmation with a token, and the
  upgrade does not start until `Confirm` arrives

#### Scenario: param change invalidates grant

- **WHEN** a grant was issued for a dev update and `Confirm` is sent while
  the pending request describes a release update
- **THEN** the redemption is rejected

#### Scenario: single redemption under concurrency

- **WHEN** two `Confirm` calls for the same token race
- **THEN** exactly one succeeds and the other reports already-redeemed

### Requirement: Service lifecycle

The watchdog SHALL manage auxiliary services — the WebUI child, the router
child, and the IM child — as supervised child processes spawned from the same
binary (`sebas webui --config <path>` / `sebas router --config <path>` /
`sebas im --config <path>`, each given the control secret). The WebUI child
SHALL be spawned when `[service.webui] enabled = true`; the router child
SHALL be spawned only when router management is explicitly enabled in the
service config (default off — existing deployments see no new process until
they opt in); the IM child SHALL be spawned when `[watchdog.im] enabled = true`,
whose default SHALL follow the feishu enablement decision (`[feishu] enabled`
or its implicit fallback) so that feishu deployments gain the IM service
without a new config key. With `--debug`, the watchdog additionally spawns the
debug router child (`sebas router --debug`) as today.

Auxiliary children SHALL survive core restarts (only the core child is
respawned by an upgrade), and an auxiliary child that exits SHALL itself be
restarted per the crash-backoff policy. `ServiceStatus` and
`ServiceStatusFor` SHALL report each managed service's actual observed
state (running / restarting / stopped / disabled) derived from process
liveness and desired state — never a synthesized or hardcoded value.

`ServiceSet { service, desired, persist, force }` and
`ServiceRestart { service }` SHALL execute for the auxiliary services
(`webui`, `router`, `im`): `desired` ∈ {on, off} stops or starts the child;
`persist: true` records the desired state so it survives a watchdog restart,
`persist: false` scopes it to the current watchdog run; `force` (default
`false`) is meaningful only for stopping the router (see below).
`ServiceSet` or `ServiceRestart` naming the core service SHALL be rejected
with an actionable error pointing at `RestartCore` (core restarts flow
exclusively through the confirmed dangerous-action path).

Stopping the router child via `ServiceSet { service: "router", desired:
"off" }` SHALL be refused while at least one session is actively routed —
a non-terminal session whose effective provider mode is Router — with a
rejection carrying the active-session count; `force: true` SHALL bypass
this protection. The active-session truth SHALL come from the core state
store over the session channel; when the core channel is unreachable the
stop SHALL proceed (no core means no live routed streams). External CLI
consumers dialing the router directly are not covered by this protection
and SHALL be documented as such.

#### Scenario: webui survives core restart

- **WHEN** the core child crashes and is restarted by the watchdog
- **THEN** the WebUI child process is untouched

#### Scenario: webui enabled by default

- **WHEN** the config has no `[service.webui]` section
- **THEN** the watchdog spawns the WebUI child（webui 是唯一默认 `enabled` 的
  服务开关；core 恒启动、无开关；im 缺省跟随 feishu 判定；router 默认关闭）

#### Scenario: crashed webui is restarted

- **WHEN** the WebUI child process exits unexpectedly
- **THEN** the watchdog restarts it after the crash-backoff delay and its
  reported status reflects the restart in progress

#### Scenario: status reflects reality

- **WHEN** the WebUI child is killed and `ServiceStatus` is queried before
  the restart completes
- **THEN** the webui entry reports a non-running state rather than
  "running"

#### Scenario: service set toggles auxiliary service

- **WHEN** a client sends `ServiceSet { service: "webui", desired: "off", persist: false }`
- **THEN** the response is `Accepted` and the WebUI child stops; a
  subsequent `ServiceStatus` reports webui as stopped with desired state off

#### Scenario: service set persisted across watchdog restart

- **WHEN** `ServiceSet { service: "router", desired: "on", persist: true }`
  is accepted and the watchdog is later restarted
- **THEN** the watchdog spawns the router child again without a new
  `ServiceSet`

#### Scenario: service commands on core are rejected

- **WHEN** a client sends `ServiceRestart { service: "core" }`
- **THEN** the response is `Rejected` with an actionable message pointing
  to `RestartCore`

#### Scenario: router stop refused with active routed sessions

- **WHEN** `ServiceSet { service: "router", desired: "off" }` arrives while
  one or more non-terminal sessions run with provider mode Router
- **THEN** the response is `Rejected` carrying the active-session count,
  and the router child keeps running

#### Scenario: force bypasses router stop protection

- **WHEN** `ServiceSet { service: "router", desired: "off", force: true }`
  arrives in the same situation
- **THEN** the response is `Accepted` and the router child stops

#### Scenario: core unreachable allows router stop

- **WHEN** the core channel is unreachable and router stop is requested
- **THEN** the stop proceeds (no core means no live routed streams)

#### Scenario: legacy watchdog config keys warned and ignored

- **WHEN** the config still carries a `[watchdog.core]`, `[watchdog.webui]`, or `[watchdog.router]` section
- **THEN** the config loader logs a deprecation warning naming the replacement key, ignores the section, and starts with defaults for those sub-tables

### Requirement: Managed service table
The watchdog SHALL supervise all child processes through one declarative table of managed services — core, webui, router, and im — where each entry declares its spawn specification (argv, env), its desired state (from config or `ServiceSet`), and its restart policy. **补充**：受管服务名在 RPC/REST 接口与 control RPC 中 SHALL 统一使用 `core` / `webui` / `router` / `im` 四个字符串（产品对外 IM 即「飞书」，但内部字符串 SHALL 为 `im` 以与 `ServiceName::Im` 枚举对齐）；webui 前端 SHALL 通过 `service_from_str("im")` 识别，禁止使用 `feishu` 作为内部名。监督循环 SHALL 维持对全部 entry 的均匀处理（spawn / 退出分类 / 重启决策），New-binary auto-rollback 仍是 core 专属。config 中 disabled 的服务 SHALL 无子进程被拉起、状态报告为 `disabled`。core 子进程的 pipe 协议 SHALL 仅承载 readiness 握手（单一 `Ready` 帧，无错误行——失败经退出码分类），控制操作不再经 pipe，control RPC socket 是唯一命令面。**补充（enable-core-by-default）**：core 为恒启 entry——无 `[watchdog.core] enabled` 开关，watchdog SHALL 无条件拉起 core 并监督之；`ServiceSet`/`ServiceRestart` 命名 core SHALL 一律拒绝（指向 `RestartCore`），config 层与 `services.json` 覆盖层对 core SHALL 被忽略（历史 `core` 覆盖告警后弃用）。**补充（无合成行）**：`ServiceStatus` / `ServiceStatusFor` 的列表 SHALL 恰好由受管 entry 的真实快照组成——SHALL NOT 注入 watchdog 自身、updater 或任何其它监督器内部角色的合成行（watchdog 是监督根进程，不接受启停/重启控制；updater 进度经 update / rollback 操作与事件时间线呈现，不是服务行）。

#### Scenario: router managed when enabled

- **WHEN** the watchdog config enables router management
- **THEN** the watchdog spawns `sebas router --config <path>` as a supervised child and `ServiceStatus` includes a real router entry

#### Scenario: im managed when enabled

- **WHEN** the watchdog config enables IM management (explicitly or via the feishu-enablement default)
- **THEN** the watchdog spawns `sebas im --config <path>` with the control secret and `ServiceStatus` includes a real im entry

#### Scenario: core managed unconditionally

- **WHEN** the watchdog runs (any config, any services.json override)
- **THEN** the watchdog spawns and supervises the core child, and `ServiceStatus` includes a real core entry

#### Scenario: disabled service reports disabled

- **WHEN** `ServiceStatus` is queried while webui management is disabled in config
- **THEN** the webui entry reports state `disabled` and no child exists

#### Scenario: 服务列表不含合成行

- **WHEN** `ServiceStatus` is queried（无论 IM 是否启用、update/rollback 操作是否在跑）
- **THEN** 列表条目名恰好等于当前受管 entry 集合（core / webui / router / im 的启用子集），SHALL NOT 出现 `watchdog` 或 `updater` 条目

#### Scenario: watchdog 根进程不可控

- **WHEN** 任何客户端试图对 `watchdog`（或其它非受管名）执行启停/重启控制
- **THEN** 请求在 wire 层即无法表达为受管服务命令并被拒绝，watchdog 监督循环不受影响

#### Scenario: upgrade commands only via RPC

- **WHEN** the core child wants an upgrade or rollback executed
- **THEN** it sends the request over the control RPC socket; the pipe carries only the readiness handshake

#### Scenario: im 字符串命名约定

- **WHEN** webui 通过 `/api/admin/services` 列出受管进程
- **THEN** IM/飞书服务的 name 字段 SHALL 为 `im`（不是 `feishu`）；前端识别 SHALL 经 `service_from_str("im")`，使用 `feishu` 调用将得到 `UnknownService` 错误

### Requirement: Bare-core degraded mode

A core started without the watchdog (no `SEBAS_IPC=1`) SHALL run all
business functions but reject control-plane commands with an actionable
error (the control secret is absent), and SHALL print a startup warning to
that effect. The one-shot `sebas update` CLI remains available for manual
upgrades in bare mode.

#### Scenario: control command in bare mode

- **WHEN** the user runs `/upgrade` against a bare-core instance
- **THEN** the reply is a failure message explaining the watchdog is not
  supervising this instance

#### Scenario: manual update still works

- **WHEN** the user runs `sebas update --config ...` directly against the
  bare-core installation
- **THEN** the update runs as a one-shot without a watchdog

### Requirement: Readiness implies channel armed

core 子进程的 readiness 信号 SHALL 在核心会话通道武装完成之后发出：watchdog 观察到 ready 时，通道 socket 必已存在于解析路径。由此消灭"进程 Running 但通道永不武装"这一监督盲区。

#### Scenario: ready 之后 socket 必然存在

- **WHEN** watchdog 启动 core 并收到其 readiness 信号
- **THEN** 此时按同一 config 解析的通道 socket 路径上存在可连接的 socket

#### Scenario: 通道武装失败不产生 ready

- **WHEN** core 的通道 socket bind 失败（路径被存活进程占用）
- **THEN** core 以 bind 失败退出码退出且从未发出 ready，supervisor 依据退出码标记 Degraded（对齐 webui bind 失败语义），不进入无限重启循环

### Requirement: Service override layer follows the state directory

The watchdog's service desired-state override layer SHALL resolve inside the state directory rather than a fixed home-relative path, and SHALL be explicitly overridable for deployments that keep it elsewhere. Because this file was previously unpinnable, a sandboxed or test instance SHALL be able to keep it out of the operator's real configuration directory without editing any configuration file. The override layer is operator configuration, on par with the configuration file: it records explicit decisions made through service-set operations, and the watchdog's entire handling of it is reading it at spawn decisions and rewriting it when such an operation arrives. The watchdog SHALL NOT acquire a persistence layer for it — no database, no schema machinery; it stays a plain file. Service-set operations arrive at the watchdog's own control socket from surfaces such as the CLI, the web UI's service page, and the IM bridge; the core is not on that path. The three-layer resolution (configuration, then override file, then runtime) and the rule that core is unconditionally managed and ignores the override layer are unchanged.

#### Scenario: sandboxed watchdog does not touch the operator's directory

- **WHEN** the state directory is pinned and the watchdog starts with its override layer defaulting to the derived location
- **THEN** the override layer is created inside the pinned directory
- **AND** nothing is written to the operator's real configuration directory

#### Scenario: explicit override still wins

- **WHEN** the override layer's own path is configured explicitly
- **THEN** that path is used instead of the derived one

#### Scenario: the watchdog acquires no persistence layer

- **WHEN** a service-set operation is recorded
- **THEN** it is written to the plain override file and nowhere else
- **AND** the watchdog binary carries no database dependency

#### Scenario: a runtime override survives a watchdog restart

- **WHEN** the operator sets a service's desired state and the watchdog later restarts
- **THEN** the spawn decision for that service still reflects the recorded override
- **AND** the override was read from the file, not from any other process

#### Scenario: the override layer works while core is down

- **WHEN** the core process is not running and the operator sets a service's desired state
- **THEN** the watchdog records the desired state and applies it without involving the core
- **AND** the recorded state is read at the next spawn decision even if the core has never started

#### Scenario: core still ignores the override layer

- **WHEN** the override layer names core as disabled
- **THEN** core is still spawned and supervised, and the override is ignored with a warning
- **AND** this is unchanged from the previous behavior
