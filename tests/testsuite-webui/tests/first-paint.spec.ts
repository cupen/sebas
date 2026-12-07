/**
 * Journey 3.1 — first paint (spec: 首屏与 reachability).
 *
 * 功能：工作台首屏 / 子功能：首屏结构与 reachability
 *
 * Opens the root path in the single-process sandbox and asserts the workbench
 * renders its structural surface (project rail, composer, project header)
 * and that reachability shows the sandbox's REAL execution state: the sole
 * workbench process is connected (no "core not connected" banner), acp is
 * available, and the built-in slot (`sebas`) availability follows the
 * provider registry — when unreachable its cause points at the configuration
 * surface (设置 → 模型), never at installation or env var names.
 */
import { expect, test } from '@playwright/test'
import {
  AppShell,
  ensureSceneProject,
  ErrorCollector,
  ProjectRail,
  resetState,
  Workbench,
} from './helpers/index'

test.describe('工作台首屏', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('首屏结构与 reachability', () => {
    test('renders rail, composer and honest reachability', async ({ page }) => {
      const shell = new AppShell(page)
      const rail = new ProjectRail(page)
      const workbench = new Workbench(page)

      // Deterministic base: no sessions (closing clears the focus pointer),
      // no projects — independent of journey ordering and retry leftovers.
      await resetState(page.request)

      await page.goto('/')
      await expect(shell.brand).toBeVisible()
      await expect(rail.host).toBeVisible()
      await expect(workbench.host).toBeVisible()
      // workbench-interaction-polish 4.1：composer 纯跟随化——无聚焦时给
      // 显式提示，不渲染任何创建控件。React's home is a stats/focus card
      // with an AntD Empty ("还没有聚焦会话"), no composer at all.
      await expect(workbench.noFocusHint).toBeVisible()
      await expect(workbench.noFocusHint).toContainText('还没有聚焦会话')
      await expect(workbench.composerTextarea).toHaveCount(0)
      await expect(workbench.submitControl).toHaveCount(0)
      await expect(workbench.modelChip).toHaveCount(0)

      // No project registered in a fresh sandbox → honest empty rail.
      await expect(rail.host.getByText('还没有项目')).toBeVisible()
      // Workbench header states the no-project truth.
      await expect(workbench.noProjectSelected).toBeVisible()
      // Nothing focused → the current-focus card carries the empty state.
      await expect(workbench.emptyStream).toBeVisible()
      await expect(workbench.emptyStream).toContainText('还没有聚焦会话')

      // Reachability, honest form: core connected (no warning banner).
      await expect(workbench.reachabilityWarning).toBeHidden()

      // D4 honest absence: with no focused session there is no submit
      // control anywhere (already asserted above) — and no model chip.

      expect(collector.clean()).toEqual([])
    })

    test('the creation dialog is the only agent choice and marks the built-in sebas slot honestly', async ({
      page,
    }) => {
      const rail = new ProjectRail(page)

      await resetState(page.request)
      const { name: projectName } = await ensureSceneProject(page.request)
      await page.goto('/')
      await expect(rail.host).toBeVisible()

      await rail.openNewSessionDialog(projectName)

      // （own-sebas-agent 5.2）内置槽位执行体是进程内 `sebas` 内核（display
      // `sebas`，恒在目录首行）。诚实性合同是「下拉行的可用态 = catalog 的
      // 真实可达态」：可达性按 provider 注册表判定，不探测二进制。不把某台
      // 机器的 provider 配置固化进断言——先取 /api/agents 真值，再核对 UI
      // 与之一致。
      const agentSelect = rail.newSessionDialog().getByRole('combobox', { name: 'Agent' })
      await agentSelect.click()
      const catalog = (await (await page.request.get('/api/agents')).json()) as {
        agents: Array<{ id: string; display: string; reachable: boolean }>
      }
      const builtinKind = catalog.agents.find((entry) => entry.id === 'sebas')
      expect(builtinKind).toBeTruthy()
      expect(builtinKind?.display).toBe('sebas')
      const builtinOption = page
        .locator('.ant-select-dropdown:not(.ant-select-dropdown-hidden)')
        .locator('.ant-select-item-option')
        .filter({ hasText: /^sebas/ })
      await expect(builtinOption).toContainText('sebas')
      if (builtinKind?.reachable === false) {
        await expect(builtinOption).toHaveClass(/ant-select-item-option-disabled/)
        // spec webui「不可用 agent 的禁用提示如实且指向启用条件」：不可达
        // cause 只指向配置面（设置 → 模型），不提安装 / 二进制 / 环境变量名。
        await expect(builtinOption).toContainText('设置 → 模型')
        await expect(builtinOption).not.toContainText('安装')
        await expect(builtinOption).not.toContainText('设置 → Agent')
        await expect(builtinOption).not.toContainText('SEBAS_AGENT_PROVIDER_API_KEY')
      } else {
        // 可达即不置灰（置灰就是说谎），也不携带不可达 cause 文案。
        await expect(builtinOption).not.toHaveClass(/ant-select-item-option-disabled/)
        await expect(builtinOption).not.toContainText('不可达')
        await expect(builtinOption).not.toContainText('设置 → 模型')
      }

      // 目录不可得（沙箱无 provider 目录）→ 显式说明，不渲染空下拉。
      await expect(
        rail.newSessionDialog().getByText(/模型目录不可用/).first(),
      ).toBeVisible()
      await expect(
        rail.newSessionDialog().getByRole('combobox', { name: '模型' }),
      ).toBeDisabled()

      // 取消：什么都不创建（[role="dialog"] 关闭后仍留在 DOM，断言隐藏）。
      await rail.cancelNewSessionDialog()
      await expect(rail.newSessionDialog()).toBeHidden()

      expect(collector.clean()).toEqual([])
    })
  })
})
