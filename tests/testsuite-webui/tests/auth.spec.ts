/**
 * Journey — rbac 鉴权闭环（restore-webui-auth；`[service.webui] auth = "rbac"`）。
 *
 * Runs ONLY under playwright.auth.config.ts（TESTSUITE_AUTH=rbac，端口 9898，
 * 沙箱内 auth.db 预置 root 账号 `AUTH_ADMIN`）。免登录对照面在 auth-off.spec.ts
 * （主套件）。
 *
 * 钉住的合同：
 *  1. 未认证深链 → 登录门（不渲染 Shell、不发受保护请求）；`/api/auth/me`
 *     恒 200 且如实报 mode=rbac + 未认证身份；用户面未认证 401。
 *  2. 登录端点只认 `{username, password}`：缺字段 400；未知用户 / 错密 /
 *     停用账户同一条 401 文案（不泄露用户名是否存在）；成功下发
 *     `sebas_webui_session`（Path=/; HttpOnly; SameSite=Lax; Max-Age=86400）。
 *  3. 登录闭环（浏览器）：错密就地拒绝 → 正确凭据进工作台 → 刷新保持 →
 *     登出回门且再刷新仍是门；登出后 API 回到 401。
 *  4. 限速：同 IP 30s 内超过 5 次尝试 → 429。**本旅程排在文件末尾**，跑完
 *     等窗口过去并以一次成功登录清空计数，避免污染同装配的后续 spec。
 *
 * 拒绝路径（401/429/403）会被 chromium 记成 console error——那是合同本身，
 * 断言只看 pageerror（与历史 auth 旅程同纪律）。
 */
import { expect, test } from '@playwright/test'
import {
  AUTH_ADMIN,
  authLogin,
  authLoginRaw,
  authLogout,
  authMe,
  backendOrigin,
  createSession,
  createUserRaw,
  ErrorCollector,
  listUsers,
  Login,
  ReactShell,
  removeUserByName,
  waitStatus,
} from './helpers/index'

const DISABLED_PROBE = 'auth-disabled-probe'
const DISABLED_PASSWORD = 'disabled-pass-123'

test.describe('rbac 鉴权闭环', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('未认证门禁', () => {
    test('deep link under auth renders the login gate, not the session', async ({
      page,
      request,
    }) => {
      const login = new Login(page)

      // Seed a session via the API. `request` is a standalone API context —
      // its auth cookie never reaches the browser, which stays logged out.
      expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
      const key = await createSession(request, { prompt: 'deep link authed' })
      await waitStatus(request, key, ['done'])

      await page.goto(`/sessions/${key}`)
      await expect(login.host).toBeVisible()
      await expect(page.getByTestId('react-shell')).toHaveCount(0)

      expect(collector.pageErrors).toEqual([])
    })

    test('/api/auth/me is always 200 and reports the unauthenticated rbac identity', async ({
      request,
    }) => {
      const resp = await request.get('/api/auth/me')
      expect(resp.status()).toBe(200)
      expect(await resp.json()).toEqual({
        mode: 'rbac',
        authenticated: false,
        username: null,
        role: null,
      })
    })

    test('the users surface answers 401 while unauthenticated', async ({ request }) => {
      expect((await request.get('/api/users')).status()).toBe(401)
    })
  })

  test.describe('登录端点合同', () => {
    test('missing field 400; wrong credentials one 401 text; success sets the HttpOnly cookie', async ({
      request,
    }) => {
      const missing = await authLoginRaw(request, { username: AUTH_ADMIN.username })
      expect(missing.status).toBe(400)
      expect(missing.setCookie).toBeNull()

      const wrong = await authLoginRaw(request, {
        username: AUTH_ADMIN.username,
        password: 'definitely-not-the-password',
      })
      expect(wrong.status).toBe(401)
      expect(wrong.setCookie).toBeNull()

      const unknown = await authLoginRaw(request, {
        username: 'no-such-user',
        password: 'definitely-not-the-password',
      })
      expect(unknown.status).toBe(401)
      // 不泄露用户名是否存在：未知用户与错密逐字同一条 401 文案。
      expect(unknown.text).toBe(wrong.text)

      const ok = await authLoginRaw(request, { ...AUTH_ADMIN })
      expect(ok.status).toBe(200)
      expect(ok.setCookie).not.toBeNull()
      expect(ok.setCookie).toContain('sebas_webui_session=')
      expect(ok.setCookie).toContain('Path=/')
      expect(ok.setCookie).toContain('HttpOnly')
      expect(ok.setCookie).toContain('SameSite=Lax')
      expect(ok.setCookie).toContain('Max-Age=86400')
      expect(ok.cookie).not.toBeNull()

      // 认证后的身份：会话绑定的用户 + 角色实时解析。
      expect(await authMe(request)).toEqual({
        mode: 'rbac',
        authenticated: true,
        username: AUTH_ADMIN.username,
        role: 'root',
      })
    })

    test('a disabled account answers the same 401 text as a wrong password', async ({
      request,
      playwright,
    }) => {
      expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
      await removeUserByName(request, DISABLED_PROBE)
      const created = await createUserRaw(request, {
        username: DISABLED_PROBE,
        password: DISABLED_PASSWORD,
        role: 'member',
      })
      expect(created.status).toBe(201)
      const row = (await listUsers(request)).users.find((u) => u.username === DISABLED_PROBE)!
      expect(
        (await request.post(`/api/users/${row.id}/enabled`, { data: { enabled: false } })).status(),
      ).toBe(200)

      // Cookie-free context: the `request` fixture carries the root session.
      const anon = await playwright.request.newContext({ baseURL: backendOrigin() })
      try {
        const wrong = await authLoginRaw(anon, {
          username: DISABLED_PROBE,
          password: 'not-the-password',
        })
        const disabled = await authLoginRaw(anon, {
          username: DISABLED_PROBE,
          password: DISABLED_PASSWORD,
        })
        expect(disabled.status).toBe(401)
        expect(wrong.status).toBe(401)
        expect(disabled.text).toBe(wrong.text)
        expect(disabled.setCookie).toBeNull()
      } finally {
        await anon.dispose()
        expect((await request.delete(`/api/users/${row.id}`)).status()).toBe(200)
      }
    })

    test('logout ends the session and the API goes back to 401', async ({ request }) => {
      expect(await authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password)).toBe(200)
      expect((await request.get('/api/summary')).status()).toBe(200)

      expect(await authLogout(request)).toBe(200)
      expect((await authMe(request)).authenticated).toBe(false)
      expect((await request.get('/api/summary')).status()).toBe(401)
    })
  })

  test.describe('登录与登出', () => {
    test('wrong credentials rejected in place; admin enters; cookie survives reload until logout', async ({
      page,
    }) => {
      const login = new Login(page)
      const shell = new ReactShell(page)

      await page.goto('/')
      await expect(login.host).toBeVisible()

      // Wrong password: rejected in place, no workbench.
      await login.login(AUTH_ADMIN.username, 'wrong-password')
      await expect(login.error).toContainText('用户名或密码错误')
      await expect(page.getByTestId('react-shell')).toHaveCount(0)

      // Correct credentials: into the workbench.
      await login.login(AUTH_ADMIN.username, AUTH_ADMIN.password)
      await expect(shell.app).toBeVisible({ timeout: 15_000 })
      // 身份面：rbac 有会话可注销，因此是下拉触发器（不是本机/免登录静态徽标）。
      await expect(shell.userMenu).toContainText(AUTH_ADMIN.username)

      // Reload: the session cookie keeps the workbench up — no gate re-prompt.
      await page.reload()
      await expect(shell.app).toBeVisible({ timeout: 15_000 })
      await expect(login.host).toHaveCount(0)

      // Logout: back to the gate, and it sticks across another reload.
      await shell.logout()
      await expect(login.host).toBeVisible({ timeout: 15_000 })
      await page.reload()
      await expect(login.host).toBeVisible()
      await expect(shell.app).toHaveCount(0)

      expect(collector.pageErrors).toEqual([])
    })
  })

  // 末尾：限速按来源 IP 计数，排在最后并等窗口过去，才不会让同装配的后续
  // spec（users-admin / qa-round14-rbac / qa-round7-ws-auth）撞上 429。
  test.describe('登录限速', () => {
    test('more than five attempts from one IP within 30s answer 429, then the window decays', async ({
      request,
    }) => {
      test.setTimeout(120_000)

      let limited = false
      for (let attempt = 1; attempt <= 8; attempt++) {
        const resp = await authLoginRaw(request, {
          username: AUTH_ADMIN.username,
          password: `wrong-password-${attempt}`,
        })
        if (resp.status === 429) {
          limited = true
          break
        }
        expect(resp.status, `attempt ${attempt} should still be answered 401`).toBe(401)
      }
      expect(limited, 'the sixth attempt within 30s must be rate limited (429)').toBe(true)

      // 窗口衰减：轮询到一次成功登录（成功即清空该 IP 的计数）。
      await expect
        .poll(
          async () => authLogin(request, AUTH_ADMIN.username, AUTH_ADMIN.password),
          { timeout: 60_000, intervals: [1_000, 2_000, 3_000] },
        )
        .toBe(200)
    })
  })
})
