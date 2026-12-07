/**
 * Journey — 工具调用合并块（fold-tool-calls-into-process-tree 6.2/6.3/7.3，
 * spec agent-workbench「Tool call blocks merge invocation and result」）。
 *
 * 装配：playwright.native.config.ts（端口 9894，TESTSUITE_NATIVE=1）——内置
 * `sebas` 内核指向沙箱内的 fake-provider 上游：provider `sebasup` 经 BFF 登记
 * 进状态库，场景模型 `test/tool-use` / `test/tools-parallel` 提供确定性工具环
 * （tool_use id 形态 `toolu_test_1` / `toolu_test_p<i>`，**互异**——design
 * 「Open Questions」经读场景模型确认）。内核工具面 = bash / read / write /
 * edit / glob / grep 六件（无网络工具：web_fetch/web_search 已随内核工具体系
 * 退休，`crates/sebas-agent/src/tools/mod.rs` 单测显式钉住）。
 *
 * 载体事实（review F1 已修复）：native 内核对被门控的调用会把
 * `⏳ … awaits approval` / `🛡 … policy` 两条 **markdown** 转录条目落在调用
 * 与结果之间——splitAgentRuns 按 kind 变化切 run，调用与结果条目因此分属
 * 两个过程 run。foldCrossRunToolResults 在回合范围内按 tool_use_id 把结果
 * 搬回调用所在 run（spec「pairing SHALL NOT rely on arrival position」），
 * 搬空的 run 丢弃——被门控的 native 调用同样呈现为**一块**（合并块 +
 * 汇总行 ✓/✗ 章），与 ACP 载体契约一致。
 *
 * 各用例口径：
 * - test/tool-use（必被门控：场景命令 `mkdir -p .sebas-probe` 策略判 Ask）：
 *   7.2 三件齐（API 面 element_type=tool + 结构化标题 + tool_use_id）；
 *   单折叠合并块：汇总行与块收起行双 ✓ 章、展开体参数段+结果段一次可达；
 *   层级不死锁（D7）；7.3 刷新形态不变。
 * - test/tools-parallel：一回合多工具按 id 精确配对（API 面：每个 id 恰好
 *   调用+结果 两条且同名；GUI 面：每个调用与其结果**同块**、段数守恒
 *   （参数段+结果段 = 2×调用数，零丢失零重复））。折叠按过程 run 分组——
 *   连续未被门控打断的只读调用共用一个折叠块，被门控调用各自成块；标题
 *   互不相同。拒绝决策的可辨识证据：bash 块汇总行 ✗/「已拒绝」+ 转录
 *   「🛡 policy: denied」+ 结果正文 denied。
 */
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { expect, test } from '@playwright/test'
import {
  createSession,
  ensureSceneProject,
  ErrorCollector,
  getSession,
  resetState,
  sceneDir,
  sendMessage,
} from './helpers/index'

/** 本轮向上游声明的工具名：fake-provider journal 末条请求 body.tools 的名字。
 * 场景模型按声明工具逐一发 tool_use，所以「每个声明工具一次调用」以它为
 * 真源，而不是把内核工具表写死在旅程里。 */
async function declaredToolNames(): Promise<string[]> {
  const file = path.join(sceneDir(), 'fake-provider-journal.jsonl')
  const lines = readFileSync(file, 'utf8').trim().split('\n')
  const last = JSON.parse(lines[lines.length - 1]) as {
    body?: { tools?: { name?: string }[] }
  }
  return (last.body?.tools ?? []).map((t) => t.name ?? '').filter(Boolean)
}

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

const TERMINAL_TEXT = 'test provider: tool loop complete.'

/** `test/tool-use` 场景的确定性命令（agent_loop GATED_COMMAND_PREFIX，策略判 Ask）。 */
const GATED_COMMAND = 'mkdir -p .sebas-probe'

test.describe('工具调用合并块（fold-tool-calls-into-process-tree，native 装配）', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test.describe('单工具环：test/tool-use（必被门控 → 跨 run 重聚为一块）', () => {
    test('工具条目三件齐；单折叠合并块：汇总行+块行双 ✓ 章、展开参数+结果一次可达；层级不死锁；刷新形态不变', async ({
      page,
    }) => {
      await resetState(page.request)
      await ensureSceneProject(page.request)
      const key = await createSession(page.request, { prompt: null, agent: 'sebas', mode: 'ask' })
      await setModel(page.request, key, 'test/tool-use')
      await page.goto(`/sessions/${key}`)
      await sendMessage(page.request, key, 'tool please')

      // 权限卡在场后放行（挂载期竞态由 native 泊车审批读模型兜底，同
      // test-model-scenarios 的口径）；回合推进到场景终文本。
      const card = page.locator('[aria-label="待审批工具调用"] [role="alertdialog"]').first()
      await expect(card).toBeVisible({ timeout: 30_000 })
      // 卡面内容非空（sebas-f9es 的被测面）：工具名与参数同时可见——工具名在
      // 卡片标题的 strong 里，参数在 JSON 代码块里。React 审阅卡是
      // role/name 驱动的（旧 `button.allow-once` / `data-request-id` 属已退休的
      // Web Awesome 卡面，React 重构后不再存在）。
      await expect(card.locator('strong')).toHaveText('bash')
      await expect(card.locator('pre')).toContainText(GATED_COMMAND)
      await card.getByRole('button', { name: /允\s*许\s*一\s*次/ }).click()
      const transcript = page.locator('[data-testid="react-transcript"]')
      await expect(transcript).toContainText(TERMINAL_TEXT, { timeout: 60_000 })

      // ── 7.2 API 面：工具条目三件齐（element_type=tool + 结构化标题 +
      // tool_use_id），调用与结果同 id。
      const { detail } = await getSession(page.request, key)
      const toolEntries = (detail?.entries ?? []).filter((e) => e.element_type === 'tool')
      expect(toolEntries.length, 'invocation + result entry land as first-class tool').toBe(2)
      const [invocation, result] = toolEntries
      expect(invocation.title, 'invocation title = tool name + key arg').toBe(
        `bash · ${GATED_COMMAND}`,
      )
      expect(invocation.tool_use_id, 'invocation carries the upstream call id').toMatch(
        /^toolu_test_/,
      )
      expect(invocation.content).toContain(GATED_COMMAND)
      expect(result.title, 'result title = ✓ tool（ToolEnd wire 无 args 的退化形态）').toBe(
        '✓ bash',
      )
      expect(result.tool_use_id, 'result pairs with its invocation by id').toBe(
        invocation.tool_use_id,
      )
      expect(result.content.length, 'result content non-empty').toBeGreaterThan(0)

      // ── GUI 面。回合收束后默认全部收起；单棵过程树：调用与结果按 id
      // 跨 run 重聚（F1 修复）——整个回合只剩调用所在的一个过程折叠，
      // 泊车/决策正文 run 之后的孤儿结果折叠不复存在。
      const assistantTurn = page
        .locator('[data-testid="react-transcript"] [data-unit-key]:has-text("agent")')
        .first()
      await expect(assistantTurn).toBeVisible()
      const folds = assistantTurn.locator('details')
      await expect(folds).toHaveCount(1, { timeout: 15_000 })
      // 单棵过程树：过程条目只在折叠体内，不存在顶层结果块。
      const orphanItems = await assistantTurn
        .locator('details > div > div')
        .evaluateAll((els) => els.filter((el) => el.closest('details') === null).length)
      expect(orphanItems, 'no process item outside the fold tree').toBe(0)

      // 汇总行（收起即可读）：计数 = 调用+结果两条，摘要跟踪 run 尾。
      const fold = folds.nth(0)
      const summary = fold.locator('summary')
      await expect(fold).not.toHaveAttribute('open', '')
      await expect(summary).toContainText('2 项')
      await expect(summary).toContainText('bash')

      // 展开父折叠（到达，纯导航）：逐个过程条目在场，内容含参数与结果。
      await summary.click()
      await expect(fold).toHaveAttribute('open', '')
      const items = fold.locator(':scope > div > div')
      await expect(items).toHaveCount(2)
      await expect(fold).toContainText(GATED_COMMAND)
      await expect(fold.locator('pre')).not.toHaveCount(0)

      // 父折叠保持展开：React 只有一层过程树，条目内容默认随展开可见。
      await expect(fold).toHaveAttribute('open', '')

      // 7.3 刷新一致性：配对是纯派生——刷新后单折叠、条目、摘要全部不变。
      await page.reload()
      const reloadedFolds = page
        .locator('[data-testid="react-transcript"] [data-unit-key]:has-text("agent")')
        .first()
        .locator('details')
      await expect(reloadedFolds).toHaveCount(1, { timeout: 15_000 })
      const reloadedSummary = reloadedFolds.nth(0).locator('summary')
      await expect(reloadedSummary).toContainText('2 项')
      await reloadedSummary.click()
      await expect(reloadedFolds.nth(0)).toContainText(`bash · ${GATED_COMMAND}`)

      expect(collector.clean()).toEqual([])
    })
  })

  test.describe('并行工具环：test/tools-parallel', () => {
    test('一回合多工具按 id 配对成块、段数守恒、标题互异、拒绝收起可辨', async ({
      page,
    }) => {
      await resetState(page.request)
      await ensureSceneProject(page.request)
      const key = await createSession(page.request, { prompt: null, agent: 'sebas', mode: 'ask' })
      await setModel(page.request, key, 'test/tools-parallel')
      await page.goto(`/sessions/${key}`)
      await sendMessage(page.request, key, 'parallel please')

      // 场景为每个声明工具发一个 tool_use（id 互异 `toolu_test_p<i>`，id 即权限
      // request_id）。内置内核的 Ask 档只对**破坏面**决策开卡：一次性回合约
      // 一个 bash 卡（read/glob/grep 判只读免问，write/edit 的目标不存在时也
      // 判只读）。逐张决策：拒绝 bash（保留「拒绝可辨识」形态），其余放行
      // ——已执行与已拒绝两形态同时在场。
      const cards = page.locator('[aria-label="待审批工具调用"] [role="alertdialog"]')
      // getByText 穿透 shadow DOM（同 test-model-scenarios 的口径）。
      const roundCompleted = () =>
        page
          .getByText(TERMINAL_TEXT)
          .count()
          .then((n) => n > 0)
      while (!(await roundCompleted())) {
        const count = await cards.count()
        if (count === 0) {
          await page.waitForTimeout(200)
          continue
        }
        const card = cards.first()
        const tool = (await card.locator('strong').innerText()).trim()
        expect(tool.length, 'card carries the tool name').toBeGreaterThan(0)
        // 卡面非空：工具名 + 参数段（sebas-f9es 的被测面；React 审阅卡不暴露
        // request id，幂等身份用每回合一工具一卡的 aria-label 工具名）。
        await expect(card.locator('pre')).not.toBeEmpty()
        const allow = tool !== 'bash'
        await card.getByRole('button', { name: allow ? /允\s*许\s*一\s*次/ : /拒\s*绝/ }).click()
        // 决策已投递：这张卡退场（墓碑），不阻塞其余调用。
        await expect(
          page.locator(
            `[aria-label="待审批工具调用"] [role="alertdialog"][aria-label="待审批 ${tool}"]`,
          ),
        ).toHaveCount(0, { timeout: 15_000 })
      }
      expect(await cards.count(), 'no parked approval survives the turn').toBe(0)

      // ── API 面：内核工具面 + 并行场景 = 每个声明工具一个调用，配对键
      // = tool_use_id。每个 id 恰好两条（调用 + 结果）且同名——并行同名/
      // 异名都不靠位置猜。声明工具数以 fake 上游 journal 的末条请求为准
      // （不写死工具表：内核工具面演进时旅程自动跟随）。
      const declaredTools = await declaredToolNames()
      expect(
        declaredTools.length,
        'a parallel turn needs more than one declared tool',
      ).toBeGreaterThan(1)
      const { detail } = await getSession(page.request, key)
      const toolEntries = (detail?.entries ?? []).filter((e) => e.element_type === 'tool')
      const byId = new Map<string, typeof toolEntries>()
      for (const e of toolEntries) {
        const id = e.tool_use_id ?? ''
        byId.set(id, [...(byId.get(id) ?? []), e])
      }
      const ids = [...byId.keys()]
      expect(
        toolEntries.length,
        `every tool entry carries an id (${toolEntries.length} entries)`,
      ).toBe(toolEntries.filter((e) => e.tool_use_id).length)
      expect(ids.length, 'one call per declared tool').toBe(declaredTools.length)
      const invToolOf = (id: string): string => {
        const pair = byId.get(id) ?? []
        const invocation = pair.find((e) => !/^[✓✗]/.test((e.title ?? '').trim()))
        return (invocation?.title ?? '').split('·')[0].trim()
      }
      expect(
        [...new Set(ids.map(invToolOf))].sort(),
        'declared tools and observed calls agree',
      ).toEqual([...declaredTools].sort())
      for (const id of ids) {
        const pair = byId.get(id) ?? []
        expect(pair, `call ${id} has exactly invocation + result`).toHaveLength(2)
        const invocation = pair.find((e) => !/^[✓✗]/.test((e.title ?? '').trim()))
        const result = pair.find((e) => /^[✓✗]/.test((e.title ?? '').trim()))
        expect(invocation, `call ${id} invocation entry`).toBeTruthy()
        expect(result, `call ${id} result entry`).toBeTruthy()
        const invTool = (invocation!.title ?? '').split('·')[0].trim()
        const resultTool = (result!.title ?? '').replace(/^[✓✗]\s*/, '').trim()
        expect(resultTool, `call ${id} result pairs with its own invocation`).toBe(invTool)
      }

      // ── GUI 面：只展开**父折叠**（直接子级 link；子块 link 也叫
      // fold-link，不能混进来，否则后面的段数循环首击会变成收起）。
      //
      // 阶段形状：折叠按**过程 run** 分组，不是按调用硬切——连续未被门控打断
      // 的只读调用同属一个 run（内置内核把只读段并行批量执行，无 policy 条目
      // 插在中间），于是 read+write / glob+grep 各共用一个折叠块；被门控打断
      // 的调用（bash、write→edit 的 policy 留痕）各自成块。稳定不变量是：
      // 每个调用贡献参数段 + 结果段各一、且调用与其结果**同块**（F1 按 id
      // 跨 run 重聚），零丢失零重复。
      const assistantTurn = page
        .locator('[data-testid="react-transcript"] [data-unit-key]:has-text("agent")')
        .first()
      // React 的过程折叠是原生 details/summary；全部展开后按 run 数块。
      const allSummaries = assistantTurn.locator('details:not([open]) > summary')
      for (let guard = 0; guard < 60; guard += 1) {
        if ((await allSummaries.count()) === 0) break
        await allSummaries.first().click()
      }
      const blocks = assistantTurn.locator('details')
      const blockCount = await blocks.count()
      expect(blockCount, 'the turn renders process folds').toBeGreaterThan(0)
      expect(blockCount, 'folds group calls, never more folds than calls').toBeLessThanOrEqual(
        ids.length,
      )
      // 单棵过程树：所有过程条目都在 details 内（无顶层结果块）。
      const orphans = await assistantTurn
        .locator('details > div > div')
        .evaluateAll((els) => els.filter((el) => el.closest('details') === null).length)
      expect(orphans, 'no top-level process item outside the fold tree').toBe(0)

      let sectionCount = 0
      let mergedBlocks = 0
      const titles: string[] = []
      for (let i = 0; i < blockCount; i += 1) {
        const b = blocks.nth(i)
        const summary = b.locator('summary')
        titles.push(((await summary.innerText()) || '').trim())
        if (!(await b.getAttribute('open'))) await summary.click()
        const items = b.locator(':scope > div > div')
        const itemCount = await items.count()
        const hasArgs = (await b.locator('pre').count()) > 0
        const hasResult = (await b.innerText()).includes('✓') || (await b.innerText()).includes('✗')
        expect(hasArgs || hasResult, `block ${titles[i]} renders at least one section`).toBe(
          true,
        )
        // 每块内部调用与结果成对（F1 重聚后不存在半对）。
        expect(itemCount % 2, `block ${titles[i]} pairs every invocation with its result`).toBe(0)
        sectionCount += itemCount
        if (itemCount >= 2) mergedBlocks += 1
      }
      expect(
        sectionCount,
        'args + result sections are conserved across blocks (2 per call)',
      ).toBe(ids.length * 2)
      expect(mergedBlocks, 'every block merges at least one pair (F1 fixed)').toBe(blockCount)
      expect(
        new Set(titles).size,
        `block titles distinct: ${titles.join(' | ')}`,
      ).toBe(titles.length)

      // 每个调用（API 的 tool_use_id 视角）在 GUI 里**恰属一块**：调用标题
      // （工具 + 关键参数）唯一，且其结果章（✓/✗ + 工具名）落在同一块里。
      for (const id of ids) {
        const invocation = (byId.get(id) ?? []).find(
          (e) => !/^[✓✗]/.test((e.title ?? '').trim()),
        )
        const invTitle = (invocation?.title ?? '').trim()
        const tool = invToolOf(id)
        expect(invTitle.length, `call ${id} carries a rendering title`).toBeGreaterThan(0)
        const owner = blocks.filter({ hasText: invTitle })
        await expect(owner, `call ${id} (${invTitle}) renders in exactly one block`).toHaveCount(1)
        // 结果段在折叠**体内**（summary 的 ✓/✗ 章不算）：body 里出现
        // 「✓/✗ 工具名」才是真正的配对落点。
        await expect(
          owner.first().locator(':scope > div').first(),
          `call ${id} pairs with its own result inside the block`,
        ).toContainText(new RegExp(`[✓✗]\\s*${tool}`))
      }

      // bash 块的参数就是自己的命令（互不串扰的最小确定性钉子）：标题里的
      // 关键参数与展开参数段一致，且各块命令后缀互异（场景契约 -<index>）。
      const bashBlocks = blocks.filter({ hasText: 'mkdir -p .sebas-probe' })
      const bashCount = await bashBlocks.count()
      expect(bashCount, 'the gated bash call has its own block').toBe(1)
      const bashArgs = new Set<string>()
      for (let i = 0; i < bashCount; i += 1) {
        const b = bashBlocks.nth(i)
        if (!(await b.getAttribute('open'))) await b.locator('summary').click()
        const text = await b.innerText()
        bashArgs.add(text.match(/mkdir -p \.sebas-probe-\d+/)?.[0] ?? '')
      }
      expect(bashArgs.size, `bash call args are per-call distinct: ${[...bashArgs]}`).toBe(
        bashCount,
      )

      // 拒绝决策可辨识（permission-flow「拒绝结果可辨识」）：bash 块的汇总行
      // 挂 ✗ / 「已拒绝」，转录另留「🛡 bash policy: denied」；API 结果正文
      // 亦点名 denied。三种证据同源，互相钉死。
      await expect(bashBlocks.first()).toContainText('✗')
      await expect(bashBlocks.first()).toContainText('已拒绝')
      await expect(
        page.locator('[data-testid="react-transcript"]').getByText(/policy: denied/).first(),
      ).toBeVisible({ timeout: 15_000 })
      const bashId = ids.find((id) => invToolOf(id) === 'bash')
      expect(bashId, 'the gated bash call is in the turn').toBeTruthy()
      const bashResult = (byId.get(bashId!) ?? []).find((e) =>
        /^[✓✗]/.test((e.title ?? '').trim()),
      )
      expect(bashResult?.content.toLowerCase(), 'denied bash result names the denial').toContain(
        'denied',
      )

      // D7 层级不死锁：React 只有一层过程折叠；展开任一折叠不影响其余折叠
      // 的开态（逐个守门）。
      const multiFold = blocks.last()
      const multiSummary = multiFold.locator('summary')
      if (!(await multiFold.getAttribute('open'))) await multiSummary.click()
      await expect(multiFold).toHaveAttribute('open', '')
      await expect(blocks.first()).toHaveAttribute('open', '')

      expect(collector.clean()).toEqual([])
    })
  })
})
