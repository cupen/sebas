# single-process-workbench Specification

## Purpose
Defines the phase-one runtime shape of the agent workbench: one process started by a single command, the only clients of which are the operator's browser and the coding agents it drives. It fixes what happens to the subcommands, configuration keys, and on-disk files of the capabilities moved to a later phase, and states the access and start-up posture that replaces the removed supervisor — including the optional authentication modes and the start-up refusals they impose.

## Requirements

### Requirement: The workbench is one process

The product SHALL run as a single operating-system process, started by invoking `sebas` with no subcommand or its `run` subcommand, which is the same entry point. That process SHALL host the session core and the web UI in-process. In a normal deployment it SHALL be the only sebas process; the only child processes it starts SHALL be the coding agents driven for open sessions and tooling invoked on the operator's behalf (for example the task tracker CLI). The process SHALL NOT create or rely on any inter-process channel artifact: no unix sockets, no channel secret file, no service-state file, and no node registry file under the sebas home.

#### Scenario: One process and no channel artifacts

- **WHEN** the operator starts `sebas` with no arguments and creates one session
- **THEN** the process tree contains exactly one sebas process plus that session's agent child
- **AND** nothing is created under `run/` in the sebas home
- **AND** no channel secret, service-state file, or node registry file appears in the sebas home

#### Scenario: A turn outlives the browser tab

- **WHEN** the operator closes the browser tab while a turn is running
- **THEN** the process keeps running and the turn completes
- **AND** reopening the workbench shows the completed transcript

### Requirement: `run` starts the same single process

`sebas run` SHALL start the workbench exactly as invoking `sebas` with no subcommand does: one process, the web UI always on, and no supervisor. `run` SHALL accept the same flags as the top-level invocation — `-c`/`--config`, `--host`, `--port`, and `--allow-non-loopback-bind` — both before and after the subcommand name; a flag given after `run` SHALL win over the same flag given before it. Flags of the retired supervisor (`--router`, `--debug`, and the like) SHALL be reported as unknown arguments, exiting non-zero without starting anything.

#### Scenario: `run` with a config path starts the workbench

- **WHEN** the operator runs `sebas run -c config/config.toml`
- **THEN** the workbench process starts from that configuration file, hosting the session core and the web UI in-process

#### Scenario: Flags are accepted on either side of `run`

- **WHEN** the operator runs `sebas -c a.toml --port 9800 run -c b.toml`
- **THEN** the workbench loads `b.toml` and binds port 9800

#### Scenario: Retired supervisor flag is unknown

- **WHEN** the operator runs `sebas run --router`
- **THEN** the CLI reports an unknown argument and exits non-zero; no process starts

### Requirement: Removed subcommands are rejected with a pointer

Invoking `sebas` with a subcommand that belonged to a moved-out capability SHALL exit with a non-zero status without starting anything. The affected subcommands are those that exist today for the supervisor and control plane (`ctl`, `control`, `status`, `services`, `update`, `service`), the separate processes (`core`, `webui`, `router`, `im`), remote nodes (`node-link`), and the chat-channel tooling (`feishu`, `record`, `replay`). The process SHALL print one line naming the subcommand as unavailable in this phase and pointing at `sebas` without arguments. The retained subcommands (`run`, `fake-provider`, `agent-kinds`, `skills`, `auth`) SHALL keep working; `auth` manages the WebUI user store and starts no process. Any subcommand whose surface left the product with the v1 kernel (`drafts/sebas-agent-v1/`) SHALL be reported as an unknown subcommand, exiting non-zero without starting anything.

#### Scenario: Supervisor command is refused

- **WHEN** `sebas ctl` is invoked
- **THEN** the process exits non-zero, prints the notice, and starts no service

#### Scenario: Retained subcommands still work

- **WHEN** `sebas agent-kinds list` is invoked
- **THEN** it reports the agent catalog exactly as before this change

#### Scenario: User management subcommand works

- **WHEN** `sebas auth list` is invoked
- **THEN** it reports the user store contents and starts no service

#### Scenario: Retired subcommand is unknown

- **WHEN** a subcommand whose surface left the product with the v1 kernel is invoked
- **THEN** the CLI reports an unknown subcommand and exits non-zero; no
  process starts and no pointer notice is printed for it

### Requirement: Retired configuration is tolerated

A `config.toml` that still contains sections or keys of moved-out capabilities SHALL load without error. This covers `[router]`, `[watchdog]` and its sub-tables, `[feishu]`, `[service.router]`, the channel-path and secret-file keys of `[service.core]`, and node-link settings. The process SHALL log one warning that names the ignored keys, and SHALL NOT act on them. Every key of a retained section SHALL keep its meaning.

Two `[service.webui]` keys are not tolerated: `enabled` (removed — the WebUI always starts with the process) and an `auth` value that is not a mode string. A configuration carrying either SHALL fail to load with a non-zero exit and an error naming the key and the accepted values; the process SHALL NOT start.

#### Scenario: Old configuration starts the workbench

- **WHEN** the operator starts with a configuration that still declares `[router]` and `[watchdog.webui]`
- **THEN** the workbench starts and the log names both keys as ignored

#### Scenario: Retained keys keep their effect

- **WHEN** the configuration sets the web UI port under `[service.webui]`
- **THEN** the workbench binds that port

#### Scenario: Removed WebUI key is rejected

- **WHEN** the operator starts with a configuration that sets `enabled` under `[service.webui]`, or sets `auth` to a boolean or an unknown word
- **THEN** the process exits non-zero, the error names the key and the accepted values, and no port is bound

### Requirement: Legacy files are left alone

Files that moved-out capabilities produced and that already exist under the sebas home SHALL NOT be read, written, or deleted: the gateway usage ledger, the service-state file, the node registry, any channel secret, and any socket under `run/`. The user store (`auth.db`) is the exception: it is live data again when `auth = "rbac"`, where an existing store SHALL be read as-is (no migration, no deletion), and it stays untouched in every other mode. The retained databases (settings, projects, local usage) SHALL keep their location and schema, so existing providers, projects, and sessions remain available after the change.

#### Scenario: Old home is untouched

- **WHEN** the workbench starts on a sebas home left by the previous topology with `auth` absent
- **THEN** every file listed above, including `auth.db`, is byte-identical afterwards

#### Scenario: Existing user store stays usable

- **WHEN** the workbench starts with `auth = "rbac"` on a home that already holds an `auth.db` at user_version 1
- **THEN** the recorded users can sign in, and the file is neither migrated nor rewritten beyond what the requests change

#### Scenario: Existing data stays available

- **WHEN** the operator upgrades an existing installation
- **THEN** the providers, projects, and sessions recorded before the upgrade are listed as before

### Requirement: Start-up failure is a plain exit

When the HTTP listener cannot be bound or the sebas home cannot be initialised, the process SHALL print the cause on stderr and exit with a non-zero status. It SHALL NOT write a readiness message, a startup-error latch file, or any other state for a supervisor to consume.

#### Scenario: Port already in use

- **WHEN** the configured port is already taken
- **THEN** the process exits non-zero, stderr names the port, and no latch file is written

### Requirement: Login is optional and selected by the auth mode

The workbench SHALL serve requests without authentication when `[service.webui] auth` is absent or empty: no login page, no session cookie, and no role check. When `auth` names a mode (`rbac` or `token`), the workbench SHALL require authentication as that mode defines; the mode semantics are stated in the `webui` and `webui-user-management` specifications. Static assets and `GET /health` SHALL stay reachable in every mode.

#### Scenario: No auth configured opens straight to the dashboard

- **WHEN** the browser opens the workbench on a fresh sebas home with `auth` absent
- **THEN** the dashboard renders directly, with no setup or login step

#### Scenario: API calls need no cookie without auth

- **WHEN** `auth` is absent and a client calls an `/api` route without a cookie
- **THEN** the request is served as an operator request

#### Scenario: Configured mode gates the API

- **WHEN** `auth` names a mode and a client calls a protected `/api` route without valid credentials
- **THEN** the request is refused with 401 and no state changes

### Requirement: A configured auth mode that cannot be satisfied stops start-up

When a configured mode cannot be satisfied, the process SHALL print the cause on stderr and exit non-zero without binding a port: `auth = "rbac"` with a zero-user store, and `auth = "token"` without a token in the environment.

#### Scenario: Configured rbac with no users refuses to start

- **WHEN** `auth = "rbac"` and the user store holds zero users
- **THEN** the process exits non-zero and stderr names both bootstrap paths (`sebas auth add`, `SEBAS_WEBUI_USER` / `SEBAS_WEBUI_PASSWORD`)

#### Scenario: Configured token without a token refuses to start

- **WHEN** `auth = "token"` and `SEBAS_WEBUI_TOKEN` is unset or empty
- **THEN** the process exits non-zero and stderr names the variable
