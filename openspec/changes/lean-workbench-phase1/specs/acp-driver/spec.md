## MODIFIED Requirements

### Requirement: Provider-driven environment injection

The system SHALL merge `extra_env` (e.g. `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN`, `OPENAI_BASE_URL`, `OPENAI_API_KEY`, and the model cover set from `claude-env-cover`) into the child process environment at spawn. Entries the resolution marks as cover variables SHALL override any OS-inherited value; all other entries SHALL merge on top of the OS environment. The same injection SHALL apply to both fresh spawns and resumes.

#### Scenario: Direct mode injects Anthropic env

- **WHEN** provider mode resolves to Direct with an Anthropic-protocol provider
- **THEN** the spawn passes `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` via `extra_env`
- **AND** the child uses those values instead of any OS-level values

#### Scenario: Cover variables override inherited values

- **WHEN** the OS environment carries `ANTHROPIC_MODEL=some-other-model` and the resolved cover set derives the provider's strongest model
- **THEN** the child sees the derived value, not the inherited one

#### Scenario: Resume applies the same injection

- **WHEN** a Claude child is resumed with the same provider resolution as its original spawn
- **THEN** the child env carries the same `extra_env`, including the cover variables

### Requirement: Streaming event pump

The system SHALL stream agent events to the session backend as they occur, without waiting for turn completion. The driver SHALL translate SDK messages into the stable `AcpEvent` vocabulary and SHALL track tool `tool_use_id → tool_name` so `tool_result` frames can be surfaced with the correct tool name.

#### Scenario: Events stream during a turn

- **WHEN** the agent is mid-turn producing thinking, text, or tool calls
- **THEN** each increment is emitted as an `AcpEvent` on the session's event channel as it arrives

#### Scenario: Tool results carry the tool name

- **WHEN** a `User(tool_result)` frame arrives carrying only a `tool_use_id`
- **THEN** the driver looks up the previously recorded tool name for that id
- **AND** emits the corresponding `ToolEnd`-style event with the tool name populated

### Requirement: Cancel via interrupt and respawn-with-resume

The system SHALL implement turn cancellation as `interrupt()` followed by a transparent respawn of the child with `resume = session_id`, because the Claude CLI is unusable after an interrupt.

#### Scenario: /cancel heals the session

- **WHEN** a `Cancel` command is issued mid-turn
- **THEN** the current child is interrupted
- **AND** a new child is spawned with `resume` set to the same session id
- **AND** the session routing id is unchanged from the workbench's perspective
- **AND** subsequent prompts continue the same conversation

### Requirement: Single terminal event guarantee

The system SHALL emit exactly one terminal `AcpEvent::Error{terminal: true}` when a session dies without an explicit `kill`, regardless of the cause (crash, EOF, driver hang kill, connect failure).

#### Scenario: Child exit surfaces one terminal event

- **WHEN** the driver loop exits without an explicit `kill` and without a prior terminal event
- **THEN** exactly one `Error{terminal: true}` event is emitted
- **AND** the session entry is removed from the manager's table

#### Scenario: Explicit kill does not emit terminal event

- **WHEN** `kill(session_id)` is invoked
- **THEN** the cancel sender fires
- **AND** the driver loop exits
- **AND** no synthetic terminal error is emitted

### Requirement: Claude 会话的启动权限模式

claude driver SHALL 支持在 spawn 时应用会话请求的权限模式：请求的 mode 按约定映射（`ask` → 不传 `--permission-mode`（CLI 默认逐次询问）、`edit` → `acceptEdits`、`allow`/`auto` → `bypassPermissions`），作为子进程参数下发。请求为缺省（不携带 mode）时行为与今日一致（不传该参数）。映射失败或 agent 不接受 SHALL NOT 使会话失败。

#### Scenario: spawn argv 携带映射后的权限模式

- **WHEN** 以 mode=edit 创建本机 claude 会话
- **THEN** 子进程 argv 含 `--permission-mode acceptEdits`，并以该模式执行首回合

#### Scenario: 缺省 mode 不改变 spawn 行为

- **WHEN** 创建会话未携带 mode
- **THEN** 子进程 argv 不含 `--permission-mode`，权限行为与既有会话一致

### Requirement: 存活探针不得覆盖会话权限模式

claude driver 的存活探针周期性下发 `set_permission_mode` 作为无副作用 liveness 探针；该探针 SHALL 发送会话当前配置的 mode（或会话未配置 mode 时的 Default），SHALL NOT 把操作者设置的权限模式覆盖回默认。

#### Scenario: 探针后 mode 保持

- **WHEN** 会话以 allow 运行且存活探针持续周期下发
- **THEN** 会话权限模式保持 allow，探针仍能按既有节奏判活
