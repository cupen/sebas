## MODIFIED Requirements

### Requirement: Serialized single-writer execution is the shared model

The workspace SHALL provide the serialized execution model — one owner of the state, commands applied one at a time by that owner, and callers receiving typed results asynchronously — through exactly one shared actor runtime crate that depends on no workspace crate. The persistence runtime crate SHALL compose that actor runtime for its single-writer database model, so components that open a SQLite database continue to obtain the execution model from the persistence runtime rather than assembling their own mailbox or thread loop. The actor runtime SHALL remain domain-agnostic: it SHALL NOT know about any domain table or type, and it SHALL NOT carry a runtime of its own beyond the channel primitives it needs.

#### Scenario: Commands serialize through one owner

- **WHEN** two callers dispatch commands concurrently
- **THEN** the commands are applied one at a time by the single owner
- **AND** each caller receives its own typed result, without observing another caller's partial state

#### Scenario: The execution model carries no domain knowledge

- **WHEN** the actor runtime's public surface is inspected
- **THEN** it names no domain table, row type, or domain concept
- **AND** a component can use it for state whose shape the runtime never sees

#### Scenario: The actor runtime is reusable outside persistence

- **WHEN** a non-persistence component needs serialized ownership of its state
- **THEN** it depends on the shared actor runtime directly
- **AND** the persistence runtime is not a prerequisite
- **AND** the actor runtime's dependency tree contains no workspace crate

#### Scenario: A caller keeping a mutex keeps its behavior

- **WHEN** a component already serializes its own access through a mutex and is migrated to the shared crate for its connection only
- **THEN** its locking and isolation behavior is unchanged
- **AND** its existing concurrency tests pass unmodified
