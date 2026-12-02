## MODIFIED Requirements

### Requirement: Model flag parity with cover env

When the same resolution path would pass a model id as the `--model` CLI
argument (Direct/Off-with-default per provider-management precedence), the
`ANTHROPIC_MODEL` cover value SHALL be the provider's strongest model id —
the same id the store's default-model accessor returns — so the env and flag
agree when both are emitted.

#### Scenario: Cover env and --model flag agree

- **WHEN** Direct resolution yields `--model deepseek-v4-pro[1m]`
- **THEN** `ANTHROPIC_MODEL` in the child env is also `deepseek-v4-pro[1m]`

### Requirement: Transparency across provider modes

The cover derivation SHALL apply in Direct and Off-with-default modes, which
explicitly select a provider. Only those two modes exist: a gateway mode is
not part of this phase, so there is no spawn shape whose model pinning would
contradict routing. An Off-mode spawn with no default selection SHALL leave
the child's own model discovery untouched.

#### Scenario: Router-mode spawn carries no cover

- **WHEN** a configuration or provider store still names the retired `router`
  mode
- **THEN** the value is refused at parse time (see `provider-management`), no
  child is spawned through a gateway, and therefore no cover variable is
  injected in that shape

#### Scenario: Bare Off leaves discovery alone

- **WHEN** provider mode is `off`, no default selection exists, and a Claude child is spawned
- **THEN** no cover variable is injected
