## ADDED Requirements

### Requirement: Driver vocabulary lives in the domain layer

第三方 agent 驱动对外发出的事件词表与接受的命令词表 SHALL 在 `sebas-domain` 中定义一次，且名字保持中立——不得以任何具体协议命名。任一驱动 crate SHALL 只依赖 `sebas-domain` 即可实现该词表，MUST NOT 为此依赖其它驱动 crate。驱动模块边界之外 MUST NOT 出现具体协议的类型，也 MUST NOT 出现驱动实现的私有字段。内置 agent 不使用该词表：它发自己的 agent 事件，由会话后端直接翻译成产品事件。

#### Scenario: 新驱动不必依赖既有驱动

- **WHEN** 一个新的驱动 crate 需要对外发出事件并接受命令
- **THEN** 它只依赖 `sebas-domain` 提供的词表，不依赖任何既有驱动 crate

#### Scenario: 协议类型不外泄

- **WHEN** 下游消费任一驱动发出的事件
- **THEN** 只观察到中立词表的变体，其中不含具体协议的类型或驱动私有字段

#### Scenario: 内置 agent 不经由驱动词表

- **WHEN** 内置 agent 的一个回合产出事件
- **THEN** 这些事件是 agent 自己的事件词表，由会话后端直接翻译成产品事件，不经过驱动词表

## MODIFIED Requirements

### Requirement: Single canonical definition per shared domain concept

The system SHALL define each shared domain concept — session identity and status, session key encoding, provider and model descriptors, session events, turn entries, approval decisions — in exactly one place, and every consumer SHALL use that definition rather than declaring its own. A consumer MAY re-export the canonical definition to preserve its existing public surface, but SHALL NOT redeclare the type or re-list its fields.

The workspace SHALL place each concept by its persistence nature. A concept whose single canonical form serves as both the domain object and a persisted row SHALL be defined in the crate that owns that table (today the project record, in the ActiveRecord crate), together with the rule that derives its identity; the neutral layer SHALL NOT keep a parallel copy of such a concept — not the type, not a re-listed field set, and not a constant that duplicates a column default or a storage key. A concept with no persisted form SHALL remain in the neutral layer.

#### Scenario: session key encoding has exactly one implementation

- **WHEN** the workspace is searched for implementations of the `channel\0reference` session key encoding
- **THEN** exactly one implementation exists, in the neutral channels crate
- **AND** every consumer (web UI routes, dispatch engine, the workbench binary's built-in `sebas` body) calls it instead of computing the encoding locally

#### Scenario: adding a consumer adds no copy

- **WHEN** a further module begins to consume session keys
- **THEN** it depends on the canonical implementation and no second codec is introduced
- **AND** the test pinning byte-identical encoding for the canonical call sites passes unchanged

#### Scenario: tilde expansion has one implementation

- **WHEN** two crates in different dependency branches need to expand a leading `~/` in a configured path
- **THEN** both call the shared implementation
- **AND** no consumer carries its own copy justified by an inability to reach the other's crate

#### Scenario: presentation views no longer re-list canonical fields

- **WHEN** a presentation view carries fields that also exist on the canonical type for the same concept
- **THEN** those fields are produced by one explicit conversion from the canonical type, not by a hand-written field-by-field listing

#### Scenario: a table-backed concept lives with its table

- **WHEN** a shared domain concept has exactly one canonical form that serves as both the domain object and a persisted row, as the project record does
- **THEN** that definition lives in the crate owning the table, next to the identity rule that derives the row's stable id
- **AND** the neutral layer declares no type, field listing, or constant of the same concept
- **AND** concepts with no persisted form stay in the neutral layer
- **AND** a duplicated constant standing in for a persisted column's default is removed rather than kept in sync by a test
