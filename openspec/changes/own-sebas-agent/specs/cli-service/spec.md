## REMOVED Requirements

### Requirement: Inherited provider env posture is reported at startup

**Reason**: 该要求的主体是 Claude 子进程：被检变量集（`ANTHROPIC_*`）与「cover 语义是否覆盖」的判定都只在 Claude spawn 路径上成立——`src/spawn_env.rs:474-484` 的 posture 检测硬绑 `ClaudeCodeDriver`（经 `resolve_spawn_overrides` 取 cover 覆盖面），告警文案即「将在 Claude 子进程生效」（`src/spawn_env.rs:506`），而 `src/session_boot.rs:95-97` 对非 claude driver 一律返回空 env（存活下来的通用 ACP 子进程自管 provider，不被注入任何 `ANTHROPIC_*`）。本次 change 把 `sebas-acp/src/claude/` 整包停放进 `drafts/claude-bridge/`、并把 `claude-env-cover` 整能力退役进 `openspec/drafts/specs/`，产品里不再 spawn 任何 Claude 子进程，「covering 模式全覆盖则静默」也失去了被检对象——要求的两条 scenario 都没有剩余主体。

**Migration**: 随 `src/spawn_env.rs` 的 posture 检测（`PROVIDER_ENV_POSTURE_VARS` / `inherited_provider_env_posture` / `warn_inherited_provider_env` 及其 `src/run.rs:226` 调用点）与 `claude-env-cover` 一并退役。若日后从 `drafts/claude-bridge/` 恢复 Claude 桥，连同 cover 语义一起把该要求与检测挪回。
