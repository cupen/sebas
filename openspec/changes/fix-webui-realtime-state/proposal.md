# Proposal

## Why

工作台的实时状态有五处结构性问题，均在隔离沙箱读码核实：

1. **增量游标形同虚设**：`api.session(key, entriesAfter?)` 支持 `entries_after`，但 `WorkbenchHome` 接线时丢掉了第二个参数，`open`/`refresh` 一律全量拉取——每次刷新与重同步都取回整份转录，违反 `webui` 既有的「正文只经详情端点的增量游标」「不得整份重取」要求。
2. **帧分发读过期闭包**：app-shell 的 WS 订阅 effect 依赖里没有 `list`，却用 `list.recent_sessions` 解析 `permission.requested` 的会话键；挂载后新建的会话解析不到，rail 的 waiting 徽标不会亮（违反 `permission-flow`「必须可观察为待批」）。
3. **可达性双源**：fatal 横幅读 WS `core.reachability` 帧，composer 提交门读 `/api/summary` 的 reachability 段；帧翻转时不刷新 summary，两者可长期不一致。
4. **重同步只覆盖聚焦会话**：`session.resync` 无载荷，客户端只重取聚焦转录；丢帧同样会让 rail 的计数与状态陈旧，却无人重取。
5. **在途快照被帧作废后不重试**：相位帧每次都推进世代令牌、作废在途 `refresh()`，丢弃后无重试，会话列表与 summary 可长期停在旧快照。

## What Changes

- 详情读取真正走增量游标：首开全量建立基线，刷新与重同步按游标增量合并。
- 帧分发按当前行集解析会话键，不再依赖 effect 闭包快照。
- 可达性归一为单一事实源，提交门与 fatal 横幅同源消费。
- 重同步信号同时重取会话列表与聚焦会话快照。
- 在途快照被实时帧作废后 SHALL 重新收敛，不得静默停留在旧快照。
- app-shell 拆分：WS 扇出下沉到 store 层，跨层通信收敛为单一机制（纯重构，无行为变化）。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `webui`: 可达性单一事实源（提交门与横幅同源）；在途快照被作废后的收敛义务。
- `live-turn-stream`: 重同步信号的重取范围（无载荷帧 SHALL 覆盖会话列表与聚焦会话）。

## Impact

- 前端：`Shell.tsx`、`WorkbenchHome.tsx`、`conversation-store.ts`、`session-store.ts`、`ConversationPane.tsx`。
- 后端：无改动（`entries_after` 已在详情端点就绪）。
- 契约：无 wire 变化。

## Non-goals

- 不改帧形状、合并窗与 resync 信号本身。
- 不改后端详情端点。
- 不引入新的状态库依赖。
- 不动任务中心、设置页与鉴权面。
