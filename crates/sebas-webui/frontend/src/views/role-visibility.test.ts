// @vitest-environment jsdom
/**
 * role→入口可见性映射表单测（gate-agent-directory-writes 2.1）：四档角色
 * （+ null = 鉴权关闭宿主）× 受裁剪入口的**逐格钉死**——映射改动必须
 * 显式过这里，并与服务端 RBAC 矩阵（sebas-webui/src/rbac.rs 的
 * permission_matrix_matches_spec）同口径。防线在服务端 403 执法；本表只
 * 管呈现层「无权限的入口不呈现」。
 */
import { describe, expect, it } from 'vitest'
import {
  canCreateSessions,
  canManageAgents,
  canManageProviders,
  canManageSkills,
  canManageUsers,
} from './role-visibility.js'
import type { Role } from '../api/client.js'

/** 映射表的一格：role → 各入口是否呈现。 */
interface Row {
  role: Role | null
  agentsWrite: boolean
  newSession: boolean
  users: boolean
}

/** spec 权限矩阵 + design「前端隐藏入口清单」的呈现层投影（逐格对照）。 */
const TABLE: readonly Row[] = [
  // auth 未配置宿主（角色探面不带角色）：除 Users（无用户面可管理）外全部
  // 保持既有可用——「无 auth 一切照旧」。
  { role: null, agentsWrite: true, newSession: true, users: false },
  // root：全量。
  { role: 'root', agentsWrite: true, newSession: true, users: true },
  // admin：+settings.manage 档（agents 写），无用户管理。
  { role: 'admin', agentsWrite: true, newSession: true, users: false },
  // member：只有 sessions.write——agents 写入口隐藏，会话入口保留。
  { role: 'member', agentsWrite: false, newSession: true, users: false },
  // viewer：只读——写入口全部隐藏。
  { role: 'viewer', agentsWrite: false, newSession: false, users: false },
]

describe('role→入口可见性映射表（gate-agent-directory-writes 2.1）', () => {
  it('逐格钉死：每档角色的受裁剪入口与 spec 矩阵同口径', () => {
    for (const row of TABLE) {
      expect(canManageAgents(row.role), `agentsWrite @ ${row.role}`).toBe(row.agentsWrite)
      expect(canCreateSessions(row.role), `newSession @ ${row.role}`).toBe(row.newSession)
      expect(canManageUsers(row.role), `users @ ${row.role}`).toBe(row.users)
    }
  })

  // （restore-webui-auth）用户管理面是 users.manage 档：仅 root。`null` 也不
  // 放开——auth 未配置时 `/api/users*` 根本未注册；未认证态永不渲染 Shell，
  // 所以 rbac / token 模式下 `null` 不会到达这里。
  it('Users 分区仅 root（users.manage），null 与其余角色一律隐藏', () => {
    expect(canManageUsers('root')).toBe(true)
    for (const role of [null, 'admin', 'member', 'viewer'] as const) {
      expect(canManageUsers(role as Role | null), `users @ ${role}`).toBe(false)
    }
  })

  it('agents 写入口与 settings.manage 同档（root/admin），读不受影响', () => {
    // agents.manage 行引用 settings.manage 同档——谓词值必须逐角色相等。
    for (const role of [null, 'root', 'admin', 'member', 'viewer'] as const) {
      expect(canManageAgents(role as Role | null)).toBe(
        role === null || role === 'root' || role === 'admin',
      )
    }
  })

  it('「新建会话」入口只对 viewer 隐藏（sessions.write 不含 viewer）', () => {
    for (const role of [null, 'root', 'admin', 'member'] as const) {
      expect(canCreateSessions(role as Role | null)).toBe(true)
    }
    expect(canCreateSessions('viewer')).toBe(false)
  })

  // （fix-webui-qa-round11 2.2，A-1/D2）Skills 删除入口归 settings.manage 档：
  // 删除是改仓动作，与服务端 DELETE /api/skills/{name} 的 403 执法同键——
  // 呈现层对 member/viewer 不渲染删除控件；auth=false（null）保持既有可用。
  it('skills 删除入口与 settings.manage 同档（root/admin/null），A-1 逐格钉死', () => {
    for (const role of [null, 'root', 'admin'] as const) {
      expect(canManageSkills(role as Role | null)).toBe(true)
    }
    for (const role of ['member', 'viewer'] as const) {
      expect(canManageSkills(role)).toBe(false)
    }
    // 与 provider 变更面同一权限键——两谓词逐角色取值一致（同一矩阵行）。
    for (const role of [null, 'root', 'admin', 'member', 'viewer'] as const) {
      expect(canManageSkills(role as Role | null)).toBe(canManageProviders(role as Role | null))
    }
  })

  // （fix-webui-qa-round12 3.2，R12-A-1/D3）同步入口与删除同门槛：sync 会把
  // 仓投影进 backend 落点并清理上次投影过、仓里已删的条目——可触发删除效果
  // 的写操作（spec agent-skills delta「Deletion and projection (sync) … SHALL
  // be gated to root/admin」），member/viewer 不渲染同步按钮；「刷新」是只读
  // 重列，不在本谓词的裁剪范围（无对应入口谓词——刷新对全角色保留）。
  it('skills 同步入口与删除同门槛（root/admin/null），R12-A-1 逐格钉死', () => {
    // 同一谓词承载删除与同步（同一权限键 → 同一呈现裁剪）。
    for (const role of [null, 'root', 'admin'] as const) {
      expect(canManageSkills(role as Role | null), `sync @ ${role}`).toBe(true)
    }
    for (const role of ['member', 'viewer'] as const) {
      expect(canManageSkills(role), `sync @ ${role}`).toBe(false)
    }
  })
})
