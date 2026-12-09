# actor-runtime Specification

## Purpose
Defines the workspace's general-purpose actor execution library: single-threaded
actors that own their state on a named thread with a bounded mailbox and typed
replies, homogeneous actor pools that provide parallelism, and the leaf-crate
boundary that keeps the runtime reusable by any component without first depending
on the persistence runtime.

## Requirements

### Requirement: Single-threaded actor execution

The shared actor runtime SHALL execute each actor on its own named thread, owning its state exclusively, and SHALL process one command at a time. A command SHALL be a value of the actor's single command type and SHALL produce a typed reply. The mailbox SHALL be bounded: a caller awaiting a reply SHALL wait for capacity rather than growing the queue without limit. Actor startup SHALL complete a readiness handshake before the owner returns, so an initialization failure is reported to the caller instead of surfacing as later send failures. A panicking handler SHALL terminate the actor thread and close its mailbox; in-flight replies SHALL fail, and subsequent sends SHALL report a closed mailbox. Supervision and restart are outside this runtime.

#### Scenario: Commands run one at a time

- **WHEN** multiple callers send commands to the same actor concurrently
- **THEN** the actor's handler observes them one at a time
- **AND** each caller receives its own typed reply

#### Scenario: Backpressure is bounded

- **WHEN** the mailbox reaches its configured capacity
- **THEN** awaiting senders wait for capacity instead of enqueuing without bound
- **AND** a non-waiting send reports a full mailbox

#### Scenario: Initialization failure refuses startup

- **WHEN** the actor's initialization fails on its thread
- **THEN** the owner returns the initialization error and no actor loop starts

#### Scenario: A panicking handler closes the mailbox

- **WHEN** a handler panics while processing a command
- **THEN** the actor thread exits and the mailbox closes
- **AND** the in-flight reply and later sends surface an actor-closed error

### Requirement: Homogeneous actor pools provide parallelism

The shared actor runtime SHALL provide a pool of N homogeneous actors, each on its own named thread with its own bounded mailbox. The pool SHALL offer round-robin dispatch, stable key-based sharding within a process, and fan-out of one command to every worker with replies collected in worker order. The pool SHALL NOT perform work stealing or expose a shared global task queue: the achievable parallelism is the number of workers, and load distribution is the caller's choice via sharding or worker count.

#### Scenario: Fan-out executes workers in parallel

- **WHEN** a caller broadcasts one command to a pool of N workers
- **THEN** all workers process their copy concurrently
- **AND** the caller receives N replies in worker order

#### Scenario: A key stays on one worker

- **WHEN** the same key is sharded twice within the same process
- **THEN** both lookups resolve to the same worker
- **AND** the pool documents that hash seeds may change across process restarts

#### Scenario: Pool shutdown joins every worker

- **WHEN** the pool is joined after all external handles are released
- **THEN** every worker mailbox closes and every worker thread is awaited

### Requirement: The actor runtime carries no workspace dependency

The actor runtime SHALL remain a leaf library: it SHALL NOT depend on any other workspace crate, SHALL NOT embed an async runtime of its own, and SHALL be usable by any component without first depending on the persistence runtime.

#### Scenario: Dependency tree stays clean

- **WHEN** the actor runtime's dependency tree is inspected
- **THEN** it contains no workspace crate
- **AND** it contains no runtime beyond the channel and future-combinator primitives it needs
