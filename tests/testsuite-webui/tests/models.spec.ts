/**
 * Journey 3.x — model面诚实语义 (phase-2 task 3.2, fallback C +
 * cover-core-channel-test-gaps B2.2).
 *
 * 功能：模型管理覆盖 / 子功能：settings provider 可编辑可抓取（模型 id 列表
 * 可编辑并持久；抓取入口在编辑器内、成功整单替换草稿列表、保存才落库、取消
 * 即丢弃）、有模型面的正向切换与 typed rejection、缺字段的诚实拒绝。
 *
 * provider 条目只有三个字段（base_url / api_key / models）：模型面是**纯 id
 * 列表**（首条即默认模型），没有能力标记、没有内置 preset 表。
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
import { expect, test } from '@playwright/test'
import http from 'node:http'
import type { AddressInfo } from 'node:net'
import type { Locator } from '@playwright/test'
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

/** 编辑器模型行（`aria-label="模型 id"`）按序断言。 */
async function expectModelRows(editor: Locator, ids: readonly string[]): Promise<void> {
  for (const [index, id] of ids.entries()) {
    await expect(editor.getByLabel('模型 id').nth(index)).toHaveValue(id, { timeout: 10_000 })
  }
}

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

  test.describe('settings provider 编辑与编辑器内抓取（redesign-provider-models-settings + revamp-settings-nav-and-models-editor）', () => {
    test('3.2 providers are editable: the model id list persists; browsing stays probe-free', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      // Seed a custom provider over the API; the UI edit journey then owns it.
      const created = await page.request.post('/api/providers', {
        data: {
          name: 'editable',
          base_url: 'http://127.0.0.1:9',
          models: ['entry-a'],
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

      // The model face is editable through the editor's ordered model rows.
      await row.getByRole('button', { name: /编\s*辑/ }).click()
      const editor = page.getByRole('dialog', { name: /编辑 provider：editable/ })
      await editor.getByLabel('模型 id').first().fill('entry-a')
      await editor.getByRole('button', { name: '添加模型' }).click()
      await editor.getByLabel('模型 id').nth(1).fill('entry-b')
      await editor.getByRole('button', { name: cjk('保存') }).click()
      await expect(editor).toBeHidden({ timeout: 10_000 })

      // API truth: plain model ids persisted (first = default) and the row is
      // kernel-serviceable.
      const resp = await page.request.get('/api/providers')
      expect(resp.ok()).toBe(true)
      const body = (await resp.json()) as {
        providers?: Array<{ name: string; models: string[]; usable: boolean }>
      }
      const stored = body.providers?.find((p) => p.name === 'editable')
      expect(stored?.models).toEqual(['entry-a', 'entry-b'])
      expect(stored?.usable).toBe(true)

      // UI parity: the row lists both ids as chips.
      await expect(row.locator('.ant-tag', { hasText: 'entry-a' })).toBeVisible()
      await expect(row.locator('.ant-tag', { hasText: 'entry-b' })).toBeVisible()

      // Browsing + editing never dialed an upstream.
      expect(fetchCalls).toBe(0)
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('editor rows: paste splits, promote default, explicit clear, host guard, fake hides key', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      const name = `rows-${Date.now()}`
      const created = await page.request.post('/api/providers', {
        data: {
          name,
          base_url: 'http://127.0.0.1:9',
          api_key: 'sk-rows',
          models: ['keep-a', 'keep-b'],
        },
      })
      expect(created.ok()).toBe(true)

      const storedRow = async (): Promise<{
        base_url: string
        api_key_configured: boolean
        models: string[]
      }> => {
        const resp = await page.request.get('/api/providers')
        expect(resp.ok()).toBe(true)
        const body = (await resp.json()) as {
          providers?: Array<{
            name: string
            base_url: string
            api_key_configured: boolean
            models: string[]
          }>
        }
        const found = body.providers?.find((p) => p.name === name)
        expect(found).toBeTruthy()
        return found!
      }

      await page.goto('/')
      await settings.openViaSidebar()
      await settings.openSection('模型')
      const row = settings.panel.getByText(name, { exact: true }).locator('xpath=../..')
      await expect(row).toBeVisible({ timeout: 10_000 })

      // ── 凭据状态徽标 + 换主机护栏：已存密钥不会被静默带到新端点。
      await row.getByRole('button', { name: /编\s*辑/ }).click()
      let editor = page.getByRole('dialog', { name: new RegExp(`编辑 provider：${name}`) })
      await expect(editor.getByText('已配置')).toBeVisible()
      await editor.getByLabel('Base URL').fill('http://127.0.0.1:10')
      await editor.getByRole('button', { name: cjk('保存') }).click()
      await expect(editor.getByText(/已存密钥不会带到新端点/)).toBeVisible()
      expect((await storedRow()).base_url).toBe('http://127.0.0.1:9')

      // ── 显式清空：提交 api_key: null，行报「未配置」。
      await editor.getByLabel('Base URL').fill('http://127.0.0.1:9')
      await editor.getByRole('button', { name: '清空密钥' }).click()
      await expect(editor.getByText('保存后清空')).toBeVisible()
      await editor.getByRole('button', { name: cjk('保存') }).click()
      await expect(editor).toBeHidden({ timeout: 10_000 })
      expect((await storedRow()).api_key_configured).toBe(false)

      // ── 模型行：粘贴列表拆行 + 「设为默认」置顶（首条即默认模型）。
      await row.getByRole('button', { name: /编\s*辑/ }).click()
      editor = page.getByRole('dialog', { name: new RegExp(`编辑 provider：${name}`) })
      await expect(editor.getByText('未配置')).toBeVisible()
      await editor.getByRole('button', { name: '添加模型' }).click()
      await editor.getByLabel('模型 id').nth(2).fill('paste-1, paste-2')
      await editor.getByLabel('模型 id').nth(2).press('Tab')
      await expectModelRows(editor, ['keep-a', 'keep-b', 'paste-1', 'paste-2'])
      await editor.getByRole('button', { name: '设为默认' }).nth(2).click()
      await expectModelRows(editor, ['paste-2', 'keep-a', 'keep-b', 'paste-1'])
      await editor.getByRole('button', { name: cjk('保存') }).click()
      await expect(editor).toBeHidden({ timeout: 10_000 })
      expect((await storedRow()).models).toEqual(['paste-2', 'keep-a', 'keep-b', 'paste-1'])

      // ── fake:// 行：表单不提供 API Key 输入，模型可留空（失焦自动抓取补上）。
      const fakeName = `rows-fake-${Date.now()}`
      await settings.panel.getByRole('button', { name: '新建 provider' }).click()
      const creator = page.getByRole('dialog', { name: '新建 provider' })
      await creator.getByLabel('provider 名称').fill(fakeName)
      await creator.getByLabel('Base URL').fill('fake://')
      await expect(creator.getByLabel('API Key')).toHaveCount(0)
      // 端点失焦后空列表自动抓一次（fake 行零网络，直接回场景模型）。
      await creator.getByLabel('Base URL').press('Tab')
      await expect(creator.getByLabel('模型 id').first()).not.toHaveValue('', { timeout: 10_000 })
      await creator.getByRole('button', { name: cjk('创建') }).click()
      await expect(creator).toBeHidden({ timeout: 10_000 })
      const fakeResp = await page.request.get('/api/providers')
      const fakeBody = (await fakeResp.json()) as {
        providers?: Array<{ name: string; api_key_configured: boolean; usable: boolean }>
      }
      const fakeRow = fakeBody.providers?.find((p) => p.name === fakeName)
      expect(fakeRow?.api_key_configured).toBe(false)
      expect(fakeRow?.usable).toBe(true)

      await page.request.delete(`/api/providers/${name}`)
      await page.request.delete(`/api/providers/${fakeName}`)
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('editor fetch replaces the draft wholesale, storage moves only on save; cancel discards', async ({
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

      /** Stored model ids for one provider. */
      const storedModels = async (): Promise<string[]> => {
        const resp = await page.request.get('/api/providers')
        expect(resp.ok()).toBe(true)
        const body = (await resp.json()) as {
          providers?: Array<{ name: string; models: string[] }>
        }
        return body.providers?.find((p) => p.name === 'fetchable')?.models ?? []
      }

      try {
        await resetState(page.request)
        // Ordinary edit path: create a custom provider pointed at the fake
        // upstream (core dials 127.0.0.1 only — sandbox-safe), pre-seeded with
        // one model id the upstream also serves.
        const created = await page.request.post('/api/providers', {
          data: {
            name: 'fetchable',
            base_url: `http://127.0.0.1:${port}`,
            models: ['fetch-m-2'],
          },
        })
        expect(created.ok()).toBe(true)
        expect(await storedModels()).toEqual(['fetch-m-2'])

        await page.goto('/')
        await settings.openViaSidebar()
        await settings.openSection('模型')

        const row = settings.panel
          .getByText('fetchable', { exact: true })
          .locator('xpath=../..')
        await expect(row).toBeVisible({ timeout: 10_000 })

        // ── Cancel-discard phase: fetch replaces the DRAFT only; cancelling
        // the editor leaves the stored model face untouched.
        await row.getByRole('button', { name: /编\s*辑/ }).click()
        let editor = page.getByRole('dialog', { name: /编辑 provider：fetchable/ })
        await expect(
          editor.getByRole('button', { name: '从 URL 抓取模型' }),
        ).toBeVisible({ timeout: 10_000 })
        await editor.getByRole('button', { name: '从 URL 抓取模型' }).click()

        // The draft now lists the upstream ids in order.
        await expectModelRows(editor, ['fetch-m-1', 'fetch-m-2'])

        // Fetch persists nothing by itself.
        expect(await storedModels()).toEqual(['fetch-m-2'])

        await editor.getByRole('button', { name: cjk('取消') }).click()
        await expect(editor).toBeHidden({ timeout: 10_000 })
        expect(await storedModels()).toEqual(['fetch-m-2'])

        // ── Save phase: reopen, fetch again, save through the ordinary edit
        // flow — the wholesale replacement reaches the store.
        await row.getByRole('button', { name: /编\s*辑/ }).click()
        editor = page.getByRole('dialog', { name: /编辑 provider：fetchable/ })
        await expect(
          editor.getByRole('button', { name: '从 URL 抓取模型' }),
        ).toBeVisible({ timeout: 10_000 })
        await editor.getByRole('button', { name: '从 URL 抓取模型' }).click()
        // fetch-m-1 只在抓取完成后出现在草稿里（存量模型面只有 fetch-m-2）——
        // 以它为同步锚点。
        await expectModelRows(editor, ['fetch-m-1', 'fetch-m-2'])
        await editor.getByRole('button', { name: cjk('保存') }).click()
        await expect(editor).toBeHidden({ timeout: 10_000 })
        await expect.poll(storedModels, { timeout: 10_000, intervals: [250] }).toEqual([
          'fetch-m-1',
          'fetch-m-2',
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

      // Node-local fake upstream (never a real provider host), same discipline
      // as the editor-fetch journey above.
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
        // Re-run safety: the provider lives in the SHARED core store.
        await page.request.delete('/api/providers/draft-seam')
        await page.goto('/')
        await settings.openViaSidebar()
        await settings.openSection('模型')

        await settings.panel.getByRole('button', { name: '新建 provider' }).click()
        const editor = page.getByRole('dialog', { name: '新建 provider' })
        // No usable base URL yet → no fetch entry.
        await expect(editor.getByRole('button', { name: '从 URL 抓取模型' })).toHaveCount(0)
        await editor.getByLabel('provider 名称').fill('draft-seam')
        await editor.getByLabel('Base URL').fill(`http://127.0.0.1:${port}`)

        // The create editor offers the same entry — the draft probe route dials
        // the UNSAVED base URL.
        await editor.getByRole('button', { name: '从 URL 抓取模型' }).click()
        await expectModelRows(editor, ['draft-m-1', 'draft-m-2'])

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
        await expectModelRows(reopened, ['draft-m-1', 'draft-m-2'])
        await reopened.getByRole('button', { name: cjk('创建') }).click()
        await expect(reopened).toBeHidden({ timeout: 10_000 })

        const after = await page.request.get('/api/providers')
        const afterBody = (await after.json()) as {
          providers?: Array<{ name: string; models: string[] }>
        }
        expect(afterBody.providers?.find((p) => p.name === 'draft-seam')?.models).toEqual(
          upstreamModels,
        )

        await page.request.delete('/api/providers/draft-seam')
        await settings.close()
      } finally {
        await new Promise<void>((resolve) => upstream.close(() => resolve()))
      }

      expect(collector.clean()).toEqual([])
    })

    test('a fetched-and-saved model face reaches the creation dialog without a restart', async ({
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
          data: {
            name: 'dialog-seam',
            base_url: `http://127.0.0.1:${port}`,
            models: ['dlg-m-2'],
          },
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
        await expectModelRows(editor, ['dlg-m-1', 'dlg-m-2'])
        await editor.getByRole('button', { name: cjk('保存') }).click()
        await expect(editor).toBeHidden({ timeout: 10_000 })

        // API truth: the fetched ids persisted through the ordinary save.
        const resp = await page.request.get('/api/providers')
        const body = (await resp.json()) as {
          providers?: Array<{ name: string; models: string[] }>
        }
        expect(body.providers?.find((p) => p.name === 'dialog-seam')?.models).toEqual(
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

    test('a row without a base URL cannot be created — the API refuses with a typed 400', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      const created = await page.request.post('/api/providers', {
        data: { name: 'urlless', models: ['m'] },
      })
      expect(created.status()).toBe(400)
      const body = (await created.json()) as { error?: string }
      expect(body.error ?? '').toContain('base_url')

      await page.goto('/')
      await settings.openViaSidebar()
      await settings.openSection('模型')
      // The panel rendered, and the rejected name is nowhere in it (earlier
      // journeys leave their own rows behind — the store is shared).
      await expect(
        settings.panel.getByText('Provider 目录；凭据只显示是否已配置，config.toml 行为只读。'),
      ).toBeVisible({ timeout: 10_000 })
      await expect(settings.panel.getByText('urlless', { exact: true })).toHaveCount(0)
      const resp = await page.request.get('/api/providers')
      const rows = (await resp.json()) as { providers?: Array<{ name: string }> }
      expect(rows.providers?.map((p) => p.name) ?? []).not.toContain('urlless')
      await settings.close()

      expect(collector.clean()).toEqual([])
    })

    test('per-model facts persist; the row check reports its category without a console error', async ({
      page,
    }) => {
      const settings = new SettingsModal(page)

      await resetState(page.request)
      const name = `facts-${Date.now()}`
      // 死端点（端口 9 拒绝连接）：检查结论应为「不可达」，而不是误判 key/模型名。
      const created = await page.request.post('/api/providers', {
        data: { name, base_url: 'http://127.0.0.1:9', models: ['m-a', 'm-b'] },
      })
      expect(created.ok()).toBe(true)

      await page.goto('/')
      await settings.openViaSidebar()
      await settings.openSection('模型')
      const row = settings.panel.getByText(name, { exact: true }).locator('xpath=../..')
      await expect(row).toBeVisible({ timeout: 10_000 })

      await row.getByRole('button', { name: /编\s*辑/ }).click()
      const editor = page.getByRole('dialog', { name: new RegExp(`编辑 provider：${name}`) })
      const first = editor.getByRole('group', { name: '模型行 1' })
      await first.getByRole('button', { name: cjk('文本') }).click()
      await first.getByRole('button', { name: cjk('视觉') }).click()
      await expect(first.getByRole('button', { name: cjk('视觉') })).toHaveAttribute(
        'aria-pressed',
        'true',
      )
      await expect(first.getByRole('button', { name: cjk('视频') })).toHaveAttribute(
        'aria-pressed',
        'false',
      )
      await first.getByLabel('上下文窗口').fill('200000')
      await first.getByLabel('最大输出').fill('64000')
      await editor.getByRole('button', { name: cjk('保存') }).click()
      await expect(editor).toBeHidden({ timeout: 10_000 })

      // API truth：事实落在 model_facts，只有声明过的那一行有条目。
      const resp = await page.request.get('/api/providers')
      expect(resp.ok()).toBe(true)
      const body = (await resp.json()) as {
        providers?: Array<{
          name: string
          models: string[]
          model_facts?: Record<string, Record<string, unknown>>
        }>
      }
      const stored = body.providers?.find((p) => p.name === name)
      expect(stored?.models).toEqual(['m-a', 'm-b'])
      expect(stored?.model_facts).toEqual({
        'm-a': {
          text: true,
          vision: true,
          video: false,
          context_window: 200000,
          max_output_tokens: 64000,
        },
      })

      // 重开编辑器：事实回填；检查按钮打一次最小请求，结论恒 200 不污染控制台。
      await row.getByRole('button', { name: /编\s*辑/ }).click()
      const reopened = page.getByRole('dialog', { name: new RegExp(`编辑 provider：${name}`) })
      await expect(reopened.getByLabel('上下文窗口').first()).toHaveValue('200000')
      await expect(reopened.getByLabel('最大输出').first()).toHaveValue('64000')
      await reopened
        .getByRole('group', { name: '模型行 1' })
        .getByRole('button', { name: '检查模型' })
        .click()
      await expect(reopened.getByText('不可达', { exact: true })).toBeVisible({ timeout: 15_000 })

      // 改模型 id 即让结论失效。
      await reopened.getByLabel('模型 id').first().fill('m-a2')
      await expect(reopened.getByText('不可达', { exact: true })).toHaveCount(0)
      await reopened.getByRole('button', { name: cjk('取消') }).click()
      await expect(reopened).toBeHidden({ timeout: 10_000 })

      // fake:// 行：检查不拨号，给中性结论。
      const fakeName = `facts-fake-${Date.now()}`
      await settings.panel.getByRole('button', { name: '新建 provider' }).click()
      const creator = page.getByRole('dialog', { name: '新建 provider' })
      await creator.getByLabel('provider 名称').fill(fakeName)
      await creator.getByLabel('Base URL').fill('fake://')
      await creator.getByLabel('Base URL').press('Tab')
      await expect(creator.getByLabel('模型 id').first()).not.toHaveValue('', { timeout: 10_000 })
      await creator
        .getByRole('group', { name: '模型行 1' })
        .getByRole('button', { name: '检查模型' })
        .click()
      await expect(creator.getByText('内置假上游', { exact: true })).toBeVisible({
        timeout: 10_000,
      })
      await creator.getByRole('button', { name: cjk('取消') }).click()
      await expect(creator).toBeHidden({ timeout: 10_000 })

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