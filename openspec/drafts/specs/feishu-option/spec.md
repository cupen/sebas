> 二期草稿（moved out of the phase-one product by lean-workbench-phase1）. Not part of the current CLI validation surface.

# feishu-option Specification

## Purpose

飞书接入作为 sebas 的可选功能：显式开关、接入判定，以及「webui 为主控端、飞书为辅助入口」的部署形态下，双通道共享同一会话状态的行为面。

## Requirements

### Requirement: Feishu 显式启用开关

sebas SHALL 提供飞书接入的显式开关节 `[feishu] enabled`。`enabled` 无默认值：当其显式缺失时，接入与否 SHALL 回退到历史隐式判定（`app_id` 与 `app_secret` 双非空即接入）；当 `enabled` 显式给出时，SHALL 以显式值为准。凭据完整性 SHALL 独立于开关校验：`app_id` 与 `app_secret` 恰好其一非空（半配置）时，无论 `enabled` 为缺省、`false` 还是 `true`，sebas SHALL 在配置校验时以配置错误拒绝启动，错误信息 SHALL 指明两者必须同时配置、或同时留空以不接入飞书；`enabled = true` 而凭据为空串属于半配置意图，SHALL 同样拒绝启动。env 覆盖（`SEBAS_FEISHU_APP_ID` / `SEBAS_FEISHU_APP_SECRET`）SHALL 发生在上述判定与校验之前：非空 env 值覆盖对应 TOML 字段，空值 SHALL NOT 覆盖；覆盖后的凭据同受本矩阵约束。启用判定仅决定 feishu 适配器是否注册进 im 服务的通道注册表（见 `channels`、`im-service` capability）；它 SHALL NOT 影响任何其他通道的注册。core 进程 SHALL NOT 读取该开关建立飞书连接（core 不再链接飞书实现）。

#### Scenario: 显式关闭时进程以 webui 主控形态运行

- **WHEN** 配置 `[feishu] enabled = false`（或缺失且凭据双空）
- **THEN** feishu 适配器不注册、im 服务不建立飞书 WebSocket 连接、不做 token 获取、不出站请求飞书 API
- **AND** watchdog 默认拉起 webui 与 core（core 恒启动，见「webui 主控部署形态」），不拉起 im 服务与 router

#### Scenario: 显式开启但凭据不完整

- **WHEN** 配置 `[feishu] enabled = true` 但 `app_id` 或 `app_secret` 为空
- **THEN** 启动校验报错并拒绝启动，指明飞书凭据缺失，feishu 适配器不注册

#### Scenario: 隐式启用仍可用

- **WHEN** 配置未写 `enabled` 字段，但 `app_id` 与 `app_secret` 均非空
- **THEN** feishu 适配器仍按历史行为注册接入（向后兼容）

#### Scenario: core 单独运行时不校验飞书凭据

- **WHEN** 配置含完整 `[feishu]` 凭据，部署仅启动 core（未启用 im 服务）
- **THEN** core 正常启动且不建立任何飞书连接

#### Scenario: 凭据半配置拒绝启动

- **WHEN** `app_id` 与 `app_secret` 恰好其一非空，且 `enabled` 为缺省、`false` 或 `true` 任一状态
- **THEN** 配置校验报错并拒绝启动，错误信息指明 `app_id` 与 `app_secret` 必须同时配置、或同时留空以不接入飞书

#### Scenario: env 覆盖在判定与校验之前生效

- **WHEN** TOML 中 `[feishu]` 凭据双空，但 `SEBAS_FEISHU_APP_ID` 与 `SEBAS_FEISHU_APP_SECRET` 均提供非空值
- **THEN** 覆盖后凭据双非空，按隐式判定接入飞书
- **WHEN** env 仅提供其一（另一字段无论 TOML 还是 env 均为空）
- **THEN** 同样构成半配置，配置校验报错并拒绝启动

### Requirement: webui 主控部署形态

watchdog 默认 SHALL 将 webui 注册为主控服务（`[service.webui] enabled` 默认 `true`），而 core（会话核心）SHALL 恒启动——无 `[service.core] enabled` 开关，watchdog SHALL 无条件拉起并监督 core；旧的 `enabled` 键被忽略并告警。im 服务（飞书 bot 宿主）SHALL 默认跟随 `[feishu]` 启用判定（飞书启用即拉起，停用即不拉起），并可经 `[watchdog.im]` 显式覆盖。webui 与 im 进程都是 core session channel 的客户端，跨 core 重启保持存活。二者是核心的两个通道（`web` 与 `feishu`），通过通道抽象与核心交互。

#### Scenario: 默认部署只起 webui

- **WHEN** 无显式配置覆盖 watchdog 默认值且飞书未启用
- **THEN** `sebas run`（watchdog 守护）恒拉起 core，并默认拉起 webui；router 不启动

#### Scenario: 飞书启用时 im 服务默认拉起

- **WHEN** 配置启用飞书且无 `[watchdog.im]` 覆盖
- **THEN** `sebas run` 拉起 im 服务（其内注册飞书适配器），webui 与 im 跨 core 重启保持存活

#### Scenario: 通过 webui 服务页启用 core

- **WHEN** 操作者尝试通过配置或服务页停用 core
- **THEN** 无此开关/入口；core 恒由 watchdog 拉起，仅支持重启（RestartCore 确认路径），不响应 enable/disable

### Requirement: 双通道共享会话状态

当 feishu 与 webui 同时启用时，两者 SHALL 汇聚到同一会话权威：webui 会话（`web-*` 前缀）与飞书会话（`oc_*` / `ou_*` chat_id）在同一个快照中可见，任何一侧创建/变更/移除的会话 SHALL 通过共享状态对另一侧可见。共享会话状态 SHALL 通过通道抽象与 `ChannelKey` 表达；`web-*` 与 `oc_*` 分别是 `web` 与 `feishu` 两个通道的 key，不由核心特判前缀。飞书通道是**唯一**允许会话没有项目目录的通道：飞书会话由聊天发起、本就没有项目目录，它们只在飞书面呈现、不进 webui 的 rail；webui 建立的会话一律从属于项目。

#### Scenario: 飞书会话出现在 webui 列表

- **WHEN** 一条飞书消息创建了一个会话
- **THEN** 该会话在 webui 的 `GET /api/sessions` 中可见，且不进任何 rail 分组（无项目归属的飞书会话是这条通道语义的例外，不是「无项目会话」的通例）

#### Scenario: webui 会话对飞书不可操作

- **WHEN** webui 会话（`web-*` 或 `agent-*` 前缀）已创建
- **THEN** 飞书侧不对它执行卡片操作，其生命周期由 webui 面承载
