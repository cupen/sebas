## REMOVED Requirements

### Requirement: Inherited provider env posture is reported at startup

**Reason**: 该要求的主体是 Claude 子进程：被检变量集（`ANTHROPIC_*`）与「cover 语义是否覆盖」的判定都只在 Claude spawn 路径上成立，而该路径连同检测实现已在本 change 整体消失——posture 检测（`PROVIDER_ENV_POSTURE_VARS` / `inherited_provider_env_posture` / `warn_inherited_provider_env`）原住 `src/spawn_env.rs`，随 `sebas-acp/src/claude/` 整包停放进 `drafts/claude-bridge/` 而被整文件删除（其唯一调用点原在 `src/run.rs:226`）。现行产品不再 spawn 任何 Claude 子进程：驱动装配对任何 agent 一律返回通用 ACP 驱动（`src/agent_store.rs:156-158`），spawn 与 resume 交给驱动的 `extra_env` 恒为空（`src/session_boot.rs:52`、`src/session_boot.rs:136`），没有任何 `ANTHROPIC_*` 注入面；`src/run.rs:52-90` 的 `log_env_posture_warnings`（调用点 `src/run.rs:122`）只报告退休变量与 `SEBAS_HOME` / `SEBAS_STATE_DIR` 别名冲突，与 provider env posture 无关。`claude-env-cover` 整能力已退役进 `openspec/drafts/specs/`，「covering 模式全覆盖则静默」也失去了被检对象——要求的两条 scenario 都没有剩余主体。

**Migration**: 无需迁移：检测随 `src/spawn_env.rs` 与 `claude-env-cover` 一并退役，现行启动日志不再有 provider env posture 告警。若日后从 `drafts/claude-bridge/` 恢复 Claude 桥，连同 cover 语义一起把该要求与检测挪回。

## MODIFIED Requirements

### Requirement: Subcommand tree

The CLI SHALL provide exactly the subcommands `fake-provider` (本地 Anthropic 线协议假上游，测试与演示用，见 `fake-provider-upstream` 能力), `agent-kinds`, and `skills` (skill 仓管理: list/add/remove/sync). Invoking `sebas` with no subcommand SHALL start the workbench — the single process defined by the `single-process-workbench` capability — instead of printing a usage error. The names of the moved-out capabilities — the supervisor and control plane, the separate processes, remote nodes, user management, and the chat-channel tooling — SHALL be refused as hidden stubs: the process SHALL exit non-zero without starting anything and print one line naming the subcommand as unavailable in this phase and pointing at `sebas` without arguments, as specified by `single-process-workbench`. Any other name the tree does not declare — including the retired `agent-bench`, whose bench surface left the product with the v1 kernel (`drafts/sebas-agent-v1/`) — SHALL be reported as an unknown subcommand and exit non-zero without starting anything. A runtime crash after the workbench has started SHALL keep the existing exit-code semantics (typically 1), distinct from the plain non-zero start-up failure.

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

#### Scenario: retired agent-bench is an unknown subcommand

- **WHEN** the user runs `sebas agent-bench --smoke`
- **THEN** the CLI reports an unknown subcommand and exits non-zero without
  starting anything; the bench surface left the product with the v1 kernel
