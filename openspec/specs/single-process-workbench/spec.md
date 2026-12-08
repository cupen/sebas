# single-process-workbench Specification

## Purpose
Defines the phase-one runtime shape of the agent workbench: one process started by a single command, the only clients of which are the operator's browser and the coding agents it drives. It fixes what happens to the subcommands, configuration keys, and on-disk files of the capabilities moved to a later phase, and states the access and start-up posture that replaces the removed supervisor — including the optional authentication modes and the start-up refusals they impose.

## Requirements

### Requirement: The workbench is one process

The product SHALL run as a single operating-system process, started by invoking `sebas` with no subcommand. That process SHALL host the session core and the web UI in-process. In a normal deployment it SHALL be the only sebas process; the only child processes it starts SHALL be the coding agents driven for open sessions and tooling invoked on the operator's behalf (for example the task tracker CLI). The process SHALL NOT create or rely on any inter-process channel artifact: no unix sockets, no channel secret file, no service-state file, and no node registry file under the sebas home.

#### Scenario: One process and no channel artifacts

- **WHEN** the operator starts `sebas` with no arguments and creates one session
- **THEN** the process tree contains exactly one sebas process plus that session's agent child
- **AND** nothing is created under `run/` in the sebas home
- **AND** no channel secret, service-state file, or node registry file appears in the sebas home

#### Scenario: A turn outlives the browser tab

- **WHEN** the operator closes the browser tab while a turn is running
- **THEN** the process keeps running and the turn completes
- **AND** reopening the workbench shows the completed transcript

### Requirement: Removed subcommands are rejected with a pointer

Invoking `sebas` with a subcommand that belonged to a moved-out capability SHALL exit with a non-zero status without starting anything. The affected subcommands are those that exist today for the supervisor and control plane (`run`, `ctl`, `control`, `status`, `services`, `update`, `service`), the separate processes (`core`, `webui`, `router`, `im`), remote nodes (`node-link`), user management (`auth`), and the chat-channel tooling (`feishu`, `record`, `replay`). The process SHALL print one line naming the subcommand as unavailable in this phase and pointing at `sebas` without arguments. The retained subcommands (`fake-provider`, `agent-kinds`, `skills`) SHALL keep working; any subcommand whose surface left the product with the v1 kernel (`drafts/sebas-agent-v1/`) SHALL be reported as an unknown subcommand, exiting non-zero without starting anything.

#### Scenario: Supervisor command is refused

- **WHEN** `sebas run` is invoked
- **THEN** the process exits non-zero, prints the notice, and starts no service

#### Scenario: Retained subcommands still work

- **WHEN** `sebas agent-kinds list` is invoked
- **THEN** it reports the agent catalog exactly as before this change

#### Scenario: Retired subcommand is unknown

- **WHEN** a subcommand whose surface left the product with the v1 kernel is invoked
- **THEN** the CLI reports an unknown subcommand and exits non-zero; no
  process starts and no pointer notice is printed for it

### Requirement: Retired configuration is tolerated

A `config.toml` that still contains sections or keys of moved-out capabilities SHALL load without error. This covers `[router]`, `[watchdog]` and its sub-tables, `[feishu]`, `[service.router]`, the channel-path and secret-file keys of `[service.core]`, node-link settings, and the login-related keys of `[service.webui]`. The process SHALL log one warning that names the ignored keys, and SHALL NOT act on them. Every key of a retained section SHALL keep its meaning.

#### Scenario: Old configuration starts the workbench

- **WHEN** the operator starts with a configuration that still declares `[router]` and `[watchdog.webui]`
- **THEN** the workbench starts and the log names both keys as ignored

#### Scenario: Retained keys keep their effect

- **WHEN** the configuration sets the web UI port under `[service.webui]`
- **THEN** the workbench binds that port

### Requirement: No login in this phase

The workbench SHALL NOT require authentication: there is no login page, no first-run account setup, and no role check on any route or action. Requests are served without a session cookie. This posture relies on the request-source guard stated in the `webui` specification and on the operator's choice of bind address.

#### Scenario: Fresh home opens straight to the dashboard

- **WHEN** the browser opens the workbench on a fresh sebas home
- **THEN** the dashboard renders directly, with no setup or login step

#### Scenario: API calls need no cookie

- **WHEN** a client calls an `/api` route without a cookie
- **THEN** the request is served as an operator request

### Requirement: Legacy files are left alone

Files that moved-out capabilities produced and that already exist under the sebas home SHALL NOT be read, written, or deleted: the gateway usage ledger, the user store, the service-state file, the node registry, any channel secret, and any socket under `run/`. The retained databases (settings, projects, local usage) SHALL keep their location and schema, so existing providers, projects, and sessions remain available after the change.

#### Scenario: Old home is untouched

- **WHEN** the workbench starts on a sebas home left by the previous topology
- **THEN** every file listed above is byte-identical afterwards

#### Scenario: Existing data stays available

- **WHEN** the operator upgrades an existing installation
- **THEN** the providers, projects, and sessions recorded before the upgrade are listed as before

### Requirement: Start-up failure is a plain exit

When the HTTP listener cannot be bound or the sebas home cannot be initialised, the process SHALL print the cause on stderr and exit with a non-zero status. It SHALL NOT write a readiness message, a startup-error latch file, or any other state for a supervisor to consume.

#### Scenario: Port already in use

- **WHEN** the configured port is already taken
- **THEN** the process exits non-zero, stderr names the port, and no latch file is written
