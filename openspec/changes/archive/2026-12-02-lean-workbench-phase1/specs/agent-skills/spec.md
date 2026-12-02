## MODIFIED Requirements

### Requirement: Webui is a viewing and removal window, not an editor

The webui Settings/Skills page SHALL list the store's skills, render each skill's `SKILL.md` (with attachment file browsing), delete an entry, refresh the listing from disk, and trigger projection. The page SHALL NOT offer create or edit affordances: creation and modification flow through the CLI or community tools (`git`, `npx skills add`), after which the operator clicks refresh. Deletion and projection (sync) are store- and backend-mutating actions — sync re-projects the store into the backend placements and removes entries it previously projected that are gone from the store.

#### Scenario: Refresh reflects on-disk community changes

- **WHEN** a skill has been added to `~/.agents/skills/` by `git clone` outside sebas
- **AND** the operator clicks refresh on the Skills page
- **THEN** the newly added skill appears in the listing

#### Scenario: Webui delete removes from the store

- **WHEN** the operator deletes skill `beads` on the Skills page
- **THEN** `<store>/beads/` is removed from disk and subsequent listings (webui and CLI) no longer show it

#### Scenario: viewer cannot delete a skill

- **WHEN** the operator opens the Skills page in this phase (there is no login and there are no roles)
- **THEN** no role-based gate exists: the delete affordance is available to the operator, a direct delete request is served, and the store directory on disk changes as requested

#### Scenario: member cannot delete a skill

- **WHEN** the operator issues a skill delete request in this phase (there is no member role)
- **THEN** the request is served — no role-based permission error exists — and the store is mutated as requested

#### Scenario: viewer sees no sync affordance

- **WHEN** the operator opens the Skills page in this phase
- **THEN** the sync control is rendered alongside the refresh control — no role hides it, because there are no roles

#### Scenario: viewer cannot trigger projection

- **WHEN** a client issues the sync request directly
- **THEN** the request is served — no typed role permission error exists — and the backend placement directories are written or cleaned as the projection dictates

### Requirement: Local-machine scope only

Projection SHALL target only backend directories on the machine the workbench runs on. Skills SHALL NOT be delivered to any other machine: there are no remote execution surfaces in this phase, and neither the store nor its projection SHALL reach beyond the local machine.

#### Scenario: Sync with a remote node configured writes nothing remotely

- **WHEN** the operator runs `sebas skills sync`
- **THEN** only the local backend directories of the configured dialects are written — remote nodes no longer exist in this phase, so nothing is written or sent to any other machine
