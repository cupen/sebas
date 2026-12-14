# Tasks

> 顺序依赖：第 5.1 条曾依赖 `fix-webui-realtime-state` 的落点；其 D2 只下沉状态扇出、通知副作用留在 app-shell，落点已定（design D6），无跨 change 依赖。

## 1. 回合占用事实同口径

- [ ] 1.1 三个序列化点全部恒带 `turn_engaged`（详情 `api.rs`、`/api/summary` 行 `routes.rs::session_summary`、`SessionRow` `models.rs`），并翻转钉住缺省的既有断言（`session_endpoints_test.rs` 的休眠行与已结算详情、`testsuite_e2e_test.rs` 的结算轮询）；`src/shell_cmd.rs` 的 `unwrap_or(false)` 改为缺省即报错；验证：`cargo test -p sebas-webui` 通过，新增断言覆盖「空闲详情与休眠行含 `turn_engaged: false`」，且 shell 侧单测覆盖缺省报错。
- [ ] 1.2 前端类型收紧（行、summary 行、详情三处必带）并补单测：详情快照的 `turn_engaged` 驱动提交控件与尾巴 live 标志（true → 停止/排队，false → 发送）；验证：`pnpm test` 与 `pnpm typecheck:react` 通过。

## 2. 流式呈现稳定

- [ ] 2.1 让流式尾巴与定稿共用同一条 Markdown 渲染路径，解析范围限于当前尾巴 run 并按固定窗口限频；`turn_engaged` 翻转时先刷出挂起的尾巴文本再应用翻转；验证：现有转录单测全绿，且新增用例断言流式与定稿走同一渲染分支、翻转时尾巴先刷出。
- [ ] 2.2 补单测：含软换行的回复在流式期与定稿后产出同一排版口径（换行折叠一致）；验证：新增用例通过。
- [ ] 2.3 在 `groupConversation` 里把四个合成前缀（`🗒 ` / `⏳ ` / `🛡 ` / `⚠ `）的 markdown 条目拆成独立单元（计 0 段），补渲染分支与单测；验证：新增用例断言摘要不与正文同段、`unitSegmentCount` 与拆分前一致、摘要之后到达的 `⚠` 尾随行不并入正文。
- [ ] 2.4 补浏览器级回归：长流式回合定稿（`turn_engaged` 翻转且正文不再变化）前后 `scrollTop` 变化不超过 1px、已渲染单元的 `offsetTop` 不变；验证：`tests/testsuite-webui` 新增用例在沙箱通过。
- [ ] 2.5 补性能证据：按 `react-webui`「流式性能具有可重复的验收证据」在 `perf.html` 跑 `stream` / `burst`，记录 `parse` / `sanitize` 计数、rAF p95 与长任务；不达标则按 design D2 备选 (c) 改为只解析最后一个块；验证：证据与结论写回 design.md 的 D2。

## 3. 未读缝与读锚基线

> 3.1 已完成（复现定因，结论与证据表在 design D3）：**不收紧基线规则**、不补 spec 条款；逐单元画缝由 3.2 修，误绘与锚滞后由 3.3 修。临时 spike 已删除。

- [x] 3.1 复现「聚焦贴底观看期间误绘且粘住」并定因：在 `tests/testsuite-webui` 用例里分别隔离三个成因——(a) rail 首见基线取到瞬时 0、(b) 面板沿用开卷边界快照不随锚重算、(c) 渲染层对每个越锚单元各画一条缝；验证：结论写回 design.md 的 D3（选「不改基线规则」或「收紧 + 补 MODIFIED 条款」），且 (c) 无论结论如何都立项修复。——**已完成**：结论 = 不改基线规则（design D3），(c) 由 3.2 修；顺带发现观看期间锚推进依赖帧序（归 3.3）。
- [ ] 3.2 渲染层只画第一条越锚边界（`TranscriptView` 的 `showSeam` 加「只画第一条」守卫）；验证：新增单测覆盖「锚后有两个以上单元时只存在一条 `role="separator"`」。
- [ ] 3.3 让未读缝按到达上下文重算，不再沿用开卷时登记的边界快照（机制见 design D4）；并让观看期间的锚推进不再依赖帧序——重推导/结算的触发须含 `turn_engaged` 翻转本身（design D3 的复现发现）；验证：新增单测覆盖「基线修正后不绘缝」「已看内容不重现分界线」「观看期间到达不绘缝」与「定稿翻转后无后续条目变化时锚仍推进到最终计数」。
- [ ] 3.4 补浏览器回归：聚焦贴底观看期间到达不画缝，切走后到达恰好画一次；夹具须复刻复现几何——开卷时已有 1 回合短未读尾段（开卷居中被夹到底部），全已读开卷测不到误绘（design D3 的 P0/P1）；验证：`tests/testsuite-webui` 新增用例通过。

## 4. 执行体不可用的可操作引导

- [ ] 4.1 消费 `/api/summary` 的 `execution_bodies`，在工作台空态与创建对话框顶部按 `ok=false` 的执行体逐体给出同源引导（`sebas` → Models，`acp` → Agents；段缺省时不渲染）；创建对话框的 summary 来源做成可注入；验证：新增单测覆盖「sebas 不可用时两处都出现引导」「acp 不可用时引导指向 Agents」「段缺省时两处都不渲染」。
- [ ] 4.2 让设置弹窗接受外部指定分区：`SettingsPage` 增 `initialSection`（优先于 localStorage 记忆），`Shell.openSettings` 接受分区，空态与创建对话框各拿到 `onOpenSettings(section)`；验证：新增单测断言点击引导后设置弹窗打开且聚焦对应分区（Models 与 Agents 各一例）。
- [ ] 4.3 模型字段提示在执行体不可用时不再声称「将使用 agent 默认模型」；验证：新增单测断言该文案不出现。
- [ ] 4.4 补浏览器回归：空 provider 实例可从首页一键到达「设置 → 模型」，零 ACP agent 定义时可一键到达「设置 → Agent」；验证：`tests/testsuite-webui` 新增用例通过。

## 5. stall 通知与浮标避让

- [ ] 5.1 在 app-shell 的 WS 分发里补 `session.turn_stalled` 分支（与 `session.pending_dropped` 同处），经分级通知层弹 warn 并按会话 key 去重；会话名读 store 当前快照的行 label（不得读 effect 闭包里的 `list`），缺省回退 encoded key 尾段；验证：新增单测断言通知内容点名会话与释放条数、重复帧只留一条。
- [ ] 5.2 把 `.scroll` 包进 `position: relative` 的滚动区容器，「跳到最新」相对该容器定位且仍在滚动容器之外（不改 `scrollHeight` 与贴底判定）；验证：浏览器用例断言桌面与 375px 视口下浮标与提交按钮、模式/模型选择器、审批区均不重叠。

## 6. 集成验收

- [ ] 6.1 进程级 e2e：详情与会话行恒带 `turn_engaged`、`session.turn_stalled` 通知可达；验证：`invoke testsuite-e2e` 相关用例通过。
- [ ] 6.2 全量门禁：`cargo test --workspace`、`pnpm test`、`pnpm typecheck:react` 与浏览器套件全绿；验证：四条命令均以零退出码结束。
