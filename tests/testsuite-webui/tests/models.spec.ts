/**
 * Journey 3.x — model面诚实语义 (phase-2 task 3.2, fallback C +
 * cover-core-channel-test-gaps B2.2 + redesign-provider-models-settings 5.1 +
 * revamp-settings-nav-and-models-editor).
 *
 * 功能：模型管理覆盖 / 子功能：claude 别名模型面与切换（workbench-composer-
 * input-polish）、settings provider 可编辑可抓取（模型条目 + 能力标记可编辑
 * 并持久；抓取入口在编辑器内、成功整单替换草稿列表、保存才落库、取消即丢
 * 弃；无 URL 不渲染入口）、有模型面的正向切换与 typed rejection
 *
 * redesign-provider-models-settings：provider 模型列表是条目列表（id + 能力
 * 标记），WebUI 编辑器可增删条目、勾选 vision/audio/video（browsing 仍
 * 然零 probe 流量）。
 *
 * revamp-settings-nav-and-models-editor：抓取入口从 provider 行内挪进编辑器
 * 「Models」区块标题旁；抓取成功直接整单替换编辑器草稿模型列表（同 id 保留
 * 人工 capability tags、按 id 去重），保存与否走普通编辑流；行内 🔍 与
 * 「只读结果列表 + 逐条挑选」UI 已删除。
 *
 * revamp-provider-editor：模型列表是**动态表单**（条目行 + 底部添加输入，
 * 逗号 textarea 已退役）；编辑器只有一个 Base URL 输入（存为
 * `base_url_anthropic`），存量只存 OpenAI 槽的行仍可经 store 探测抓取；抓取
 * 按钮文案是「从 URL 抓取模型」，新建态走草稿探测路由（保存前不写库）。
 *
 * ## 模型面判别器（B2.2；own-sebas-agent 5.4 改写）
 *
 * 判别器是 **agent 是否通告模型面**（ACP `configOptions` 的 `model` 选择器）。
 * own-sebas-agent 5.4 起 claude 驱动退役，沙箱的 `claude` 档也是通用 ACP 桩
 * （不带 `--model-options`）——它**不再通告**模型面，原「别名表可达 + 切换
 * 乐观同步」旅程没有产品对应面，已随之删除；同一条产品契约（切换被 agent
 * 接受 / typed 拒绝且会话存活）由 `fakeacp` 档完整覆盖：
 *
 * - `fakeacp` agent 会话（generic-ACP 驱动 + fake-acp-agent）：通告
 *   `ok-model`/`bad-model` 两个模型 id（初值 = 列表首位 bad-model），
 *   并对 `bad-model` 的 set_config_option 回 RPC 错误：
 *   - `ok-model` POST → agent 接受 → ModelChanged → current_model 同步；
 *   - `bad-model` POST → agent typed rejection → 会话存活、current_model 不变。
 *   （删除理由：再为 claude 档补一套别名表只是把同一契约测两遍；无模型面
 *   的诚实缺省由 session-mgmt.spec 的 claude 档旅程承载。）
 * 共同契约：拒绝不销毁会话、不伪造成功。
 */
import { expect, test, type Locator } from '@playwright/test'
import http from 'node:http'
import type { AddressInfo } from 'node:net'
import {
  createSession,
  ensureSceneProject,
  ErrorCollector,
  getSession,
  listSessions,
  resetState,
  FocusedSession,
  ProjectRail,
  SettingsModal,
  cjk,
  waitStatus,
} from './helpers/index'

test.describe('模型管理覆盖', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('有模型面的正向切换（acp:fakeacp，B2.2）', () => {
    test('set_session_model happy path — POST ok-model → ModelChanged → current_model 同步 + 选择器呈现', async ({
      page,
    }) => {
      const detail = new FocusedSession(page)

      await resetState(page.request)
      const key = await createSession(page.request, {
        prompt: 'model-switch',
        agent: 'fakeacp',
      })
      // The generic-ACP turn completes its echo response but the session
      // stays `working` (pre-existing: that driver emits no Finished event).
      // Wait only for the model surface to appear after session/new.
      await expect
        .poll(async () => (await getSession(page.request, key)).detail?.current_model, {
          timeout: 15_000,
          intervals: [250],
        })
        .toBe('bad-model')
      expect((await getSession(page.request, key)).detail?.available_models).toContain('ok-model')

      // The route is POST (the webui delivers; the agent accepts/rejects
      // over the event stream).
      const resp = await page.request.post(`/api/sessions/${key}/model`, {
        data: { model_id: 'ok-model' },
      })
      expect(resp.ok()).toBe(true)

      // Snapshot syncs via the agent's ModelChanged event.
      await expect
        .poll(async () => (await getSession(page.request, key)).detail?.current_model, {
          timeout: 15_000,
          intervals: [250],
        })
        .toBe('ok-model')

      // The UI renders the composer model chip for this session and shows
      // the new model selected（4.2：选择器归 composer 底沿）.
      await page.goto(`/sessions/${key}`)
      await expect(detail.host).toBeVisible()
      await expect(detail.modelPick).toBeVisible()
      await expect(detail.modelPick).toContainText('ok-model', { timeout: 15_000 })

      expect(collector.clean()).toEqual([])
    })

    test('set_session_model rejects unknown model — typed rejection 到达但 webui 无内联错误面（observed product gap），会话存活、current_model 不变', async ({
      page,
    }) => {
      const detail = new FocusedSession(page)

      await resetState(page.request)
      const key = await createSession(page.request, {
        prompt: 'model-reject',
        agent: 'fakeacp',
      })
      // Same pre-existing no-Finished trait: the model surface appears once
      // session/new lands.
      await expect
        .poll(async () => (await getSession(page.request, key)).detail?.current_model, {
          timeout: 15_000,
          intervals: [250],
        })
        .toBe('bad-model')

      const resp = await page.request.post(`/api/sessions/${key}/model`, {
        data: { model_id: 'bad-model' },
      })
      // The webui only delivers (HTTP 200); the AGENT rejects over the event
      // stream — a typed, NON-terminal rejection (vs 3.2's terminal teardown).
      expect(resp.ok()).toBe(true)

      await page.goto(`/sessions/${key}`)
      await expect(detail.host).toBeVisible()

      // Observed product gap (same style as the allow-session journey in
      // permission.spec): the agent's typed rejection arrives as a
      // non-terminal Error event, but the webui has no inline surface for
      // agent-level Error events yet — nothing renders it. The honest
      // contract that IS observable: no fake success (the model truth does
      // NOT move) and the session survives untouched.
      await expect
        .poll(async () => (await listSessions(page.request)).some((r) => r.encoded_key === key), {
          timeout: 10_000,
          intervals: [200],
        })
        .toBe(true)
      const after = await getSession(page.request, key)
      expect(after.status).toBe(200)
      expect(after.detail?.current_model).toBe('bad-model')

      expect(collector.clean()).toEqual([])
    })
  })

  test.describe('settings provider 编辑与编辑器内抓取（redesign-provider-models-settings + revamp-settings-nav-and-models-editor + revamp-provider-editor）', () => {
    /** 编辑器里的条目行（动态表单：每条一行，带删除按钮）。 */
    const entryRow = (editor: Locator, id: string) =>
      editor.getByRole('button', { name: `删除模型 ${id}` })

    /** 底部添加输入：回车添加一条。 */
    async function addModel(editor: Locator, id: string): Promise<void> {
      const box = editor.getByLabel('添加模型')
      await box.fill(id)
      await box.press('Enter')
    }

    test('3.2 providers are editable: model entries with capability tags persist; browsing stays probe-free', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      // Seed a custom provider over the API; the UI edit journey then owns it.
      await page.request.delete('/api/providers/editable')
      const created = await page.request.post('/api/providers', {
        data: {
          name: 'editable',
          base_url_openai_chat: 'http://127.0.0.1:9/v1',
          models: [{ id: 'entry-a', tags: ['vision'] }],
        },
      })
      expect(created.ok()).toBe(true)

      await page.goto('/')
      await settings.openViaSidebar()
      await settings.openSection('模型')

      // Browsing the list stays read-only on the network: zero fetch traffic
      // (each fetch dials the provider's upstream from core).
      let fetchCalls = 0
      await page.route('**/probe*', (route) => {
        fetchCalls += 1
        void route.continue()
      })

      const row = settings.panel
        .getByText('editable', { exact: true })
        .locator('xpath=../..')
      await expect(row).toBeVisible({ timeout: 10_000 })
      // The provider row carries no fetch button (the entry lives in the editor).
      await expect(row.getByRole('button', { name: '从 URL 抓取模型' })).toHaveCount(0)

      // Model entries are a dynamic form: the stored entry keeps its capability
      // tags, and a new entry is added through the add input.
      await row.getByRole('button', { name: /编\s*辑/ }).click()
      const editor = page.getByRole('dialog', { name: /编辑 provider：editable/ })
      await expect(entryRow(editor, 'entry-a')).toBeVisible({ timeout: 10_000 })
      await addModel(editor, 'entry-b')
      await expect(entryRow(editor, 'entry-b')).toBeVisible()
      await editor.getByRole('button', { name: cjk('保存') }).click()
      await expect(editor).toBeHidden({ timeout: 10_000 })

      // API truth: the entries persisted with their capability tags (entry
      // objects; text implicit and never stored).
      const resp = await page.request.get('/api/providers')
      expect(resp.ok()).toBe(true)
      const body = (await resp.json()) as {
        providers?: Array<{ name: string; models: Array<{ id: string; tags: string[] }> }>
      }
      const stored = body.providers?.find((p) => p.name === 'editable')
      expect(stored?.models).toEqual([
        { id: 'entry-a', tags: ['vision'] },
        { id: 'entry-b', tags: [] },
      ])

      // UI parity: the row lists the entries and the vision tag.
      await expect(row.locator('.ant-tag', { hasText: 'entry-a' })).toContainText('vision')
      await expect(row.locator('.ant-tag', { hasText: 'entry-b' })).toBeVisible()

      // Browsing + editing never dialed an upstream.
      expect(fetchCalls).toBe(0)
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('editor fetch replaces the draft wholesale (tags preserved), storage moves only on save; cancel discards', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      // Node-local fake upstream (never a real provider host): serves an
      // openai-style /v1/models envelope to whatever path core dials.
      const upstreamModels = ['fetch-m-1', 'fetch-m-2']
      const upstream = http.createServer((_req, res) => {
        res.setHeader('content-type', 'application/json')
        res.end(
          JSON.stringify({
            object: 'list',
            data: upstreamModels.map((id) => ({ id, object: 'model' })),
          }),
        )
      })
      await new Promise<void>((resolve) => upstream.listen(0, '127.0.0.1', resolve))
      const port = (upstream.address() as AddressInfo).port

      /** Stored catalog entries (ids + tags) for one provider. */
      const storedEntries = async (): Promise<Array<{ id: string; tags: string[] }>> => {
        const resp = await page.request.get('/api/providers')
        expect(resp.ok()).toBe(true)
        const body = (await resp.json()) as {
          providers?: Array<{ name: string; models: Array<{ id: string; tags: string[] }> }>
        }
        return body.providers?.find((p) => p.name === 'fetchable')?.models ?? []
      }

      try {
        await resetState(page.request)
        // Ordinary edit path: create a custom provider pointed at the fake
        // upstream (core dials 127.0.0.1 only — sandbox-safe), pre-seeded with
        // one manually tagged entry whose id the upstream also serves. The row
        // stores only the legacy OpenAI slot: the editor offers a single
        // (Anthropic) base URL input, and the fetch still dials the stored row.
        await page.request.delete('/api/providers/fetchable')
        const created = await page.request.post('/api/providers', {
          data: {
            name: 'fetchable',
            base_url_openai_chat: `http://127.0.0.1:${port}/v1`,
            models: [{ id: 'fetch-m-2', tags: ['vision'] }],
          },
        })
        expect(created.ok()).toBe(true)
        expect(await storedEntries()).toEqual([{ id: 'fetch-m-2', tags: ['vision'] }])

        await page.goto('/')
        await settings.openViaSidebar()
        await settings.openSection('模型')

        const row = settings.panel
          .getByText('fetchable', { exact: true })
          .locator('xpath=../..')
        await expect(row).toBeVisible({ timeout: 10_000 })

        // ── Cancel-discard phase: fetch replaces the DRAFT only; cancelling
        // the editor leaves the stored catalog untouched.
        await row.getByRole('button', { name: /编\s*辑/ }).click()
        let editor = page.getByRole('dialog', { name: /编辑 provider：fetchable/ })
        await expect(editor.getByRole('button', { name: '从 URL 抓取模型' })).toBeVisible({
          timeout: 10_000,
        })
        await editor.getByRole('button', { name: '从 URL 抓取模型' }).click()

        // The draft now lists the upstream ids as entry rows, in order.
        await expect(entryRow(editor, 'fetch-m-1')).toBeVisible({ timeout: 10_000 })
        await expect(entryRow(editor, 'fetch-m-2')).toBeVisible()

        // Fetch persists nothing by itself.
        expect(await storedEntries()).toEqual([{ id: 'fetch-m-2', tags: ['vision'] }])

        await editor.getByRole('button', { name: cjk('取消') }).click()
        await expect(editor).toBeHidden({ timeout: 10_000 })
        expect(await storedEntries()).toEqual([{ id: 'fetch-m-2', tags: ['vision'] }])

        // ── Save phase: reopen, fetch again, save through the ordinary edit
        // flow — the wholesale replacement (dedup by id) reaches the store.
        await row.getByRole('button', { name: /编\s*辑/ }).click()
        editor = page.getByRole('dialog', { name: /编辑 provider：fetchable/ })
        await expect(editor.getByRole('button', { name: '从 URL 抓取模型' })).toBeVisible({
          timeout: 10_000,
        })
        await editor.getByRole('button', { name: '从 URL 抓取模型' }).click()
        // fetch-m-1 只在抓取完成后出现在草稿里（存量目录只有 fetch-m-2）——
        // 以它为同步锚点。
        await expect(entryRow(editor, 'fetch-m-1')).toBeVisible({ timeout: 10_000 })
        await editor.getByRole('button', { name: cjk('保存') }).click()
        await expect(editor).toBeHidden({ timeout: 10_000 })
        await expect.poll(storedEntries, { timeout: 10_000, intervals: [250] }).toEqual([
          { id: 'fetch-m-1', tags: [] },
          { id: 'fetch-m-2', tags: ['vision'] },
        ])
      } finally {
        await new Promise<void>((resolve) => upstream.close(() => resolve()))
      }

      expect(collector.clean()).toEqual([])
    })

    test('the create editor fetches from the unsaved base URL and writes nothing', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      const upstreamModels = ['draft-m-1', 'draft-m-2']
      const upstream = http.createServer((_req, res) => {
        res.setHeader('content-type', 'application/json')
        res.end(
          JSON.stringify({
            object: 'list',
            data: upstreamModels.map((id) => ({ id, object: 'model' })),
          }),
        )
      })
      await new Promise<void>((resolve) => upstream.listen(0, '127.0.0.1', resolve))
      const port = (upstream.address() as AddressInfo).port

      try {
        await resetState(page.request)
        await page.request.delete('/api/providers/draft-seam')
        await page.goto('/')
        await settings.openViaSidebar()
        await settings.openSection('模型')

        await settings.panel.getByRole('button', { name: '新建 provider' }).click()
        const editor = page.getByRole('dialog', { name: '新建 provider' })
        await editor.getByLabel('provider 名称').fill('draft-seam')
        await editor.getByLabel('Base URL').fill(`http://127.0.0.1:${port}`)

        // The create editor offers the same fetch entry (draft probe route).
        await editor.getByRole('button', { name: '从 URL 抓取模型' }).click()
        await expect(entryRow(editor, 'draft-m-1')).toBeVisible({ timeout: 10_000 })
        await expect(entryRow(editor, 'draft-m-2')).toBeVisible()

        // Nothing is persisted before the save.
        const before = await page.request.get('/api/providers')
        const beforeBody = (await before.json()) as { providers?: Array<{ name: string }> }
        expect(beforeBody.providers?.some((p) => p.name === 'draft-seam')).toBe(false)

        // Cancelling discards the fetched list; saving lands it.
        await editor.getByRole('button', { name: cjk('取消') }).click()
        await expect(editor).toBeHidden({ timeout: 10_000 })

        await settings.panel.getByRole('button', { name: '新建 provider' }).click()
        const reopened = page.getByRole('dialog', { name: '新建 provider' })
        await reopened.getByLabel('provider 名称').fill('draft-seam')
        await reopened.getByLabel('Base URL').fill(`http://127.0.0.1:${port}`)
        await reopened.getByRole('button', { name: '从 URL 抓取模型' }).click()
        await expect(entryRow(reopened, 'draft-m-1')).toBeVisible({ timeout: 10_000 })
        await reopened.getByRole('button', { name: cjk('创建') }).click()
        await expect(reopened).toBeHidden({ timeout: 10_000 })

        const after = await page.request.get('/api/providers')
        const afterBody = (await after.json()) as {
          providers?: Array<{ name: string; models: Array<{ id: string }> }>
        }
        expect(
          afterBody.providers?.find((p) => p.name === 'draft-seam')?.models.map((m) => m.id),
        ).toEqual(upstreamModels)

        await page.request.delete('/api/providers/draft-seam')
        await settings.close()
      } finally {
        await new Promise<void>((resolve) => upstream.close(() => resolve()))
      }

      expect(collector.clean()).toEqual([])
    })

    test('a fetched-and-saved catalog reaches the creation dialog without a restart', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)
      const rail = new ProjectRail(page)

      // Node-local fake upstream (never a real provider host), same discipline
      // as the editor-fetch journey above.
      const upstreamModels = ['dlg-m-1', 'dlg-m-2']
      const upstream = http.createServer((_req, res) => {
        res.setHeader('content-type', 'application/json')
        res.end(
          JSON.stringify({
            object: 'list',
            data: upstreamModels.map((id) => ({ id, object: 'model' })),
          }),
        )
      })
      await new Promise<void>((resolve) => upstream.listen(0, '127.0.0.1', resolve))
      const port = (upstream.address() as AddressInfo).port

      try {
        await resetState(page.request)
        const { name: projectName } = await ensureSceneProject(page.request)
        // Re-run safety: the provider lives in the SHARED core store.
        await page.request.delete('/api/providers/dialog-seam')
        const created = await page.request.post('/api/providers', {
          data: { name: 'dialog-seam', base_url_openai_chat: `http://127.0.0.1:${port}/v1` },
        })
        expect(created.ok()).toBe(true)

        // The real Settings write path: editor fetch replaces the draft, save
        // lands it in the core store.
        await page.goto('/')
        await settings.openViaSidebar()
        await settings.openSection('模型')
        const row = settings.panel
          .getByText('dialog-seam', { exact: true })
          .locator('xpath=../..')
        await expect(row).toBeVisible({ timeout: 10_000 })
        await row.getByRole('button', { name: /编\s*辑/ }).click()
        const editor = page.getByRole('dialog', { name: /编辑 provider：dialog-seam/ })
        await editor.getByRole('button', { name: '从 URL 抓取模型' }).click()
        await expect(entryRow(editor, 'dlg-m-1')).toBeVisible({ timeout: 10_000 })
        await editor.getByRole('button', { name: cjk('保存') }).click()
        await expect(editor).toBeHidden({ timeout: 10_000 })

        // API truth: the fetched ids persisted through the ordinary save.
        const resp = await page.request.get('/api/providers')
        const body = (await resp.json()) as {
          providers?: Array<{ name: string; models: Array<{ id: string }> }>
        }
        expect(body.providers?.find((p) => p.name === 'dialog-seam')?.models.map((m) => m.id)).toEqual(
          upstreamModels,
        )
        await settings.close()

        // The seam: WITHOUT any reload the creation dialog's catalog (same
        // shared store) offers the fetched provider → models — the dialog
        // reflects catalog changes live (spec: reflected without a restart).
        await rail.expandProject(projectName)
        await rail.openNewSessionDialog(projectName)
        const dialog = rail.newSessionDialog()
        const modelSelect = dialog.getByRole('combobox', { name: '模型' })
        await expect(modelSelect).toBeEnabled({ timeout: 15_000 })
        await modelSelect.click()
        const option = page
          .locator('.ant-select-dropdown:not(.ant-select-dropdown-hidden)')
          .locator('.ant-select-item-option')
          .filter({ hasText: 'dialog-seam / dlg-m-1' })
        await expect(option).toHaveCount(1)
        await rail.cancelNewSessionDialog()

        // Hygiene: drop the provider so later journeys' honest "no provider
        // configured" assertions stay valid.
        const removed = await page.request.delete('/api/providers/dialog-seam')
        expect(removed.ok()).toBe(true)
      } finally {
        await new Promise<void>((resolve) => upstream.close(() => resolve()))
      }

      expect(collector.clean()).toEqual([])
    })

    test('a provider without any usable base URL renders no fetch entry in its editor', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      await page.request.delete('/api/providers/urlless')
      const created = await page.request.post('/api/providers', {
        data: { name: 'urlless' },
      })
      expect(created.ok()).toBe(true)

      await page.goto('/')
      await settings.openViaSidebar()
      await settings.openSection('模型')

      const row = settings.panel
        .getByText('urlless', { exact: true })
        .locator('xpath=../..')
      await expect(row).toBeVisible({ timeout: 10_000 })
      await row.getByRole('button', { name: /编\s*辑/ }).click()
      const editor = page.getByRole('dialog', { name: /编辑 provider：urlless/ })
      await expect(editor.getByRole('button', { name: cjk('保存') })).toBeVisible()
      await expect(editor.getByRole('button', { name: '从 URL 抓取模型' })).toHaveCount(0)
      await editor.getByRole('button', { name: cjk('取消') }).click()
      await expect(editor).toBeHidden({ timeout: 10_000 })
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('the gated fake control stores only protocol=fake and its fetch answers the scenario catalogue', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      const name = `fake-ui-${Date.now()}`
      await page.request.delete(`/api/providers/${name}`)

      await page.goto('/')
      await settings.openViaSidebar()
      await settings.openSection('模型')

      await settings.panel.getByRole('button', { name: '新建 provider' }).click()
      const editor = page.getByRole('dialog', { name: '新建 provider' })
      // The Playwright sandbox is a debug build, so the workbench reports the
      // fake entry as enabled and the control renders.
      const fakeSwitch = editor.getByRole('switch', { name: '测试用：进程内 fake provider' })
      await expect(fakeSwitch).toBeVisible({ timeout: 10_000 })
      await editor.getByLabel('provider 名称').fill(name)
      await fakeSwitch.click()

      // On: URL / credential / model-entry inputs disappear, the fetch entry
      // stays and answers from the scenario catalogue (zero network).
      await expect(editor.getByLabel('Base URL')).toHaveCount(0)
      await expect(editor.getByLabel('API Key')).toHaveCount(0)
      await expect(editor.getByLabel('添加模型')).toHaveCount(0)
      await editor.getByRole('button', { name: '从 URL 抓取模型' }).click()
      // The fake hint line above also names the catalogue, so match the fetched note.
      await expect(editor.getByText(/场景模型清单（\d+ 个）/)).toBeVisible({ timeout: 10_000 })

      await editor.getByRole('button', { name: cjk('创建') }).click()
      await expect(editor).toBeHidden({ timeout: 10_000 })

      // The stored row carries no endpoint or credential — only the protocol.
      const listed = await page.request.get('/api/providers')
      const body = (await listed.json()) as {
        providers?: Array<{
          name: string
          protocol: string | null
          base_url_anthropic: string | null
          api_key_configured: boolean
        }>
      }
      const row = body.providers?.find((p) => p.name === name)
      expect(row?.protocol).toBe('fake')
      expect(row?.base_url_anthropic ?? null).toBeNull()
      expect(row?.api_key_configured).toBe(false)

      await page.request.delete(`/api/providers/${name}`)
      await settings.close()

      expect(collector.clean()).toEqual([])
    })
  })

  test.describe('agent 不可变的锁定提示（workbench-agent-wire-fix）', () => {
    test('detail head shows the bound agent with the lock affordance', async ({ page }) => {
      const detail = new FocusedSession(page)

      await resetState(page.request)
      const key = await createSession(page.request, { prompt: 'lock check' })
      await waitStatus(page.request, key, ['done'])
      await page.goto(`/sessions/${key}`)
      await expect(detail.host).toBeVisible()

      // Agent 不可变的 UI 承诺：React composer 以只读 Tag 呈现绑定的 agent，
      // 且不渲染任何 agent 切换控件。
      const composer = page.getByTestId('composer')
      await expect(composer.getByText('claude', { exact: true })).toBeVisible()
      await expect(composer.getByRole('combobox', { name: /agent/i })).toHaveCount(0)

      expect(collector.clean()).toEqual([])
    })
  })

})