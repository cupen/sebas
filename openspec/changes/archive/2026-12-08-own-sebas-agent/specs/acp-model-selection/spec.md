## REMOVED Requirements

### Requirement: Session model list is exposed

**Reason**: Claude 桥退役后，内置别名表与 `[acp.claude] models` 覆盖都不再有主体；通用 ACP 驱动只从 `session/new` / `session/load` 的 `configOptions` 取模型面（`sebas-acp/src/acp_driver/mod.rs:469-514`），两条 Claude 专属 scenario 无法成立，按工具规则删 scenario 必须退役旧标题。

**Migration**: 由新要求「Session model list comes from the agent's config options」整体接替；无模型选项即无下拉、只读 chip、创建期目录独立等语义原样保留。

### Requirement: Model change via session/set_config_option

**Reason**: Claude 控制协议 `set_model` 与「乐观反映、被下一帧模型名覆盖」随 Claude 桥退役，`Claude switch applies from the next turn` scenario 失去主体。

**Migration**: 由新要求「Model change is applied through session/set_config_option」整体接替；标准 `session/set_config_option` 契约、类型化拒绝与 composer 回滚语义不变。

## ADDED Requirements

### Requirement: Session model list comes from the agent's config options

For each ACP session, the system SHALL expose the set of selectable models reported by the agent via its `configOptions` (the `model`-category option's select values), together with the session's current model. The source for generic ACP agents SHALL be the agent's own `session/new`/`session/load` response — never a hardcoded list. When an agent exposes no model option and no model surface of its own, and no current model can be observed, the model surface SHALL be absent (no dropdown), not an error. A session whose current model is observable but that offers no switchable options SHALL present the model chip as a read-only display of the current model rather than a "no models" placeholder.

This session-scoped list SHALL be authoritative for switching within that
session. Choosing the model of a session that does not exist yet is a separate
surface — the composer's catalog selector, fed by the operator's Settings
configuration (see `agent-workbench`) — and SHALL NOT be derived from another
session's list.

#### Scenario: ConfigOptions model list feeds the dropdown

- **WHEN** an ACP agent returns a `model` config option listing selectable models
- **THEN** the session exposes those model ids plus the current value
- **AND** the webui session form renders a model dropdown populated from that list

#### Scenario: observed current model renders read-only

- **WHEN** a session reports a current model but offers no switchable options
- **THEN** the model chip displays the current model as read-only status and no model error is raised

#### Scenario: Agent without model option shows no dropdown

- **WHEN** an ACP agent returns no `model` config option and no current model is observable
- **THEN** no model dropdown is shown and no model error is raised

#### Scenario: session list and creation-time catalog are independent

- **WHEN** the operator views a session whose agent exposes no model option, while providers with model lists are configured in Settings
- **THEN** the session offers no model dropdown and no model error, and the creation-time selector still offers the configured catalog for the next session

### Requirement: Model change is applied through session/set_config_option

The system SHALL implement model switching on an ACP session by issuing the standard ACP `session/set_config_option` with `configId = "model"` and the chosen model id. A rejected or unknown model value SHALL surface an explicit error and SHALL NOT change the session's current model silently. The workbench composer's model selector SHALL be wired to this contract: picking a model from the composer MUST actually dispatch the switch (not merely update local UI state), and a rejection MUST surface the typed error to the operator with the selection rolled back to the session's effective model.

#### Scenario: Selecting a model switches the session

- **WHEN** the user picks a model from the session's list
- **THEN** the driver sends `session/set_config_option {configId:"model", value:<chosen>}`
- **AND** on success the session reports the new model

#### Scenario: Invalid model is rejected explicitly

- **WHEN** the agent rejects the model value (unknown id)
- **THEN** the caller receives an explicit error naming the model
- **AND** the session's current model is unchanged

#### Scenario: Composer picking a reject-listed model surfaces the typed rejection

- **WHEN** an ACP session's agent advertises model options where a listed model is reject-listed (fakeacp's `bad-model` with `--reject-model`), and the operator selects it in the composer
- **THEN** the switch request is dispatched and the operator sees an explicit rejection naming the model (no silent success, no normal turn under the rejected model)
- **AND** the composer's model selection falls back to the session's effective model

#### Scenario: 拒绝后回合不留挂起

- **WHEN** 一个 fakeacp 会话先成功切换到可用模型，再切换到被拒模型（类型化拒绝卡已如实上屏）
- **THEN** 该会话在拒绝回执后不再显示运行态，composer 恢复可提交
- **AND** core 日志与 turn 状态均无滞留回合，停滞 watchdog 未被触发（远早于 600 秒即收尾）

#### Scenario: 无虚假操作者中断条目

- **WHEN** 上述拒绝收尾后，操作者发送一条新消息并正常完成回合
- **THEN** 该新回合的呈现只有其真实内容，不出现「回合被停止（操作者中断了本次回复）」类条目

## MODIFIED Requirements

### Requirement: Model selection survives into the session lifecycle

A model chosen at session creation SHALL be applied to that session; a model chosen mid-session SHALL apply to subsequent turns. The model SHALL be part of the session's descriptive snapshot where the webui reads it. A runtime switch through `session/set_config_option` SHALL take effect from the moment it succeeds.

#### Scenario: Create-with-model applies at spawn

- **WHEN** a session is created with a requested model
- **THEN** the driver applies the model via `session/set_config_option` once the session is established, before or with the first prompt

#### Scenario: Mid-session switch applies to later turns

- **WHEN** the user changes the model during an active session
- **THEN** subsequent prompts run under the new model
