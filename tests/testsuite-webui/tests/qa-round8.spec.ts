/**
 * fix-webui-qa-round8 的两条契约留痕旅程（默认沙箱装配，端口 9899，
 * ACP 载体 = fake-acp-agent）：
 *
 * 1. permission-flow「升级决策的可见降级」（tasks 1.x 浏览器半边）：ACP
 *    审批卡提交「上抛」→ 转录落 `escalate_downgrade` 中性系统条目（降级
 *    语义 + 工具名 + 操作者原因原文），工具照常执行——降级不再静默；
 *    顺带钉住 agent-workbench「编码会话标识展示友好化」的审批面板展示位
 *    （4.4）：卡片会话 chip 是「渠道 · 本地段」，不带 `%00`。
 *
 * 2. agent-workbench「会话内模型切换留痕」（tasks 5.2 浏览器半边，ACP）：
 *    中程切模型成功后转录落 `model_change` 系统条目（含新旧模型名）。
 *    native 半边在 qa-round8-native.spec.ts（native 装配）。
 *
 * escalate 的确定性基座与 permission.spec.ts 同款：`perm` 触发词经
 * `session/request_permission` 闸门泊车出卡，页面先落座（WS 在场）再触发。
 */
import { expect, test } from '@playwright/test'
import {
  createSession,
  ErrorCollector,
  FocusedSession,
  getSession,
  resetState,
  ReviewCards,
  waitStatus,
} from './helpers/index'

test.describe('fix-webui-qa-round8 契约留痕与管理面', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('升级决策的可见降级（permission-flow）', () => {
    test('ACP 审批卡提交「上抛」：转录落降级留痕条目（含原因），工具照常执行', async ({
      page,
    }) => {
      const detail = new FocusedSession(page)
      const cards = new ReviewCards(page)

      await resetState(page.request)
      const key = await createSession(page.request, { prompt: 'idle' })
      await waitStatus(page.request, key, ['done'])
      await page.goto(`/sessions/${key}`)
      await expect(detail.host).toBeVisible()
      await detail.sendFollowUp('perm')

      await expect(cards.all().first()).toBeVisible({ timeout: 15_000 })

      // 审批卡由 React 以 role=alertdialog（aria-label 点名工具）呈现。
      await expect(cards.card()).toHaveAccessibleName(/待审批 Bash/)
      // React 审批卡尚未提供「上抛 + 原因」控件（实现缺口）：按语义寻找原因
      // 输入与上抛按钮；缺席时本断言如实失败，不删除旅程。
      const reason = cards.card().getByRole('textbox', { name: /原\s*因/ })
      await expect(reason).toBeVisible({ timeout: 10_000 })
      await reason.fill('need sudo once')
      await cards.card().getByRole('button', { name: /上\s*抛|升级/ }).click()
      await expect(cards.all()).toHaveCount(0, { timeout: 15_000 })

      // 转录的可见降级条目：中性系统条目点名降级语义、工具名与原因原文。
      const entry = page
        .getByTestId('react-transcript')
        .locator('[data-unit-key]', { hasText: '审批降级' })
      await expect(entry).toBeVisible({ timeout: 15_000 })
      await expect(entry).toContainText('仅放行一次')
      await expect(entry).toContainText('Bash')
      await expect(entry).toContainText('need sudo once')

      // 工具执行有痕：降级后的 allow_once 真的放行——'perm done' 落折叠体，
      // 回合照常收尾。
      await detail.expectFoldedText('perm done')
      await detail.expectStatus('done')

      expect(collector.clean()).toEqual([])
    })
  })

  test.describe('会话内模型切换留痕（agent-workbench，ACP 半边）', () => {
    // （fix-webui-qa-round8 5.2 review 转正，2026-10-02）此前的缺陷钉子
    // （test.fail）已随引擎修复转正：apply_event 的 ModelChanged 分支收敛
    // 调用 `apply_model_changed`（映射更新 + `model_change` 条目 + publish
    // 一处），泵的流式臂与 dispatch_acp_event 直达线两条到达线都落条目，
    // 与该函数 docstring 的既有声明对齐。本旅程钉的就是「泵线也留痕」这层
    // 接线（单测直调 apply_model_changed 盖不住它）。
    test('中程切模型成功后转录落 model_change 条目，含新旧模型名', async ({ page }) => {
      await resetState(page.request)
      // own-sebas-agent 5.4：claude 档不再通告模型面（通用 ACP 桩无
      // configOptions），有模型面的载体改用 fakeacp（bad-model/ok-model，
      // 初值 = 首位 bad-model）。
      const key = await createSession(page.request, { prompt: 'model entry', agent: 'fakeacp' })
      await waitStatus(page.request, key, ['done'])

      // 先等 wire 帧观察覆盖 spawn 初值（fakeacp 广告初值 bad-model）——
      // 切换条目的 from 才有确定值。
      await expect
        .poll(async () => (await getSession(page.request, key)).detail?.current_model, {
          timeout: 15_000,
          intervals: [250],
        })
        .toBe('bad-model')

      const resp = await page.request.post(`/api/sessions/${key}/model`, {
        data: { model_id: 'ok-model' },
      })
      expect(resp.ok()).toBe(true)
      await expect
        .poll(async () => (await getSession(page.request, key)).detail?.current_model, {
          timeout: 15_000,
          intervals: [250],
        })
        .toBe('ok-model')

      // 转录留痕：模型已切换 bad-model → ok-model（桩的 session/new 观察若也
      // 落一条 from=null 的条目，它不含 ok-model——按 hasText 精确锁定本次切换）。
      await page.goto(`/sessions/${key}`)
      const entry = page
        .getByTestId('react-transcript')
        .locator('[data-unit-key]', { hasText: 'ok-model' })
        .filter({ has: page.getByText('模型', { exact: true }) })
      await expect(entry).toBeVisible({ timeout: 15_000 })
      await expect(entry).toContainText('bad-model')
      await expect(entry).toContainText('ok-model')

      expect(collector.clean()).toEqual([])
    })
  })

  test.describe('全部会话页有固定入口（agent-workbench 4.3）', () => {
    test('项目树的「历史」组头链接区导航到 /sessions 总览页（归档为空也在场）', async ({
      page,
    }) => {
      await resetState(page.request)
      await page.goto('/')
      // React 壳把总览入口放在主导航（常驻，归档为空也可达）。
      const link = page
        .getByRole('navigation', { name: '主导航' })
        .getByRole('button', { name: '会话总览' })
      await expect(link).toBeVisible({ timeout: 10_000 })
      await link.click()
      // SPA 路由（history pushState）：总览页宿主上屏即达。
      await expect(page.getByTestId('sessions-page')).toBeVisible({ timeout: 10_000 })

      expect(collector.clean()).toEqual([])
    })
  })
})
