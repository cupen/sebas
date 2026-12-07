/**
 * Journey — 待执行堆叠区 (workbench-turn-queue 7.1–7.3, design D8).
 *
 * 功能：工作台堆叠区 / 子功能：忙中提交可见、刷新后仍在、归档点名丢弃、
 * 终结提示（未执行）。
 *
 * 场景基座：沙箱 fake-acp-agent 带 `--slow-ms 800`（tasks.py 装配）。首 prompt
 * 用 "stream" 内容触发场景（5 帧 × 250ms 停顿 + settle）——WORKING 窗口
 * ≈2s，忙中提交确定性入队；帧间 stdin 可读，driver 的 watchdog 探测
 * （1.5s 超时）始终可被应答。
 */
import { expect, test } from '@playwright/test'
import {
  createSession,
  ensureSceneProject,
  ErrorCollector,
  getSession,
  ProjectRail,
  resetState,
  sendMessage,
  waitStatus,
} from './helpers/index'

test.describe('待执行堆叠区', () => {
  let collector: ErrorCollector

  test.beforeEach(({ page }) => {
    collector = new ErrorCollector(page)
  })

  test('busy-time submission rides the stack, survives refresh, and archive names the loss', async ({
    page,
  }) => {
    const rail = new ProjectRail(page)
    await resetState(page.request)

    // 首会话：流式场景让 turn 在飞一段时间。
    // rail-declutter-unread：会话要出现在 rail（供 … 菜单归档），须绑定项目。
    const { id: projectId, name: projectName } = await ensureSceneProject(page.request)
    const key = await createSession(page.request, { prompt: 'stream', projectId })
    await page.goto(`/sessions/${key}`)

    // turn 已开轮：转录出现流式 chunk（WORKING 窗口内）。
    await expect(
      page.locator('[data-testid="react-transcript"]').first(),
    ).toContainText(/chunk/, { timeout: 15_000 })

    // 忙中提交 → 堆叠区可见该提交（不占 transcript，带处置文案）。回合在飞
    // 时条目点名阻塞条件与起等时刻（fix-pending-queue-liveness 3.2：栈要
    // 解释「为什么不前进」，不再只给裸位置词）。
    await sendMessage(page.request, key, 'queued while busy')
    const stack = page.getByTestId('composer').getByLabel('待执行提交')
    await expect(stack).toBeVisible({ timeout: 5_000 })
    await expect(stack).toContainText('queued while busy')
    await expect(stack).toContainText('queued while busy')

    // 刷新后仍以服务端 payload 呈现（D8 对账语义）。
    await page.reload()
    await expect(page.getByTestId('composer').getByLabel('待执行提交')).toContainText(
      'queued while busy',
      { timeout: 10_000 },
    )

    // 等两个回合（排队回合也会跑完）收敛到 done，再造一个确定性的
    // WORKING 窗口用于「带队列归档」段。
    await waitStatus(page.request, key, ['done'], 20_000)
    await sendMessage(page.request, key, 'stream')
    // 等 turn 真正进入 WORKING（首个内容帧），随后的提交才确定性入队——
    // 卡片尚在 SEED 时提交会开新轮而不是排队。
    await waitStatus(page.request, key, ['working'], 10_000)
    await sendMessage(page.request, key, 'drop me')

    // Rail 归档该会话（归档即关闭，4.2：唯一生命周期出口）：确认对话框
    // 点名「将丢弃 1 条」，确认后出现一次性「未执行」提示，逐条点名被
    // 丢弃的提交（7.3）。
    await rail.ensureProjectExpanded(projectName)
    const dialog = await rail.openArchiveDialog('stream')
    // [role="dialog"] host 在 top layer 读作 hidden——断言渲染出的内部元素
    // （与 settings.spec 的既有纪律一致）。
    const discardLine = dialog.getByRole('alert')
    await expect(discardLine).toContainText('1', { timeout: 10_000 })
    await rail.confirmArchive()

    // 会话终结：未执行提示在焦点清空后仍然可见（提示是唯一记录）。
    const notice = page.getByText(/未被执行/)
    await expect(notice).toBeVisible({ timeout: 10_000 })
    await expect(notice).toContainText('drop me')
    await expect(notice).toContainText('未被执行')

    expect(collector.clean()).toEqual([])
  })

  test('deterministic rejection of a removal surfaces a low-severity notice naming the entry', async ({
    page,
  }) => {
    // fix-pending-queue-liveness 3.3 拒绝反馈旅程：确定性拒绝（未知条目
    // 404，服务端 truth 里条目仍在）→ 分级通知低档就地呈现，点名条目与
    // 原因；堆叠区对账回服务端真相（条目仍在）。绝不无感。
    await resetState(page.request)
    await ensureSceneProject(page.request)
    const key = await createSession(page.request, { prompt: 'stream' })
    await page.goto(`/sessions/${key}`)

    await expect(
      page.locator('[data-testid="react-transcript"]').first(),
    ).toContainText(/chunk/, { timeout: 15_000 })
    await sendMessage(page.request, key, 'reject me')
    const stack = page.getByTestId('composer').getByLabel('待执行提交')
    await expect(stack).toBeVisible({ timeout: 5_000 })
    await expect(stack).toContainText('reject me')

    // 拦截 remove 调用并伪造类型化 404（真实现面同形：`{error: 文案}`）。
    // 其余请求照常透传——失败后的对账 GET 看到的服务端真相里条目仍在，
    // 两级判据落「确定性拒绝」半边。
    await page.route('**/pending/*/remove', (route) =>
      route.fulfill({
        status: 404,
        contentType: 'application/json',
        body: JSON.stringify({ error: '待执行提交不存在' }),
      }),
    )
    await stack.getByRole('button', { name: /移除提交 1/ }).click()

    const toast = page.getByRole('alert').filter({ hasText: '移除未生效' })
    await expect(toast).toBeVisible({ timeout: 5_000 })
    await expect(toast).toContainText('reject me')
    await expect(toast).toContainText('待执行提交不存在')
    // 对账：条目仍在服务端真相里 → 堆叠区不吞条目。
    await expect(stack).toContainText('reject me', { timeout: 10_000 })

    expect(collector.clean()).toEqual([])
  })

  test('move up and remove ride the composite to the hosting backend; queue and API agree (round5 A)', async ({
    page,
  }) => {
    // core-session-channel delta「reorder from the web UI in an embedded
    // deployment」+「removing a pending submission over the channel」
    // （fix-webui-qa-defects-round5 1.1：复合后端把 pending 管理调用按 key
    // 转发到承载子后端）。沙箱即 bare-core embedded 形态：GUI 点「上移/
    // 移除」→ webui API → 复合后端 → acp 桥，顺序与移除经
    // GET /api/sessions/<key> 的 pending 全量对账。
    //
    // 竞态策略：入飞回合用 'stream'（WORKING ≈2s），随后快速连发 6 条排队
    // ——每回合约 800ms，队列寿命 ≈5s；操作只碰队尾两条（FIFO 下最后才
    // 消费），断言全部用相对序/存在性谓词，队头消费不构成干扰。
    test.setTimeout(90_000)
    await resetState(page.request)
    await ensureSceneProject(page.request)

    const key = await createSession(page.request, { prompt: 'stream' })
    await page.goto(`/sessions/${key}`)
    await expect(page.locator('[data-testid="react-transcript"]').first()).toContainText(/chunk/, {
      timeout: 15_000,
    })

    // 边发边排：6 条排队（流式回合在飞，全部确定性入队）。
    const t = Date.now()
    const tags = Array.from({ length: 6 }, (_, i) => `q${i + 1}-${t}`)
    for (const tag of tags) {
      await sendMessage(page.request, key, tag)
    }
    const stack = page.getByTestId('composer').getByLabel('待执行提交')
    await expect(stack).toBeVisible({ timeout: 5_000 })
    await expect(stack).toContainText(tags[5])

    // API 真源：pending 全量按投递序呈现（helpers SessionDetail.pending）。
    // 断言全用队尾两条的相对序/存在性——队头消费（FIFO 先跑先离队）不改写
    // 相对序，规避「边跑边排」的竞态。
    const apiPending = async () =>
      (await getSession(page.request, key)).detail?.pending?.map((p) => p.text) ?? []

    // 上移队尾：tags[5] 换到 tags[4] 之前（组内 splice 语义）。
    const tail = stack.locator('div', { hasText: tags[5] }).filter({ has: page.getByRole('button', { name: /上移提交/ }) }).first()
    await tail.getByRole('button', { name: /上移提交/ }).click()
    await expect
      .poll(
        async () => {
          const texts = await apiPending()
          const a = texts.indexOf(tags[5])
          const b = texts.indexOf(tags[4])
          return a >= 0 && b >= 0 && a === b - 1
        },
        { timeout: 10_000 },
      )
      .toBe(true)
    // GUI 与 API 一致：栈内 tags[5] 行紧邻 tags[4] 行之前（队头可能已在
    // 消费，故按行序相对断言，不钉绝对下标）。
    await expect
      .poll(
        async () => {
          const texts = await stack.locator(':scope > div').allInnerTexts()
          const a = texts.findIndex((t) => t.includes(tags[5]))
          const b = texts.findIndex((t) => t.includes(tags[4]))
          return a >= 0 && b >= 0 && a === b - 1
        },
        { timeout: 10_000 },
      )
      .toBe(true)

    // 移除（新）队尾 tags[4]：API 与 GUI 一致缺失该条目。
    const newTail = stack.locator(':scope > div', { hasText: tags[4] })
    await newTail.getByRole('button', { name: /移除提交/ }).click()
    await expect.poll(apiPending, { timeout: 10_000 }).not.toContain(tags[4])
    await expect(stack.locator(':scope > div', { hasText: tags[4] })).toHaveCount(0, {
      timeout: 10_000,
    })
    // 其余条目原位保留：tags[5] 仍在队尾（相对序谓词，不钉全量数组——
    // 队头可能已在消费）。
    await expect
      .poll(
        async () => {
          const texts = await apiPending()
          return texts.includes(tags[5]) && texts.indexOf(tags[5]) === texts.length - 1
        },
        { timeout: 10_000 },
      )
      .toBe(true)

    // 队列自然排空（排队回合也会跑完），会话收敛回 done。
    await waitStatus(page.request, key, ['done'], 30_000)
    await expect(stack).toHaveCount(0, { timeout: 10_000 })

    expect(collector.clean()).toEqual([])
  })
})
