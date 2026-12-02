/**
 * Journey — 免登录直达（single-process workbench）.
 *
 * 单进程形态没有登录页、也没有首启设置页：根路径直达工作台，rail 底部如实
 * 标注「本机 / 免登录」，刷新与重连都不会弹出任何门禁。文件名沿用历史名称，
 * 本文件不再探测任何鉴权 API。
 */
import { expect, test } from '@playwright/test'
import { ErrorCollector } from './helpers/index'

test.describe('免登录直达', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test('the workbench is the homepage and no gate ever appears', async ({ page }) => {
    await page.goto('/')
    const workbench = page.locator(
      ':is([data-testid="workbench-session"],[data-testid="workbench-home"])',
    )
    await expect(workbench).toBeVisible({ timeout: 15_000 })

    // 单进程身份面：rail 底部标注本机 + 免登录，不做任何登录/建户引导。
    const identity = page.locator('[aria-label="本机工作台"]')
    await expect(identity).toContainText('本机')
    await expect(identity).toContainText('免登录')

    // Reload: still the workbench, no gate re-prompt.
    await page.reload()
    await expect(workbench).toBeVisible({ timeout: 15_000 })
    await expect(identity).toContainText('免登录')

    expect(collector.clean()).toEqual([])
  })
})
