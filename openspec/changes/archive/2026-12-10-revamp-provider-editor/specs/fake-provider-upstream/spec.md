# Spec Delta

## ADDED Requirements

### Requirement: UI fake provider entry is gated by build or environment

The settings provider editor SHALL offer a control that stores a provider with
`protocol = "fake"` only while the workbench reports the fake entry as enabled: a debug
build, or `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1` in the workbench process environment. A
release build without that variable SHALL NOT render the control. The gate SHALL affect
the surface only: the provider store SHALL continue to accept `protocol = "fake"` rows
from any client, and the kernel SHALL keep resolving them.

#### Scenario: debug build renders the fake control

- **WHEN** the workbench runs a debug build and the operator opens the provider editor
- **THEN** the editor renders the control that stores a provider with `protocol = "fake"`

#### Scenario: release build hides the fake control

- **WHEN** the workbench runs a release build without `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER`
  and the operator opens the provider editor
- **THEN** the editor renders no fake control

#### Scenario: environment variable enables the control in a release build

- **WHEN** a release build runs with `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1`
- **THEN** the editor renders the fake control

#### Scenario: the gate does not restrict the store

- **WHEN** a client creates a provider with `protocol = "fake"` through the provider API
  on a release build without the variable
- **THEN** the row is stored and the kernel resolves it as an in-process fake provider

#### Scenario: fake control stores no endpoint or credential

- **WHEN** the operator saves a provider with the fake control enabled
- **THEN** the stored row carries `protocol = "fake"` and no base URL and no key material
