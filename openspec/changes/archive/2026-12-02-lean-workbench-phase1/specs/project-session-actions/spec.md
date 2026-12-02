## MODIFIED Requirements

### Requirement: History group is the archive

The History group SHALL contain only archived sessions, listed newest-first by archive time. The rail SHALL NOT render an Inbox group: every session the workbench presents belongs to a registered project, so no session is listed outside a project group. The History group SHALL show the total count of archived sessions and be collapsible.

#### Scenario: History holds only archived sessions

- **WHEN** the History group is expanded
- **THEN** every session listed has been archived

#### Scenario: History is sorted newest-first

- **WHEN** sessions are archived at different times
- **THEN** the History group lists them in descending order of archive time

#### Scenario: unbound sessions stay out of the rail

- **WHEN** a session has no project directory
- **THEN** no such session can exist in this phase: creation paths always bind a
  project, so the rail lists no unbound session, the Inbox group stays
  nonexistent, and History lists only archived sessions
