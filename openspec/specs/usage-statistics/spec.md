# usage-statistics Specification

## Purpose

usage 的时序聚合查询面：把本地账本 usage_local.db 里逐请求的 token 消耗记录聚合成按天/按小时的分模型统计，由工作台进程直接服务 `/usage` 折线图。工作台进程是 usage 数据的唯一所有者与聚合者。

## Requirements

### Requirement: Router timeseries aggregation endpoint

router SHALL expose `GET /admin/usage/timeseries` behind the existing admin
authentication layer, accepting `granularity` (`day` | `hour`), `days`
(1–30, default 14, day granularity only), and `tz_offset` (minutes east of
UTC). The response SHALL aggregate the persisted usage records grouped by
model within time buckets: each bucket SHALL report per-model sums of
input, output, cache_read, and cache_creation tokens, plus request count.
Records whose token counts were not observed (null) SHALL contribute
nothing to token sums. Buckets SHALL cover the full requested window
zero-filled: day granularity returns every date in the window, hour
granularity returns hours 0–23 of the current day. The response SHALL NOT
contain key material or request content.

#### Scenario: two models aggregate into separate day buckets

- **WHEN** usage records exist for models `claude-sonnet` (input 10,
  output 50) and `gpt-4o-mini` (input 5, output 8) on the same day, and
  `GET /admin/usage/timeseries?granularity=day` is called
- **THEN** that date's bucket reports both models with their own token
  sums, and every other date in the window appears zero-filled

#### Scenario: unobserved tokens contribute nothing

- **WHEN** a record with null token counts (upstream error response) falls
  in the window
- **THEN** its bucket's token sums are unchanged, and its request count
  includes the record

#### Scenario: endpoint requires admin auth

- **WHEN** `GET /admin/usage/timeseries` is called from a non-loopback
  address without the admin bearer token
- **THEN** the response is 401, identical to other `/admin/*` endpoints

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
  `GET /admin/usage/timeseries?granularity=hour&tz_offset=480` is called
- **THEN** the response contains exactly 24 buckets for today (in the
  requested offset) and no data from yesterday

### Requirement: Core usage proxy endpoint

core SHALL expose `GET /api/usage/timeseries` for authenticated WebUI
sessions (all roles) with a `source` parameter (`router` | `local` |
`all`, default `all`). For `source=router` core SHALL forward the query
parameters to the router's aggregation endpoint over loopback HTTP with
the admin bearer credential and return the aggregation response
unchanged, resolving the router address from configuration and tolerating
router absence as before. For `source=local` core SHALL aggregate its
local usage store directly. For `source=all` core SHALL aggregate the
local store AND, when the router is reachable, merge the router
aggregation into the same bucket structure (per-model rows carry
per-source subtotals); when the router is unreachable the response SHALL
still succeed with the local contribution intact and SHALL carry a
structured router-unreachable cause so clients can flag the missing
source honestly.

#### Scenario: authenticated request returns aggregation

- **WHEN** a logged-in session calls `GET /api/usage/timeseries?source=router`
  while the router is running
- **THEN** the response carries the router's aggregation payload unchanged

#### Scenario: router unreachable reports a cause

- **WHEN** `source=router` is requested explicitly while the router
  process is not running
- **THEN** the response is a structured error naming the cause, returned
  promptly without hanging, and other `/api/*` endpoints are unaffected

#### Scenario: source=local aggregates without the router

- **WHEN** `source=local` is requested while the router is not running
- **THEN** the response is a complete aggregation of the local store with
  no error

#### Scenario: source=all merges both sources with per-source subtotals

- **WHEN** `source=all` is requested and both the local store and the
  router store hold rows for the same day and model
- **THEN** that bucket's model row reports the combined sums plus
  per-source subtotals, and the same request is never counted twice

#### Scenario: source=all tolerates router absence

- **WHEN** `source=all` is requested while the router is unreachable
- **THEN** the response succeeds with the local contribution intact and
  carries the structured router-unreachable cause

#### Scenario: unauthenticated request is rejected

- **WHEN** an unauthenticated client calls `/api/usage/timeseries`
- **THEN** the response is the same auth rejection as other `/api/*`
  endpoints

### Requirement: WebUI usage view

The WebUI SHALL provide a usage view (route `/usage`, reachable from the
sidebar) that renders the timeseries as a line chart: one line per model,
with a day/hour granularity toggle, a token dimension selector (total,
input, output, cache), and a source selector (all, router, local). The
view SHALL show summary numbers for the current window and SHALL
distinguish the honest empty states: no usage data versus router
unreachable; with `source=all` a router-unreachable cause SHALL be shown
as a partial-data notice while local data still renders. The view SHALL
require an authenticated session, like other views.

#### Scenario: day view renders per-model lines

- **WHEN** the usage view is open with day granularity and the aggregation
  reports two models over the window
- **THEN** the chart draws two distinguishable lines over the date axis,
  and the legend identifies each model

#### Scenario: granularity toggle switches the series

- **WHEN** the user switches the granularity toggle from day to hour
- **THEN** the chart re-renders with the 24 hourly buckets of today

#### Scenario: source selector switches the aggregation

- **WHEN** the user switches the source selector from all to local
- **THEN** the chart re-renders from the local-source aggregation only

#### Scenario: router unreachable empty state

- **WHEN** the aggregation request returns the router-unreachable cause
  with `source=router`
- **THEN** the view presents a router-unreachable notice (not a bare
  error), distinct from the no-data empty state shown when aggregation
  succeeds with all-zero buckets

#### Scenario: partial data notice under source=all

- **WHEN** the view is on `source=all` and the response carries the
  router-unreachable cause with local data present
- **THEN** the chart still renders the local data and the view shows a
  partial-data notice naming the missing router source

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
- **THEN** y 轴实际呈现的刻度序列相邻互异（如 0/1/2/3/4 或 0/1），不存在
  相邻重复（1/1/1/0/0 形态绝迹）

#### Scenario: 纯 ACP 流量窗口呈现无数据空态

- **WHEN** 聚合窗口内只有 ACP 直连会话产生了 token（router 用量记录为零）
- **THEN** 视图呈现「无用量数据」空态，并带「数据来自 router 流量」口径
  说明行
- **AND** 视图不渲染空图、不呈现 router 不可达错误

### Requirement: 会话级 token 用量可见

操作者 SHALL 能在会话呈现面（会话详情/转录区）看到该会话累计的 token 用量（input/output），数据源为调度引擎随会话快照输出的既有 usage 累计；展示 SHALL 随回合完成而增长。对未上报 token 计数的 agent（如通用 ACP 内核），界面 SHALL 如实呈现「未上报」语义，SHALL NOT 以 0 或其它实数冒充。

本需求不改变 router 逐请求 timeseries 的口径与归属：`/usage` 页继续只反映 router 代理链路。

#### Scenario: claude 会话累计 token 随回合增长

- **WHEN** 一个 fake-claude 会话完成至少一个回合
- **THEN** 会话呈现面出现该会话的累计 input/output token，数值与引擎累计一致
- **AND** 再完成一个回合后数值增长

#### Scenario: 未上报 token 的 agent 如实呈现

- **WHEN** 一个通用 ACP 会话（不提供 token 计数）完成回合
- **THEN** 会话呈现面明确显示未上报/不可得语义，而非 0

#### Scenario: 用量页口径不受影响

- **WHEN** 操作者打开 `/usage` 页
- **THEN** 内容仍为 router 逐请求 timeseries，ACP 会话 token 不混入该页
