## REMOVED Requirements

### Requirement: One subprocess per session

**Reason**: 该要求钉的是 claude 子进程的 argv 语义（`--session-id` 与 `--resume` 互斥、路由 id 即 claude 会话 id），随 claude 桥停放而失效。「一会话一子进程」由 `agent-driver` 的驱动契约（`spawn(config)` 产出一个会话句柄）承载，路由 id ↔ agent 真实会话 id 的映射由 `acp-session-mapping` 承载。

**Migration**: 无需迁移。通用 ACP 驱动一会话一子进程的既有行为不变；claude 的 id 语义随桥停在 `drafts/claude-bridge/`。

### Requirement: Startup handshake with timeout

**Reason**: `startup_timeout` 的强制与「超时即杀子进程」只在 claude 桥实现；通用 ACP 驱动把连接交给 SDK 的 `connect()`，该超时字段未被消费。`setting_sources` 置空同样是 claude SDK 专属选项。

**Migration**: 无需迁移。若日后要给通用 ACP 驱动加握手超时，另立一条通用要求，不必恢复 claude 措辞。

### Requirement: Resume rejection falls back to fresh session

**Reason**: 该要求以 claude 的 "No conversation found" 拒绝串为触发条件。通用 ACP 的恢复失败回退已由本能力内的「ACP session resume through session/load」与 `acp-session-mapping` 的「Missing mapping falls back honestly」覆盖。

**Migration**: 无需迁移——通用路径的等价语义仍在现行要求中。

### Requirement: Streaming event pump

**Reason**: 该要求以 claude SDK 报文与 `tool_use_id → tool_name` 关联表为对象。驱动对外事件词表的契约由 `agent-driver` 的「AgentDriver abstraction with a single ACP implementation」承载（只发中立词表、协议类型不外泄），流式呈现由 `live-turn-stream` 承载。

**Migration**: 无需迁移。通用 ACP 驱动把 `session/update` 翻译成驱动词表的既有行为不变。

### Requirement: Hang detection with escalating kill

**Reason**: 原文已自陈「kill ladder 只在 claude driver 实现，通用 ACP 子进程挂死不升级」。claude 桥停放后该要求无实施主体。

**Migration**: 挂死升级阶梯随桥停在 `drafts/claude-bridge/`。若日后要给通用 ACP 驱动加挂死检测，另立通用要求，并同时钉住原文的三条收尾语义（回合以可见失败收尾、会话与转录保留、排队提交显式释放）。

### Requirement: Claude 会话的启动权限模式

**Reason**: claude driver 的 spawn argv 权限模式映射随桥停放而失效。

**Migration**: 权限模式的产品面契约仍在 `permission-flow`（模式门控）与 `agent-workbench`（composer 模式开关的档位映射）；内置 agent 的模式映射由其策略门实现。

### Requirement: Claude 会话的运行时权限模式切换

**Reason**: 运行时 `set_permission_mode` 是 claude 控制协议专属通道，桥停放后不存在。

**Migration**: 模式切换的产品面语义仍在 `permission-flow`；通用 ACP 驱动无模式词表，按 `agent-workbench` 的 typed 提示处理。

### Requirement: 存活探针不得覆盖会话权限模式

**Reason**: 该要求的主体是 claude driver 以 `set_permission_mode` 作无副作用存活探针的实现手法，桥停放后不存在。

**Migration**: 无需迁移。通用 ACP 驱动无此探针。

### Requirement: Agent argv fidelity

**Reason**: 该要求的存在理由是 claude driver 的 flag-map 无法表达位置参数。通用 ACP 驱动的 `command` 本就是 argv 数组，配置解析对 acp 驱动不做 `args` 检查，故解析期拒绝随桥退役。

**Migration**: 无需迁移。`[acp.agents.*]` 的 `command` 数组继续接受位置参数；claude 形态的 `args` 键随桥停放。

### Requirement: Cancel via interrupt and respawn-with-resume

**Reason**: 取消语义「interrupt 后透明重spawn + resume」是 claude CLI 的专属约束（interrupt 后子进程不可用）；通用 ACP 驱动走 ACP 取消通知，不需要重spawn。条款由「Cancel via the ACP cancel notification」取代。

**Migration**: 无需迁移——通用 ACP 驱动的取消路径已按 ACP 取消通知实现；claude 的 interrupt-and-heal 随桥停在 `drafts/claude-bridge/`。

### Requirement: Provider-driven environment injection

**Reason**: 该要求的主体是 claude 子进程的 provider env 注入与 `claude-env-cover` 模型覆盖集。claude 桥停放后，spawn 覆盖解析对任何非 claude 驱动都返回空 env（通用 ACP 子进程自管凭据），通用驱动的 `extra_env` 管道因此没有生产者。

**Migration**: 无需迁移。驱动的 `extra_env` 管道保留在代码里；若日后出现为 ACP 子进程注入 env 的生产者，再立一条通用要求（须同时钉住「同名变量覆盖 OS 继承值」与「恢复时同样注入」）。

## ADDED Requirements

### Requirement: Cancel via the ACP cancel notification

The generic ACP driver SHALL implement turn cancellation by issuing the ACP cancel notification for the agent's session. Cancellation SHALL NOT require respawning the child: the routing id SHALL stay unchanged and the session SHALL remain usable for subsequent prompts.

#### Scenario: /cancel keeps the session usable

- **WHEN** a `Cancel` command is issued mid-turn
- **THEN** the driver sends the ACP cancel notification for the agent's session id
- **AND** the routing id is unchanged from the workbench's perspective
- **AND** subsequent prompts continue the same conversation

## MODIFIED Requirements

### Requirement: Single terminal event guarantee

The system SHALL emit exactly one terminal `DriverEvent::Error{terminal: true}` when a session dies without an explicit `kill`, regardless of the cause (crash, EOF, connect failure).

#### Scenario: Child exit surfaces one terminal event

- **WHEN** the driver loop exits without an explicit `kill` and without a prior terminal event
- **THEN** exactly one `Error{terminal: true}` event is emitted
- **AND** the session entry is removed from the manager's table

#### Scenario: Explicit kill does not emit terminal event

- **WHEN** `kill(session_id)` is invoked
- **THEN** the cancel sender fires
- **AND** the driver loop exits
- **AND** no synthetic terminal error is emitted

### Requirement: Permission reply routing

The system SHALL route `DriverCommand::PermissionReply` to the parked responder for the given `request_id`, bypassing the command channel. A reply for an unknown `request_id` SHALL be logged and dropped without erroring the caller.

#### Scenario: Reply resolves the parked oneshot

- **WHEN** a `PermissionReply { request_id, decision }` arrives and a responder is parked under that id
- **THEN** the responder is removed from the pending map
- **AND** the decision is delivered to the driver's parked permission responder

#### Scenario: Reply for unknown id is dropped

- **WHEN** a `PermissionReply` arrives for a `request_id` with no parked responder
- **THEN** the reply is logged with the set of currently-known request ids
- **AND** the call returns `Ok(())`

### Requirement: ACP model switch command

The generic ACP driver SHALL accept a session command to set the model and translate it to the standard ACP `session/set_config_option` (`configId = "model"`). A rejected value SHALL surface an explicit error; an agent without the method or option SHALL report the same explicit error.

#### Scenario: SetModel issues set_config_option

- **WHEN** a `SetModel { model_id }` command targets an ACP session
- **THEN** the driver sends `session/set_config_option` with the model value
- **AND** reports success or an explicit model-rejected error

#### Scenario: Unsupported agent reports explicit error

- **WHEN** the agent lacks `set_config_option`/the model option
- **THEN** the driver returns an explicit "model not supported" error instead of failing silently
