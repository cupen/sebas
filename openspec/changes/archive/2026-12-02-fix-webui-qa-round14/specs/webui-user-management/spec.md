## MODIFIED Requirements

### Requirement: RBAC 角色与权限执法

角色集 SHALL 固定为四档，角色到权限的映射由服务端代码定义（不可经
API 修改）：

| 权限 | root | admin | member | viewer |
|---|---|---|---|---|
| 用户管理（users.manage） | ✓ | | | |
| 系统设置（卡片/显示偏好写，settings.manage） | ✓ | ✓ | | |
| 服务控制（watchdog 服务启停/升级/回滚，services.control） | ✓ | ✓ | | |
| 会话与项目写（创建/发消息/归档/恢复/项目增删，sessions.write） | ✓ | ✓ | ✓ | |
| 只读（工作台读面 + `/ws` 事件流） | ✓ | ✓ | ✓ | ✓ |

执法 SHALL 完全在服务端路由层完成：无对应权限的已认证请求得到 403
（而非仅前端隐藏入口）。前端 SHALL 按当前用户角色隐藏其无权限的入口，
但这只是呈现层优化，不构成防线。被权限拒绝的操作 SHALL 在前端得到明确
的「无权限」呈现（点名角色限制），SHALL NOT 静默失败。被禁用用户的登录
SHALL 被拒绝（401，与凭据错误同文案），其既有会话立即失效。

「只读」的口径 SHALL 覆盖工作台读面：viewer 打开会话 SHALL 走纯 GET
只读视图（读转录与元数据），SHALL NOT 因打开会话而触发 `switch` 等
sessions.write 操作；switch 语义（切换活跃焦点）保持写档执法不变。

provider 管理面（`/api/providers*`、`/api/provider-presets`、
`/api/provider-defaults`、`/api/model-aliases*`）的角色执法见
`provider-management` 能力的「Provider and alias mutations are role-gated」
（变更面挂 settings.manage，读面维持登录门）；本能力不再重复声明其
执法档位。router 进程自身的下游 token 鉴权（`[router] auth_token`，默认
关闭）不在本能力范围，暂不改动。

#### Scenario: viewer 只读

- **WHEN** viewer 会话 `POST /api/sessions`（或任何会话/项目写操作）
- **THEN** 返回 403

#### Scenario: viewer 只读视图可读转录

- **WHEN** viewer 打开一个会话（深链或列表进入）
- **THEN** 前端以纯 GET 读取转录与元数据并正常呈现，不发起 `switch` 写
  请求；后续写操作仍被 403 拒绝并有明确呈现

#### Scenario: 被拒操作明确呈现

- **WHEN** 任意角色触发其权限外的操作且后端返回 403
- **THEN** 前端呈现点名角色限制的「无权限」提示，不静默失败

#### Scenario: member 不能碰设置与服务

- **WHEN** member 会话调用 `POST /api/settings` 或 `/api/admin/services`
  类控制面
- **THEN** 返回 403

#### Scenario: router BFF 仅登录门

- **WHEN** member 会话调用 `/api/providers` 读面（原 `/router/api/*` 面）
- **THEN** 不因角色被 403（登录门与自身 origin 守卫照常生效）；provider/
  别名**变更面**的角色执法归 `provider-management`「Provider and alias
  mutations are role-gated」（round10 起 member 写面被 403，本场景仅覆盖
  读面）

#### Scenario: admin 不能管用户

- **WHEN** admin 会话调用用户管理端点
- **THEN** 返回 403

#### Scenario: 禁用用户即刻失效

- **WHEN** root 禁用某在线用户
- **THEN** 该用户后续 API 请求返回 401，重新登录被拒绝

#### Scenario: viewer 不能写 agent 目录

- **WHEN** viewer 会话对 `/api/agents` 执行增、改、删任一写操作
- **THEN** 返回 403，agent 目录不变

#### Scenario: member 不能写 agent 目录

- **WHEN** member 会话对 `/api/agents` 执行增、改、删任一写操作
- **THEN** 返回 403

#### Scenario: admin 可写 agent 目录

- **WHEN** admin（或 root）会话对 `/api/agents` 执行增、改、删
- **THEN** 操作生效（与现状一致）

#### Scenario: 无权限入口在 UI 隐藏

- **WHEN** viewer 登录进入工作台
- **THEN** 「新建会话」入口与 Settings → Agents 的写入口（New/Edit/Delete）
  不呈现；只读浏览（agent 列表、会话读面）不受影响
