## MODIFIED Requirements

### Requirement: Session-forwarded commands

`/status`, `/cost`, `/compact`, and `/cancel` SHALL be forwarded to the mapped live session: the first three as prompt text to the session; `/cancel` as a cancel instruction. When no live session is mapped (including while a spawn is in flight), the command SHALL NOT be forwarded; instead the user SHALL receive an explicit plain-text notice that there is no active session (with a `/new` hint) — no silent no-op. `/compact` SHALL additionally surface a progress indicator in the session transcript that updates live until the operation finishes.

#### Scenario: /cost with a live session

- **WHEN** the user sends `/cost` while a session is active for the key
- **THEN** the prompt `/cost` is forwarded to the session and its answer streams back as usual

#### Scenario: /compact shows a progress card

- **WHEN** the user sends `/compact` while a session is active
- **THEN** a progress indicator appears in the session transcript while the command runs (no separate card is sent)
- **AND** its elapsed-time display updates periodically until the operation completes

#### Scenario: /status with no session reports explicitly

- **WHEN** the user sends `/status` with no mapped session
- **THEN** a plain-text notice is shown stating there is no active session
  (with a `/new` hint), and nothing is forwarded

### Requirement: Per-command argument validation

Each command SHALL enforce its own argument contract: `/switch` requires a numeric argument (otherwise the line passes through); empty `/btw` passes through as text; `/confirm` requires its token argument (bare `/confirm` does not pass through — it is handled locally as an incomplete confirmation).

#### Scenario: Router with invalid action passes through

- **WHEN** the user sends `/router enable`
- **THEN** the line is not recognized as a command (the router commands are retired in this phase) and passes through as a prompt

#### Scenario: Upgrade flag normalization

- **WHEN** the user sends `/upgrade dev dry-run`
- **THEN** the line passes through as an unrecognized prompt (the upgrade command is retired in this phase; no flag normalization runs)

#### Scenario: /switch without a number passes through

- **WHEN** the user sends `/switch abc`
- **THEN** the line is not recognized as a command and passes through as a prompt

#### Scenario: bare /confirm is handled locally

- **WHEN** the user sends `/confirm` without a token
- **THEN** the line does not pass through to the session and is handled locally as an incomplete confirmation

### Requirement: /new spawns a fresh session

`/new [prompt]` SHALL start a fresh session for the key, with trailing text used as the initial prompt. It SHALL clear the key's session-scoped permission grants so the new session inherits nothing. When a spawn is already in flight for the key, `/new` SHALL be ignored.

#### Scenario: /new with initial prompt

- **WHEN** the user sends `/new refactor the auth module`
- **THEN** a fresh session spawns and receives "refactor the auth module" as its first prompt

#### Scenario: /new resets session-scoped grants

- **WHEN** the user sends `/new` after having granted "allow session" permissions in the old session
- **THEN** the new session prompts for permissions again

### Requirement: /settings read and write

`/settings` SHALL operate through the in-process engine path: no arguments SHALL list all supported keys with current values and the settings file path; `/settings <key>` SHALL show one key's value; `/settings <key> <value>` SHALL validate the value (enumerations and numeric ranges per key; `theme_color` accepts any string) and persist to the settings file, applying to the live configuration atomically. The reply SHALL be plain text and SHALL never apply an invalid value.

#### Scenario: Invalid value rejected

- **WHEN** the user sends `/settings thinking maybe`
- **THEN** the reply lists the accepted values (`show`/`hide`) and the setting is unchanged

#### Scenario: Valid value persists and applies

- **WHEN** the user sends `/settings thinking hide`
- **THEN** the value is written to the settings file, the live config is updated, and the reply confirms the new value and file path

### Requirement: Session-independent local commands

`/sessions`, `/help`, and `/settings` SHALL function without a mapped session. `/sessions` SHALL list all sessions, each labeled with its state (active / spawning / dormant) and last-active time; an empty list SHALL invite the user to send `/new`.

#### Scenario: /sessions lists across threads

- **WHEN** the user sends `/sessions` while an active session and a dormant session exist
- **THEN** both are listed with their respective states

#### Scenario: /help sends an interactive card

- **WHEN** the user sends `/help`
- **THEN** the command groups are answered as plain text in the workbench (the interactive card form is retired with the chat channel; there are no tappable buttons)

### Requirement: Passthrough commands

`/model <text>` and `/goal <text>` SHALL be forwarded verbatim (full original line) as prompts to the session, not interpreted locally. `/cd <path>`, `/switch <n>`, and `/resume <sid>` are parsed but have no routing yet: they SHALL reply with an explicit plain-text "暂未支持" notice (naming the command and the available alternatives `/new` and `/sessions`) rather than silently doing nothing.

#### Scenario: /model forwards as prompt

- **WHEN** the user sends `/model sonnet`
- **THEN** the session receives the literal prompt `/model sonnet`

#### Scenario: /cd replies an explicit unsupported notice

- **WHEN** the user sends `/cd /tmp`
- **THEN** the working directory is not changed and the user sees the plain-text "暂未支持" notice naming `/cd` (with the `/new` and `/sessions` alternatives)

## REMOVED Requirements

### Requirement: Control commands forwarded to the watchdog

**Reason**: The watchdog supervisor and its control RPC moved to a later phase; `/upgrade`, `/rollback`, `/restart`, `/services`, `/system`, `/router`, and `/webui` have no process to talk to.

**Migration**: Process lifecycle is the operator's concern (one `sebas` process started and stopped by hand); provider mode is Off/Direct in settings; there is no router or separate webui process to control. The command words are no longer recognized and fall through per the parsing rules.

### Requirement: Inbound acknowledgment reaction

**Reason**: The emoji reaction acknowledged inbound chat messages on the chat platform (Feishu); the workbench is the only inbound surface in this phase and it acknowledges submissions through the composer and pending-stack state.

**Migration**: Acknowledgment is covered by the existing submission semantics: the waiting indicator on queued submissions (turn back-pressure) and the immediate cancel acknowledgement in session-lifecycle.
