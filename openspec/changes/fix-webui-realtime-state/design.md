# Design

## Context

见 proposal.md 的 Why。三条现状约束决定做法：

- `webui` 的「Session dashboard and focus semantics」已要求正文只经详情端点的增量游标读取、且流式帧不得引发整份重取；后端 `entries_after` 已就绪，缺的只是前端接线。
- `permission-flow` 要求审批请求「必须可观察为待批（读模型 + rail waiting 徽标）」；当前徽标路径依赖一个读过期闭包的 key 解析。
- `api/ws.ts` 的注释声称「app-shell 独占持有可达性状态，横幅与 composer 提交门同源消费」，实现并未同源——提交门读的是 summary 快照。

## Goals / Non-Goals

**Goals:**

- 让「正文」「会话行事实」「可达性」三类状态各只有一个读取路径。
- 消除因闭包快照与世代作废造成的静默陈旧。

**Non-Goals:**

- 不改帧形状、合并窗与 resync 信号本身（不给 resync 加载荷）。
- 不改后端详情端点。
- 不引入新的状态库。

## Decisions

### D1 游标接线：首开全量、刷新与重同步走增量

**选择**：`open` 保持全量以建立基线；`refresh` 传 `entries_after = cursor` 并按 `position` **合并**而非替换；`resetCursor` 后（重同步、世代矛盾）回退全量。

**理由**：现状 `load` 直接用响应 `entries` 覆盖本地列表——一旦传游标就会丢历史，必须先改成合并。既有要求已规定「快照世代与本地游标矛盾时丢弃游标重取全量」，回退路径现成。

**备选**：refresh 也全量（现状）——长转录下每次刷新与重同步都取回整份，违反既有要求。

### D2 WS 扇出下沉到 store，视图不再解析帧

**选择**：会话帧的扇出从 app-shell 的 effect 移到 store 层（store 自己订阅 `sharedWs`），app-shell 只订阅 store 快照。`permission.requested` 的 key 解析在 store 内读当前行集。

**理由**：把 `list` 加进 effect 依赖会让每次列表变化都重订阅并触发一次 `refresh()`（effect 体里有 `reconnectNow()` 与 `sessions.refresh()`），比现状更糟；下沉到 store 后解析天然读最新行集。

**备选**：在 effect 外用 `useRef` 持有最新 `list`——能修好这一处，但帧分发仍散在布局组件里，Shell 的职责问题没解。

### D3 可达性归一为单一状态

**选择**：新增一份归一化的可达性状态，来源为 `core.reachability` 推送与 `core.reachability.get` 主动查询；summary 的 reachability 段只作首屏初值。横幅与提交门同读这一份。

**理由**：帧翻转时刷新 summary 既多一次请求又留窗口。备选「帧到达时 `sessions.refresh()`」被否。

### D4 重同步范围

**选择**：收到 `session.resync` 时，store 层重取会话列表，聚焦会话侧重取详情与审批读模型。

**理由**：帧无载荷，客户端无法判定「受影响会话」；丢帧影响 rail 的计数与相位（它们来自帧），只重取转录不够。**备选**：给帧加会话载荷——改 wire 形状，超出本 change。

### D5 在途快照重新收敛

**选择**：被世代令牌作废的 `refresh()` SHALL 重新排一次（同一窗口内去重），不静默丢弃。

**理由**：现状 `refresh` 在 `!isCurrent(token)` 时直接返回旧状态且无重试；持续帧下列表与 summary 会长期停在旧快照。

### D6 拆分的边界

**选择**：app-shell 收敛为「布局 + 路由 + 浮层」；WS 扇出、会话行事实与可达性归 store。跨层通信收敛为 store 订阅；`sebas:ws-state` 与 `sebas:refetch` 两条 `window` 事件改为 store 订阅，`sebas:anchor-advanced` 保留（它是 localStorage 非响应式源的桥，与 React 无关）。

**理由**：三套并存是 Shell 膨胀的根因；anchor-advanced 的语义是「外部存储写入后通知读侧失效」，换掉它需要把读锚也搬进 store，超出本 change。

## Risks / Trade-offs

- **游标合并在 position 不连续时可能漏条目** → 保留既有「矛盾即全量」回退；合并按 position 幂等。
- **拆分会动到大量既有测试** → 按组推进，每组自带测试与回归。
- **重同步触发列表重取可能与在途刷新叠加** → 世代令牌 + 同窗口去重。
- **可达性归一会改变提交门的现有时序** → 需要回归「summary 请求失败时提交门不受影响」的既有场景。

## Migration Plan

纯前端发布，无 wire 变化、无数据迁移；`frontend/dist` 烘进同一二进制。回滚即整包回退。

## Open Questions

无。
