## MODIFIED Requirements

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
