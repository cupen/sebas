## MODIFIED Requirements

### Requirement: Database location and single-writer ownership

The domain state SHALL live in a set of purpose-layered SQLite databases inside the single sebas home directory (`SEBAS_HOME`, defaulting to `~/.sebas`), each opened in WAL mode, rather than in one undifferentiated database. Layering SHALL follow a two-level rule: first by **writer** — each database SHALL have exactly one writer (a state store inside the workbench process), and code that is not that database's state store SHALL NOT open it, accessing that state exclusively through the owning state store; then, by **growth characteristic** — bounded system configuration (providers and runtime settings, whose row count is decided by hand-written configuration) SHALL be separated from user data that grows with use (projects, the session map, and the session and message content that follows it). Database paths SHALL expand a leading `~/`. All mutations SHALL be applied by the owning state store, serialized one at a time per database. Because the databases are layered, an operation that rebuilds or resets one of them SHALL NOT affect the other.

#### Scenario: Environment override relocates the database

- **WHEN** the environment variable for one database points to a custom path
- **THEN** the owning state store opens that database at that path
- **AND** the other databases keep resolving inside the sebas home

#### Scenario: Tilde paths expand to home

- **WHEN** a configured database path begins with `~/`
- **THEN** the path is expanded to the user's home directory before use

#### Scenario: Concurrent mutations serialize

- **WHEN** two callers issue state mutations concurrently
- **THEN** both apply in serialization order and a later read reflects the combined result — never a torn or lost update without an explicit error

#### Scenario: bounded configuration is separated from growing user data

- **WHEN** the databases are inspected after extended use
- **THEN** provider and settings rows live in the bounded configuration database
- **AND** projects and the session map live in the user-data database
- **AND** the configuration database's size is not driven by how much the user accumulates

#### Scenario: one database per writer

- **WHEN** the set of databases and their writers is inspected
- **THEN** each database is written by exactly one state store inside the workbench process
- **AND** no code path opens a database other than through its owning state store

#### Scenario: resetting user data leaves configuration intact

- **WHEN** the user-data database is rebuilt because its structure diverged from the models
- **THEN** the configuration database is untouched
- **AND** settings survive the rebuild

#### Scenario: a database's unavailability is reported, not hidden

- **WHEN** one database cannot be opened while another opens successfully
- **THEN** the unavailable domain reports an explicit unavailable state naming the cause
- **AND** the process does not present substitute or default values as if the state were current

### Requirement: Mutation durability

Every state mutation SHALL be committed to the database before its method response is returned. There is no batching, debounce, or shutdown-only flush. Committed mutations SHALL survive an unclean termination of the workbench process.

#### Scenario: Mutation survives SIGKILL

- **WHEN** a provider mutation's response has returned and the workbench process is immediately killed
- **THEN** after restart the provider data read through the state store includes the mutation

### Requirement: Unavailable store degrades honestly

A client that cannot reach the state store — because the workbench process is down or its WebSocket connection is broken — SHALL present an explicit unavailable state naming the cause. It MUST NOT fabricate success, present stale snapshots as current, or silently discard mutations.

#### Scenario: Core unreachable disables state features

- **WHEN** the workbench process is not running or its WebSocket connection is
  broken and a client requests a state snapshot
- **THEN** the client presents an explicit unavailable state naming the cause —
  a connection/interruption state, not a「core 未连接」category, because there is
  no separate core process — and mutation entry points are disabled

### Requirement: Runtime state boundaries for persisted session state

The state store SHALL NOT persist the permission allowlist, outstanding permission cards, card states, or in-flight spawn placeholders — these SHALL be reconstructed or re-prompted after a restart. The agent session map SHALL be persisted in the state store and written per mutation, so that an unclean exit preserves every committed mapping; `session-lifecycle`「Restart recovery with corruption tolerance」governs how it is restored, and `session-persistence`「Runtime state is not persisted by this store」governs what is deliberately excluded. The state store SHALL NOT keep a second, shutdown-time snapshot of the session map, and no separate session-map file SHALL be written or read.

#### Scenario: Allowlist survives no restart

- **WHEN** the workbench process restarts
- **THEN** previously granted session-scoped permissions are gone and the user is prompted again

#### Scenario: Spawn placeholders are never written

- **WHEN** the workbench process shuts down while a spawn is in flight
- **THEN** the persisted state contains no trace of the in-flight spawn

#### Scenario: Session map survives unclean exit

- **WHEN** the workbench process is terminated without a graceful shutdown (e.g. SIGKILL) while sessions are active
- **THEN** the session map at next start reflects every mapping committed before the kill, not the state at the last graceful shutdown
- **AND** no shutdown-time snapshot of the session map is required to achieve this

#### Scenario: No separate session-map file exists

- **WHEN** sessions are created, mutated, and closed
- **THEN** no session-map file is created or modified on disk
- **AND** the state store is the only place the session map is persisted

## REMOVED Requirements

### Requirement: State methods on the core channel

**Reason**: the core session channel (unix socket + secret) is removed;
state access is in-process calls against the workbench process's state
store, so there is no channel surface, no channel authentication, and no
cross-process change subscription to specify.
**Migration**: read state through the workbench's HTTP/WebSocket surfaces;
mutations applied by the workbench are immediately visible to later reads
in the same process.
