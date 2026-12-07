## MODIFIED Requirements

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
