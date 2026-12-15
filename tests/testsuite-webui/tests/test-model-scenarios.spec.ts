/**
 * 场景模型（native）浏览器级呈现（extend-test-model-scenarios 3.10）。
 *
 * 装配：`playwright.native.config.ts`（端口 9894，`TESTSUITE_NATIVE=1`）——
 * harness 把内置 `sebas` 内核指向沙箱内的 fake-provider 上游（场景模型由它
 * 应答）：provider `sebasup` 经 BFF 登记进状态库，模型面 = 九个场景 + bare
 * `test`，默认模型 `test/text`。默认沙箱没有这组 provider，本文件只在
 * native 装配下运行。
 *
 * 覆盖：
 * - `test/tools-parallel`：被门控的调用逐张弹出**各自的**审批卡（独立卡片 /
 *   工具名 / 参数 / request_id），逐张决策互不串扰，决策后回合推进到场景
 *   终文本（对应 permission-flow「并行工具调用独立 request_id」与
 *   testsuite-webui-browser「并行审批卡片在浏览器中各自独立」的 sebas 通路
 *   半边）。内置内核的 Ask 档按**破坏面**开卡：bash 恒开卡；write/edit 的
 *   目标文件存在时开卡（本旅程先落 `<project>/ok`，把场景的确定性 input
 *   `path: "ok"` 变成既有文件），read/glob/grep 判只读直接放行——卡片集合
 *   是「被门控调用」而非「全部声明工具」，与 ACP 桩的「全批同场」形态不同，
 *   属载体已知差异；
 * - `test/empty`：零输出回合在 **native 载体**上也落 notice 中性条目（与 ACP
 *   载体的 empty-turn-notice.spec.ts 双载体同断言，对应会话管理「零输出回合
 *   追加通知」）；
 * - `test/long` + composer 停止：流式中经 UI 取消（流停止、取消以中性
 *   notice 如实呈现、会话此后可再跑完新回合）——对应 testsuite-webui-browser
 *   「流式中经 UI 取消」的 sebas 通路半边（ACP 半边在 stop-settle.spec.ts，
 *   双载体分工见 spec 正文，互不替代）；
 * - `test/text` → UI 切 `test/tool-use`：切换后的下一回合按新场景行为弹
 *   审批卡，切换前后两个回合各留自己的呈现形状——对应「UI 模型切换下一
 *   回合生效」（该场景的后半句「新场景行为生效」只有 sebas 通路能证明：
 *   ACP 载体的模型切换只改 configOption，改不了下一回合的响应形状）。
 */
import { writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, test } from '@playwright/test'
import {
  createSession,
  ensureSceneProject,
  ErrorCollector,
  getSession,
  getSessionApprovals,
  pickSelectOption,
  resetState,
  sceneDir,
  sendMessage,
} from './helpers/index'

/** 把 0 轮占位会话的模型切到场景名。目标必须在注册表模型面里（内置内核
 * 只认 provider 行的 `models`），再经会话模型切换 API 落 override。 */
async function setModel(request: Parameters<typeof sendMessage>[0], key: string, model: string) {
  const { detail } = await getSession(request, key)
  expect(
    detail?.available_models ?? [],
    `switch target ${model} comes from the provider registry catalog`,
  ).toContain(model)
  const resp = await request.post(`/api/sessions/${key}/model`, { data: { model_id: model } })
  expect(resp.ok(), `switch model to ${model}: HTTP ${resp.status()}`).toBe(true)
}

test.describe('场景模型（native）呈现（extend-test-model-scenarios）', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('并行工具调用：审批卡片各自独立', () => {
    test('test/tools-parallel：每张被门控调用的审批卡独立呈现、各带独立 request_id/工具名/参数，逐张决策后回合推进到终文本', async ({
      page,
    }) => {
      test.setTimeout(180_000)
      await resetState(page.request)
      await ensureSceneProject(page.request)
      // 场景模型的确定性 input：write/edit 的 path = "ok"。先把该文件落到项目
      // 工作目录，让这两个写类调用被判「覆盖既有文件」（Destructive → Ask），
      // 于是同一回合里得到 bash / write / edit 三张各自独立的审批卡；
      // read / glob / grep 判只读直接放行、不出卡（Ask 档的风险门控语义）。
      writeFileSync(path.join(sceneDir(), 'ok'), 'ok')

      const key = await createSession(page.request, { prompt: null, agent: 'sebas', mode: 'ask' })
      await setModel(page.request, key, 'test/tools-parallel')

      // 先落到会话页（WS 在场），再提交——权限请求经 WS 推来的卡片才是被测面。
      await page.goto(`/sessions/${key}`)
      await sendMessage(page.request, key, 'parallel please')

      const transcript = page.locator('[data-testid="react-transcript"]')
      const cards = page.locator('[aria-label="待审批工具调用"] [role="alertdialog"]')
      const terminalText = 'test provider: tool loop complete.'
      // getByText 穿透 shadow DOM（宿主元素的 textContent 只含 light DOM），
      // 折叠块的内容在 DOM 里即算在场——与 toContainText 同口径。
      const roundCompleted = () => page.getByText(terminalText).count().then((n) => n > 0)
      const parked = async () => (await getSessionApprovals(page.request, key)).approvals

      const seenIds = new Set<string>()
      const seenTools = new Set<string>()
      while (!(await roundCompleted())) {
        if ((await cards.count()) === 0) {
          await page.waitForTimeout(200)
          continue
        }
        const card = cards.first()
        const tool = (await card.locator('strong').innerText()).trim()
        // 卡面非空（sebas-f9es 的被测面）：工具名与 JSON 参数同时可见。
        expect(tool.length, 'card carries the tool name').toBeGreaterThan(0)
        await expect(card.locator('pre')).toContainText('{')

        // 泊车读模型与卡面同源：这张卡对应一条 request_id 互异的泊车行
        // （每回合一个声明工具一次调用 → 工具名在本回合内唯一）。
        await expect
          .poll(async () => (await parked()).some((a) => a.tool_name === tool), {
            timeout: 15_000,
          })
          .toBe(true)
        const rows = await parked()
        const row = rows.find((a) => a.tool_name === tool)!
        expect(row.request_id.length, `card for ${tool} carries a request id`).toBeGreaterThan(0)
        expect(row.args, `card for ${tool} carries its arguments`).toBeTruthy()
        expect(seenIds.has(row.request_id), `request id ${row.request_id} is unique`).toBe(false)
        expect(seenTools.has(tool), `tool ${tool} opens exactly one card`).toBe(false)
        seenIds.add(row.request_id)
        seenTools.add(tool)
        const others = rows.filter((a) => a.request_id !== row.request_id).map((a) => a.request_id)

        await card.getByRole('button', { name: /允\s*许\s*一\s*次/ }).click()
        // 决策只退场这一张：该 id 从读模型消失、卡片墓碑，其余泊车原样留存
        // ——逐张决策互不串扰。
        await expect
          .poll(async () => (await parked()).some((a) => a.request_id === row.request_id), {
            timeout: 15_000,
          })
          .toBe(false)
        await expect(cards.filter({ hasText: tool })).toHaveCount(0, { timeout: 15_000 })
        for (const id of others) {
          expect(
            (await parked()).some((a) => a.request_id === id),
            `parked request ${id} survives the other decision`,
          ).toBe(true)
        }
      }

      // 被门控的三类写/执行调用各开一张卡（只读三类只放行、不出卡）。
      for (const tool of ['bash', 'write', 'edit']) {
        expect(seenTools, `card for ${tool}`).toContain(tool)
      }
      expect(seenIds.size, 'every card had an independent request id').toBe(seenTools.size)
      expect(seenIds.size, 'the destructive calls each asked independently').toBeGreaterThanOrEqual(
        3,
      )
      expect((await parked()).length, 'no parked approval survives the turn').toBe(0)

      // 全部决策后回合推进到场景终文本（并行 tool_use → 全部 tool_result →
      // 次轮终文本）。
      await expect(transcript).toContainText(terminalText, { timeout: 60_000 })
      expect(collector.pageErrors).toEqual([])
      expect(collector.consoleErrors).toEqual([])
    })
  })

  test.describe('零输出回合：native 载体的 notice 呈现', () => {
    test('test/empty：回合无可见输出，时间线落 notice 中性条目（与 ACP 载体同断言）', async ({
      page,
    }) => {
      await resetState(page.request)
      await ensureSceneProject(page.request)
      const key = await createSession(page.request, { prompt: null, agent: 'sebas' })
      await setModel(page.request, key, 'test/empty')

      await page.goto(`/sessions/${key}`)
      await sendMessage(page.request, key, 'say nothing')

      // 等被测面而不是状态词：零输出回合的终态投影与通知条目的落点序不构成
      // 判据（notice 条目一出现即是被测事实）。
      const notice = page
        .getByTestId('react-transcript')
        .locator('[data-unit-key]')
        .filter({ hasText: '回合已结束且无输出' })
      await expect(notice).toBeVisible({ timeout: 30_000 })
      await expect(notice).toContainText('回合已结束且无输出')
      await expect(notice.getByText('提示', { exact: true })).toBeVisible()

      // 零输出回合不再不可见地消失：notice 条目在场 + 助手回合照常收尾（收尾标记
      // 落在 notice 之后，与进程级 journey 的落点序一致）。操作者 prompt 的
      // 用户气泡由 qa-round8-native.spec.ts 承担；这里只钉 notice 与回合收尾。
      const transcript = page.locator('[data-testid="react-transcript"]')
      await expect(transcript.locator('[data-unit-key]:has-text("agent")').last()).toContainText(
        'turn summary',
      )
      // native 泊车审批读模型补齐后，挂载期的 `/api/sessions/{key}/approvals`
      // 拉取返回 200（无泊车 = 空表），不再有旧注释里的 503 网络噪声——
      // 控制台错误与 JS 异常照旧零容忍。
      expect(collector.pageErrors).toEqual([])
      expect(collector.consoleErrors).toEqual([])
    })
  })

  test.describe('流式中经 UI 取消', () => {
    test('test/long 流式期间经 composer 停止：流停止、取消如实呈现，会话此后可再发起并跑完新回合', async ({
      page,
    }) => {
      test.setTimeout(180_000)
      await resetState(page.request)
      await ensureSceneProject(page.request)
      const key = await createSession(page.request, { prompt: null, agent: 'sebas' })
      await setModel(page.request, key, 'test/long')
      await page.goto(`/sessions/${key}`)

      const transcript = page.locator('[data-testid="react-transcript"]')
      const composer = page.getByTestId('composer')
      const input = composer.getByRole('textbox', { name: '输入消息' })
      const stop = composer.locator('button[data-state]')
      // 完整应答的确定性指纹：test/long 的 39 行 26 字母正文（markdown 把
      // 单个换行并成空格，同样这 26 字母段在正文里重复出现）。半截流 < 39。
      const LONG_LINE = 'abcdefghijklmnopqrstuvwxyz'
      const longLines = async () => (await transcript.innerText()).split(LONG_LINE).length - 1

      // 开轮（操作者路径）：提交后回合占用 = 停止控件与占位文案同时就位
      // （滴流窗口 ≈2s：33 帧 × 60ms，另加内核首启开销）。
      await input.fill('stream me')
      await input.press('Enter')
      await expect(
        transcript.locator('[data-unit-key]:has-text("你")', { hasText: 'stream me' }),
      ).toBeVisible({ timeout: 15_000 })
      await expect(stop).toHaveAttribute('data-state', 'stop', { timeout: 15_000 })
      await expect(input, 'engaged turn announces the queue behaviour').toHaveAttribute(
        'placeholder',
        /回合进行中/,
      )

      // 经 UI 取消（操作者路径）：流停止 → 回合以中性取消条目收尾，停止
      // 控件随结算退出 stop 态。呈现形状是「提示」中性条目（notice 单元），
      // 不是错误面（error 单元带 role=alert）——主动停止不是失败语义。
      const cancelNotice = transcript.locator('[data-unit-key]').filter({ hasText: '回合已取消' })
      await stop.click()
      await expect(cancelNotice).toBeVisible({ timeout: 15_000 })
      await expect(cancelNotice.getByText('提示', { exact: true })).toBeVisible()
      await expect(
        cancelNotice.locator('[role="alert"]'),
        'an operator cancel is a notice, not an error surface',
      ).toHaveCount(0)
      await expect(stop).not.toHaveAttribute('data-state', 'stop', { timeout: 15_000 })

      // 取消如实呈现（API 真源）：中性 notice、无 turn_engaged、无 error
      // 条目——主动停止不是失败语义。
      const settled = (await getSession(page.request, key)).detail!
      expect(settled.turn_engaged).toBeUndefined()
      expect(
        settled.entries.some(
          (e) => e.element_type === 'notice' && e.content.includes('回合已取消'),
        ),
        'the cancellation is recorded as a neutral notice',
      ).toBe(true)
      expect(
        settled.entries.filter((e) => e.element_type === 'error'),
        'an operator cancel is not an error entry',
      ).toEqual([])
      // 流真的停在中间：被取消的回合没有把完整长文落地。
      const aborted = await longLines()
      expect(aborted, 'the cancelled stream never lands the complete response').toBeLessThan(39)

      // 会话此后可发起新回合：同一会话再跑一轮 test/long 并等到完整应答
      // （39 行全到）。取消条目与新回合并存。
      await input.fill('again please')
      await input.press('Enter')
      await expect.poll(longLines, { timeout: 60_000 }).toBeGreaterThanOrEqual(39 + aborted)
      await expect(cancelNotice, 'the cancel entry survives the next turn').toBeVisible()

      expect(collector.clean()).toEqual([])
    })
  })

  test.describe('UI 模型切换下一回合生效', () => {
    test('test/text 首回合 → composer 切到 test/tool-use → 下一回合弹审批卡，前后回合各留其呈现形状', async ({
      page,
    }) => {
      test.setTimeout(180_000)
      await resetState(page.request)
      await ensureSceneProject(page.request)
      const key = await createSession(page.request, { prompt: null, agent: 'sebas', mode: 'ask' })
      // 切换前的形状锚：会话真的从注册表默认场景模型起步。
      expect(
        (await getSession(page.request, key)).detail?.current_model,
        'the session starts on the default scenario model',
      ).toBe('test/text')

      await page.goto(`/sessions/${key}`)
      const transcript = page.locator('[data-testid="react-transcript"]')
      const composer = page.getByTestId('composer')
      const input = composer.getByRole('textbox', { name: '输入消息' })
      const cards = page.locator('[aria-label="待审批工具调用"] [role="alertdialog"]')

      // ── 切换前：test/text 的纯文本回合 ──
      const firstTag = 'plain turn'
      await input.fill(firstTag)
      await input.press('Enter')
      const firstReply = `I'm test provider. I received your message "${firstTag}".`
      const firstTurn = transcript
        .locator('[data-unit-key^="agent-"]')
        .filter({ hasText: firstReply })
      await expect(firstTurn).toHaveCount(1, { timeout: 30_000 })
      // 纯文本形状：无过程折叠、无审批卡、无模型徽章（切换前无观察值，
      // 徽章如实缺省而不是从「当前模型」回填）。
      await expect(firstTurn.locator('details')).toHaveCount(0)
      await expect(cards).toHaveCount(0)
      expect(
        (await getSession(page.request, key)).detail?.entries.filter(
          (e) => e.element_type === 'tool',
        ),
        'a pure-text turn leaves no tool entries',
      ).toEqual([])

      // ── 经 UI 切换模型（操作者路径）──
      const chip = composer.getByRole('combobox', { name: '会话模型' })
      await expect(chip).toBeVisible({ timeout: 15_000 })
      await pickSelectOption(page, chip, 'test/tool-use')
      // 切换确实下发并生效：服务端 current_model 与 composer 芯片回读一致。
      await expect
        .poll(async () => (await getSession(page.request, key)).detail?.current_model, {
          timeout: 15_000,
        })
        .toBe('test/tool-use')
      await expect(chip.locator('xpath=..'), 'the chip reads back the applied model').toContainText(
        'test/tool-use',
        { timeout: 15_000 },
      )
      const change = transcript.getByTestId('model-change-entry')
      await expect(change).toContainText('test/text')
      await expect(change).toContainText('test/tool-use')

      // ── 切换后：含工具的任务 → 审批卡出现（新场景行为真的生效）──
      await input.fill('tool please')
      await input.press('Enter')
      const card = cards.first()
      await expect(card).toBeVisible({ timeout: 30_000 })
      await expect(card.locator('strong')).toHaveText('bash')
      await expect(card.locator('pre')).toContainText('mkdir -p .sebas-probe')
      await card.getByRole('button', { name: /允\s*许\s*一\s*次/ }).click()

      const terminalText = 'test provider: tool loop complete.'
      await expect(transcript).toContainText(terminalText, { timeout: 60_000 })

      // 切换后的回合自留其形状：过程折叠 + 本回合生效模型徽章。切换前的
      // 回合仍是纯文本（无折叠、无徽章），两回合互不串。
      const secondTurn = transcript
        .locator('[data-unit-key^="agent-"]')
        .filter({ hasText: terminalText })
      await expect(secondTurn).toHaveCount(1)
      await expect(secondTurn.locator('[data-testid="turn-model"]')).toHaveText('test/tool-use')
      await expect(secondTurn.locator('details[data-process-fold]')).toHaveCount(1)
      await expect(firstTurn).toHaveCount(1)
      await expect(firstTurn.locator('details')).toHaveCount(0)
      await expect(firstTurn.locator('[data-testid="turn-model"]')).toHaveCount(0)
      // API 真源：工具条目只属于切换后的回合（调用 + 结果各一）。
      const toolEntries =
        (await getSession(page.request, key)).detail?.entries.filter(
          (e) => e.element_type === 'tool',
        ) ?? []
      expect(
        toolEntries.length,
        'the tool call belongs to the post-switch turn',
      ).toBe(2)

      expect(collector.clean()).toEqual([])
    })
  })
})
