/**
 * Journey — fix-webui-qa-round14 的浏览器半边（webui / agent-workbench 增量）。
 * Runs in the MAIN suite (single-process sandbox, port 9899). 单测已有的组件
 * 半边之外，这里以真实后端 + 真渲染钉三件只有浏览器能证明的事：
 *
 *  1. 「Session creation rejections are surfaced」：创建提交被类型化拒绝
 *     （容量满文案形状）→ notice 层 toast + 对话框内联错误就地呈现，浏览器
 *     留在工作台、无幻影 /sessions/<key> URL。容量=32 在沙箱不可达，用
 *     Playwright route 拦截返回后端 `rejection_response` 的真实错误形状
 *     （{"error": SessionRejection Display}）——GUI 黑盒只关心呈现半边，
 *     拒绝文案本身是后端单测钉过的字面量。
 *  2. 「History group expanded state persists」：展开 → reload 仍展开；
 *     收起 → reload 仍收起（缺省收起，真 localStorage + 真刷新）。
 *  3. 「Creation dialog accepts an optional session title」：带 title 创建 →
 *     rail 行即显该名（创建后立即重命名兜底链，免单独改名步骤）。
 */
import { expect, test } from '@playwright/test'
import {
  ensureSceneProject,
  ErrorCollector,
  ProjectRail,
  resetState,
} from './helpers/index'

let collector: ErrorCollector
test.beforeEach(({ page }) => {
  collector = new ErrorCollector(page)
})
test.afterEach(() => {
  expect(collector.pageErrors).toEqual([])
  expect(collector.consoleErrors).toEqual([])
})

const CAPACITY_MESSAGE = '会话数已达上限 32'

test.describe('创建失败的类型化拒绝呈现（round14 2.1，webui delta）', () => {
  test('容量拒绝：notice 上屏 + 对话框就地报错 + 无幻影会话 URL', async ({ page, request }) => {
    await resetState(request)
    await ensureSceneProject(request)

    // 拦截创建 POST：返回后端容量拒绝的真实错误形状（400 + {"error"}）。
    await page.route('**/api/sessions', async (route) => {
      if (route.request().method() !== 'POST') return route.continue()
      await route.fulfill({
        status: 400,
        contentType: 'application/json',
        body: JSON.stringify({ error: CAPACITY_MESSAGE }),
      })
    })

    await page.goto('/')
    const rail = new ProjectRail(page)
    const { name: projectName } = await ensureSceneProject(request)
    await rail.ensureProjectExpanded(projectName)
    await rail.openNewSessionDialog(projectName)
    await rail.pickDialogAgent('claude')
    await rail.confirmNewSessionDialog()

    // 类型化文案经 notice 层上屏（操作者在动作点上得到显式失败反馈）。
    await expect(
      page.getByRole('alert').filter({ hasText: CAPACITY_MESSAGE }),
    ).toBeVisible({ timeout: 10_000 })
    // 对话框保持打开、内联错误就地呈现同一文案（不假装创建成功）。
    // 注意 [role="dialog"] 的宿主元素在 top layer 里读作 hidden——可见性断言
    // 落在渲染内容（heading / 内联错误）上，与 ProjectRail helper 同纪律。
    const dialog = rail.newSessionDialog()
    await expect(
      dialog.locator('h2, [role="heading"]').first(),
    ).toBeVisible({ timeout: 10_000 })
    await expect(dialog.getByRole('alert')).toContainText(CAPACITY_MESSAGE, {
      timeout: 10_000,
    })
    // 无幻影 URL：浏览器留在工作台，历史里没有 /sessions/<key>。
    expect(new URL(page.url()).pathname).toBe('/')

    await page.unroute('**/api/sessions')
  })
})

test.describe('rail 历史组展开态持久（round14 4.4，agent-workbench delta）', () => {
  test('展开 → reload 仍展开；收起 → reload 仍收起（缺省收起）', async ({ page, request }) => {
    await resetState(request)
    await page.goto('/')
    const rail = new ProjectRail(page)
    await expect(rail.host).toBeVisible({ timeout: 15_000 })

    const head = rail.historyToggle

    // 缺省收起（全新上下文 = 无存储记录）。
    await expect(head).toBeVisible({ timeout: 15_000 })
    await expect(head).toHaveAttribute('aria-expanded', 'false')

    // 展开：toggle 即写 localStorage。
    await head.click()
    await expect(head).toHaveAttribute('aria-expanded', 'true')

    // reload：展开态恢复（D-1-1 不再回弹）。
    await page.reload()
    await expect(rail.host).toBeVisible({ timeout: 15_000 })
    await expect(rail.historyToggle).toHaveAttribute('aria-expanded', 'true', {
      timeout: 15_000,
    })

    // 收起：记录随 toggle 移除，reload 后回到缺省收起。
    await rail.historyToggle.click()
    await expect(rail.historyToggle).toHaveAttribute('aria-expanded', 'false')
    await page.reload()
    await expect(rail.host).toBeVisible({ timeout: 15_000 })
    await expect(rail.historyToggle).toHaveAttribute('aria-expanded', 'false', {
      timeout: 15_000,
    })
  })
})

test.describe('创建弹窗可选预命名（round14 4.7，agent-workbench delta）', () => {
  test('带 title 创建：rail 行即显该名，免单独改名步骤', async ({ page, request }) => {
    test.setTimeout(60_000)
    await resetState(request)
    const { name: projectName } = await ensureSceneProject(request)

    await page.goto('/')
    const rail = new ProjectRail(page)
    await rail.ensureProjectExpanded(projectName)
    await rail.openNewSessionDialog(projectName)
    await rail.pickDialogAgent('claude')

    // React 创建弹窗尚未提供「可选标题」输入（实现缺口）：按语义寻找标题
    // 字段；缺席时本断言如实失败，不删除旅程。
    const titleInput = rail
      .newSessionDialog()
      .getByRole('textbox', { name: /标\s*题/ })
    await titleInput.click()
    await titleInput.pressSequentially('gui-round14-titled')
    await rail.confirmNewSessionDialog()

    // 占位会话以该名出现在 rail（创建后立即重命名兜底链的可见半边）。
    await expect(rail.sessionItem('gui-round14-titled')).toBeVisible({ timeout: 15_000 })
  })
})
