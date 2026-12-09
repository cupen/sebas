## ADDED Requirements

### Requirement: 进程内 fake provider 可由 provider 或模型名激活

内核 SHALL 支持不经任何上游进程、不占端口、不带凭据的进程内 fake provider，两种激活面等价：`protocol = "fake"` 的 provider 行 SHALL 在无端点、无凭据时解析成功并由进程内客户端应答；任意 provider 上模型名为 `fake` 或 `fake/<scenario>` 的回合 SHALL 同样由进程内客户端应答（`test/*` 不拦截）。应答 SHALL 与 HTTP 假上游同源（场景表与内置 agent-loop 规则），并经真实 SSE 解析链装配成事件与回合。

#### Scenario: fake provider 行无需端点与凭据

- **WHEN** 注册 `protocol = "fake"` 的 provider 行并用它建会话发消息
- **THEN** 该行解析成功、回合由进程内应答完成
- **AND** 不发起任何网络请求，也不拉起任何上游进程

#### Scenario: 模型名激活进程内 fake

- **WHEN** 在端点指向无人监听地址的 provider 上以模型 `fake/text` 发消息
- **THEN** 回合成功并给出场景模型的确定性应答
- **AND** 同一 provider 上的普通模型仍如实拨号并失败

#### Scenario: 应答与 HTTP 假上游同源

- **WHEN** 同一场景模型分别经进程内 fake 与 HTTP 假上游应答
- **THEN** 两者的 content 块、stop_reason 与 usage 一致

#### Scenario: 长文场景保持逐帧节流

- **WHEN** 以模型 `test/long` 或 `fake/long` 发起流式回合
- **THEN** 应答按固定窗口逐帧到达，增量拼接结果与非流式一致
