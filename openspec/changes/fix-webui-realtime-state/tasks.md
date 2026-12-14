# Tasks

## 1. 详情增量游标接线

- [x] 1.1 把 `WorkbenchHome` 的 `ConversationStore` 接线改为透传 `entriesAfter`；验证：新增单测断言 refresh 传入了当前游标。
- [x] 1.2 把 `ConversationStore.load` 从「响应覆盖」改为「按 position 合并」，并保留世代矛盾时回退全量；验证：新增单测覆盖增量合并、重复 position 幂等、矛盾回退三种情形。
- [x] 1.3 回归：长转录会话刷新与重同步不再取回整份转录；验证：新增单测断言请求带 `entries_after` 且历史条目未被重写。

## 2. 帧分发与过期闭包

- [x] 2.1 把会话帧扇出从 app-shell 的 effect 下沉到 store 层，store 自行订阅 `sharedWs`；验证：现有 store 与 shell 单测全绿。
- [x] 2.2 `permission.requested` 的会话键解析改读 store 当前行集；验证：新增单测覆盖「挂载后新建的会话收到审批帧时 rail waiting 徽标亮起」。
- [x] 2.3 回归 effect 体不再随依赖变化重订阅与重发 `refresh()`；验证：新增单测断言列表变化不触发重订阅。

## 3. 可达性单一事实源

- [x] 3.1 新增归一化的可达性状态（推送 + 主动查询 + summary 初值），横幅与提交门同读；验证：新增单测断言两者读到同一份状态。
- [x] 3.2 提交门不再读取 `/api/summary` 的 reachability 段；验证：新增单测断言推送翻转后提交门同步变化。
- [x] 3.3 回归「summary 请求失败时提交门不受影响」的既有场景；验证：既有与新增用例均通过。

## 4. 重同步范围与在途收敛

- [x] 4.1 `session.resync` 到达时同时重取会话列表与聚焦会话快照（含审批读模型）；验证：新增单测覆盖非聚焦会话行在重同步后收敛。
- [x] 4.2 被世代令牌作废的 `refresh()` 重新排一次（同窗口去重）；验证：新增单测覆盖「刷新在途时来了相位帧」与「持续帧不饿死刷新」。
- [x] 4.3 补浏览器回归：丢帧后重同步，rail 计数与相位收敛到最新；验证：`tests/testsuite-webui` 新增用例通过。

## 5. app-shell 拆分与通信收敛

- [x] 5.1 app-shell 收敛为布局、路由与浮层，WS 扇出与会话行事实归 store；验证：现有 shell 相关单测与浏览器用例全绿。
- [x] 5.2 把 `sebas:ws-state` 与 `sebas:refetch` 两条 `window` 事件改为 store 订阅，保留 `sebas:anchor-advanced`；验证：新增单测断言两条事件路径不再被使用且行为不变。

## 6. 集成验收

- [x] 6.1 进程级 e2e：长转录会话的刷新与重同步走增量游标、审批帧点亮 rail waiting 徽标；验证：`invoke testsuite-e2e` 相关用例通过。
- [x] 6.2 全量门禁：`cargo test --workspace`、`pnpm test`、`pnpm typecheck:react` 与浏览器套件全绿；验证：四条命令均以零退出码结束。
