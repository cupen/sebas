# Proposal

## Why

工作台主流程（开对话 → 发消息 → 看流式回复）在四类状态下不可用或表现错误，实测于隔离沙箱：

1. 执行体不可用时（无 provider），首页零提示，创建对话框里唯一 agent 是一条**不可点击**的灰字；同屏「模型」字段却写着「模型目录不可用，将使用 agent 默认模型」，与真相矛盾。
2. 会话详情快照不带 `turn_engaged`（服务端 `skip_serializing_if` 仅 true 时上 wire，前端类型却声明必带且禁用了字符串回退）。刷新或深链进入在跑回合时，提交控件显示「发送」而非「停止/排队」，流式尾巴还会误走 Markdown 管线。
3. 流式尾巴按 `pre-wrap` 原样保留软换行，定稿后切 Markdown 折叠换行——回合结束瞬间整块重排（实测高度 1297px → 726px）、阅读位置倒退 571px。
4. 未读缝在聚焦贴底会话里误绘且粘住：读锚基线取到瞬时 `msg_count`（常为 0），缝只在开卷时取一次、此后不随锚重算。

## What Changes

- 执行体不可用升为一等状态：工作台空态与创建对话框给出**可操作**的引导（指向「设置 → 模型」），「模型」字段提示不得与执行体不可用自相矛盾。
- 会话详情快照恒带 `turn_engaged`。**BREAKING**：该键从「仅 true 时出现」改为每次响应都在。
- 流式尾巴与定稿排版口径一致：定稿 SHALL NOT 重排已渲染内容、阅读位置不得跳变；回合摘要等元信息独立成单元，不与正文同段。
- 未读缝：读锚基线不得取瞬时计数；缝随锚推进重算；聚焦且贴底观看期间 SHALL NOT 绘出。
- 补齐 `session.turn_stalled` 的分级通知消费（点名会话与释放条数）——该事件已在帧词表里声明但无消费方。
- 「跳到最新」浮标不得遮挡提交控件。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `webui`: 执行体不可用的呈现与可操作引导；会话详情快照恒带 `turn_engaged`；stall 解除队列的分级通知。
- `session-unread-badge`: 读锚基线的取值时机与未读缝的重算规则。
- `react-webui`: 流式呈现稳定性（定稿不重排、阅读位置不跳变、元信息独立成单元）与浮标避让。

## Impact

- 前端：`Shell.tsx`、`WorkbenchHome.tsx`、`SessionCreateModal.tsx`、`ConversationPane.tsx`、`TranscriptView.tsx`、`transcript-model.ts`、`ProjectRail.tsx`、`conversation.module.css`。
- 后端：`crates/sebas-webui/src/models.rs`、`api.rs`（详情快照序列化）。
- 契约：`GET /api/sessions/{key}` 响应新增恒定键；无新增端点、无帧形状变更。

## Non-goals

- 不重做交互蓝图，不改主题与配色。
- 不改流式传输契约（合并窗、帧形状、resync 语义）。
- 不动任务中心、设置页、鉴权面。
- 不引入转录虚拟化或窗口化。
