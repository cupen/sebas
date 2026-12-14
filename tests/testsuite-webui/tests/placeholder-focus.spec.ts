/**
 * 聚焦即拉起（sebas-8gtb）：0-turn 占位在打开会话时由聚焦前端
 * fire-and-forget 调用 `POST /api/sessions/{key}/activate`，后台拉起子进程。
 *
 * 此前 React 聚焦面板从不调用 activate，ACP 占位会永久停在 starting（且
 * 启动中禁用停止），首条消息是唯一逃生口。
 *
 * 回归口径：建会话与 API 读详情都不拉起子进程（聚焦前仍是 starting 前提）；
 * 只有页面聚焦后行相位离开 starting，且空 prompt 激活不跑首轮（零条目）。
 */
import { expect, test } from '@playwright/test'
import { createSession, getSession, listSessions, resetState } from './helpers/index'

test.describe('聚焦即拉起', () => {
  test('opening a 0-turn placeholder starts its child without an explicit activate call', async ({
    page,
    request,
  }) => {
    await resetState(request)
    const key = await createSession(request, { prompt: null })
    // 建会话与 API 读详情都不拉起子进程：聚焦前它仍是 starting 占位。
    const before = await getSession(request, key)
    expect(before.detail?.status_slug).toBe('starting')

    // 仅凭前端聚焦（WorkbenchHome → POST /activate）拉起子进程。
    await page.goto(`/sessions/${key}`)
    await expect
      .poll(
        async () =>
          (await listSessions(request)).find((row) => row.encoded_key === key)?.status_slug ??
          null,
        { timeout: 20_000 },
      )
      .not.toBe('starting')

    // 空 prompt 激活不跑首轮：转录保持空。
    const after = await getSession(request, key)
    expect(after.detail?.entries ?? []).toHaveLength(0)
  })
})
