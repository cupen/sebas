/**
 * Journey — Settings → Agents 统一目录与 ACP 启动定义的浏览器级收口
 * （add-claude-model-slots 4.1/4.2/4.3/5.3 → own-sebas-agent 5.4 改写）。
 *
 * own-sebas-agent 5.4：`driver = "claude"` 驱动与 `[acp.agents.<name>.models]`
 * 档位表都已退役（模型面由 agent 自身的 `configOptions` 广告）。因此本文件
 * 原来覆盖的「claude 档位映射闭环 / PI 内置槽位」两条旅程没有产品对应面，
 * 改写为通用 ACP 启动定义的三条旅程：
 *
 *   1. 统一目录形态：内置 `sebas` 行恒在且只读（无编辑/删除/安装）；config
 *      种子 claude 行可达 + 可编辑 + 可删除；未装配方行（OpenCode）与已装
 *      行同列，行内「安装」按钮——独立配方区块不再存在。
 *   2. 启动定义回填与部分更新：编辑表单以存量值预填（显示名 / 工作目录 /
 *      完整 argv 命令框），非 opencode 预设的 agent 落在「自定义 ACP 命令」；
 *      改命令框保存 → driver/path 不动、只改提交面；切回「保持现有启动定义」
 *      → 存量参数回到参数区（同一份参数只有一个落点）。
 *   3. new-session 联动：任意 agent 在创建对话框里都只有 provider/模型目录
 *      （「模型档位」下拉已随退役装配消失）；确认创建 → 0-turn 会话入册并
 *      绑定该 agent。
 *
 * 专用 agent（slot-acp）随旅程 API 自建自清，不污染种子态（编辑种子 claude
 * 行会把 store 行翻 source=ui，遮蔽 config 种子——测试隔离纪律）。
 */
import { expect, test, type APIRequestContext } from '@playwright/test'
import fs from 'node:fs'
import path from 'node:path'
import {
  ErrorCollector,
  ProjectRail,
  SettingsModal,
  ensureSceneProject,
  getSession,
  listSessions,
  resetState,
} from './helpers'
import { pickSelectOption } from './helpers/pages/react'

const AGENT_ID = 'slot-acp'
const DISPLAY = 'Slot ACP'

/** fake-acp-agent 绝对路径（与 agents.spec 同款；harness 已先构建）。 */
function fakeAcpBin(): string {
  const bin = `fake-acp-agent${process.platform === 'win32' ? '.exe' : ''}`
  let dir = process.cwd()
  for (let depth = 0; depth < 6; depth++) {
    const candidate = path.join(dir, 'target', 'debug', bin)
    if (fs.existsSync(candidate)) return candidate
    const parent = path.dirname(dir)
    if (parent === dir) break
    dir = parent
  }
  throw new Error(`fake-acp-agent not found under ${process.cwd()} — run via invoke testsuite-webui`)
}

/** 轮询会话列表，等「agent_kind 绑定到指定 agent」的 0-turn 占位入册。 */
async function waitForAgentSession(
  request: APIRequestContext,
  agent: string,
): Promise<string | null> {
  let found: string | null = null
  await expect
    .poll(async () => {
      const rows = await listSessions(request)
      const row = rows.find((r) => r.agent_kind === agent)
      found = row?.encoded_key ?? null
      return found
    })
    .not.toBeNull()
  return found
}

test.describe.serial('Settings → Agents 统一目录与 ACP 启动定义', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.afterEach(() => {
    expect(collector.pageErrors).toEqual([])
    expect(collector.consoleErrors).toEqual([])
  })

  test('统一目录：一行一 agent + 安装状态 + 未装配方行内安装入口', async ({ page }) => {
    await page.goto('/')
    const settings = new SettingsModal(page)
    await settings.openViaSidebar()
    await settings.openSection('Agent')

    // 内置 sebas 行：恒在、只读（不可编辑/删除/安装）。
    const builtin = settings.panel
      .getByText('sebas', { exact: true })
      .first()
      .locator('xpath=../..')
    await expect(builtin).toBeVisible()
    await expect(builtin).toContainText('内置')
    await expect(builtin).toContainText('只读')
    await expect(builtin.getByRole('button', { name: /编\s*辑/ })).toHaveCount(0)
    await expect(builtin.getByRole('button', { name: /删\s*除/ })).toHaveCount(0)
    await expect(builtin.getByRole('button', { name: /安\s*装/ })).toHaveCount(0)

    // 已装 ACP 行：可达状态 + 编辑 + 删除（config 种子 claude 行）。
    const claude = settings.panel.getByText('claude', { exact: true }).locator('xpath=../..')
    await expect(claude).toContainText('可达')
    await expect(claude).toContainText('ACP')
    await expect(claude.getByRole('button', { name: /编\s*辑/ })).toBeVisible()
    await expect(claude.getByRole('button', { name: /删\s*除/ })).toHaveCount(1)

    // 未装配方行与已装行同列（统一目录，无独立配方区块）：至少一条配方行
    // 带「未安装」徽标与安装按钮。
    const uninstalled = settings.panel.getByText('未安装', { exact: true })
    const recipeCount = await uninstalled.count()
    expect(recipeCount).toBeGreaterThanOrEqual(1)
    const firstRecipe = uninstalled.first().locator('xpath=../..')
    await expect(firstRecipe.getByRole('button', { name: /安\s*装/ })).toBeVisible()

    await settings.close()
  })

  test('启动定义回填与部分更新：编辑表单以存量值预填，保存不动 driver/path', async ({
    page,
    request,
  }) => {
    await resetState(request)
    // 重跑自愈：清掉同名残留。
    expect((await request.delete(`/api/agents/${AGENT_ID}`)).status()).toBeLessThan(500)

    const workDir = path.join(process.cwd(), 'target')
    const created = await request.post('/api/agents', {
      data: {
        id: AGENT_ID,
        driver: 'acp',
        path: fakeAcpBin(),
        args: ['--scenario', 'empty'],
        display: DISPLAY,
        work_dir: workDir,
      },
    })
    expect(created.ok()).toBe(true)

    await page.goto('/')
    const settings = new SettingsModal(page)
    await settings.openViaSidebar()
    await settings.openSection('Agent')
    const row = settings.panel.getByText(AGENT_ID, { exact: true }).locator('xpath=../..')
    await expect(row).toBeVisible({ timeout: 10_000 })
    await expect(row).toContainText(DISPLAY)
    await row.getByRole('button', { name: /编\s*辑/ }).click()
    const dialog = page.getByRole('dialog', { name: `编辑 agent：${AGENT_ID}` })
    await expect(dialog.getByRole('button', { name: /保\s*存/ })).toBeVisible()

    // 存量值预填（agent-settings「编辑表单以存储值预填」明文）：显示名、
    // 工作目录，以及**完整 argv**（path + 全部参数）在命令框里——非 opencode
    // 预设的 agent 直接落在「自定义 ACP 命令」，argv[0] 不会被硬编码覆盖。
    await expect(dialog.getByLabel('agent 显示名')).toHaveValue(DISPLAY)
    await expect(dialog.getByLabel('工作目录')).toHaveValue(workDir)
    await expect(dialog.getByLabel('ACP 命令')).toHaveValue(`${fakeAcpBin()} --scenario empty`)
    await expect(dialog.getByLabel('启动参数')).toHaveValue('')
    await expect(
      dialog.locator('.ant-select-content').filter({ hasText: '自定义 ACP 命令' }),
    ).toBeVisible()

    // 改命令框里的参数（部分更新语义）：driver/path 保留存量。
    await dialog.getByLabel('ACP 命令').fill(`${fakeAcpBin()} --delta-gap-ms 500`)
    await dialog.getByRole('button', { name: /保\s*存/ }).click()
    await expect(settings.panel.getByRole('alert')).toContainText(`已更新 ${AGENT_ID}`)

    // API 同框：args 更新，driver 仍是 acp、path 未被覆盖。
    const catalog = (await (await request.get('/api/agents')).json()) as {
      agents: Array<{ id: string; driver_raw?: string; path_raw?: string; args?: string[] }>
    }
    const entry = catalog.agents.find((a) => a.id === AGENT_ID)
    expect(entry?.driver_raw).toBe('acp')
    expect(entry?.path_raw).toBe(fakeAcpBin())
    expect(entry?.args).toEqual(['--delta-gap-ms', '500'])

    // 重开表单：预填跟随新值（不恢复旧值）。
    await row.getByRole('button', { name: /编\s*辑/ }).click()
    await expect(dialog.getByRole('button', { name: /保\s*存/ })).toBeVisible()
    await expect(dialog.getByLabel('ACP 命令')).toHaveValue(`${fakeAcpBin()} --delta-gap-ms 500`)

    // 切到「保持现有启动定义」：命令框收起，存量参数回到参数区（同一份参数
    // 只有一个落点，不会被写两遍）。
    await pickSelectOption(page, dialog.getByRole('combobox', { name: '启动定义' }), '保持现有启动定义')
    await expect(dialog.getByLabel('ACP 命令')).toHaveCount(0)
    await expect(dialog.getByLabel('启动参数')).toHaveValue('--delta-gap-ms 500')
    await dialog.getByRole('button', { name: /取\s*消/ }).click()
    await expect(dialog).toBeHidden()
    await settings.close()

    expect(collector.clean()).toEqual([])
  })

  test('new-session 联动：任意 agent 只有 provider/模型目录，无「模型档位」面', async ({
    page,
    request,
  }) => {
    await resetState(request)
    const { name: projectName } = await ensureSceneProject(request)
    await page.goto('/')

    const rail = new ProjectRail(page)
    await rail.openNewSessionDialog(projectName)
    const dialog = rail.newSessionDialog()
    const agentSelect = dialog.getByRole('combobox', { name: 'Agent' })
    // 目录异步拉取：展开后等 slot-acp 进清单（display 是选项标签）。
    await agentSelect.click()
    const agentOption = page
      .locator('.ant-select-dropdown:not(.ant-select-dropdown-hidden) .ant-select-item-option')
      .filter({ hasText: new RegExp(`^${DISPLAY}$`) })
    await expect(agentOption).toBeVisible({ timeout: 10_000 })
    await agentOption.click()

    // 档位面退役：通用 ACP agent 不再有「模型档位」下拉，只剩 provider/模型
    // 目录（沙箱无 provider → 目录不可用，如实置灰）。
    await expect(dialog.getByRole('combobox', { name: /模型档位/ })).toHaveCount(0)
    await expect(dialog.getByRole('combobox', { name: '模型' })).toBeVisible()

    // 内置 sebas 也一样（展示名 = id），恒在目录里。
    await agentSelect.click()
    const agentDropdown = page.locator('.ant-select-dropdown:not(.ant-select-dropdown-hidden)')
    await expect(
      agentDropdown.locator('.ant-select-item-option').filter({ hasText: /^sebas/ }),
    ).toBeVisible()
    await page.keyboard.press('Escape')

    // 回到 slot-acp 确认创建：0-turn 会话入册并绑定。
    await agentSelect.click()
    await agentOption.click()
    await rail.confirmNewSessionDialog()
    await expect(rail.newSessionDialog()).toBeHidden()
    const key = await waitForAgentSession(request, AGENT_ID)
    if (!key) throw new Error('dialog confirm 未产生绑定 slot-acp 的会话')
    const bound = await getSession(request, key)
    expect(bound.detail?.agent_kind).toBe(AGENT_ID)

    // 清理：专用 agent 随旅程离场（种子态不残留）。
    expect((await request.delete(`/api/agents/${AGENT_ID}`)).status()).toBeLessThan(500)
  })
})
