/**
 * Journey — Settings → Users 管理闭环（restore-webui-auth；`auth = "rbac"`）。
 *
 * Runs ONLY under playwright.auth.config.ts（TESTSUITE_AUTH=rbac，端口 9898，
 * 沙箱内 auth.db 预置 root 账号 `AUTH_ADMIN`）。整个用户面只在 rbac 模式注册
 * 且仅 root 可达：非 root 的已认证请求 403，未认证 401，`off` / `token` 下 404。
 *
 * 覆盖：建户（201 + 行即时可见）、重名 409（大小写不敏感）、短密码（客户端
 * 拦截 + 服务端 400）、角色变更即时生效且跨面板重开仍在、停用/启用、删除后
 * 凭据失效、改密踢会话、非 root 的入口裁剪 + API 403、自我行与最后一个启用的
 * root 的保护（UI 自锁 + 服务端 400）。
 */
import { expect, test } from '@playwright/test'
import type { Page } from '@playwright/test'
import {
  AUTH_ADMIN,
  authLogin,
  backendOrigin,
  createUserRaw,
  ErrorCollector,
  listUsers,
  Login,
  ReactSettings,
  ReactShell,
  removeUserByName,
} from './helpers/index'
import { pickSelectOption } from './helpers/pages/react'

const USERNAME = 'tester'
const PASSWORD = 'tester-pass-123'
const WEAK_PASSWORD = 'short'
const CONTRACT_USER = 'api-contract-user'
const ROOT2 = 'root-two'
const ROOT2_PASSWORD = 'root-two-pass-123'
const RESET_PROBE = 'reset-probe'
const RESET_OLD = 'reset-old-123'
const RESET_NEW = 'reset-new-456'

/** Common setup for the root cases: fresh context has no cookie — pass the gate first. */
async function loginAsRoot(page: Page): Promise<ReactSettings> {
  await page.goto('/')
  const login = new Login(page)
  await login.visible()
  await login.login(AUTH_ADMIN.username, AUTH_ADMIN.password)
  await expect(page.getByTestId('react-shell')).toBeVisible()
  const settings = new ReactSettings(page)
  await new ReactShell(page).openSettings()
  await settings.openSection('用户')
  return settings
}

function userRow(settings: ReactSettings, username: string) {
  return settings.region
    .locator('strong', { hasText: new RegExp(`^${username}$`) })
    .locator('xpath=../..')
}

test.describe('Users 管理闭环', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.afterEach(() => {
    expect(collector.pageErrors).toEqual([])
    expect(collector.consoleErrors).toEqual([])
  })

  // 重试/复用场景的自愈：root 身份经 API 清掉同名残留，保证首案从干净名册出发。
  test.beforeAll(async ({ request }) => {
    expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
    for (const name of [USERNAME, CONTRACT_USER, ROOT2, RESET_PROBE]) {
      await removeUserByName(request, name)
    }
  })

  test('root 经对话框创建 member 用户，列表即时可见', async ({ page }) => {
    const settings = await loginAsRoot(page)

    await settings.region.getByRole('button', { name: '新建用户' }).click()
    const dialog = page.getByRole('dialog', { name: '新建用户' })
    await expect(dialog.getByRole('button', { name: /创\s*建/ })).toBeVisible()

    await dialog.getByLabel('新用户名').fill(USERNAME)
    await dialog.getByLabel('新用户密码').fill(PASSWORD)
    // 角色留默认 member（对话框打开即 member，无需再选）。
    await dialog.getByRole('button', { name: /创\s*建/ }).click()

    await expect(dialog).toBeHidden()
    await expect(settings.region.getByRole('alert')).toContainText('用户已创建')
    const row = userRow(settings, USERNAME)
    await expect(row).toBeVisible()
    await expect(row.getByText('member', { exact: true }).first()).toBeVisible()
    await expect(row).toContainText('已启用')
  })

  test('重名创建被 409 拒绝并就地展示（大小写不敏感）', async ({ page }) => {
    const settings = await loginAsRoot(page)

    await settings.region.getByRole('button', { name: '新建用户' }).click()
    const dialog = page.getByRole('dialog', { name: '新建用户' })
    await expect(dialog.getByRole('button', { name: /创\s*建/ })).toBeVisible()

    // 大写变体：唯一性按 NOCASE 判定（user_store 的 COLLATE NOCASE 契约）。
    await dialog.getByLabel('新用户名').fill(USERNAME.toUpperCase())
    await dialog.getByLabel('新用户密码').fill(PASSWORD)
    await dialog.getByRole('button', { name: /创\s*建/ }).click()

    // 失败放在设置区的 action alert（对话框仍在）；断言错误语义而不是把错误
    // 的安置位置写成实现细节。
    await expect(settings.region.getByRole('alert')).toContainText('用户名已存在')
    await expect(dialog).toBeVisible()
    await dialog.getByRole('button', { name: /取\s*消/ }).click()
    await expect(dialog).toBeHidden()
  })

  test('member 登录后 Users 管理入口被裁剪，API 越权 403', async ({ page }) => {
    // 同一浏览器上下文里可能还揣着 root 的会话 cookie：先清掉再以 member 登录。
    await page.context().clearCookies()

    await page.goto('/')
    const login = new Login(page)
    await login.visible()
    await login.login(USERNAME, PASSWORD)
    await expect(page.getByTestId('react-shell')).toBeVisible()
    // 可见的角色限制：身份面标出该角色的实际档位。
    await expect(page.getByRole('button', { name: '用户菜单' })).toContainText('member')

    const settings = new ReactSettings(page)
    await new ReactShell(page).openSettings()
    // 角色驱动入口裁剪：非 root 不渲染 Users 分区。
    await expect(settings.section('用户')).toHaveCount(0)
    // API 侧同一把尺：同一成员会话直呼 /api/users 被点名拒绝。
    expect((await page.request.get('/api/users')).status()).toBe(403)
  })

  test('角色 member→viewer 即时生效且重开面板后仍在', async ({ page }) => {
    const settings = await loginAsRoot(page)

    const row = userRow(settings, USERNAME)
    await pickSelectOption(page, row.getByRole('combobox', { name: `${USERNAME} 的角色` }), 'viewer')

    await expect(settings.region.getByRole('alert')).toContainText(`${USERNAME} 角色更新`)
    await expect(row.getByText('viewer', { exact: true }).first()).toBeVisible()

    // 关掉重开：角色来自 auth.db 读回，不是前端残留状态。
    await settings.close()
    await new ReactShell(page).openSettings()
    await settings.openSection('用户')
    await expect(
      userRow(settings, USERNAME).getByText('viewer', { exact: true }).first(),
    ).toBeVisible()
  })

  test('停用用户后行内状态翻转，可再启用', async ({ page }) => {
    const settings = await loginAsRoot(page)

    const row = userRow(settings, USERNAME)
    await row.getByRole('button', { name: /停\s*用/ }).click()
    await expect(settings.region.getByRole('alert')).toContainText('已停用用户')
    await expect(row).toContainText('已禁用')

    await row.getByRole('button', { name: /启\s*用/ }).click()
    await expect(row).toContainText('已启用')
  })

  test('删除用户后从名册消失且无法再登录', async ({ page, playwright }) => {
    const settings = await loginAsRoot(page)

    const row = userRow(settings, USERNAME)
    await row.getByRole('button', { name: /删\s*除/ }).click()
    const dialog = page.getByRole('dialog', { name: '删除用户' })
    await expect(dialog).toContainText(USERNAME)
    await dialog.getByRole('button', { name: /删\s*除/ }).click()

    await expect(settings.region.getByRole('alert')).toContainText('已删除用户')
    await expect(row).toHaveCount(0)

    // 删除即时生效：旧凭据登录被拒。用无 cookie 的独立 API context——页面
    // 上下文里揣着 root 会话，不能代表路人。
    const dead = await playwright.request.newContext({ baseURL: backendOrigin() })
    try {
      expect(await authLogin(dead, USERNAME, PASSWORD)).toBe(401)
    } finally {
      await dead.dispose()
    }
  })

  test('弱密码被客户端拦截，不发起请求', async ({ page }) => {
    const settings = await loginAsRoot(page)
    const creates: string[] = []
    page.on('request', (request) => {
      if (request.method() === 'POST' && request.url().endsWith('/api/users')) {
        creates.push(request.url())
      }
    })

    await settings.region.getByRole('button', { name: '新建用户' }).click()
    const dialog = page.getByRole('dialog', { name: '新建用户' })
    await expect(dialog.getByRole('button', { name: /创\s*建/ })).toBeVisible()

    await dialog.getByLabel('新用户名').fill('shortlived')
    await dialog.getByLabel('新用户密码').fill(WEAK_PASSWORD)
    await dialog.getByRole('button', { name: /创\s*建/ }).click()

    await expect(settings.region.getByRole('alert')).toContainText('密码至少需要 8 个字符')
    await expect(dialog).toBeVisible()
    // 客户端拦截＝请求根本没有发出（不是服务端 400 的另一种说法）。
    expect(creates).toEqual([])
    await dialog.getByRole('button', { name: /取\s*消/ }).click()
    await expect(userRow(settings, 'shortlived')).toHaveCount(0)
  })

  test('创建面 API 合同：201 + user 行（无哈希字段）；短密码 400；重名 409；非法角色 400', async ({
    request,
  }) => {
    expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)

    const created = await createUserRaw(request, {
      username: CONTRACT_USER,
      password: 'contract-pass-123',
      role: 'member',
    })
    expect(created.status).toBe(201)
    const body = JSON.parse(created.text) as { user: Record<string, unknown> }
    expect(Object.keys(body)).toEqual(['user'])
    expect(body.user).toMatchObject({ username: CONTRACT_USER, role: 'member', enabled: true })
    expect(typeof body.user.id).toBe('number')
    expect(typeof body.user.created_at_unix).toBe('number')
    expect(typeof body.user.updated_at_unix).toBe('number')
    // 盐/哈希绝不 travels the wire。
    expect(body.user).not.toHaveProperty('password')
    expect(body.user).not.toHaveProperty('password_hash')
    expect(body.user).not.toHaveProperty('salt')

    const duplicate = await createUserRaw(request, {
      username: CONTRACT_USER.toUpperCase(),
      password: 'contract-pass-123',
      role: 'member',
    })
    expect(duplicate.status).toBe(409)

    const weak = await createUserRaw(request, {
      username: 'weak-probe',
      password: WEAK_PASSWORD,
      role: 'member',
    })
    expect(weak.status).toBe(400)

    const badRole = await createUserRaw(request, {
      username: 'role-probe',
      password: 'contract-pass-123',
      role: 'superuser',
    })
    expect(badRole.status).toBe(400)

    await removeUserByName(request, CONTRACT_USER)
  })

  test('重置密码即时生效：旧会话被踢（401），新密码可登录', async ({ request, playwright }) => {
    expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
    await removeUserByName(request, RESET_PROBE)
    expect(
      (
        await createUserRaw(request, {
          username: RESET_PROBE,
          password: RESET_OLD,
          role: 'member',
        })
      ).status,
    ).toBe(201)
    const row = (await listUsers(request)).users.find((u) => u.username === RESET_PROBE)!

    const probe = await playwright.request.newContext({ baseURL: backendOrigin() })
    try {
      expect(await authLogin(probe, RESET_PROBE, RESET_OLD)).toBe(200)
      expect((await probe.get('/api/summary')).status()).toBe(200)

      expect(
        (await request.post(`/api/users/${row.id}/password`, { data: { password: RESET_NEW } }))
          .status(),
      ).toBe(200)

      // 改密踢掉该用户的全部会话：旧 cookie 立即 401。
      expect((await probe.get('/api/summary')).status()).toBe(401)
      expect(await authLogin(probe, RESET_PROBE, RESET_NEW)).toBe(200)
    } finally {
      await probe.dispose()
      expect((await request.delete(`/api/users/${row.id}`)).status()).toBe(200)
    }
  })

  test('自我行受保护：UI 自锁 + 服务端 400（改角色 / 停用 / 删除）', async ({ page, request }) => {
    const settings = await loginAsRoot(page)

    // 契约：自己那一行的停用/删除禁用且 title 点名原因，角色下拉同锁；
    // 重置密码不受自锁约束。
    const adminRow = userRow(settings, AUTH_ADMIN.username)
    const selfGuardTitle = '不能对自己行执行该操作（自锁防护）'
    const stop = adminRow.getByRole('button', { name: /停\s*用/ })
    const reset = adminRow.getByRole('button', { name: '重置密码' })
    const remove = adminRow.getByRole('button', { name: /删\s*除/ })
    await expect(stop).toBeDisabled()
    await expect(stop).toHaveAttribute('title', selfGuardTitle)
    await expect(reset).toBeEnabled()
    await expect(remove).toBeDisabled()
    await expect(remove).toHaveAttribute('title', selfGuardTitle)
    await expect(
      adminRow.getByRole('combobox', { name: `${AUTH_ADMIN.username} 的角色` }),
    ).toBeDisabled()
    await expect(adminRow).toContainText('已启用')

    // 服务端半边（同一把尺）：自指变更一律 400，名册不变。
    expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
    const me = (await listUsers(request)).users.find((u) => u.username === AUTH_ADMIN.username)!
    expect((await request.post(`/api/users/${me.id}/role`, { data: { role: 'viewer' } })).status()).toBe(400)
    expect(
      (await request.post(`/api/users/${me.id}/enabled`, { data: { enabled: false } })).status(),
    ).toBe(400)
    expect((await request.delete(`/api/users/${me.id}`)).status()).toBe(400)

    const after = (await listUsers(request)).users.find((u) => u.id === me.id)!
    expect(after.role).toBe('root')
    expect(after.enabled).toBe(true)
  })

  test('第二个 root 可被停用与删除：保护只针对「最后一个启用的 root」与自己', async ({
    request,
  }) => {
    expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
    await removeUserByName(request, ROOT2)
    expect(
      (await createUserRaw(request, { username: ROOT2, password: ROOT2_PASSWORD, role: 'root' }))
        .status,
    ).toBe(201)
    const row = (await listUsers(request)).users.find((u) => u.username === ROOT2)!

    // 非自己、也不是最后一个启用的 root：停用 / 启用 / 删除都放行。
    expect(
      (await request.post(`/api/users/${row.id}/enabled`, { data: { enabled: false } })).status(),
    ).toBe(200)
    expect(
      (await request.post(`/api/users/${row.id}/enabled`, { data: { enabled: true } })).status(),
    ).toBe(200)
    expect((await request.delete(`/api/users/${row.id}`)).status()).toBe(200)
    expect((await listUsers(request)).users.map((u) => u.username)).not.toContain(ROOT2)
  })
})
