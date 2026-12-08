# usage-statistics Specification

## Purpose

usage 的时序聚合查询面：把本地账本 usage_local.db 里逐请求的 token 消耗记录聚合成按天/按小时的分模型统计，由工作台进程直接服务 `/usage` 折线图。工作台进程是 usage 数据的唯一所有者与聚合者。

## Requirements

### Requirement: Timezone-aware bucketing

Day and hour bucket boundaries SHALL be computed in the timezone offset
carried by the request (`tz_offset`), not in UTC: a record logged at UTC
23:00 SHALL land in the next calendar day's bucket for an offset of
+8 hours.

#### Scenario: UTC 23:00 record lands on the next day for UTC+8

- **WHEN** a record is logged at `2026-09-29T23:00:00+00:00` and the
  timeseries is queried with `tz_offset=480`
- **THEN** the record's tokens appear in the bucket for `2026-09-30`

#### Scenario: default offset is UTC

- **WHEN** `tz_offset` is omitted
- **THEN** buckets are computed as if `tz_offset=0`

### Requirement: Hour granularity covers only the current day

Hour granularity SHALL aggregate only records from the current calendar
day computed in the requested offset, across hours 0–23. Once the day has
rolled over, an hour query SHALL NOT include previous days' hourly detail;
earlier days are only available through day granularity.

#### Scenario: hour query ignores yesterday

- **WHEN** records exist yesterday and today, and
  `GET /api/usage/timeseries?granularity=hour&tz_offset=480` is called
- **THEN** the response contains exactly 24 buckets for today (in the
  requested offset) and no data from yesterday

### Requirement: Core usage proxy endpoint

The workbench process SHALL expose `GET /api/usage/timeseries` and SHALL
aggregate the local usage ledger directly in-process: no proxy hop, no
aggregation endpoint in another process, no admin credential, and no
secondary source. The endpoint SHALL be read-only: when auth is configured
(`[service.webui] auth` = `"rbac"` or `"token"`) it SHALL require a valid
session credential and SHALL answer 401 without one, and every authenticated
role MAY read it; when auth is not configured (key absent or `""`) it SHALL
be served without any cookie, exactly as today. It SHALL
accept `granularity` (`day` | `hour`), `days` (1–30, default 14, day
granularity only), and `tz_offset` (minutes east of UTC), and SHALL
aggregate the persisted local usage records grouped by model within time
buckets: each bucket SHALL report per-model sums of input, output,
cache_read, and cache_creation tokens, plus request count. Records whose
token counts were not observed (null) SHALL contribute nothing to token
sums while still counting toward request count. Buckets SHALL cover the
full requested window zero-filled: day granularity returns every date in
the window, hour granularity returns hours 0–23 of the current day. The
response SHALL NOT contain key material or request content.

#### Scenario: authenticated request returns aggregation

- **WHEN** auth is configured and a client with a valid session calls
  `GET /api/usage/timeseries?granularity=day&tz_offset=480`
  while the workbench process is running
- **THEN** the response carries the aggregation computed from the local usage
  ledger

#### Scenario: unauthenticated request is rejected

- **WHEN** auth is configured and a client calls `/api/usage/timeseries`
  without a session cookie
- **THEN** the request is rejected with 401; the request-source guard
  (Host / same-origin) remains in force as the second layer

#### Scenario: auth off serves the endpoint without a cookie

- **WHEN** auth is not configured (key absent or `""`) and a client calls
  `/api/usage/timeseries` without any session cookie
- **THEN** the request is served — no auth rejection exists in that mode; the
  only rejection is the request-source guard (Host / same-origin)

#### Scenario: router unreachable reports a cause

- **WHEN** `GET /api/usage/timeseries` is called
- **THEN** no router process is contacted and no router-unreachable state can
  arise: the response is computed in-process, or fails with the local store's
  own unavailability cause

#### Scenario: aggregation is served from the local ledger in-process

- **WHEN** a client calls `GET /api/usage/timeseries`（auth 未配置时无需任何 cookie）
- **THEN** the same process serving the workbench computes the response
  from the local usage ledger and returns it
- **AND** no other process is contacted and no admin credential is used

#### Scenario: two models aggregate into separate day buckets

- **WHEN** usage records exist for models `claude-sonnet` (input 10,
  output 50) and `gpt-4o-mini` (input 5, output 8) on the same day, and
  `GET /api/usage/timeseries?granularity=day` is called
- **THEN** that date's bucket reports both models with their own token
  sums, and every other date in the window appears zero-filled

#### Scenario: unobserved tokens contribute nothing

- **WHEN** a record with null token counts (upstream error response) falls
  in the window
- **THEN** its bucket's token sums are unchanged, and its request count
  includes the record

#### Scenario: no unreachable-source state exists

- **WHEN** the aggregation is requested while no other data source exists
- **THEN** the response either succeeds with the ledger's buckets or fails
  with the store's own unavailability cause
- **AND** no router-unreachable or partial-source state is ever reported

#### Scenario: source=local aggregates without the router

- **WHEN** the workbench serves `GET /api/usage/timeseries`（本阶段没有 `source` 参数）
- **THEN** 本地账本是唯一数据源，响应即完整的本地聚合且无错误

#### Scenario: source=all merges both sources with per-source subtotals

- **WHEN** `GET /api/usage/timeseries` 被调用（本阶段没有第二个数据源可合并）
- **THEN** 响应仅含本地账本的聚合，没有分源小计也没有重复计数——router 数据源不存在

#### Scenario: source=all tolerates router absence

- **WHEN** `GET /api/usage/timeseries` 在没有其它进程时被调用
- **THEN** 响应由本地账本成功产出，不带任何 router 不可达 cause——router 缺失在本阶段不是概念

### Requirement: WebUI usage view

The workbench SHALL provide a usage view (route `/usage`, reachable from
the sidebar) that renders the timeseries of the local usage ledger as a
line chart: one line per model, with a day/hour granularity toggle and a
token dimension selector (total, input, output, cache). The view SHALL
show summary numbers for the current window and SHALL distinguish the
honest empty state (no usage data, all-zero buckets) from a load error.
The view SHALL be read-only: when auth is configured it SHALL require a
valid session (an unauthenticated aggregation request is answered 401 and
the view is not rendered until the operator is authenticated), and every
authenticated role MAY read it; when auth is not configured (key absent or
`""`) it SHALL render without any session cookie, exactly as today.

#### Scenario: day view renders per-model lines

- **WHEN** the usage view is open with day granularity and the aggregation
  reports two models over the window
- **THEN** the chart draws two distinguishable lines over the date axis,
  and the legend identifies each model

#### Scenario: granularity toggle switches the series

- **WHEN** the user switches the granularity toggle from day to hour
- **THEN** the chart re-renders with the 24 hourly buckets of today

#### Scenario: router unreachable empty state

- **WHEN** the aggregation fails because the local usage store is unavailable
- **THEN** the view presents that unavailable-store notice (not a bare error),
  distinct from the no-data empty state shown when aggregation succeeds with
  all-zero buckets; no router-unreachable notice exists in this phase

#### Scenario: no-data empty state

- **WHEN** the aggregation succeeds with all-zero buckets
- **THEN** the view presents the no-data empty state, distinct from an
  error presentation

#### Scenario: view opens without login

- **WHEN** auth is not configured and the browser opens `/usage` without any
  session cookie
- **THEN** the view renders as an operator view

#### Scenario: view requires a session when auth is configured

- **WHEN** auth is configured and the browser opens `/usage` without a valid
  session
- **THEN** the aggregation request is answered 401 and the view is not
  rendered until the operator is authenticated

#### Scenario: source selector switches the aggregation

- **WHEN** the operator opens the usage view（本阶段没有来源选择器）
- **THEN** 图表只呈现本地账本的聚合——没有第二个数据源可切换

#### Scenario: partial data notice under source=all

- **WHEN** usage 视图渲染
- **THEN** 不呈现局部数据警示条——没有第二个数据源，其缺失无从报告

#### Scenario: summary cards follow the selected window

- **WHEN** the operator switches granularity or time range（如从近 14 天切到今天按小时）
- **THEN** 汇总卡数字与图表窗口一致地重算（今日无数据的窗口下请求数等卡片反映该窗口，而非全量历史）

#### Scenario: controls stay inside the container

- **WHEN** 1280px 宽视口打开 usage 视图
- **THEN** 刷新按钮等控件完整落在视口/容器内，无右缘溢出截断

#### Scenario: rightmost axis label fully visible

- **WHEN** the chart renders with data at either granularity
- **THEN** the rightmost x-axis label (e.g. the latest date) is displayed in full, not truncated at the chart edge

#### Scenario: 相邻刻度不重复

- **WHEN** 窗口内数值很小（如最大值 ≤5）使默认刻度生成出等值相邻标签
- **THEN** y 轴实际呈现的刻度序列相邻互异（如 0/1/2/3/4 或 0/1），不存在相邻重复（1/1/1/0/0 形态绝迹）

#### Scenario: 纯 ACP 流量窗口呈现无数据空态

- **WHEN** 聚合窗口内只有 ACP 直连会话产生了 token
- **THEN** 本地账本已记录这些回合的用量，故视图照常呈现该窗口的数据，不进入「无用量数据」空态

### Requirement: Session-level token usage is visible

操作者 SHALL 能在会话呈现面（会话详情/转录区）看到该会话累计的 token 用量（input/output），数据源为调度引擎随会话快照输出的既有 usage 累计；展示 SHALL 随回合完成而增长。对未上报 token 计数的 agent（如通用 ACP 内核），界面 SHALL 如实呈现「未上报」语义，SHALL NOT 以 0 或其它实数冒充。

本需求不改变 `/usage` 页的口径与归属：该页仍由 `GET /api/usage/timeseries` 的本地账本聚合供给（单进程阶段 `source=router|local|all` 一律由本地账本产出，router 数据源不存在），会话级 token 芯片是会话呈现面的独立读数，不新增端点。

#### Scenario: 内置 agent 累计 token 随回合增长

- **WHEN** 一个内置 `sebas` 会话完成至少一个回合
- **THEN** 会话呈现面出现该会话的累计 input/output token，数值与引擎累计一致
- **AND** 再完成一个回合后数值增长

#### Scenario: 未上报 token 的 agent 如实呈现

- **WHEN** 一个通用 ACP 会话（不提供 token 计数）完成回合
- **THEN** 会话呈现面明确显示未上报/不可得语义，而非 0

#### Scenario: 用量页口径不受影响

- **WHEN** 操作者打开 `/usage` 页
- **THEN** 内容仍是 `GET /api/usage/timeseries` 的本地账本时序聚合（单进程阶段 `source=router|local|all` 一律由本地账本产出，router 数据源不存在），会话级 token 芯片不改变该页口径
