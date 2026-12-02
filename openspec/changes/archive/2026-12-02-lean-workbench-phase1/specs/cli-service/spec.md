## MODIFIED Requirements

### Requirement: Subcommand tree

The CLI SHALL provide exactly the subcommands `fake-provider` (本地 Anthropic 线协议假上游，测试与演示用，见 `fake-provider-upstream` 能力), `agent-kinds`, `agent-bench`, and `skills` (skill 仓管理: list/add/remove/sync). Invoking `sebas` with no subcommand SHALL start the workbench — the single process defined by the `single-process-workbench` capability — instead of printing a usage error. Any other subcommand name, including the names of the supervisor and control plane, the separate processes, remote nodes, user management, and the chat-channel tooling, SHALL be refused: the process SHALL exit non-zero without starting anything and print one line naming the subcommand as unavailable in this phase and pointing at `sebas` without arguments, as specified by `single-process-workbench`. A runtime crash after the workbench has started SHALL keep the existing exit-code semantics (typically 1), distinct from the plain non-zero start-up failure.

#### Scenario: bare invocation starts the workbench

- **WHEN** the operator runs `sebas` with no arguments
- **THEN** the workbench process starts, hosting the session core and the web UI in-process

#### Scenario: bare invocation rejected

- **WHEN** the user runs `sebas` with no arguments
- **THEN** the former usage-error behavior is reversed: the workbench starts;
  no usage error is printed and no separate service is spawned

#### Scenario: core startup failure exits 75

- **WHEN** `sebas core --config bad.toml` is invoked
- **THEN** the retired subcommand is refused with the pointer notice and exits
  non-zero without starting anything; there is no EX_TEMPFAIL (75) convention —
  the single process exits plainly non-zero on a start-up failure

#### Scenario: webui startup failure exits 75

- **WHEN** `sebas webui --config <path>` is invoked, or the workbench process
  itself cannot bind its configured address
- **THEN** the retired subcommand is refused with the pointer notice; a bind
  failure of the one process prints the cause on stderr and exits plainly
  non-zero — no 75 code and no startup-error file

#### Scenario: startup failure summary line

- **WHEN** the workbench process fails during start-up
- **THEN** the cause is printed on stderr; there is no `startup-failure:`
  summary line, and `SEBAS_STARTUP_ERROR_FILE` is neither read nor written

#### Scenario: status alias

- **WHEN** the user runs `sebas status`
- **THEN** the removed control-plane shorthand is refused with the pointer
  notice and exits non-zero without contacting anything

#### Scenario: removed subcommand refused with a pointer

- **WHEN** `sebas run` or `sebas router` is invoked
- **THEN** the process exits non-zero, prints one line naming the subcommand as unavailable and pointing at `sebas` without arguments, and starts nothing

#### Scenario: pre-rename subcommand aliases rejected

- **WHEN** the user runs `sebas gateway ...` or `sebas watchdog ...`
- **THEN** the CLI reports an unknown subcommand and exits nonzero without
  starting any service

#### Scenario: retired webui-passwd rejected

- **WHEN** the user runs `sebas webui-passwd ...`
- **THEN** the CLI refuses it as an unavailable subcommand (non-zero, pointer
  notice); account management does not exist in this phase

#### Scenario: fake-provider 启动假上游

- **WHEN** the user runs `sebas fake-provider --listen 127.0.0.1:0`
- **THEN** the CLI 在 127.0.0.1 上以系统分配端口启动 fake 上游并输出实际绑定地址，Anthropic `/v1/messages` 可被拨号应答

#### Scenario: runtime crash uses existing exit codes

- **WHEN** the workbench process has finished starting and then exits via panic
- **THEN** the process exit code follows the existing semantics (typically 1), distinct from a start-up failure

### Requirement: Config discovery

Every subcommand SHALL take an explicit `--config`/`-c` path defaulting to
`<SEBAS_HOME>/config.toml` (the configuration file inside the sebas home);
there is no multi-path search and no `SEBAS_CONFIG` environment override. An
explicit `--config`/`-c` flag SHALL always win over the default, and a path
that is unreadable or absent keeps the existing env-only bootstrap behavior.

#### Scenario: default path

- **WHEN** `sebas` is invoked with no subcommand and no `-c` while
  `SEBAS_HOME` is unset
- **THEN** the configuration file resolves to `<home>/.sebas/config.toml`
  and is loaded when present

#### Scenario: explicit flag wins

- **WHEN** `-c ./config.toml` is passed while `SEBAS_HOME` points elsewhere
- **THEN** the working-directory file is loaded
- **AND** no configuration is read from the sebas home

### Requirement: Env-only bootstrap for core

When the workbench's config file is unreadable or absent, invoking `sebas`
with no subcommand SHALL fabricate a minimal configuration from the
environment variables it still honors instead of failing — enabling
container/env-driven deployments with no config file.

#### Scenario: no config file

- **WHEN** `sebas --config ./missing.toml` runs with the honored
  environment variables set
- **THEN** the workbench starts using the env-provided values

### Requirement: Config precedence and environment variables

Configuration precedence SHALL be: environment overrides over TOML over
built-in defaults. The env override set comprises `SEBAS_LOG_LEVEL` (empty
values ignored so a blank variable never blanks a configured value) and
`RUST_LOG`, which drives tracing for the workbench process (which filters on
`[log] level`); `SEBAS_HOME` sets the sebas home per its own requirement.
Variables of moved-out capabilities — the Feishu credential variables, the
control socket and control secret variables, the watchdog supervision mark
(`SEBAS_IPC`), and the agent router URL/auth variables — SHALL NOT be
honored: startup SHALL log one warning naming them as ignored, and they
SHALL have no effect. The retired state-file and provider-overlay variables
SHALL NOT be honored either: they are no longer part of the override set,
and setting them SHALL have no effect on where state is read or written.

#### Scenario: env satisfies the log level

- **WHEN** the TOML omits the log level but `SEBAS_LOG_LEVEL` is set
- **THEN** the log level comes from the environment

#### Scenario: env satisfies required field

- **WHEN** the TOML omits `feishu.app_secret` and `SEBAS_FEISHU_APP_SECRET`
  is set
- **THEN** no credential is required: the Feishu section is retired, the
  variable is ignored with a warning, and the workbench starts

#### Scenario: empty env ignored

- **WHEN** `SEBAS_LOG_LEVEL=""` is exported and the TOML sets a log level
- **THEN** the TOML value is kept

#### Scenario: removed-capability variables are warned and ignored

- **WHEN** `SEBAS_AGENT_ROUTER_URL` or `SEBAS_CONTROL_SOCKET` is exported
- **THEN** startup warns that the variable is ignored
- **AND** the variable has no effect on the workbench process

#### Scenario: pre-rename env names are not honored

- **WHEN** only `SEBAS_GATEWAY_PROVIDER_OVERLAY` is set
- **THEN** no router exists to read a provider overlay; the variable is ignored
  with the removed-capability warning and changes nothing

#### Scenario: retired state-file variables are not honored

- **WHEN** the retired state-file or provider-overlay variable is exported
  alongside a configured state database
- **THEN** the configured state database is used
- **AND** the retired variable changes neither the read nor the write path

### Requirement: Sebas home derives every file location

The system SHALL resolve every sebas-owned file location — the layered state
databases (settings, projects, and the local usage ledger), the archive
registry, the project registry, the configuration file default, and the
media download cache — from a single sebas home directory. `SEBAS_HOME`
SHALL be the one environment variable that sets it, and it SHALL otherwise
default to `~/.sebas`. Derived paths SHALL be fixed names inside it:
databases and registry files flat in the home root, and the media cache
under `cache/downloads/`. The legacy alias `SEBAS_STATE_DIR` SHALL still be
honored when `SEBAS_HOME` is unset, with a startup warning announcing the
rename; when both are set `SEBAS_HOME` SHALL win. A per-file environment
variable or configuration key SHALL remain honored as an explicit override
of that one location, taking precedence over the derived path. No
sebas-owned location SHALL default outside the sebas home. The retired
single-database variable SHALL NOT be honored, so that a leftover value
cannot silently point state at a file the system no longer uses.

#### Scenario: one variable relocates every state file

- **WHEN** only `SEBAS_HOME` is set
- **THEN** every sebas-owned file — databases, registries, configuration
  default, caches — resolves inside that directory
- **AND** no sebas-owned file is created or read outside it

#### Scenario: a per-file override wins over the derived path

- **WHEN** `SEBAS_HOME` and one per-file variable are both set
- **THEN** that one file resolves to the per-file value
- **AND** every other file still resolves inside the sebas home

#### Scenario: defaults all live under the default state directory

- **WHEN** neither `SEBAS_HOME` nor any per-file variable is set
- **THEN** every sebas-owned path resolves inside the default sebas home
  `~/.sebas`
- **AND** no default points somewhere else, so there is exactly one rule
  rather than a table of exceptions

#### Scenario: no state write escapes the derived directory

- **WHEN** the sebas home is set and the process runs its normal lifecycle
  including first start, mutations, and shutdown
- **THEN** every sebas-owned file that is created or modified lies inside it
- **AND** a file outside it is a defect, reported by the mechanical check

#### Scenario: every derived location stays pinnable

- **WHEN** the sebas home is set and a per-file-overridable location (for
  example the media cache) is written
- **THEN** it is written inside the sebas home
- **AND** it can be relocated without editing any configuration file

#### Scenario: a file with no previous override becomes pinnable

- **WHEN** the sebas home is set and a retained location (a database, the
  configuration default, the media cache) is written
- **THEN** it is written inside the sebas home and can be relocated without
  editing any configuration file; locations of moved-out capabilities (the
  service-override file, the node-link registry, sockets, node and upgrade
  state) no longer exist, and any leftover file is left untouched

#### Scenario: the retired database variable has no effect

- **WHEN** the retired single-database variable is exported while the sebas
  home is configured
- **THEN** no database is opened at the retired variable's path
- **AND** the layered databases resolve from the sebas home as normal

#### Scenario: the legacy alias still works but warns

- **WHEN** only `SEBAS_STATE_DIR` is set and the system starts
- **THEN** every file location resolves inside that directory exactly as if
  it were `SEBAS_HOME`
- **AND** the startup log carries a warning naming `SEBAS_HOME` as the
  canonical variable

#### Scenario: both variables set — home wins

- **WHEN** `SEBAS_HOME` and `SEBAS_STATE_DIR` are both set to different
  directories
- **THEN** every file location resolves inside `SEBAS_HOME`
- **AND** the startup log warns about the conflict

#### Scenario: a socket leaves XDG_RUNTIME_DIR

- **WHEN** `XDG_RUNTIME_DIR` is set or unset and the workbench starts with no
  explicit override
- **THEN** no channel or control socket is created at all, and no path under
  `XDG_RUNTIME_DIR` or a per-uid temporary directory is consulted

## REMOVED Requirements

### Requirement: Service unit generation

**Reason**: the systemd service unit, the watchdog supervisor, and
self-upgrade moved to a later phase; the workbench is started directly as
one process.
**Migration**: start `sebas` (no subcommand) directly, under whatever
process supervision the operator prefers.

### Requirement: Service install validation and exit codes

**Reason**: the service installer is withdrawn together with the systemd
unit it produced; its distinct exit-code ladder existed only for that
installer.
**Migration**: none — the installer no longer exists.

### Requirement: Service start and uninstall

**Reason**: enabling, restarting, and uninstalling the systemd unit
supervised a process shape that moved to a later phase.
**Migration**: none — start and stop the workbench process directly.

### Requirement: Control client

**Reason**: the control RPC plane and the watchdog it talked to moved to a
later phase.
**Migration**: operate the workbench through its web UI; start and stop the
process directly.

### Requirement: Router runs standalone-only

**Reason**: the router process and the Router provider mode are removed;
the model gateway moved to a later phase, so there is no standalone router
entrypoint to shape.
**Migration**: point agent children directly at a provider (Direct mode) or
run without provider env (Off mode); the `test/<scenario>` debug models are
served by `sebas fake-provider`.
