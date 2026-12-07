# local-usage-capture Specification

## Purpose
本地用量落账：ACP 与内置 `sebas` 回合的 usage 持久化、请求计数、本地库归属与保留期。本地账本是工作台唯一的数据源（本阶段无 router），由工作台进程独占写入。

## Requirements

### Requirement: One shared usage domain type drives both aggregations

The turn-usage record shape (timestamp, model, provider, status, input,
output, cache_read, cache_creation token counts, latency) and the
timeseries query/response shapes SHALL be defined once in the neutral
domain layer and consumed by the local usage aggregation. This phase has a
single data source — the local ledger — so "both aggregations" reduces to
the workbench's in-process aggregation over that ledger; the shapes stay
identical to the persisted rows.

#### Scenario: identical records aggregate identically on both sides

- **WHEN** the same usage records are aggregated through the local ledger
- **THEN** the aggregation uses the shared query/response shapes and no
  per-side record copy is introduced

#### Scenario: local rows carry the shared record fields

- **WHEN** a local usage row is written for an agent turn
- **THEN** it carries exactly the shared record fields (no extra
  presentation-only column) and reads back through the shared type

### Requirement: ACP turn usage is persisted locally

ACP agent sessions SHALL be recorded in the local ledger: one row per
completed turn carrying the upstream usage, exactly once.

#### Scenario: ACP turn lands one local row

- **WHEN** an ACP session turn completes with upstream usage reporting
  input 10 / output 50 for model `claude-sonnet`
- **THEN** exactly one local usage row exists for that turn with those
  token counts, and a subsequent local-source timeseries aggregation
  includes them

#### Scenario: core restart does not lose local history

- **WHEN** ACP turns have been recorded locally and the workbench process
  restarts
- **THEN** the previously persisted rows still appear in local-source
  aggregations

### Requirement: Native turn usage is extracted and persisted locally

The native kernel SHALL parse the usage fields of upstream responses
(Anthropic and OpenAI shapes) for each turn and the workbench SHALL persist
one local usage row per completed native turn, same shape as ACP rows. Turns
whose upstream responses carry no usage SHALL contribute request count
only.

#### Scenario: native direct turn records usage

- **WHEN** a native session (direct provider connection) completes a turn
  and the upstream response reports input 5 / output 8
- **THEN** one local usage row exists with those counts and the response's
  model

#### Scenario: native turn without observable usage still counts requests

- **WHEN** a native turn fails before any usage is reported
- **THEN** the local row records the request with null token counts, and
  token sums are unchanged while the request count includes it

### Requirement: Turns routed through the router are not recorded locally

This phase has no router: every agent turn — ACP or native — reaches its
provider directly and SHALL be recorded in the local ledger exactly once.
There is no upstream path that bypasses the local ledger, so the
double-counting rule this requirement used to encode has no case to
exclude.

#### Scenario: native via router counts once, in the router source

- **WHEN** a native session completes a turn
- **THEN** exactly one local row exists for it and the local aggregation
  counts the request once; no router-side source exists to hold a second
  copy

#### Scenario: ACP session never double counts

- **WHEN** an ACP session turn completes
- **THEN** only one local row exists for the turn

### Requirement: Local usage store ownership and retention

Local usage rows SHALL live in a dedicated store owned and written
exclusively by the workbench process, located by the sebas-home mapping
with an explicit env override available. The store SHALL use the shared
persistence layer for its connection recipe, schema sync, and single-writer
execution model. Retention SHALL use two gates (age and row cap) with the
existing defaults (30 days, 200 000 rows) and a background prune interval;
prune actions SHALL be logged with counts.

#### Scenario: store lands inside sebas home

- **WHEN** no explicit override is set
- **THEN** the local usage store resolves inside the sebas home and is
  created there on first write

#### Scenario: retention prunes aged local rows

- **WHEN** rows older than the age gate exist
- **THEN** the prune removes them, logs the counts, and keeps rows inside
  the gates
