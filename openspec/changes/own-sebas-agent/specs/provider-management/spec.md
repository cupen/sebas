## REMOVED Requirements

### Requirement: Off mode resolution

**Reason**: 该要求钉的是 spawn 期把 provider 模式翻译成 ACP 子进程 env / argv 的行为（端点 env、`--model` 旗标、`claude-env-cover` 的模型 cover 集），产品里已无任何实施主体：spawn 与 resume 一律传空 env、原样 argv（`src/session_boot.rs:52`、`src/session_boot.rs:136` 的 `let (extra_env, full_command) = (Vec::new(), command);`），`--model` 不再由任何代码追加（`src/dispatch.rs:137`、`src/dispatch.rs:210` 把 `agent.command()` 原样交给会话引导），cover 集随 `claude-env-cover` 整能力退役、`src/spawn_env.rs` 整文件删除。provider 模式本身仍作为休眠词表在状态库里往返（`crates/sebas-domain/src/provider.rs:20-29`；读写只有 `src/sebas_state/repo.rs:319-323`、`crates/sebas-dispatch/src/provider_state.rs:34-49`、`crates/sebas-dispatch/src/state_store.rs:597-601` 的合并保留与 `crates/sebas-dispatch/src/state_store.rs:1144-1165` 的 `repair_mode`），没有任何写面或 spawn 期消费者。两条 scenario 中「implicit direct」断言的 `--model` 与 cover env 行为已不存在，「bare off mode」也失去对比对象。

**Migration**: 由新要求「Provider mode does not shape the ACP child spawn」接替现行行为。默认选择（`default_selection`）仍生效，但只经内置 `sebas` 内核的进程内解析消费（`src/provider_resolution.rs:99-116`；凭据只走内存 `ResolvedProvider::llm_client`，`src/provider_resolution.rs:53-58`）。spawn 期的 env / argv 翻译随 `src/spawn_env.rs` 与 `claude-env-cover` 一并退役；若日后从 `drafts/claude-bridge/` 恢复 Claude 桥或新增为 ACP 子进程注入 env 的生产者，再把该要求与 cover 语义一并挪回。

## ADDED Requirements

### Requirement: Provider mode does not shape the ACP child spawn

Spawning or resuming an ACP-backed session SHALL hand the child the agent's configured launch argv unchanged, and SHALL NOT inject any provider-derived environment variable into it: no provider endpoint or credential variable, no model cover variable, and no `--model` argument (the child inherits the OS environment as-is; the workbench adds nothing on top). The persisted provider mode (`off` / `direct`) and the default selection SHALL remain state-store data with no spawn-time consumer, so switching the mode or the default selection SHALL NOT change what a new or resumed ACP child receives. Provider and model selection SHALL take effect only through the built-in `sebas` agent, which resolves the selected provider in-process from the provider registry and SHALL keep the credential in memory — never in a child process's argv or environment.

#### Scenario: ACP spawn carries no provider env

- **WHEN** a session is created for an ACP agent while the provider store holds
  mode `direct` and a default selection
- **THEN** the child is launched with the configured command argv and an empty
  `extra_env` — no provider endpoint, credential, or model cover variable

#### Scenario: no model flag is appended

- **WHEN** the default selection names a provider and a model
- **THEN** no `--model` argument is added to the ACP child's argv, and no model
  cover variable is set

#### Scenario: resume applies the same empty injection

- **WHEN** an ACP session is resumed
- **THEN** the resumed child receives the same unchanged argv and the same empty
  env injection as a fresh spawn

#### Scenario: default selection stays in-process for the built-in agent

- **WHEN** a session runs on the built-in `sebas` agent with a default selection
  naming provider `alpha`
- **THEN** the kernel resolves `alpha`'s endpoint and credential from the
  provider registry in-process, and no child process receives them in argv or
  env
