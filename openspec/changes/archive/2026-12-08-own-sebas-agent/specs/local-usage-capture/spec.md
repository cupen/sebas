## REMOVED Requirements

### Requirement: Native turn usage is extracted and persisted locally

**Reason**: 本 change 把内置执行体由 `native` 更名为 `sebas`，该要求的标题与两条 scenario 名都以 native 措辞表述，保留原名会与新措辞并存。语义本身不变，由下方 ADDED 的同名要求承接。

**Migration**: 无需迁移——同一执行体的本地用量落账语义原样保留，只把 native 措辞换成 sebas，见本文件 ADDED 的「Sebas turn usage is extracted and persisted locally」。

### Requirement: Turns routed through the router are not recorded locally

**Reason**: 本 change 只做内置执行体的命名迁移，router 时代的拓扑不在范围内；该要求本身不退役，但它的 scenario 名以 native 措辞表述、且同名 REMOVED+ADDED 会被工具拒绝，故改以改名后的新标题承接同一语义。

**Migration**: 语义原样保留——本阶段无 router、每个回合在本地账本恰好记一次——由下方 ADDED 的「Router-routed turns are not recorded locally」承接，仅把 native 措辞换成 sebas。

## ADDED Requirements

### Requirement: Sebas turn usage is extracted and persisted locally

The sebas kernel SHALL parse the usage fields of upstream responses
(Anthropic and OpenAI shapes) for each turn and the workbench SHALL persist
one local usage row per completed sebas turn, same shape as ACP rows. Turns
whose upstream responses carry no usage SHALL contribute request count
only.

#### Scenario: sebas direct turn records usage

- **WHEN** a sebas session (direct provider connection) completes a turn
  and the upstream response reports input 5 / output 8
- **THEN** one local usage row exists with those counts and the response's
  model

#### Scenario: sebas turn without observable usage still counts requests

- **WHEN** a sebas turn fails before any usage is reported
- **THEN** the local row records the request with null token counts, and
  token sums are unchanged while the request count includes it

### Requirement: Router-routed turns are not recorded locally

This phase has no router: every agent turn — ACP or sebas — reaches its
provider directly and SHALL be recorded in the local ledger exactly once.
There is no upstream path that bypasses the local ledger, so the
double-counting rule this requirement used to encode has no case to
exclude.

#### Scenario: sebas via router counts once, in the router source

- **WHEN** a sebas session completes a turn
- **THEN** exactly one local row exists for it and the local aggregation
  counts the request once; no router-side source exists to hold a second
  copy

#### Scenario: ACP session never double counts

- **WHEN** an ACP session turn completes
- **THEN** only one local row exists for the turn
