/**
 * React 入口的鉴权与 RBAC 旅程（restore-webui-auth）。
 *
 * 只在 `playwright.react-auth.config.ts`（rbac 沙箱 9892，预置 root
 * `AUTH_ADMIN`）下运行：深链门禁、错误凭据就地拒绝、登录后续跳深链、cookie
 * 跨刷新、登出，以及只读角色在项目导航与设置分区上的入口裁剪（每处裁剪都
 * 配一条服务端 403）。
 */
import { expect, test } from '@playwright/test'
import type { APIRequestContext } from '@playwright/test'
import {
  AUTH_ADMIN,
  authLogin,
  createSession,
  createUserRaw,
  ensureSceneProject,
  ErrorCollector,
  listUsers,
  Login,
  ReactRail,
  ReactSettings,
  ReactShell,
  ReactWorkbench,
  removeUserByName,
  waitStatus,
} from './helpers/index'
import { escapeRe } from './helpers/pages/react'

const VIEWER = 'react-review-viewer'
const VIEWER_PASSWORD = 'viewer-pass-123'

/** Reuse-safe fixture: drop a leftover viewer from an interrupted run. */
async function ensureViewer(request: APIRequestContext): Promise<void> {
  expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
  await removeUserByName(request, VIEWER)
  const created = await createUserRaw(request, {
    username: VIEWER,
    password: VIEWER_PASSWORD,
    role: 'viewer',
  })
  expect(created.status).toBe(201)
}

test.describe('React 鉴权与 RBAC 旅程', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('深链重定向', () => {
    test('deep link under auth renders the login gate, not the session', async ({
      page,
      request,
    }) => {
      const login = new Login(page)
      expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
      const project = await ensureSceneProject(request)
      const key = await createSession(request, {
        prompt: 'react deep link authed',
        projectId: project.id,
      })
      await waitStatus(request, key, ['done'])

      await page.goto(`/sessions/${key}`)
      await expect(login.host).toBeVisible()
      await expect(page.getByTestId('react-shell')).toHaveCount(0)

      // Logged-out pages surface WS auth-failed noise by design; only real
      // uncaught exceptions must be absent.
      expect(collector.pageErrors).toEqual([])
    })
  })

  test.describe('登录闭环', () => {
    test('wrong credentials are rejected in place with the honest reason', async ({ page }) => {
      const login = new Login(page)

      await page.goto('/')
      await expect(login.host).toBeVisible()
      await login.login(AUTH_ADMIN.username, 'wrong-password')

      await expect(login.error).toContainText('用户名或密码错误', { timeout: 5_000 })
      await expect(page.getByTestId('react-shell')).toHaveCount(0)
    })

    test('login from a deep link lands on that session', async ({ page, request }) => {
      const login = new Login(page)
      const workbench = new ReactWorkbench(page)
      expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
      const project = await ensureSceneProject(request)
      const key = await createSession(request, {
        prompt: 'react login deep link',
        projectId: project.id,
      })
      await waitStatus(request, key, ['done'])

      await page.goto(`/sessions/${key}`)
      await expect(login.host).toBeVisible()
      await login.login(AUTH_ADMIN.username, AUTH_ADMIN.password)

      await expect(page.getByTestId('react-shell')).toBeVisible({ timeout: 15_000 })
      await expect(page).toHaveURL(new RegExp(`/sessions/${escapeRe(key)}$`))
      await expect(workbench.title).toHaveText('react login deep link', { timeout: 15_000 })
      await expect(workbench.transcript).toContainText('hello')

      expect(collector.pageErrors).toEqual([])
    })

    test('session cookie survives reload until logout, then the gate returns', async ({
      page,
    }) => {
      const login = new Login(page)
      const shell = new ReactShell(page)

      await page.goto('/')
      await expect(login.host).toBeVisible()
      await login.login(AUTH_ADMIN.username, AUTH_ADMIN.password)
      await expect(shell.app).toBeVisible({ timeout: 15_000 })

      await page.reload()
      await expect(shell.app).toBeVisible({ timeout: 15_000 })
      await expect(login.host).toHaveCount(0)

      await shell.logout()
      await expect(login.host).toBeVisible({ timeout: 15_000 })
      await page.reload()
      await expect(login.host).toBeVisible()
      await expect(shell.app).toHaveCount(0)

      expect(collector.pageErrors).toEqual([])
    })
  })

  test.describe('RBAC 入口裁剪', () => {
    test('viewer sees no create entries, no users section, and the server still says 403', async ({
      page,
      request,
    }) => {
      // Reuse-safe fixture: drop a leftover viewer from an interrupted run.
      await ensureViewer(request)

      try {
        const login = new Login(page)
        const shell = new ReactShell(page)
        const rail = new ReactRail(page)
        const settings = new ReactSettings(page)

        await page.goto('/')
        await expect(login.host).toBeVisible()
        await login.login(VIEWER, VIEWER_PASSWORD)
        await expect(shell.app).toBeVisible({ timeout: 15_000 })

        // 可见的角色限制：身份面标出只读档位。
        await expect(shell.userMenu).toContainText('只读')

        // Creation entries are hidden for sessions.write=false.
        await expect(rail.addProjectButton).toHaveCount(0)
        await expect(rail.host.getByRole('button', { name: /项目操作/ })).toHaveCount(0)

        // Settings: user administration is root-only; provider/agent writes
        // degrade to read-only for a viewer.
        await shell.openSettings()
        await expect(settings.nav.getByRole('button', { name: '用户' })).toHaveCount(0)
        await expect(settings.nav.getByRole('button', { name: '模型' })).toBeVisible()
        await expect(settings.nav.getByRole('button', { name: '通用' })).toBeVisible()
        await settings.openSection('模型')
        await expect(settings.region.getByRole('button', { name: '新建 provider' })).toHaveCount(0)
        await settings.openSection('Agent')
        await expect(settings.region.getByRole('button', { name: '新建 agent' })).toHaveCount(0)

        // 服务端是最终防线：同一 viewer 会话直调写面与用户面都被点名拒绝。
        expect((await page.request.get('/api/users')).status()).toBe(403)
        expect(
          (
            await page.request.post('/api/sessions', {
              data: { prompt: 'nope', agent: 'claude' },
            })
          ).status(),
        ).toBe(403)

        expect(collector.pageErrors).toEqual([])
      } finally {
        expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
        await removeUserByName(request, VIEWER)
      }
    })

    test('root 的名册读面：viewer 在册，且行上不带任何口令材料', async ({ request }) => {
      await ensureViewer(request)
      try {
        const listed = await listUsers(request)
        expect(listed.status).toBe(200)
        expect(listed.users.map((u) => u.username)).toContain(VIEWER)
        expect(listed.users.every((u) => !('password_hash' in u))).toBe(true)
      } finally {
        await removeUserByName(request, VIEWER)
      }
    })
  })
})
