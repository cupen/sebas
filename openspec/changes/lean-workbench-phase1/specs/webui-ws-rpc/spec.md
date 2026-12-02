## MODIFIED Requirements

### Requirement: 鉴权与连接姿态不变

本阶段无鉴权门：不存在升级前的鉴权拦截，也没有登录态与连接的联动。`/ws` 的既有连接生命周期（协议级 ping/pong 心跳、断线重连由客户端承担）SHALL 不因协议层改变。满足请求来源护栏（见 `webui` 能力的 Host 与同源要求）的升级请求 SHALL 照常服务。

#### Scenario: 未认证升级仍被拒

- **WHEN** 任意客户端发起 `/ws` 升级
- **THEN** 不存在鉴权拒绝档——升级仅受请求来源护栏（Host / 同源，见 `webui`
  能力）约束，护栏之外以 403 拒绝

#### Scenario: 升级无鉴权前置

- **WHEN** 浏览器发起满足 Host 与同源护栏的 `/ws` 升级（不带任何会话凭据）
- **THEN** 升级照常成功，协议层照常服务

#### Scenario: 连接生命周期不因协议层改变

- **WHEN** 客户端建立 `/ws` 连接并收发 Request / Notification
- **THEN** 协议级 ping/pong 心跳与客户端承担的断线重连行为与既有契约一致

#### Scenario: 登录前无重试噪音

- **WHEN** 操作者打开任意页面（本阶段没有 auth 开关）
- **THEN** 页面对 `/ws` 至多一次静默尝试，console 不出现反复 401 失败刷屏——本阶段没有登录态，故不存在登录前的鉴权失败

### Requirement: 既有事件迁入 Notification

会话事件帧（session.created / session.updated / session.removed / session.pending_dropped / session.turn_stalled / session.resync / config.updated / permission.requested / turn.append）SHALL 以 `Notification{method: 原 type, params: 原 payload}` 投递，裸 `{type, ...}` 帧 SHALL 不再出现。订阅方按 method 分发，分发 key 与既有契约一致；未知 method 的 Notification SHALL 被容忍（忽略，不断连）。

#### Scenario: turn.append 以 Notification 到达

- **WHEN** 会话追加 transcript 条目
- **THEN** 客户端收到 `Notification{method:"turn.append", params: 含 entries 与 seq}`

#### Scenario: 未知 method 通知被忽略

- **WHEN** 服务端推送未知 method 的 Notification
- **THEN** 客户端忽略该帧，连接与既有订阅不受影响
