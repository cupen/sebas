/**
 * Journey S.x — settings surface (phase-3 tasks S2–S5b).
 *
 * 功能：设置面 / 子功能：只读呈现、provider 管理旅程（core store 承载）
 *
 * 单进程形态下的分区：通用 → 外观 → 模型 → Agent → 技能 → 环境变量 → 关于。
 * About 的 INSTANCE 段来自 /api/about（默认 agent / provider 数 / router 行在
 * 单进程下如实显示「未监听」/ 版本 / 运行时长），BUILD 段来自编译期注入；缺失
 * 构建信息时如实降级为 'unknown'，行不隐藏。Env Vars 是服务端策划的只读清单
 * （敏感项只显示是否已设置，不泄漏值）。Models 段承载 provider 管理
 * （/api/providers* 由 core 状态库提供）：沙箱里 store 真实可写，
 * create/edit/delete 持久化（S5a/S5b）。最小 preset 新建只要 preset + key
 * （实例名默认取 preset 名）；自定义新建要 name + 一个 base URL（存为
 * `base_url_anthropic`，revamp-provider-editor 起只有一个 URL 输入）。
 * 抓取入口住在 provider 编辑器内（models.spec.ts 覆盖）；S5b 钉无 base URL
 * 的诚实无入口形态（不再有 router 代理面）。
 */
import { expect, test } from '@playwright/test'
import {
  cjk,
  ErrorCollector,
  getAbout,
  listRouterProviders,
  pickSelectOption,
  resetState,
  SettingsModal,
} from './helpers/index'

test.describe('设置面', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('只读呈现', () => {
    test('S2 about section shows INSTANCE segment above BUILD, both reconciled to API truth', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      const truth = await getAbout(page.request)
      await page.goto('/')
      await settings.openViaSidebar()
      await settings.openSection('关于')

      // React About 把实例与构建事实合并为一个 dl.facts；逐项对账 /api/about
      // 真值（不锚绝对值：监听地址与运行时随沙箱移动）。
      const facts = settings.panel.locator('dl')
      await expect(facts).toBeVisible({ timeout: 10_000 })
      const row = (label: string) => facts.locator('dt', { hasText: label }).locator('xpath=following-sibling::dd[1]')
      await expect(row('默认 agent')).toContainText(truth.default_agent_kind)
      await expect(row('provider 数')).toContainText(String(truth.provider_count))
      await expect(row('router')).toContainText(truth.router_listen ?? '未监听')
      await expect(row('版本')).toContainText(truth.version)
      await expect(row('运行时长')).not.toBeEmpty()
      await expect(row('构建时间')).toContainText(truth.build_time)
      await expect(row('Git')).toContainText(
        `${truth.git_branch} · ${truth.git_hash}`,
      )
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('S3 env table renders placeholder semantics under Env Vars', async ({ page }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      await page.goto('/')
      await settings.openViaSidebar()
      // split-env-vars-settings-section D4：Env 表自 Generic 迁出，住底部
      // 只读组「Env Vars」（与 About 同组，压底分隔线）。
      await settings.openSection('环境变量')

      const table = settings.panel.locator('table')
      await expect(table).toBeVisible({ timeout: 10_000 })
      const row = table.locator('tr', { hasText: 'SEBAS_WEBUI_PASSWORD' })
      await expect(row).toBeVisible()
      // Placeholder semantics（该条目是服务端策划的 set_unset 敏感项）：
      // presence is documented, values are not leaked — 沙箱未设置该变量 →
      // 如实呈现「未设置」，绝不展示/编造值。
      await expect(row.locator('td').nth(2)).toHaveText('未设置')
      await settings.close()

      expect(collector.clean()).toEqual([])
    })
  })

  test.describe('分区导航 IA', () => {
    test('nav order Generic→Appearance→Models→Agents→Skills→Env Vars→About(pinned), default focus, memory, stale-value fallback', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      await page.goto('/')
      await settings.openViaSidebar()

      // revamp-settings-nav-and-models-editor：无历史记忆时缺省聚焦 Generic。
      const navItem = (label: string) => settings.panel.getByRole('button', { name: label, exact: true })
      await expect(navItem('通用')).toHaveAttribute('aria-current', 'page', {
        timeout: 10_000,
      })

      // 分区顺序即规约（SETTINGS_SECTIONS）：通用 → 外观 → 模型 → Agent →
      // 技能 → 环境变量 → 关于。React 导航列表没有组间分隔线元素。
      const signature = await settings.panel
        .getByRole('complementary', { name: '设置分区' })
        .locator('nav button')
        .allInnerTexts()
      expect(signature).toEqual([
        '通用',
        '外观',
        '模型',
        'Agent',
        '技能',
        '环境变量',
        '关于',
      ])

      // 历史记忆：切到 Models 后关闭再打开，缺省直接回到 Models（无点击）。
      await settings.openSection('模型')
      await settings.close()
      await settings.openViaSidebar()
      await expect(navItem('模型')).toHaveAttribute('aria-current', 'page', {
        timeout: 10_000,
      })
      await expect(navItem('通用')).not.toHaveAttribute('aria-current', 'page')
      await settings.close()

      // 旧值回退：记忆值 `settings`（本变更前的合法分区名）按非法值处理，
      // 重载后打开聚焦 Generic 而非报错或空白。
      await page.evaluate(() => localStorage.setItem('lastSettingsSection', 'settings'))
      await page.reload()
      await settings.openViaSidebar()
      await expect(navItem('通用')).toHaveAttribute('aria-current', 'page', {
        timeout: 10_000,
      })
      await expect(navItem('模型')).not.toHaveAttribute('aria-current', 'page')
      await settings.close()

      expect(collector.clean()).toEqual([])
    })
  })

  test.describe('写降级', () => {
    test('S4 defaults read parity; set-default stays local, provider seeded via API', async ({ page }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      // workbench-agent-wire-fix 3.3：/api/agent-defaults 端点退役——读回
      // 404，诚实性改由 UI 的「no default set」与写降级路径共同承担。
      const gone = await page.request.get('/api/agent-defaults')
      expect(gone.status()).toBe(404)
      // make-core-own-provider-data：provider 列表来自 core 状态库（空库
      // 起）——为 default-dialog 旅程经 API 预置一行。
      const seededName = `spec-default-${Date.now()}`
      const seeded = await page.request.post('/api/providers', {
        data: { name: seededName, preset: 'deepseek', api_key: 'sk-spec' },
      })
      expect(seeded.status()).toBe(201)
      await page.goto('/')
      await settings.openViaSidebar()
      // Default section is Generic — defaults live under Models.
      await settings.openSection('模型')

      // React Models 面板把默认值呈现为只读文案（默认来自 /api/provider-defaults，
      // 新建会话预选走 last-used；旧 set-default 对话框已随蓝图退役）。
      await expect(settings.panel.getByText(/未设置默认|默认：/)).toBeVisible({
        timeout: 10_000,
      })
      // provider 行仍在列表中（真值来自 core store）。
      const firstRow = settings.panel
        .getByText(seededName, { exact: true })
        .locator('xpath=../..')
      await expect(firstRow).toBeVisible({ timeout: 10_000 })
      // 旧的全局默认写入口已退役：面板不提供「设为新建会话的默认」。
      await expect(
        settings.panel.getByRole('button', { name: /设为新建会话的默认|设为默认/ }),
      ).toHaveCount(0)
      // 全局默认无服务端持久化面（端点已退役）。
      expect((await page.request.get('/api/agent-defaults')).status()).toBe(404)
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('S5a create/edit journeys persist through the core store (minimal forms)', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      await page.goto('/')
      await settings.openViaSidebar()
      // Default section is Generic — provider management lives under Models.
      await settings.openSection('模型')

      // Empty create is rejected client-side with zero network traffic (the
      // editor requires the instance name).
      let postCalls = 0
      await page.route('**/api/providers', (route) => {
        if (route.request().method() === 'POST') postCalls += 1
        void route.continue()
      })
      await settings.panel.getByRole('button', { name: '新建 provider' }).click()
      const editor = page.getByRole('dialog', { name: '新建 provider' })
      await expect(editor.getByRole('button', { name: cjk('创建') })).toBeVisible()
      await editor.getByRole('button', { name: cjk('创建') }).click()
      await expect(editor.getByRole('alert')).toContainText('provider 名称必填')
      expect(postCalls).toBe(0)

      // A named create now SUCCEEDS with the minimal input (name + one base
      // URL); dialog closes, list refreshes.
      const probeName = `spec-create-${Date.now()}`
      await editor.getByLabel('provider 名称').fill(probeName)
      await editor.getByLabel('Base URL').fill('http://127.0.0.1:9/v1')
      await editor.getByRole('button', { name: cjk('创建') }).click()
      await expect(editor).toBeHidden({ timeout: 10_000 })
      await expect
        .poll(async () => (await listRouterProviders(page.request)).includes(probeName))
        .toBe(true)
      const probeRow = () =>
        settings.panel.getByText(probeName, { exact: true }).locator('xpath=../..')
      await expect(probeRow()).toBeVisible({ timeout: 10_000 })

      // Persistence: the store is core-owned — a fresh page load still sees it.
      await page.reload()
      await settings.openViaSidebar()
      await settings.openSection('模型')
      await expect(probeRow()).toBeVisible({ timeout: 10_000 })

      // Edit-save on the new row persists over the same seam (empty key keeps
      // the stored key).
      await probeRow().getByRole('button', { name: /编\s*辑/ }).click()
      const editDialog = page.getByRole('dialog', { name: /编辑 provider：/ })
      await expect(editDialog.getByRole('button', { name: cjk('保存') })).toBeVisible()
      await editDialog.getByRole('button', { name: cjk('保存') }).click()
      await expect(editDialog).toBeHidden({ timeout: 10_000 })
      await expect(probeRow()).toBeVisible({ timeout: 10_000 })

      // Preset create: selecting a built-in preset seeds the instance name
      // from the code table (no URL / model inputs are rendered); saving
      // persists the provider under that name. Re-run hygiene: the editor
      // rejects a duplicate instance name against the list it has loaded, so
      // drop a leftover row first AND reload the panel so the check sees it.
      await page.request.delete('/api/providers/anthropic')
      await page.reload()
      await settings.openViaSidebar()
      await settings.openSection('模型')
      await settings.panel.getByRole('button', { name: '新建 provider' }).click()
      const presetEditor = page.getByRole('dialog', { name: '新建 provider' })
      await pickSelectOption(
        page,
        presetEditor.getByRole('combobox', { name: '内置 preset' }),
        'anthropic',
      )
      await expect(presetEditor.getByLabel('provider 名称')).toHaveValue('anthropic')
      // preset 行不渲染 Base URL 与模型条目输入。
      await expect(presetEditor.getByLabel('Base URL')).toHaveCount(0)
      await expect(presetEditor.getByLabel('添加模型')).toHaveCount(0)
      await presetEditor.getByRole('button', { name: cjk('创建') }).click()
      await expect(presetEditor).toBeHidden({ timeout: 10_000 })
      const presetResp = await page.request.get('/api/providers')
      const presetBody = (await presetResp.json()) as {
        providers?: Array<{ name: string; preset: string | null; models: Array<{ id: string }> }>
      }
      const presetRow = presetBody.providers?.find((p) => p.name === 'anthropic')
      expect(presetRow?.preset).toBe('anthropic')
      expect((presetRow?.models ?? []).map((m) => m.id)).toContain('claude-opus-4-20250514')
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('S5b delete persists; fetch entry hidden without a base URL', async ({ page }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      // Seed a row over the API so the delete journey owns a known target.
      const seededName = `spec-delete-${Date.now()}`
      const seeded = await page.request.post('/api/providers', {
        data: { name: seededName, preset: 'deepseek', api_key: 'sk-spec' },
      })
      expect(seeded.status()).toBe(201)
      await page.goto('/')
      await settings.openViaSidebar()
      // Default section is Generic — provider management lives under Models.
      await settings.openSection('模型')
      const seededRow = settings.panel
        .getByText(seededName, { exact: true })
        .locator('xpath=../..')
      await expect(seededRow).toBeVisible({ timeout: 10_000 })

      // React provider rows delete directly (no confirm dialog); the row and
      // API truth must converge.
      await seededRow.getByRole('button', { name: /删\s*除/ }).click()
      await expect(seededRow).toHaveCount(0, { timeout: 10_000 })
      await expect
        .poll(async () => (await listRouterProviders(page.request)).includes(seededName))
        .toBe(false)

      // The fetch entry lives inside the provider editor and exists only for
      // providers with a usable base URL. A URL-less provider's editor renders
      // no entry at all (and the API answers a typed 400 — never a fabricated
      // success).
      await settings.close()
      const urllessName = `spec-nourl-${Date.now()}`
      const urlless = await page.request.post('/api/providers', {
        data: { name: urllessName },
      })
      expect(urlless.status()).toBe(201)
      await page.reload()
      await settings.openViaSidebar()
      await settings.openSection('模型')
      const urllessRow = settings.panel
        .getByText(urllessName, { exact: true })
        .locator('xpath=../..')
      await expect(urllessRow).toBeVisible({ timeout: 10_000 })
      await urllessRow.getByRole('button', { name: /编\s*辑/ }).click()
      const urllessEditor = page.getByRole('dialog', { name: /编辑 provider：/ })
      await expect(urllessEditor.getByRole('button', { name: cjk('保存') })).toBeVisible()
      await expect(
        urllessEditor.getByRole('button', { name: '从 URL 抓取模型' }),
      ).toHaveCount(0)
      await urllessEditor.getByRole('button', { name: cjk('取消') }).click()
      await expect(urllessEditor).toBeHidden({ timeout: 10_000 })
      const probe = await page.request.post(
        `/api/providers/${encodeURIComponent(urllessName)}/probe`,
      )
      expect(probe.status()).toBe(400)
      const probeBody = (await probe.json()) as { error?: string }
      expect(probeBody.error ?? '').toContain('base URL')
      await settings.close()

      expect(collector.clean()).toEqual([])
    })
  })
})
