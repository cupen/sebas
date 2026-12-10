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
 * create/edit/delete 持久化（S5a/S5b）。provider 条目只有三个字段：
 * `base_url`（Anthropic Messages 端点根，或 `fake://`）、`api_key`（可空 =
 * 匿名）、`models`（模型 id 数组，首条即默认模型）。抓取入口住在 provider
 * 编辑器内（models.spec.ts 覆盖）；S5b 钉缺字段的诚实拒绝（内置 preset 表
 * 已随条目契约一起删除）。
 */
import { expect, test } from '@playwright/test'
import {
  cjk,
  ErrorCollector,
  getAbout,
  listRouterProviders,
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
    test('S4 defaults read parity; set/clear default persists through the write routes', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      // workbench-agent-wire-fix 3.3：/api/agent-defaults 端点退役——读回
      // 404，诚实性改由 UI 的「未设置默认」文案与写路径共同承担。
      const gone = await page.request.get('/api/agent-defaults')
      expect(gone.status()).toBe(404)
      // 共享 store 跨旅程留存（resetState 只收会话与项目）：先把默认选择
      // 清干净，本旅程的读面对账才从「未设置」起。
      expect((await page.request.delete('/api/provider-defaults')).status()).toBe(200)
      // make-core-own-provider-data：provider 列表来自 core 状态库（空库
      // 起）——为默认选择旅程经 API 预置一行（真实端点行必须带模型面）。
      const seededName = `spec-default-${Date.now()}`
      const seeded = await page.request.post('/api/providers', {
        data: {
          name: seededName,
          base_url: 'http://127.0.0.1:9',
          api_key: 'sk-spec',
          models: ['spec-model', 'spec-model-2'],
        },
      })
      expect(seeded.status()).toBe(201)
      await page.goto('/')
      await settings.openViaSidebar()
      // Default section is Generic — defaults live under Models.
      await settings.openSection('模型')

      // React Models 面板把默认值呈现为文案（默认来自 /api/provider-defaults，
      // 新建会话预选走 last-used）。
      await expect(settings.panel.getByText('未设置默认')).toBeVisible({
        timeout: 10_000,
      })
      // provider 行仍在列表中（真值来自 core store）。
      const seededRow = settings.panel
        .getByText(seededName, { exact: true })
        .locator('xpath=../..')
      await expect(seededRow).toBeVisible({ timeout: 10_000 })

      // 写路径：设为默认 → 行内选模型（多个模型时给选择器）→ PUT
      // /api/provider-defaults，读面随之翻转。
      await seededRow.getByRole('button', { name: /设为默认/ }).click()
      await page.getByRole('menuitem', { name: 'spec-model', exact: true }).click()
      await expect
        .poll(async () => (await page.request.get('/api/provider-defaults')).json())
        .toEqual({ default_provider: seededName, default_model: 'spec-model' })
      await expect(settings.panel.getByText(`默认：${seededName} / spec-model`)).toBeVisible()

      // 清默认 → DELETE /api/provider-defaults，读面回到双 null。
      await settings.panel.getByRole('button', { name: /清除默认/ }).click()
      await expect
        .poll(async () => (await page.request.get('/api/provider-defaults')).json())
        .toEqual({ default_provider: null, default_model: null })
      await expect(settings.panel.getByText('未设置默认')).toBeVisible()

      // 旧的全局默认写入口已退役：面板不提供「设为新建会话的默认」。
      await expect(
        settings.panel.getByRole('button', { name: /设为新建会话的默认/ }),
      ).toHaveCount(0)
      // 全局默认无服务端持久化面（端点已退役）。
      expect((await page.request.get('/api/agent-defaults')).status()).toBe(404)
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('S5a create/edit journeys persist through the core store (three-field item)', async ({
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
      await expect(editor.getByText('名称必填')).toBeVisible()
      expect(postCalls).toBe(0)

      // A named create with a base URL + model face SUCCEEDS; dialog closes,
      // list refreshes.
      const probeName = `spec-create-${Date.now()}`
      await editor.getByLabel('provider 名称').fill(probeName)
      await editor.getByLabel('Base URL').fill('http://127.0.0.1:9')
      await editor.getByLabel('API Key').fill('sk-spec-create')
      await editor.getByLabel('模型 id').first().fill('spec-m1')
      await editor.getByRole('button', { name: '添加模型' }).click()
      await editor.getByLabel('模型 id').nth(1).fill('spec-m2')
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

      // API truth: the row carries the three-field item (the key is never
      // echoed, models are plain ids with the first as default) and is
      // kernel-serviceable.
      const body = (await (await page.request.get('/api/providers')).json()) as {
        providers?: Array<{
          name: string
          base_url: string
          api_key_configured: boolean
          models: string[]
          usable: boolean
        }>
      }
      const row = body.providers?.find((p) => p.name === probeName)
      expect(row?.base_url).toBe('http://127.0.0.1:9')
      expect(row?.api_key_configured).toBe(true)
      expect(row?.models).toEqual(['spec-m1', 'spec-m2'])
      expect(row?.usable).toBe(true)
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('S5b delete persists; malformed items are refused with typed 400s', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      // Seed a row over the API so the delete journey owns a known target.
      const seededName = `spec-delete-${Date.now()}`
      const seeded = await page.request.post('/api/providers', {
        data: {
          name: seededName,
          base_url: 'http://127.0.0.1:9',
          api_key: 'sk-spec',
          models: ['spec-model'],
        },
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

      // React provider rows confirm before deleting; the row and API truth
      // must converge after the confirmation.
      await seededRow.getByRole('button', { name: /删\s*除/ }).click()
      await page.getByRole('button', { name: '确认删除' }).click()
      await expect(seededRow).toHaveCount(0, { timeout: 10_000 })
      await expect
        .poll(async () => (await listRouterProviders(page.request)).includes(seededName))
        .toBe(false)

      // Typed rejections (never a fabricated success): a row without a base
      // URL, a real-endpoint row without a model face, and a retired field are
      // all refused with a 400 naming the field — and none of them lands.
      await settings.close()
      const rejected = async (data: Record<string, unknown>): Promise<string> => {
        const resp = await page.request.post('/api/providers', { data })
        expect(resp.status()).toBe(400)
        const body = (await resp.json()) as { error?: string }
        return body.error ?? ''
      }
      expect(await rejected({ name: 'spec-nourl', models: ['m'] })).toContain('base_url')
      expect(
        await rejected({ name: 'spec-nomodels', base_url: 'http://127.0.0.1:9' }),
      ).toContain('models')
      expect(
        await rejected({
          name: 'spec-retired',
          base_url: 'http://127.0.0.1:9',
          models: ['m'],
          preset: 'deepseek',
        }),
      ).toContain('preset')
      const names = await listRouterProviders(page.request)
      expect(names).not.toContain('spec-nourl')
      expect(names).not.toContain('spec-nomodels')
      expect(names).not.toContain('spec-retired')

      expect(collector.clean()).toEqual([])
    })
  })
})
