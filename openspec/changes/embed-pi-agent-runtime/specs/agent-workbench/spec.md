## MODIFIED Requirements

### Requirement: Execution-body availability is stated, not discovered

The composer's execution-body selector SHALL reflect, for each execution body,
whether it can serve new sessions in the current process configuration. An
execution body that cannot serve new sessions — for example the built-in pi slot
when no provider can be resolved — SHALL be presented as unavailable with
its cause stated, and SHALL NOT be selectable such that the operator only
discovers the failure on submission. Availability SHALL be derived from the
session backend's own report of both execution bodies, not from the ACP side
alone. The built-in slot's availability SHALL NOT depend on any external binary
or runtime being installed; its only precondition is a resolvable provider.

The cause SHALL be stated in operator-facing language: it SHALL name the
remediation surface (for example "未配置模型凭据 — 到 Settings → Models 配置
provider"), and SHALL NOT expose internal environment variable names or other
implementation identifiers in the default-visible copy; such identifiers MAY
appear in a tooltip or help link only. The cause SHALL NOT direct the operator
to install any agent binary.

#### Scenario: native kernel without credentials shown as unavailable

- **WHEN** the built-in pi slot has no resolvable provider and the composer is rendered
- **THEN** the `native` option is shown as unavailable with the cause stated,
  and submitting a native spawn is prevented at the composer rather than
  failing at the core

#### Scenario: unavailable cause speaks operator language

- **WHEN** the native slot is unavailable for lack of a provider
- **THEN** the visible cause names the remediation surface and contains no
  environment variable identifier such as `SEBAS_AGENT_PROVIDER_API_KEY`, and
  no installation instruction

#### Scenario: both bodies available

- **WHEN** both the ACP bridge and the built-in pi slot can serve new sessions
- **THEN** the selector offers both without degradation notices

#### Scenario: availability recovers without reload

- **WHEN** the cause making an execution body unavailable is resolved while the
  page stays open
- **THEN** the selector offers that body again without the operator reloading
