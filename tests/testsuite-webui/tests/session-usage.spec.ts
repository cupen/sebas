/**
 * Journey — 会话级 token 用量可见（add-webui-round7-gaps 1.2，tasks.md 1.2）。
 *
 * 功能：会话用量呈现 / 对应 delta：usage-statistics「会话级 token 用量可见」
 *
 * own-sebas-agent 5d-1：退役的 fake-claude 曾按成功回合序号递增携带 usage
 * （第 n 个成功回合 result 帧 in 100n / out 10n），该载体随 claude 驱动一并
 * 退役；工作区构建的通用 ACP 桩 fake-acp-agent 从不发 UsageUpdate，沙箱里
 * 没有带 token 计数的 agent。因此本文件钉的是 spec 的诚实半边：未上报的
 * 会话如实呈现「token 未上报」，绝不伪造 0（引擎卡态记 usage_reported 事实，
 * 快照按它门控——「{0,0} 冒充已上报」缺陷已修）。原先「两回合累计严格增长」
 * 的正向旅程暂无浏览器级载体（引擎累计逻辑由单测 / 集成覆盖）；桩日后若
 * 长出 usage 触发词，可在此恢复正向断言。
 *
 * 两个载体都覆盖：沙箱缺省 agent（claude）与显式 ACP agent（fakeacp，带
 * 模型面）。芯片（data-testid="composer" 内的 Tag）数据源是引擎随会话快照
 * 透传的 usage（detail / summary / 相位帧三处同源）。
 */
import { expect, test } from '@playwright/test'
import {
  createSession,
  ErrorCollector,
  FocusedSession,
  waitStatus,
} from './helpers/index'

/** 会话 composer 的用量芯片（React 以 Tag 呈现累计）。 */
function usageChip(page: import('@playwright/test').Page) {
  return page.getByTestId('composer').getByText(/^(入 \d+ · 出 \d+|token 未上报)$/)
}

test.describe('会话用量呈现', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('未上报 token 的 agent 如实呈现', () => {
    test('default claude (ACP stub) session shows the unreported chip, never a fabricated 0', async ({
      page,
    }) => {
      const t = Date.now()
      const detail = new FocusedSession(page)

      const key = await createSession(page.request, { prompt: `usage-default-${t}` })
      await waitStatus(page.request, key, ['done'])
      await page.goto(`/sessions/${key}`)
      await expect(detail.host).toBeVisible()

      const chip = usageChip(page)
      await expect(chip).toBeVisible({ timeout: 15_000 })
      // spec「明确显示未上报/不可得语义，而非 0」：文案即合同，绝不显示伪造的 0。
      await expect(chip).toHaveText('token 未上报')

      expect(collector.clean()).toEqual([])
    })

    test('fakeacp session shows the unreported chip, never a fabricated 0', async ({ page }) => {
      const t = Date.now()

      const key = await createSession(page.request, { prompt: `acp-usage-${t}`, agent: 'fakeacp' })
      await waitStatus(page.request, key, ['done'])
      await page.goto(`/sessions/${key}`)
      const chip = usageChip(page)
      await expect(chip).toBeVisible({ timeout: 15_000 })

      // spec「明确显示未上报/不可得语义，而非 0」：文案即合同，绝不显示伪造的 0。
      await expect(chip).toHaveText('token 未上报')

      expect(collector.clean()).toEqual([])
    })
  })
})
