# Spec Delta

## ADDED Requirements

### Requirement: The shell client is a short-lived client process

`sebas shell` SHALL be a short-lived client process: it SHALL talk to an already-running workbench over HTTP, exit when its verb completes, and start or supervise nothing. It SHALL NOT make the workbench a multi-process product, and it SHALL NOT create any inter-process channel artifact or any file under the sebas home.

#### Scenario: A shell call does not change the process topology

- **WHEN** the operator runs a `sebas shell` verb against a running workbench
- **THEN** the process tree holds the one workbench process plus the transient client, which exits when the verb completes

#### Scenario: A shell call leaves no artifacts

- **WHEN** a `sebas shell` verb completes
- **THEN** nothing is created under `run/` or anywhere else in the sebas home, and no socket, secret file or state file appears

## MODIFIED Requirements

### Requirement: Removed subcommands are rejected with a pointer

Invoking `sebas` with a subcommand that belonged to a moved-out capability SHALL exit with a non-zero status without starting anything. The affected subcommands are those that exist today for the supervisor and control plane (`run`, `ctl`, `control`, `status`, `services`, `update`, `service`), the separate processes (`core`, `webui`, `router`, `im`), remote nodes (`node-link`), and the chat-channel tooling (`feishu`, `record`, `replay`). The process SHALL print one line naming the subcommand as unavailable in this phase and pointing at `sebas` without arguments. The retained subcommands (`shell`, `fake-provider`, `agent-kinds`, `skills`, `auth`) SHALL keep working; `auth` manages the WebUI user store and starts no process; `shell` drives a running workbench over HTTP and starts no process. Any subcommand whose surface left the product with the v1 kernel (`drafts/sebas-agent-v1/`) SHALL be reported as an unknown subcommand, exiting non-zero without starting anything.

#### Scenario: Supervisor command is refused

- **WHEN** `sebas run` is invoked
- **THEN** the process exits non-zero, prints the notice, and starts no service

#### Scenario: Retained subcommands still work

- **WHEN** `sebas agent-kinds list` is invoked
- **THEN** it reports the agent catalog exactly as before this change

#### Scenario: User management subcommand works

- **WHEN** `sebas auth list` is invoked
- **THEN** it reports the user store contents and starts no service

#### Scenario: Shell subcommand starts no service

- **WHEN** `sebas shell sessions list` is invoked
- **THEN** it lists the sessions of a running workbench over HTTP and starts
  no service

#### Scenario: Retired subcommand is unknown

- **WHEN** a subcommand whose surface left the product with the v1 kernel is invoked
- **THEN** the CLI reports an unknown subcommand and exits non-zero; no
  process starts and no pointer notice is printed for it

