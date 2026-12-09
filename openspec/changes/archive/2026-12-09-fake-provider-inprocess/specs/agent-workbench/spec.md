## MODIFIED Requirements

### Requirement: Session execution over the sebas agent kernel

The built-in agent slot (wire id `sebas`) SHALL execute sessions on the in-process
sebas agent kernel. The slot SHALL always be present and non-deletable, and SHALL NOT
resolve a launch definition, probe a binary, or spawn a child process: it is not a
driver-backed agent. The kernel SHALL own session creation, the turn loop, the
six-tool set (bash / read / write / edit / glob / grep), project memory injection, the
policy gate with its approval requests, model switching, and cancellation and budget
semantics. The slot's availability SHALL be stated from its only precondition — a
provider in the workbench's provider registry that resolves to an endpoint and a
credential, or declares itself an in-process fake provider (which needs neither) — not
from any external binary or routing layer.

Sessions created before this slot existed (`agent-*` keys) SHALL keep their recorded
history readable through the existing read paths and SHALL NOT be treated as a
separate execution body. Where a rebuild from archive cannot be served by the kernel,
the workbench SHALL answer with a typed rejection naming the cause instead of
fabricating a session.

#### Scenario: WebUI session on the sebas kernel

- **WHEN** a workbench create-session request carries `agent = "sebas"`
- **THEN** the session runs on the in-process kernel, appears in the workbench snapshot with project_dir honored and zero turns until the first prompt

#### Scenario: no agent hint resolves to the built-in agent

- **WHEN** a session is created without an explicit agent and `[acp] default` is unset
- **THEN** it executes on the built-in `sebas` agent and no third-party binary is probed

#### Scenario: built-in slot needs no launch definition

- **WHEN** the workbench starts with no `[acp.agents.*]` entry and an empty agents store
- **THEN** the `sebas` slot is present and can serve new sessions as soon as a provider resolves

#### Scenario: legacy sessions stay readable

- **WHEN** a previously created `agent-*` session is listed or reopened
- **THEN** its recorded turns and tool traces remain readable through the turn-content API, and the session is not routed to a second execution body

#### Scenario: unsupported archive rebuild is refused honestly

- **WHEN** a rebuild from archive is requested for a session the kernel cannot rebuild
- **THEN** the workbench answers with a typed rejection naming the cause and no session is fabricated

#### Scenario: fake provider row satisfies the precondition

- **WHEN** the registry holds a provider row with `protocol = "fake"` and no endpoint or key
- **THEN** the slot is available and a session turn completes from the in-process fake
- **AND** no child process is spawned and no outbound request is made
