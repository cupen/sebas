/**
 * Journey — token 模式（restore-webui-auth；`[service.webui] auth = "token"`）。
 *
 * Runs ONLY under playwright.token.config.ts（TESTSUITE_AUTH=token，端口 9891，
 * `SEBAS_WEBUI_TOKEN` 由 harness 钉进沙箱进程环境）。**baseURL 直连工作台
 * 进程**：`GET /?token=<SEBAS_WEBUI_TOKEN>` 的 cookie 换发发生在服务端根路径
 * 上，Vite dev server 会把 `/` 截走。
 *
 * 钉住的合同：
 *  1. 未认证根路径 → 令牌提示页（不渲染 Shell、不发受保护请求）。
 *  2. `GET /?token=<token>` 换发 HttpOnly 会话 cookie 并进入工作台；token 随即
 *     被前端从 URL 清掉（不进历史/Referer）。
 *  3. 错 token → 401（根路径与 Bearer 两条入口都是）。
 *  4. API 认 `Authorization: Bearer <token>`（恒为 root、无用户名）；之后 API
 *     与 `/ws` 一律凭 cookie 通行，不再需要 `?token=`。
 *  5. 没有用户库：用户面与登录/登出端点一律 404；设置面没有用户分区；Shell
 *     没有登出入口。
 */
import { expect, test } from '@playwright/test'
import {
  authMe,
  backendOrigin,
  ErrorCollector,
  ReactSettings,
  ReactShell,
  sessionCookieValue,
  setCookieHeader,
  wsUpgradeProbe,
} from './helpers/index'

const TOKEN = process.env.TESTSUITE_TOKEN ?? 'sebas-testsuite-token'

test.describe('token 模式', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('未认证与换发', () => {
    test('未认证根路径显示令牌提示页，不渲染 Shell', async ({ page }) => {
      await page.goto('/')

      await expect(page.getByTestId('token-hint-url')).toBeVisible()
      await expect(page.getByTestId('token-hint-url')).toContainText('/?token=')
      await expect(page.getByTestId('react-shell')).toHaveCount(0)

      // 探面如实报告模式与未认证身份；受保护面一律 401。
      expect(await authMe(page.request)).toEqual({
        mode: 'token',
        authenticated: false,
        username: null,
        role: null,
      })
      expect((await page.request.get('/api/summary')).status()).toBe(401)

      expect(collector.pageErrors).toEqual([])
    })

    test('带 token 的根路径换发 cookie 并进入工作台，token 随即从 URL 消失', async ({
      page,
    }) => {
      await page.goto(`/?token=${TOKEN}`)

      await expect(page.getByTestId('react-shell')).toBeVisible({ timeout: 15_000 })
      expect(page.url()).not.toContain('token=')
      await expect(page).toHaveURL(/\/$/)

      // 之后凭 cookie 通行：API 不再需要 `?token=`。
      expect(await authMe(page.request)).toEqual({
        mode: 'token',
        authenticated: true,
        username: null,
        role: 'root',
      })
      expect((await page.request.get('/api/summary')).status()).toBe(200)

      // token 模式没有会话可注销：身份面是静态徽标，不是登出下拉。
      await expect(page.getByRole('button', { name: '用户菜单' })).toHaveCount(0)
      await expect(page.locator('[aria-label="本机工作台"]')).toContainText('root')

      expect(collector.pageErrors).toEqual([])
    })

    test('错误 token 被拒（401），不进工作台', async ({ page, request }) => {
      expect((await request.get('/?token=definitely-wrong')).status()).toBe(401)
      expect((await request.get('/')).status()).toBe(200)

      await page.goto('/?token=definitely-wrong')
      await expect(page.getByTestId('react-shell')).toHaveCount(0)
    })
  })

  test.describe('API 与 /ws 的呈递方式', () => {
    test('API 认 Authorization: Bearer；错 token 与无凭据 401', async ({ request }) => {
      const bearer = { Authorization: `Bearer ${TOKEN}` }
      expect((await request.get('/api/summary', { headers: bearer })).status()).toBe(200)
      expect((await request.get('/api/summary', { headers: { Authorization: 'Bearer nope' } })).status()).toBe(401)
      expect((await request.get('/api/summary')).status()).toBe(401)

      // Bearer 认出的身份恒为 root、没有用户名。
      const me = await (await request.get('/api/auth/me', { headers: bearer })).json()
      expect(me).toEqual({ mode: 'token', authenticated: true, username: null, role: 'root' })
    })

    test('/ws 升级：未认证 401；?token= 与已换发的 cookie 都 101', async ({ request }) => {
      expect(await wsUpgradeProbe(backendOrigin())).toBe(401)
      expect(await wsUpgradeProbe(backendOrigin(), { path: `/ws?token=${TOKEN}` })).toBe(101)

      // 根路径换发的 cookie 之后足以升级 `/ws`，无需再带 `?token=`。
      const exchanged = await request.get(`/?token=${TOKEN}`)
      expect(exchanged.status()).toBe(200)
      const cookie = sessionCookieValue(setCookieHeader(exchanged))
      expect(cookie).not.toBeNull()
      expect(
        await wsUpgradeProbe(backendOrigin(), {
          headers: { Cookie: `sebas_webui_session=${cookie}` },
        }),
      ).toBe(101)
    })
  })

  test.describe('没有用户库', () => {
    test('用户面与登录/登出端点一律 404', async ({ request }) => {
      const bearer = { Authorization: `Bearer ${TOKEN}` }
      expect((await request.get('/api/users', { headers: bearer })).status()).toBe(404)
      expect(
        (
          await request.post('/api/users', {
            headers: bearer,
            data: { username: 'nope', password: 'nope-pass-123', role: 'member' },
          })
        ).status(),
      ).toBe(404)
      expect(
        (
          await request.post('/api/auth/login', {
            data: { username: 'nope', password: 'nope' },
          })
        ).status(),
      ).toBe(404)
      expect((await request.post('/api/auth/logout', { headers: bearer })).status()).toBe(404)
    })

    test('设置面没有用户分区（token 模式不注册用户管理面）', async ({ page }) => {
      await page.goto(`/?token=${TOKEN}`)
      await expect(page.getByTestId('react-shell')).toBeVisible({ timeout: 15_000 })

      const shell = new ReactShell(page)
      await shell.openSettings()
      const settings = new ReactSettings(page)
      await expect(settings.section('用户')).toHaveCount(0)
      await expect(settings.section('模型')).toBeVisible()
      await expect(settings.section('通用')).toBeVisible()
    })
  })
})
