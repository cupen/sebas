## MODIFIED Requirements

### Requirement: Agent catalog lives in the state store

The settings database SHALL own the agent catalog: each user-manageable agent is a row in the `agents` table (id, driver tag, launch definition, display name, provenance, timestamps), and the built-in `native` entry SHALL always appear in the catalog without being stored or deletable. Agent definitions SHALL be served to their consumers in-process from that store, and agent mutations SHALL commit through the same single-writer store discipline as the other settings.db tables.

#### Scenario: native kernel is always present

- **WHEN** the agent catalog is listed while the agents table is empty
- **THEN** the catalog contains exactly the `native` entry, marked built-in and non-deletable

#### Scenario: agents survive restart

- **WHEN** an agent is created through the UI and the workbench process restarts
- **THEN** the agent is still listed with the same definition (persisted in the state store, not process memory)
