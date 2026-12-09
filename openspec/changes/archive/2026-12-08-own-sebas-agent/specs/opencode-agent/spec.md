## MODIFIED Requirements

### Requirement: opencode sessions stream and answer permission requests

A session bound to the opencode kind SHALL behave like any other ACP session: prompts stream text and tool events through the standard driver event vocabulary (`DriverEvent` / `DriverCommand`), permits raise the webui review card, and cancellation works.

#### Scenario: opencode session streams a turn

- **WHEN** a user prompts an opencode session
- **THEN** the session streams text deltas (and tool start/end events when tools run) to the same event surface as any other ACP session

#### Scenario: opencode permission request reaches the webui

- **WHEN** opencode requests permission for a tool call
- **THEN** a `PermissionRequest` with a `opencode:<raw-id>` request id is raised
- **AND** an `allow_once` / `allow_session` / `deny` decision from the review card is delivered back to opencode
