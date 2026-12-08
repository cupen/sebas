## MODIFIED Requirements

### Requirement: Removed subcommands are rejected with a pointer

Invoking `sebas` with a subcommand that belonged to a moved-out capability SHALL exit with a non-zero status without starting anything. The affected subcommands are those that exist today for the supervisor and control plane (`run`, `ctl`, `control`, `status`, `services`, `update`, `service`), the separate processes (`core`, `webui`, `router`, `im`), remote nodes (`node-link`), and the chat-channel tooling (`feishu`, `record`, `replay`). The process SHALL print one line naming the subcommand as unavailable in this phase and pointing at `sebas` without arguments. The retained subcommands (`fake-provider`, `agent-kinds`, `skills`, `auth`) SHALL keep working; `auth` manages the WebUI user store and starts no process. Any subcommand whose surface left the product with the v1 kernel (`drafts/sebas-agent-v1/`) SHALL be reported as an unknown subcommand, exiting non-zero without starting anything.

#### Scenario: Supervisor command is refused

- **WHEN** `sebas run` is invoked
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

## REMOVED Requirements

### Requirement: No login in this phase

**Reason**: 登录面已由本 change 恢复为按模式可选——`[service.webui] auth` 未配置时行为与本要求一致（无登录页、无首启设置、无角色检查、无 cookie），但配置了 `rbac` 或 `token` 时本要求会与之矛盾。

**Migration**: 由下方 ADDED 的「Login is optional and selected by the auth mode」接替；模式语义分别在 `webui` 与 `webui-user-management` 声明。

## ADDED Requirements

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
