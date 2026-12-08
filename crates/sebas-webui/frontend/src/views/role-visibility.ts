/**
 * role→入口可见性映射表（gate-agent-directory-writes 2.1，design「前端隐藏
 * 入口清单」）：呈现层裁剪的唯一事实源——防线在服务端路由层（无权限的已
 * 认证请求 403），这里只决定「无权限的入口不呈现」（spec：呈现层优化，
 * 不构成防线）。
 *
 * `role = null` 的语义是「宿主未启用登录鉴权」（auth 未配置，角色探面不带
 * 角色）：一切入口保持既有可用——映射表只在鉴权开启时收窄。**未认证状态
 * 永远不渲染 Shell**（rbac 走登录页、token 走令牌提示页），因此 `null` 不会
 * 在 rbac / token 模式下到达这些谓词，也就不需要把谓词改成对 `null` 拒绝。
 * 各谓词与 spec「RBAC 角色与权限执法」权限矩阵逐行对应：
 *
 * | 入口 | 权限档 | root | admin | member | viewer |
 * |---|---|---|---|---|---|
 * | Agents 写入口（New/Edit/Delete） | agents.manage（settings.manage 档） | ✓ | ✓ | | |
 * | Provider/默认选择写入口（fix-webui-qa-round10 3.2） | settings.manage | ✓ | ✓ | | |
 * | Skills 删除入口（fix-webui-qa-round11 2.2） | settings.manage 档 | ✓ | ✓ | | |
 * | 「新建会话」入口（sessions.write） | sessions.write | ✓ | ✓ | ✓ | |
 * | Settings → Users 分区 | users.manage | ✓ | | | |
 */

import type { Role } from '../api/client.js'

/**
 * Agents 分区写入口（agents.manage）：归 settings.manage 档（root/admin，
 * design：不新设独立权限位）；agent 目录**读**（列表/详情）保持登录门，
 * 任何已认证角色都可浏览。
 */
export function canManageAgents(role: Role | null): boolean {
  return role === null || role === 'root' || role === 'admin'
}

/**
 * Provider/别名/默认选择的写入口（fix-webui-qa-round10 3.2，C-DEF-02）：
 * 归 settings.manage 档（root/admin）——provider 携带上游凭据，属管理面
 * （spec「Provider and alias mutations are role-gated」）；服务端对变更面
 * 的 403 执法在 `required_permission` 中央表，这里只决定 member/viewer 的
 * 设置页不呈现写控件（新建/编辑/删除/设默认/清默认）。provider 列表**读**
 * 对全部登录角色保留。
 */
export function canManageProviders(role: Role | null): boolean {
  return role === null || role === 'root' || role === 'admin'
}

/**
 * Skills 分区的删除与同步入口（fix-webui-qa-round11 2.2，A-1/D2；
 * fix-webui-qa-round12 3.2，R12-A-1/D3）：归 settings.manage 档（root/admin，
 * 与 provider 变更面同键）——删除是改仓动作，同步（sync）会把仓投影进
 * backend 落点并清理上次投影过、仓里已删的条目，属可触发删除效果的写操作，
 * 与删除同门槛（spec agent-skills delta「Deletion and projection (sync) …
 * SHALL be gated to root/admin」）。服务端对 DELETE /api/skills/{name} 与
 * POST /api/skills/sync 的 403 执法在 `required_permission` 中央表，这里只
 * 决定只读角色的技能行不渲染删除控件、工具条不渲染同步按钮（「刷新」是
 * 只读重列，保留）。列表/预览对全部登录角色保留。
 */
export function canManageSkills(role: Role | null): boolean {
  return role === null || role === 'root' || role === 'admin'
}

/** 「新建会话」入口（sessions.write）：viewer 之外全部可建。 */
export function canCreateSessions(role: Role | null): boolean {
  return role === null || role !== 'viewer'
}

/**
 * Settings → Users 分区（users.manage）：仅 root。与上面三个谓词不同，
 * `role = null` **不**放开——auth 未配置时没有用户面可管理（`/api/users*`
 * 未注册），分区保持隐藏；token 模式同样隐藏（该面不注册），由分区自身的
 * 模式判定（SettingsPage 的 `authMode`）收口。
 */
export function canManageUsers(role: Role | null): boolean {
  return role === 'root'
}
