## REMOVED Requirements

### Requirement: Off mode resolution

**Reason**: 该要求钉的是 spawn 期把 provider 模式翻译成 ACP 子进程 env / argv 的行为（端点 env、`--model` 旗标、`claude-env-cover` 的模型 cover 集），产品里已无任何实施主体：spawn 与 resume 一律传空 env、原样 argv（`src/session_boot.rs:52`、`src/session_boot.rs:136` 的 `let (extra_env, full_command) = (Vec::new(), command);`），`--model` 不再由任何代码追加（`src/dispatch.rs:137`、`src/dispatch.rs:210` 把 `agent.command()` 原样交给会话引导），cover 集随 `claude-env-cover` 整能力退役、`src/spawn_env.rs` 整文件删除。provider 模式本身仍作为休眠词表在状态库里往返（`crates/sebas-domain/src/provider.rs:20-29`；读写只有 `src/sebas_state/repo.rs:319-323`、`crates/sebas-dispatch/src/provider_state.rs:34-49`、`crates/sebas-dispatch/src/state_store.rs:597-601` 的合并保留与 `crates/sebas-dispatch/src/state_store.rs:1144-1165` 的 `repair_mode`），没有任何写面或 spawn 期消费者。两条 scenario 中「implicit direct」断言的 `--model` 与 cover env 行为已不存在，「bare off mode」也失去对比对象。

**Migration**: 由新要求「Provider mode does not shape the ACP child spawn」接替现行行为。默认选择（`default_selection`）仍生效，但只经内置 `sebas` 内核的进程内解析消费（`src/provider_resolution.rs:99-116`；凭据只走内存 `ResolvedProvider::llm_client`，`src/provider_resolution.rs:53-58`）。spawn 期的 env / argv 翻译随 `src/spawn_env.rs` 与 `claude-env-cover` 一并退役；若日后从 `drafts/claude-bridge/` 恢复 Claude 桥或新增为 ACP 子进程注入 env 的生产者，再把该要求与 cover 语义一并挪回。

### Requirement: Mode switching

**Reason**: 该要求钉的是「provider 管理模式在管理面上写回 store 并就地刷新」。产品里已无写面：webui 的 HTTP 路由没有任何写 provider 模式的端点（`GET /api/provider-defaults` 只读，`crates/sebas-webui/src/server.rs:211-213`；`/api/sessions/{key}/mode` 是会话模式，不是 provider 模式）。唯一写入口 `provider_card.rs`（`crates/sebas-dispatch/src/engine/provider_card.rs:150` 的 `handle_mode`）只挂在 channel inbound 事件上，而本阶段通道只剩会话键——`WebAdapter` 不启传输、不渲染卡片（`crates/sebas-webui/src/web_adapter.rs:32-51`），`ChannelEvent` 的生产者只存在于测试，没有任何入站事件源把点击送到它。mode 因此只是状态库里的休眠值（`crates/sebas-domain/src/provider.rs:20-29` 的 `ProviderMode`；`src/sebas_state/repo.rs:319-323` 落库；`crates/sebas-dispatch/src/provider_state.rs:43-48` 的 `apply_to`；`crates/sebas-dispatch/src/state_store.rs:597-600` 在 admin 保存时原样保留；`crates/sebas-dispatch/src/state_store.rs:1144-1165` 的 `repair_mode` 自愈），没有 spawn 期消费者。三条 scenario（direct auto-fill、router mode write、pre-rename state value rejected）都以管理面写者为前提。

**Migration**: 无需迁移——spawn 期不再消费 provider 模式（见下方 ADDED「Provider mode does not shape the ACP child spawn」）。持久化层的词表校验仍在：`ProviderMode` 只接受 `off` / `direct`，`gateway` / `router` 旧值在反序列化期失败（`crates/sebas-domain/src/provider.rs:20-29`）。若日后恢复 provider 管理模式面，再把「写回并就地刷新」与「切 Direct 自动填首个 provider」一并立回。

### Requirement: Direct mode env translation

**Reason**: 该要求把 Direct 模式翻译成注入 ACP 子进程的 `ANTHROPIC_BASE_URL` / `ANTHROPIC_AUTH_TOKEN` / `OPENAI_*` env。产品里已无生产者：spawn 与 resume 一律传空 `extra_env`（`src/session_boot.rs:52`、`src/session_boot.rs:136` 的 `let (extra_env, full_command) = (Vec::new(), command);`），`src/spawn_env.rs` 整文件已随 claude 桥停放删除（commit `0780cd77`），`SEBAS_PROVIDER_ERROR` 在 `src/` + `crates/` 零命中。四条 scenario（anthropic env translation、openai env uses chat slot、unknown provider falls back、missing api key env aborts）都以 env 注入为前提。

**Migration**: 无需迁移——provider 凭据只在进程内交给内置 `sebas` 内核（`src/provider_resolution.rs:51-58` 的 `ResolvedProvider::llm_client`），不进任何子进程 argv 或 env。若日后出现为 ACP 子进程注入 env 的生产者，再立一条通用要求。

### Requirement: Model flag precedence

**Reason**: 该要求钉的是 spawn 期给 ACP 子进程追加 `--model` 旗标与 `ANTHROPIC_MODEL` 模型 cover 的优先级链。产品里不再有任何代码追加 `--model`：`src/dispatch.rs:137` 与 `src/dispatch.rs:210` 把 `agent.command()` 原样交给会话引导，`src/session_boot.rs:52`、`src/session_boot.rs:136` 不再改写 argv；模型 cover 随 `claude-env-cover` 整能力退役。四条 scenario（default selection wins、overlay default model fallback、router never pins model、no resolvable model）都以 spawn 期写 `--model` / cover env 为前提。

**Migration**: 无需迁移——模型选择只经内置 `sebas` 内核的进程内解析（`src/provider_resolution.rs:99-116` 的 `resolve_from_registry` 从 default selection 得出 `default_model`，凭据走内存）；ACP 子进程自管模型选择（`session/set_config_option`，见 acp-driver 的「ACP model switch command」）。

### Requirement: Provider error abort

**Reason**: 该要求靠 `SEBAS_PROVIDER_ERROR` env 让 spawn wrapper 在启动 ACP 二进制前打印原因并退出 1。该变量在 `src/` + `crates/` 零命中；`src/spawn_env.rs` 已随 claude 桥停放整体删除（commit `0780cd77`），provider 解析失败不再有「写 env 让另一个进程退出」的通道。唯一 scenario（error aborts spawn）以该 env 与 wrapper 为前提。

**Migration**: 无需迁移——provider 解析失败只经内置 `sebas` 内核的可用性报告呈现（`src/provider_resolution.rs` 的 `ProviderResolutionError` 与 `SEBAS_NO_PROVIDER_CAUSE`），不再有子进程 wrapper。

### Requirement: Provider and alias mutations are role-gated

**Reason**: 该要求以登录主体与四档角色（root / admin / member / viewer）为前提，要求 provider 变更面挂 `settings.manage` 权限并对 member / viewer 返回授权错误。产品里已无实施主体：单进程工作台没有登录面、用户库与角色（主 `webui` spec 的 mutation posture 明示「no control plane, login, or role check exists in this phase」，`openspec/specs/webui/spec.md:127-128`），`settings.manage` 在 `src/` 与 `crates/` 零命中；provider 写面实际由 loopback-origin 守卫与 core 的 typed 校验覆盖。三条 scenario（member 被拒、admin 全权、viewer 只读）都以「已登录角色」为前提。

**Migration**: 无需迁移——本阶段 provider 写面的现行约束由 `webui` 的 mutation posture（POST-only + 非 loopback origin 403）与 core 的 typed 校验承担。该要求随多用户登录 / RBAC 一并保存在二期草稿 `openspec/drafts/specs/webui-user-management/spec.md`（其 RBAC 表已把 `settings.manage` 挂在 root / admin），恢复登录面时从草稿挪回本能力。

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
