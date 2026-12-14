/**
 * Journey — 丢帧后的重同步收敛（fix-webui-realtime-state 4.3，design D4）。
 *
 * 场景：浏览器错过会话帧（网络抖动 / 订阅落后）后，服务端发出无载荷的
 * `session.resync`。此时客户端不能只补转录增量——rail 的计数与相位同样
 * 由帧驱动，必须一并收敛。
 *
 * 做法：用 Playwright 的 WebSocket 路由挡住 `/ws`，在「丢帧窗口」内丢弃
 * 服务端下发的一切会话帧（等价于广播落后），随后按服务端落后时的同一契约
 * 注入一条 `session.resync` 通知，断言：
 *
 * 1. 计数（rail 未读徽标 = msg_count − 读锚）收敛到服务端最新值；
 * 2. 相位（行状态文案）从丢帧前的「完成」收敛到最新事实「等待你处理」。
 *
 * 断言只读操作者看得见的面（rail 行），服务端真值经 HTTP 取（不当作断言
 * 目标，只当作期望值来源）。
 */
import { expect, test } from '@playwright/test'
import {
  createSession,
  ensureSceneProject,
  ErrorCollector,
  listSessions,
  ProjectRail,
  resetState,
  sendMessage,
  waitListStatus,
} from './helpers/index'

const STATUS = {
  waiting: '等待你处理',
  done: '完成',
} as const

test.describe('实时状态重同步（丢帧后收敛）', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.afterEach(() => {
    expect(collector.clean()).toEqual([])
  })

  test('a resync signal converges the rail count and phase after dropped frames', async ({
    page,
  }) => {
    await resetState(page.request)
    const { id: projectId, name: projectName } = await ensureSceneProject(page.request)
    const key = await createSession(page.request, { prompt: 'hello', projectId })
    // 列表读取不走详情端点：详情读取会顺手把服务端焦点切到该会话，
    // 未读徽标的断言随之失真（helpers 的 focus-safe 约定）。
    await waitListStatus(page.request, key, ['done'], 30_000)

    // WS 截流：默认逐帧转发；`dropping` 打开时整段丢弃服务端帧（丢帧窗口）。
    let dropping = false
    let pageSocket: { send: (message: string) => void } | null = null
    await page.routeWebSocket(/\/ws$/, (ws) => {
      pageSocket = { send: (message) => ws.send(message) }
      const server = ws.connectToServer()
      ws.onMessage((message) => {
        server.send(message)
      })
      server.onMessage((message) => {
        if (dropping) return
        ws.send(message)
      })
    })

    await page.goto('/')
    const rail = new ProjectRail(page)
    await rail.ensureProjectExpanded(projectName)
    // 行名由 label → 首条预览 → 占位符决定（引擎可能给首轮自动标题），
    // 所以按 rail 会话列表里的行定位，而不是按固定文案匹配。
    const row = rail.host.locator('ul li').first()
    await expect(row).toContainText(STATUS.done, { timeout: 15_000 })

    const unread = row.locator('.ant-tag').filter({ hasText: /^\d+$/ })
    const before = (await unread.count()) === 0 ? 0 : Number((await unread.first().innerText()).trim())
    const beforeRows = await listSessions(page.request)
    const beforeCount = beforeRows.find((item) => item.encoded_key === key)?.msg_count ?? 0

    // 丢帧窗口：这一轮的相位/增量帧一条都到不了浏览器。
    dropping = true
    await sendMessage(page.request, key, 'hello again')
    await waitListStatus(page.request, key, ['done'], 30_000)
    const afterRows = await listSessions(page.request)
    const afterCount = afterRows.find((item) => item.encoded_key === key)?.msg_count ?? 0
    const grew = afterCount - beforeCount
    expect(grew).toBeGreaterThan(0)

    // 丢帧期间 rail 停在旧计数（没有重同步就不会自己收敛）。
    if (before > 0) await expect(unread.first()).toHaveText(String(before))

    // 服务端落后时下发的正是这一帧：无载荷的 resync。
    dropping = false
    pageSocket!.send(JSON.stringify({ method: 'session.resync', params: { type: 'session.resync' } }))
    await expect
      .poll(async () => {
        if ((await unread.count()) === 0) return 0
        return Number((await unread.first().innerText()).trim())
      }, { timeout: 15_000 })
      .toBe(before + grew)

    // 相位同源收敛：丢帧窗口中泊车的审批只在服务端推进了相位。
    dropping = true
    await sendMessage(page.request, key, 'perm')
    await waitListStatus(page.request, key, ['waiting'], 30_000)
    await expect(row).toContainText(STATUS.done)

    dropping = false
    pageSocket!.send(JSON.stringify({ method: 'session.resync', params: { type: 'session.resync' } }))
    await expect(row).toContainText(STATUS.waiting, { timeout: 15_000 })
  })
})
