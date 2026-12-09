# webui-ws-rpc Specification

## Purpose
为浏览器↔webui 的 `/ws` 提供双向 RPC 语义与可替换的序列化格式：封套三帧模型加 codec 缝，事件推送统一为 Notification，为业务方法（首个消费者是会话事件推送）提供传输基座。

## Requirements

### Requirement: 封套三帧模型

`/ws` 上的每个应用层帧 SHALL 为三态之一：`Request{id, method, params}`（客户端→服务端，id 在连接内唯一）、`Response{id, result | error}`（服务端→客户端，id 与对应 Request 一致，result 与 error 二选一互斥）、`Notification{method, params}`（服务端→客户端单向推送，无 id）。帧 SHALL 不携带协议级保留字段之外的其他字段。

#### Scenario: Request 收到同 id Response

- **WHEN** 客户端发送 `Request{id:7, method:"ping"}`
- **THEN** 服务端回 `Response{id:7, ...}`，id 与请求一致

#### Scenario: error 与 result 互斥

- **WHEN** handler 处理出错
- **THEN** Response 只含 error（语义化 code 与 message），不含 result

### Requirement: codec 缝与 JSON 首实现

帧的序列化 SHALL 经由可替换的 codec 缝：Rust 侧帧 encode/decode trait，TS 侧对称的 encode/decode 函数对；JSON 为首实现。换 codec SHALL 不改变帧的语义字段与分发行为，仅改变线上字节表示。

#### Scenario: 换 codec 不改帧语义

- **WHEN** 以另一 codec 实现替换 JSON 实现
- **THEN** 三帧模型的语义字段、id 关联与分发行为不变

### Requirement: 服务端 method 分发与未知容忍

服务端 SHALL 按 method 将 Request 分发给已注册 handler；未知 method 的 Request SHALL 得到带语义化 code（如 `unknown_method`）的 error Response 且连接不断。Notification 沿用既有事件广播面投递。

#### Scenario: 未知 method 拒单不断连

- **WHEN** 客户端 Request 一个未注册的 method
- **THEN** 收到 `unknown_method` 类 error Response，连接保持，后续帧正常处理

### Requirement: 客户端 request 关联语义

客户端 `request(method, params)` SHALL 返回由匹配 id 的 Response 完成的 Promise：超时以错误拒付；连接断开时全部在途请求 SHALL 统一拒付（不悬挂）。Response 到达顺序 SHALL 不要求与请求顺序一致。

#### Scenario: 断线拒付在途请求

- **WHEN** 请求在途时 WS 断开
- **THEN** 该连接上所有在途请求以连接错误拒付

#### Scenario: 超时拒付

- **WHEN** 服务端未在超时窗内回 Response
- **THEN** 请求以超时错误拒付

### Requirement: 既有事件迁入 Notification

会话事件帧（session.created / session.updated / session.removed / session.pending_dropped / session.turn_stalled / session.resync / config.updated / permission.requested / turn.append）SHALL 以 `Notification{method: 原 type, params: 原 payload}` 投递，裸 `{type, ...}` 帧 SHALL 不再出现。订阅方按 method 分发，分发 key 与既有契约一致；未知 method 的 Notification SHALL 被容忍（忽略，不断连）。

#### Scenario: turn.append 以 Notification 到达

- **WHEN** 会话追加 transcript 条目
- **THEN** 客户端收到 `Notification{method:"turn.append", params: 含 entries 与 seq}`

#### Scenario: 未知 method 通知被忽略

- **WHEN** 服务端推送未知 method 的 Notification
- **THEN** 客户端忽略该帧，连接与既有订阅不受影响

### Requirement: ping 自证方法

协议层 SHALL 内置无业务依赖的 `ping` 方法：`Request{method:"ping"}` 对应 `Response{result:"pong"}` 等价常量载荷，作为协议往返的自证面。

#### Scenario: ping 往返

- **WHEN** 客户端发送 ping
- **THEN** 收到 id 匹配的 pong Response

### Requirement: 鉴权与连接姿态不变

`/ws` 的鉴权拦截与既有连接生命周期（协议级 ping/pong 心跳、断线重连由客户端承担）SHALL 不因协议层改变。auth 已配置（`[service.webui] auth = "rbac"` 或 `"token"`）时，`/ws` 升级 SHALL 要求有效会话凭据——`rbac` 模式认 `sebas_webui_session` cookie，`token` 模式认换得的同名会话 cookie 或 `?token=<token>`——未认证的升级 SHALL 在升级完成前被拒（不建立 socket；对应 API 形状为 401），协议层不参与该判定。auth 未配置（键缺省或空串）时不存在鉴权门：满足请求来源护栏（见 `webui` 能力的 Host 与同源要求）的升级请求 SHALL 照常服务。

#### Scenario: 未认证升级仍被拒

- **WHEN** auth 已配置且客户端不带有效会话凭据发起 `/ws` 升级
- **THEN** 升级在完成前被拒、不建立 socket（对应 API 形状为 401），协议层不参与该判定
- **AND** auth 未配置时不存在鉴权拒绝档——升级仅受请求来源护栏（Host / 同源，见 `webui`
  能力）约束，护栏之外以 403 拒绝

#### Scenario: 升级无鉴权前置

- **WHEN** auth 未配置（键缺省或空串），浏览器发起满足 Host 与同源护栏的 `/ws` 升级（不带任何会话凭据）
- **THEN** 升级照常成功，协议层照常服务

#### Scenario: 连接生命周期不因协议层改变

- **WHEN** 客户端建立 `/ws` 连接并收发 Request / Notification
- **THEN** 协议级 ping/pong 心跳与客户端承担的断线重连行为与既有契约一致

#### Scenario: 登录前无重试噪音

- **WHEN** auth 已配置且未登录的操作者打开任意页面
- **THEN** 页面对 `/ws` 至多一次静默尝试，console 不出现反复 401 失败刷屏
- **AND** auth 未配置时不存在登录前的鉴权失败，页面对 `/ws` 同样至多一次静默尝试

### Requirement: 未认证客户端不反复撞升级端点

WS 客户端 SHALL 把升级结果纳入重连决策：当连接从未成功打开过（升级即被拒，典型为未认证 401）时，客户端 SHALL NOT 进入短退避重连梯反复尝试，而 SHALL 处于静默等待态——仅在鉴权闸判定已认证（登录成功、会话恢复）或操作者显式触发时恢复连接尝试。已成功打开过的连接断线后的自动重连能力 SHALL 保留不变（既有断线自愈语义不受此需求约束）。

#### Scenario: 登录页无重连噪音

- **WHEN** auth 开启，操作者停留在登录页（或登出后停留）
- **THEN** 浏览器 console 不出现周期性重复的 `/ws` 升级失败错误（模块装载的首次尝试允许存在）
- **AND** 登录成功后 WS 正常建立，实时事件链路可用

#### Scenario: 会话失效不死循环重连

- **WHEN** 一个已建立连接的客户端其会话凭据失效（连接被服务端关闭且不再能升级成功）
- **THEN** 客户端收敛到静默等待态而非无限急连
- **AND** 重新登录后连接自动恢复
