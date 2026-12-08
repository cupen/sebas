## ADDED Requirements

### Requirement: Provider and alias mutations are role-gated

Mutations on the provider surface — creating, editing, or deleting providers (including API key material) — SHALL require the `settings.manage` permission (root and admin). Members and viewers SHALL be read-only: the server SHALL reject their mutations with 403 and persist nothing, and the WebUI SHALL hide or disable those controls. Reading the provider list, presets, and default selection stays open to every signed-in role; `POST /api/providers/{name}/probe` is a read-only probe, ungated.

#### Scenario: Member cannot mutate a provider

- **WHEN** a signed-in member creates (`POST /api/providers`), edits (`PUT /api/providers/{name}`), or deletes (`DELETE /api/providers/{name}`) a provider, via the API directly or the settings UI
- **THEN** the server rejects the mutation with 403 and no store change occurs
- **AND** the settings UI does not offer the mutation controls to that member

#### Scenario: Admin retains full provider management

- **WHEN** a signed-in admin creates, edits, or deletes a provider
- **THEN** the mutation succeeds and is reflected in the provider list

#### Scenario: Viewer sees the provider list read-only

- **WHEN** a signed-in viewer opens the provider settings
- **THEN** the list is visible read-only, with no mutation controls offered

#### Scenario: Probe stays ungated

- **WHEN** a signed-in member calls `POST /api/providers/{name}/probe`
- **THEN** the probe is served; the read-only probe is not role-gated

### Requirement: Provider role gating depends on the auth mode

The role gate above SHALL apply only when `[service.webui] auth` is `rbac` or `token`; under `token` every authenticated request is root. When `auth` is absent or empty, provider mutations SHALL NOT be role-gated: they are accepted without a session, subject only to the request-source guard stated in the `webui` specification.

#### Scenario: No auth configured leaves mutations ungated

- **WHEN** `auth` is absent and a client creates or edits a provider without a session
- **THEN** the mutation succeeds, subject only to the request-source guard
