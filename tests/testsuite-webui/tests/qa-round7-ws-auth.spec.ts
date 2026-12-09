/**
 * Journey — `/ws` 的鉴权闸（restore-webui-auth；`auth = "rbac"`）。
 *
 * Runs ONLY under playwright.auth.config.ts（TESTSUITE_AUTH=rbac，端口 9898，
 * 沙箱内预置 root `AUTH_ADMIN`）。
 *
 * 钉住的合同：
 *   1. 未认证的 `/ws` 升级**在建立 socket 之前**被拒（原始 HTTP 握手拿 401，
 *      不是「连上再关」）；登录页停留期间浏览器也不反复撞升级端点（至多一条
 *      模块装载的首连失败）。
 *   2. 已登录会话的 socket 可用：原始握手 101，且浏览器里的实时链路真通——
 *      对既有会话经 API 追加一条消息，agent 回复**不经刷新**上屏（只能走 WS
 *      turn.append 推送）。
 *
 * retries: 0 —— 重连/鉴权语义缺陷不得被 retry 掩盖。
 */
import { expect, test } from '@playwright/test'
import {
  AUTH_ADMIN,
  authLoginRaw,
  backendOrigin,
  createSession,
  ErrorCollector,
  Login,
  ReactShell,
  ReactWorkbench,
  sendMessage,
  wsUpgradeProbe,
} from './helpers/index'

test.describe('未认证 /ws 升级被拒 + 登录后 socket 可用', () => {
  test.describe.configure({ retries: 0 })

  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.afterEach(() => {
    // 登录页那一条模块装载首连失败是明文允许的既有形状（ErrorCollector 对
    // ws://127.0.0.1 的 close 噪音有窄过滤），此处只挡 pageerror。
    expect(collector.pageErrors).toEqual([])
  })

  test('未认证 /ws 升级被拒（401），登录页停留期也不反复撞升级端点', async ({ page }) => {
    test.setTimeout(60_000)

    // 原始握手：服务端在升级前拒绝，不存在「连上再关」的 socket。
    expect(await wsUpgradeProbe(backendOrigin())).toBe(401)

    // 浏览器半边：停在登录页时不得周期性重试升级（鉴权闸上闸后静默等待）。
    const wsFailures: string[] = []
    page.on('console', (msg) => {
      if (
        msg.type() === 'error' &&
        /WebSocket connection to 'ws:\/\/127\.0\.0\.1:\d+\/ws'/.test(msg.text())
      ) {
        wsFailures.push(msg.text())
      }
    })

    await page.goto('/')
    const login = new Login(page)
    await expect(login.host).toBeVisible({ timeout: 15_000 })
    await page.waitForTimeout(10_000)
    expect(
      wsFailures.length,
      `unauthenticated login page must not repeatedly hit the /ws upgrade (got ${wsFailures.length}): ${JSON.stringify(wsFailures)}`,
    ).toBeLessThanOrEqual(1)
  })

  test('登录后的会话 socket 可用：握手 101 + agent 回复实时上屏（无刷新）', async ({
    page,
    request,
  }) => {
    // API 侧独立登录（request fixture 不带浏览器的 cookie）。
    const session = await authLoginRaw(request, { ...AUTH_ADMIN })
    expect(session.status).toBe(200)
    expect(session.cookie).not.toBeNull()
    // 同一张会话 cookie 让原始握手升级成功。
    expect(
      await wsUpgradeProbe(backendOrigin(), {
        headers: { Cookie: `sebas_webui_session=${session.cookie}` },
      }),
    ).toBe(101)

    const key = await createSession(request, { prompt: 'ws round7' })
    await sendMessage(request, key, 'hello')

    // UI 侧登录进工作台。
    await page.goto('/')
    const login = new Login(page)
    await expect(login.host).toBeVisible({ timeout: 15_000 })
    await login.login(AUTH_ADMIN.username, AUTH_ADMIN.password)
    await expect(new ReactShell(page).app).toBeVisible({ timeout: 15_000 })

    // WS 已建立：断线驻留横幅缺席（Shell 只在 ready 态 setWsDown——
    // 「服务器连接已断开…」横幅驻留即 WS 未建立的信号）。
    const disconnected = page.getByText(/服务器连接已断开/)
    await expect(disconnected).toHaveCount(0)

    // 深链聚焦会话；首屏渲染走初始拉取，之后的增量只能来自 WS 推送。
    const workbench = new ReactWorkbench(page)
    await page.goto(`/sessions/${key}`)
    await expect(workbench.unitWith('world').first()).toBeVisible({ timeout: 20_000 })
    await expect(workbench.composerTextarea).toBeVisible()
    const before = await workbench.units.count()

    // 实时事件链路：页面已就位后经 API 追加一条消息，其气泡**不经刷新**上屏
    // ——只能走 WS turn.append 推送。
    await sendMessage(request, key, 'realtime probe')
    await expect
      .poll(async () => workbench.units.count(), { timeout: 20_000 })
      .toBeGreaterThan(before)
    await expect(disconnected).toHaveCount(0)
  })
})
