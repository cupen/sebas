/**
 * Typed client for the backend JSON API (`/api/*`), mirroring the
 * `webui-api` capability contract. One place owns the shapes; views never
 * hand-roll fetch calls.
 */

import { notify } from '../notify.js'

export type StatusSlug =
  | 'starting'
  | 'queued'
  | 'working'
  | 'waiting'
  | 'done'
  | 'failed'
  | 'dormant'

/**
 * 待生效提交的处置（workbench-turn-queue D1）：`staging` = 并入首条消息
 * （spawn 窗口暂存）；`turn` = 按序执行的待执行回合。
 */
export type PendingDisposition = 'staging' | 'turn'

/**
 * One pending submission (workbench-turn-queue D1/D6): accepted by the core
 * but not yet started. `position` is the delivery-order index (staging
 * entries precede the turn queue); ids are per-session monotonic.
 */
export interface PendingSubmission {
  id: number
  text: string
  position: number
  disposition: PendingDisposition
  priority: boolean
}

/**
 * （add-remote-execution-node 8.x）远端会话的呈现信息，逐字对应 core 的
 * `RemoteSessionView`（冻结的 wire 契约）。`null`/缺省 = 主控本机会话——本机
 * 没有「节点在线吗」这个维度，**不伪造**一个 `online`。
 */
export interface RemoteSessionView {
  /** 会话所在执行节点的稳定标识。 */
  node_id: string
  /** `online` | `offline` | `terminated` | `gone`。 */
  node_status: string
  /** 离线/终止的成因（如实陈述；`terminated` 不等于「暂时联系不上」）。 */
  node_cause?: string | null
  /** 会话**期望**的 mode（`ask` / `edit` / `allow` / `auto`）。 */
  desired_mode?: string | null
  /** 执行体**实际强制**的 mode；与 desired 不同即「强制不了」，两个都要显示。 */
  effective_mode?: string | null
  /** 仍在等主控决定的悬空审批数；`> 0` = 在等人，不是在跑。 */
  parked_approvals: number
}

/**
 * （add-webui-round7-gaps 1.1）会话累计 token 用量，逐字对应引擎随会话快照
 * 输出的 `AppUsage`。通用 ACP 无 token 上报（其 usage 语义是 context/cost，
 * 不折算）——此时服务端 usage 为 null/缺省，界面如实呈现「未上报」，不以 0
 * 冒充。router 逐请求 timeseries（/usage 页）口径不受此影响。
 */
export interface SessionUsage {
  /** 报告用量的模型全名；null/缺省 = 引擎未报模型名。 */
  model?: string | null
  total_input: number
  total_output: number
}

export interface SessionRow {
  encoded_key: string
  /**
   * ⚠ /api/sessions 行**不带** `chat_id`（它在 summary 的 active_session
   * 与 detail 的词表里）；0-turn 占位行连 prompt_preview /
   * session_id_short 都为 null——展示名走 fullSessionLabel 的键尾段兜底。
   */
  chat_id?: string
  thread_id: string | null
  session_id: string | null
  session_id_short: string | null
  status: string
  status_label: string
  status_slug: StatusSlug
  status_glyph: string
  last_active: string
  last_active_unix: number
  is_active: boolean
  /** 绑定项目的稳定 id。`null` = inbox（无项目）。 */
  project_id: string | null
  /** Short preview of the first user message, used as display label. */
  prompt_preview: string | null
  /**
   * （fix-webui-approval-restore-and-session-identity 5.1，design D6）操作者
   * 设置的会话 label；null/缺省 = 未设置。行命名优先级：label → 首条 prompt
   * 预览 → 短 id。
   */
  label?: string | null
  /**
   * rail-declutter-unread：服务端累计的可见回复段数。rail 未读徽标 =
   * `msg_count − 共享读锚（unread-cursor 模块）`，聚焦会话即清零。
   */
  msg_count: number
  /** 当前生效的模型 id（ACP agent 的 configOptions）；null = 无模型选择面。 */
  current_model: string | null
  /** 该会话可选的模型 id 列表；fallback 给创建会话表单当下拉数据源。 */
  available_models: string[] | null
  /** 创建时绑定的执行后端 kind（add-composer-agent-binding）；null = 默认 kind。 */
  agent_kind: string | null
  /**
   * （agent-task-center 6.1/8.4）该会话推进的 beads 任务 id；缺省/null =
   * 非任务会话（服务端 None 不上 wire）。任务卡片的会话计数与详情页会话
   * 列表的数据源。
   */
  task_id?: string | null
  /** （wire-webui-sebas-agent-e2e）会话所属执行体（"acp"/"sebas"）；null = 未打标。 */
  backend?: string | null
  /** （workbench-turn-queue 7.4）待生效提交条数（Rail 关闭确认文案用）。 */
  pending_count: number
  /** （add-remote-execution-node 8.x）远端节点/mode/悬空审批呈现；null = 本机。 */
  remote?: RemoteSessionView | null
  /**
   * （session-slash-commands 2.2）agent 自广告的会话命令表。可选：空表不上
   * wire（旧 core 组合下键缺省）；缺省/空 = 无命令表面（composer 不渲染
   * 面板、不拦截 `/` 输入）。
   */
  available_commands?: AvailableCommandInfo[]
  /**
   * （fix-pending-queue-liveness 2.3）「回合占用」的引擎事实（WORKING ∨
   * 泊车 ∨ spawn 窗口）。（session-parallel-liveness-and-unread-polish 2.1，
   * D2）每帧/每行必带（无「只在 true 时上 wire」的兼容保留），消费方不再
   * 做 `status_slug === 'working'` 字符串回退。
   */
  turn_engaged: boolean
  /**
   * （session-parallel-liveness-and-unread-polish 1.3）spawn 失败原因原文。
   * 缺省/null = 非 spawn-failed 会话；失败会话行就地呈现原因。
   */
  spawn_failure_reason?: string | null
  /**
   * （3.2，D5b）操作者期望的 mode（控制面词汇）。非空 `string`，缺省
   * `'ask'`——wire/内存/UI 四层同一份字符串，无 null 路径。
   */
  desired_mode: string
  /**
   * （add-webui-round7-gaps 1.1）会话累计 token 用量（引擎快照透传）；
   * null/缺省 = 引擎尚无 usage 事件（通用 ACP 不上报 token——如实呈现
   * 「未上报」，不冒充 0）。
   */
  usage?: SessionUsage | null
}

export interface SessionSummary {
  chat_id: string
  thread_id: string | null
  session_id: string | null
  status: string
  status_label: string
  status_slug: StatusSlug
  status_glyph: string
  encoded_key: string
  /** 当前生效的模型 id；null = 无模型选择面。 */
  current_model: string | null
  /** 该会话可选的模型 id 列表；null/空 = 无模型选择面。 */
  available_models: string[] | null
  /** 创建时绑定的执行后端 kind（add-composer-agent-binding）；null = 默认 kind。 */
  agent_kind: string | null
  /** （wire-webui-sebas-agent-e2e）会话所属执行体（"acp"/"sebas"）；null = 未打标。 */
  backend?: string | null
  /**
   * （fix-webui-approval-restore-and-session-identity 4.1）绑定项目的稳定 id
   * ——聚焦反投影项目上下文的查找键。null = 无项目会话。
   */
  project_id?: string | null
  /** （workbench-turn-queue 6.1）待生效提交全量视图（投递序）。 */
  pending: PendingSubmission[]
  /** （add-remote-execution-node 8.x）远端节点/mode/悬空审批呈现；null = 本机。 */
  remote?: RemoteSessionView | null
  /**
   * （session-slash-commands 2.2）聚焦会话的命令表（composer 面板数据源）。
   * 可选：空表不上 wire；缺省/空 = 无命令表面。
   */
  available_commands?: AvailableCommandInfo[]
  /**
   * （fix-pending-queue-liveness 2.3）「回合占用」的引擎事实（WORKING ∨
   * 泊车 ∨ spawn 窗口）。（2.1，D2）每行必带，无字符串回退。
   */
  turn_engaged?: boolean
  // （fix-webui-streaming-liveness 3.3，D3 BREAKING）`entries` 已随 summary
  // 拆分退役：聚焦会话正文一律走 detail 游标路径
  // （`/api/sessions/{key}?entries_after=<n>`）。
  /**
   * （3.2，D5b）操作者期望的 mode（控制面词汇）。非空 `string`，缺省
   * `'ask'`；detail/行同形状真源。
   *
   * summary 投影按旧 core 兼容只在有值时透出（同 `turn_engaged`），消费端
   * 一律带 `?? 'ask'` 回退。
   */
  desired_mode?: string
  /**
   * （add-webui-round7-gaps 1.1）聚焦会话累计 token 用量；null/缺省 =
   * 引擎尚无 usage 事件（如实呈现「未上报」，不冒充 0）。
   */
  usage?: SessionUsage | null
}

export interface CardConfig {
  theme_color: string
  fold_long_output: boolean
  thinking_display: string
  max_user_text_chars: number
  max_tool_output_chars: number
}

export interface ProviderInfo {
  name: string
  /** config.toml `[provider.*]` 种子值（只读展示，不喂内核）。 */
  base_url: string | null
}

/**
 * （fix-webui-qa-round8 6.1）模型别名条目（providers 快照 `model_aliases`
 * 段的读形）：别名 → provider（可选上游模型覆写）。
 */
export interface ModelAliasEntry {
  provider: string
  upstream_model?: string
}

/** 操作员声明的模型事实（**只记录与展示**，内核请求行为不读它）。 */
export interface ModelFacts {
  text?: boolean
  vision?: boolean
  video?: boolean
  /** 上下文窗口（token）；`null`/缺省 = 未声明。 */
  context_window?: number | null
  /** 单次回复上限（token）；`null`/缺省 = 未声明。 */
  max_output_tokens?: number | null
}

/** 单模型可用性检查的结论：`category` 词表 = `ok` / `auth` / `model` /
 *  `rate_limited` / `upstream` / `unreachable` / `fake`（进程内假上游，不拨号）。
 *  结论恒 200——检查失败是诊断结果，不是请求错误。 */
export interface ModelCheckResult {
  model: string
  provider?: string
  ok: boolean
  category: 'ok' | 'auth' | 'model' | 'rate_limited' | 'upstream' | 'unreachable' | 'fake'
  status?: number | null
  detail?: string
}

/** /api/providers 的列表行（BFF 透传 core 状态库投影）。 */
export interface ProviderAdmin {
  name: string
  /** 内核唯一会拨的 Anthropic Messages 端点根；`fake://` = 进程内假上游。 */
  base_url: string
  /** 密钥只报是否已配置，原值永不出现在响应里。 */
  api_key_configured: boolean
  /** 模型 id 列表（强→弱，首条是默认模型）。 */
  models: string[]
  /** 模型 id → 事实（操作员声明；缺省/空表 = 未声明）。 */
  model_facts?: Record<string, ModelFacts>
  /** 该行能否被内核解析；`false` 时 `reason` 点名原因（存量脏行）。 */
  usable: boolean
  reason: string | null
}

/** （fix-webui-qa-findings M7）config.toml 种子 provider 行（Models 页只读视图）。 */
export interface ConfigSeededProvider {
  name: string
  base_url: string | null
  source: 'config'
  editable: false
  /** store 已有同名行 = store 赢（运行时权威），config 行仅存档语义。 */
  also_in_store: boolean
}

/** provider 创建/编辑 payload：条目三个必答字段 + 可选 `model_facts`（`name`
 *  是映射键，服务端从条目里剥掉）。`api_key` 空串 = 匿名；编辑时留空 = 保留
 *  库里的旧值（`base_url` 改成 `fake://` 时旧值不再继承）；显式 `null` = 清空
 *  已存密钥。`model_facts` 缺省 = 保留旧事实；显式给出（含 `{}`）= 整体替换。 */
export interface ProviderPayload {
  name?: string
  base_url: string
  api_key?: string | null
  /** 模型 id 列表，强→弱，首条是默认模型；`fake://` 行可留空。 */
  models: string[]
  model_facts?: Record<string, ModelFacts>
}

export interface RouterInfo {
  listen: string | null
  provider_count: number
  debug: boolean
  has_auth: boolean
  providers: ProviderInfo[]
}

/**
 * 一条 agent 自广告的会话斜杠命令（session-slash-commands D1/D2 的 TS 镜像，
 * 对应 Rust `sebas_acp::AvailableCommand`）。`name` 是提交时的命令词
 * （`/name`），`description` 是面板说明，`hint` 是参数提示（claude 的
 * `argumentHint` / ACP 的 `UnstructuredCommandInput.hint`）。命令表真源是
 * agent 自己的广告（claude 握手 / 通用 ACP `available_commands_update`），
 * 前端绝不硬编码；空表 = 无命令表面（内置 sebas 等），不是错误。
 */
export interface AvailableCommandInfo {
  name: string
  description: string
  hint?: string | null
}

/**
 * One conversation entry on the session payload（workbench-conversation-view
 * 1.1，design D1/D2）: `kind` is who produced it (`prompt` = operator
 * submission, `content` = agent side), `element_type` is the render type
 * (`markdown` | `thinking` | `tool` | `error`). The two sides of the
 * conversation share one ordered sequence — a client never rebuilds the
 * operator's turns from a separate field or from timestamps.
 */
/**
 * 转写条目的渲染类型词表（`element_type`，与 core 侧 `TurnEntry` 同源）：
 * markdown 正文 / thinking 过程 / tool 工具 / error 错误气泡 /
 * permission_mode_result 权限模式切换契约条目 / notice 中性提示条目。
 * `notice` 是零输出回合的合成提示（close-acceptance-blind-spots 4.2，
 * design D3）：回合正常结束但零可见输出时 core 追加，前端渲染为中性
 * 信息条——非错误语义，绝不复用 error 的红泡形态。
 */
export type ConversationElementType =
  | 'markdown'
  | 'thinking'
  | 'tool'
  | 'error'
  | 'permission_mode_result'
  | 'notice'
  // （fix-webui-qa-round8）一等系统契约条目：升级降级留痕（1.1）与模型
  // 切换留痕（5.2）——wire 词表见 sebas-domain TurnElementType。
  | 'escalate_downgrade'
  | 'model_change'

export interface ConversationEntryView {
  /** 0-based monotonic transcript position. */
  position: number
  kind: string
  element_type: ConversationElementType
  content: string
  /**
   * Unix seconds when this entry was appended (stamped at push time by
   * the core). `0` for entries without a known time — the client treats
   * those as anchor-less for the seen-boundary seam. The value is the
   * stable-identity anchor used by the conversation view's seam
   * visualisation: anchoring by position alone would drift onto a
   * different element when an older card refreshes in place.
   */
  created_at_unix: number
  /**
   * （workbench-agent-identity-and-process-folds D2）后端为工具条目构造的
   * 结构化标题（工具名 + 关键参数，如 `read · src/main.rs`）。可选：
   * 旧持久化条目没有该字段（undefined/null），前端回退通用标签。
   */
  title?: string | null
  /**
   * （fix-webui-qa-defects 5.2，design D5）错误条目的失败分类
   * （`spawn` | `stall` | `generic`）。可选：旧条目没有该字段，前端回退
   * 中性标签——错误气泡标签不再一律写死「spawn failed」。
   */
  failure_class?: string | null
  /**
   * （fold-tool-calls-into-process-tree 4.5）工具条目的上游 call id：
   * 前端按它把一次调用的 📖 条目与 ✓ 结果条目精确配对合并成一块。可选：
   * 旧持久化条目没有该字段（undefined/null），前端退化为未配对自成一块。
   */
  tool_use_id?: string | null
}

export interface SessionDetail {
  chat_id: string
  thread_id: string | null
  session_id: string | null
  status: string
  status_label: string
  status_slug: StatusSlug
  status_glyph: string
  /**
   * The conversation as one ordered entry sequence（design D1）. The former
   * single `user_prompt` and agent-output-only `body` fields are retired —
   * a client SHALL NOT reconstruct operator turns from a separate field.
   */
  entries: ConversationEntryView[]
  msg_id: string | null
  last_active: string
  /** （fix-webui-qa-round2 3.3）unix 原值：前端按本机时钟持续重渲相对时间。 */
  last_active_unix?: number
  encoded_key: string
  /**
   * rail-declutter-unread：服务端累计的可见回复段数。transcript 标记已读时
   * 以它推进共享读锚的 `anchor_count`，rail 徽标与 seam 保持一致。
   */
  msg_count: number
  /** 当前生效的模型 id（add-acp-model-selection）；null = agent 无模型选项。 */
  current_model: string | null
  /** 可选模型列表（agent 的 configOptions），会话详情模型选择器的数据源。 */
  available_models: string[] | null
  /** 创建时绑定的执行后端 kind（add-composer-agent-binding）；null = 默认 kind。 */
  agent_kind: string | null
  /**
   * （agent-task-center 9.1）该会话推进的 beads 任务 id；null = 非任务会话。
   * 会话头「Task bd-XX」回链的数据源。
   */
  task_id?: string | null
  /** （wire-webui-sebas-agent-e2e）会话所属执行体（"acp"/"sebas"）；null = 未打标。 */
  backend?: string | null
  /**
   * （fix-webui-qa-defects-round3 4.2）绑定项目的稳定 id——与 summary 行的
   * `project_id` 同词表（detail 投影本就下发，接口此前漏声明）。深链窗口
   * 里 summary 的焦点指针未落位时，归属反投影从 detail 取它。
   */
  project_id?: string | null
  /** （workbench-turn-queue 6.1）待生效提交全量视图（投递序）。 */
  pending: PendingSubmission[]
  /** （add-remote-execution-node 8.x）远端节点/mode/悬空审批呈现；null = 本机。 */
  remote?: RemoteSessionView | null
  /**
   * 操作者期望的 mode（add-agent-mode-selection，控制面词汇）。（3.2，D5b）
   * 非空 `string`，缺省 `'ask'`；composer 真源渲染，无空态选择器。
   */
  desired_mode: string
  /** 执行体回报的实际生效 mode；null = 未声称生效（与 desired 差异如实可见）。 */
  effective_mode?: string | null
  /**
   * （session-slash-commands 2.2）agent 自广告的会话命令表。可选：空表不上
   * wire（旧 core 组合下键缺省）；缺省/空 = 无命令表面。
   */
  available_commands?: AvailableCommandInfo[]
  /**
   * （fix-pending-queue-liveness 2.3）「回合占用」的引擎事实（WORKING ∨
   * 泊车 ∨ spawn 窗口）。（2.1，D2）每响应必带，无字符串回退。
   */
  turn_engaged: boolean
  /**
   * （session-parallel-liveness-and-unread-polish 1.3）spawn 失败原因原文
   * （与列表行同形状）。缺省/null = 非 spawn-failed；composer 就地呈现
   * 原因与重试入口。
   */
  spawn_failure_reason?: string | null
  /**
   * （add-webui-round7-gaps 1.1）会话累计 token 用量（引擎快照透传）；
   * null/缺省 = 引擎尚无 usage 事件（通用 ACP 不上报 token——如实呈现
   * 「未上报」，不冒充 0）。会话头芯片的数据源。
   */
  usage?: SessionUsage | null
}

/**
 * Whether the agent core is reachable from the backend. When `ok` is false
 * the composer is gated — submitting would only produce a confusing error
 * from the spawned child, so we surface `cause` up front.
 */
export interface ReachabilityInfo {
  ok: boolean
  /**
   * （add-webui-tiered-notices D5）机器可读不可达分档，与 `core.reachability`
   * 推送 / `core.reachability.get` 响应同词表；fatal 横幅按它分文案，kind
   * 缺失退化通用「核心不可达」。可达时缺省。
   */
  kind?: 'startup_failed' | 'auth_rejected' | 'disconnected'
  cause?: string
}

/**
 * wire-webui-sebas-agent-e2e: 双执行体的逐体可用性。`sebas` 不可用时 composer
 * 渲染该选项为 disabled + cause（不让操作员提交后才看到失败）。后端不区分
 * 执行体时省略该段（`execution_bodies?: …`）。
 */
export interface ExecutionBodyStatus {
  name: string
  ok: boolean
  cause?: string | null
}

export interface Summary {
  active_count: number
  dormant_count: number
  spawning_count: number
  total_sessions: number
  uptime: string
  recent_sessions: SessionRow[]
  active_session: SessionSummary | null
  active_session_key: string | null
  reachability: ReachabilityInfo
  execution_bodies?: ExecutionBodyStatus[]
}

export interface SessionList {
  recent_sessions: SessionRow[]
  active_count: number
  dormant_count: number
  spawning_count: number
  total_sessions: number
  active_session_key: string | null
}

/**
 * （fix-webui-qa-findings M9）Rust toolchain 探测三态：`ok`（版本在
 * `version`）/ `missing`（未安装）/ `error`（探测失败，`cause` 说明）。
 * About 据此区分「没装」与「没探测到」，不再显示裸「未知」。
 */
export interface ToolchainProbe {
  state: 'ok' | 'missing' | 'error'
  version?: string
  cause?: string
}

export interface About {
  uptime: string
  version: string
  /**
   * 构建时间（add-about-build-info）：UTC 口径 `YYYY-MM-DD HH:mm` 分钟精度；
   * 编译期不可得时为 `'unknown'`（照实显示，不隐藏行）。
   */
  build_time: string
  /** Git 分支名（add-about-build-info），编译期不可得时为 `'unknown'`。 */
  git_branch: string
  /** Git 短 hash（add-about-build-info），编译期不可得时为 `'unknown'`。 */
  git_hash: string
  /** （M9）运行时探测的 toolchain 三态。 */
  rustc: ToolchainProbe
  /** 编译期要求的最低 Rust 版本（构建门槛，与运行时探测是两个语义）。 */
  rustc_required: string
  router_listen: string | null
  provider_count: number
  /**
   * 新会话缺省 agent kind（preselect-last-used-model 3.2）：装配点从
   * `cfg.acp.default_kind()` 注入的运行时真值（About INSTANCE 段只读行）。
   */
  default_agent_kind: string
}

/**
 * One agent in the catalog (`GET /api/agents`，workbench-agent-wire-fix
 * 3.1/3.2) — the single availability source. `id` is the wire vocabulary
 * (`[acp.agents.*]` config key or the reserved `"sebas"`); `display` is
 * presentation only. Driver concepts never appear here.
 */
/**
 * （add-claude-model-slots）claude 模型档位名（封闭四档，序即强弱）。
 */
export type ModelSlot = 'fable' | 'opus' | 'sonnet' | 'haiku'

/** 四档位全清单（强弱序）——表单渲染与校验的单一出处。 */
export const MODEL_SLOTS: readonly ModelSlot[] = ['fable', 'opus', 'sonnet', 'haiku'] as const

/**
 * （add-claude-model-slots 3.1）claude agent 的模型档位映射 wire 形状：扁平
 * 对象 `{ <slot>: <modelId>, ..., default: <slot> }`。至少启用一档，且
 * `default` 必须落在启用档上（服务端校验；前端组装时同样保证）。
 */
export interface ModelSlotMapping {
  fable?: string
  opus?: string
  sonnet?: string
  haiku?: string
  default: ModelSlot
}

export interface AgentKindInfo {
  id: string
  display: string
  reachable: boolean
  cause?: string
  version?: string
  /**
   * （fix-webui-qa-round2 2.4，D-A4）未兜底的原始 display 配置（null = 未
   * 设置）。`display` 缺省回退 id，编辑表单回填以此字段为准才能区分
   * 「显式设置为与 id 相同」与「从未设置」。
   */
  display_raw?: string | null
  // ---- 以下为 store 行的 launch 定义回填面（fix-webui-qa-round2 2.4，
  // ---- M-A4）：仅 /api/agents 对 store 行富化时出现；键缺省 = 未设置。
  driver_raw?: string
  /**
   * （fix-webui-qa-round14 4.8，D-4-4）store 行的存量启动 path（未兜底）：
   * 编辑表单的「自定义 ACP 命令」以它（加存量参数）预填——不得以硬编码
   * `opencode` 覆盖存量 argv[0]（agent-settings「以存储值预填」明文）。键
   * 缺省 = 未设置（config 种子行 / 内置行不携带）。
   */
  path_raw?: string
  args?: string[]
  work_dir?: string | null
  sessions_dir?: string | null
  /**
   * （add-claude-model-slots 3.1）store 行的存量模型档位映射（含 default）：
   * 编辑表单预填与 new-session 联动据此；键缺省 = 未配置（回退内置表）。
   */
  models?: ModelSlotMapping
}

/**
 * agents 域 mutation 的 launch 定义载荷（add-agent-settings-and-session-titles
 * 5.3）：与 core 校验词表逐字对齐。`driver` 封闭于 `acp`（opencode 是表单
 * 预设 = `driver: "acp"` + `path: "opencode"` + `args: ["acp"]`，不是驱动）。
 * POST 需要完整定义；PUT 是**部分更新**——只提交改动面，未提交的字段保留
 * 存量，显式 `null` 清除。
 */
export interface AgentLaunchPayload {
  driver: string
  path?: string | null
  args?: string[] | null
  display?: string | null
  /**
   * （add-claude-model-slots 3.1）claude 模型档位映射（仅 claude driver 可
   * 携带）；`null` = 清除存量（未配置）。旧 `string[]` 形状已被服务端
   * typed 拒绝。
   */
  models?: ModelSlotMapping | null
  startup_timeout_secs?: number | null
  idle_kill_secs?: number | null
  work_dir?: string | null
  /** （fix-webui-qa-round2 2.4，M-A4）claude 驱动的 sessions 目录覆盖。 */
  sessions_dir?: string | null
}

/**
 * （add-agent-auto-install 3.1）`POST /api/agents/install` 的应答：
 * 私有前缀里最终 bin 的绝对路径 + 探测版本（探测不到则缺省），以及本次是否
 * 补建了 agents store 行（false = 该 id 已有定义，未改动）。
 */
export interface AgentInstallResult {
  installed: boolean
  path: string
  version?: string
  agent_created: boolean
}

/**
 * `GET /api/env` 单条目的分类（split-env-vars-settings-section D2）：
 * `plain` = 非敏感（可显实际值）；`set_unset` = 敏感（只显已设置/未设置，
 * 值经服务端遮蔽、永不出现在响应里）。
 */
export type EnvVarKind = 'plain' | 'set_unset'

/**
 * `GET /api/env` 策划清单里的一条环境变量。`plain` 已设置时 `value` 是
 * 实际值，未设置时 `value = null`（默认值说明随 `what` 下发，前端标注
 * 「未设置（用默认）」）。`set_unset` 项 `value` 恒为 null；`set` 布尔表达
 * 已设置与否——**该字段缺失时前端无法断言状态**，必须如实呈现「无法确定」
 * 而不是按未设置处理（防御性解析）。
 */
export interface EnvVarEntry {
  name: string
  what: string
  kind: EnvVarKind
  value: string | null
  set?: boolean
}

// ─── usage 时序聚合（add-usage-statistics；add-local-usage-statistics 4.2
// 起为双源聚合形状：桶内模型行带可选 per-source 小计，`source=all` 且
// router 缺席时载荷带 `router_cause`）──────

/** 一个来源的小计（五项数值；载荷缺省时按 0 补齐）。 */
export interface UsageSourceSubtotal {
  requests: number
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_creation_tokens: number
}

/** 桶内单模型行的 per-source 小计（仅合并口径 `source=all` 的载荷携带）。 */
export interface UsageSourceSplit {
  router: UsageSourceSubtotal
  local: UsageSourceSubtotal
}

/** 一桶内单模型的四类 token 明细 + 请求数。 */
export interface UsageModelUsage {
  /** 路由模型名；router 侧 `model` 为 NULL 的记录归 `(unknown)` 桶。 */
  model: string
  requests: number
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_creation_tokens: number
  /** per-source 小计（合并口径独有；单源载荷缺席）。 */
  by_source?: UsageSourceSplit
}

/** 一个时间桶：天粒度 `bucket` = `YYYY-MM-DD`；小时粒度 = `00`–`23`。 */
export interface UsageBucket {
  bucket: string
  models: UsageModelUsage[]
}

/** 聚合响应：零填充完整窗口 + 全窗合计。 */
export interface UsageTimeseries {
  granularity: 'day' | 'hour'
  days: number
  tz_offset: number
  buckets: UsageBucket[]
  totals: UsageModelUsage
  /** `source=all` 且 router 缺席时的结构化 cause（缺席源如实标注；
   * 单源与 router 在场的合并响应不带此键）。 */
  router_cause?: string
}

/**
 * Execution-backend hint sent with `POST /api/sessions`. `"sebas"` spawns the
 * built-in kernel; `"acp"` (the default) spawns the configured default
 * third-party agent; `"acp:<slug>"` selects a specific configured agent kind.
 * Single-backend seams ignore the field.
 */
export type BackendHint = 'acp' | `acp:${string}` | 'sebas'

/** Parsed form of a [`BackendHint`]: the driver plus the optional kind slug. */
export interface ParsedBackendHint {
  driver: 'acp' | 'sebas'
  /** Agent kind slug for `acp:<slug>`; absent for the default `acp`. */
  slug?: string
}

/**
 * Normalize a backend-hint string into its driver + optional slug. The bare
 * `acp` hint (and any unrecognized value) resolves to the configured default
 * third-party agent, mirroring the backend's "empty kind = default" rule.
 */
export function parseBackendHint(hint: string): ParsedBackendHint {
  if (hint === 'sebas') return { driver: 'sebas' }
  if (hint.startsWith('acp:')) {
    const slug = hint.slice('acp:'.length)
    return slug ? { driver: 'acp', slug } : { driver: 'acp' }
  }
  return { driver: 'acp' }
}

/**
 * The operator's answer to a gated tool call, mirroring the backend's
 * internally-tagged `PermissionDecision` (session_backend.rs): on the wire
 * each variant is `{"decision": "allow_once" | "allow_session" | "deny"}`
 * or `{"decision": "escalate", "reason": "…"}`, and the answer endpoint
 * nests it as `{decision: <PermissionDecision>}`.
 */
export type PermissionDecision =
  | { decision: 'allow_once' }
  | { decision: 'allow_session' }
  | { decision: 'deny' }
  | { decision: 'escalate'; reason: string }

/**
 * RBAC 角色词表（add-webui-multiuser-rbac）：固定四档，映射由服务端代码
 * 定义（D3）。前端只做呈现层裁剪（隐藏无权限入口），防线在服务端路由层。
 */
export type Role = 'root' | 'admin' | 'member' | 'viewer'

/** 角色词表的规范顺序（新建/改角色下拉的数据源；跟随代码，不落配置）。 */
export const ROLES: readonly Role[] = ['root', 'admin', 'member', 'viewer'] as const

/**
 * 鉴权模式（restore-webui-auth）：`[service.webui] auth` 的三态——缺省/空串
 * = `off`（无门禁）、`rbac`（多用户 + 角色 + 密码）、`token`（单个 env
 * token，恒为 root）。模式只由 `GET /api/auth/me` 报告，前端不猜。
 */
export type AuthMode = 'off' | 'rbac' | 'token'

/**
 * `GET /api/auth/me` 的响应（每种模式下恒 200、免登录门）。`role`/`username`
 * 未认证时为 null；token 模式已认证时 `role` 为 `root`、`username` 为 null。
 */
export interface AuthInfo {
  mode: AuthMode
  authenticated: boolean
  username: string | null
  role: Role | null
}

/**
 * `/api/users` 列表条目（仅 rbac 模式注册，仅 root 可读）：无任何哈希字段——
 * 盐/哈希绝不 travels the wire，这里也不为它们留位。
 */
export interface UserRecord {
  id: number
  username: string
  role: Role
  enabled: boolean
  created_at_unix: number
  updated_at_unix: number
}

// ---- Skills 管理面（add-agent-skills 5.2）--------------------------------

/**
 * `GET /api/skills` 的一行：仓内一个条目（agentskills 格式：目录 +
 * SKILL.md + 随附文件）。`reason` 只在 `valid=false` 时出现在 wire 上。
 */
export interface SkillEntry {
  name: string
  description: string | null
  /** 随附文件（`/` 分隔的相对路径，已排序）；不含 SKILL.md 本身。 */
  attachments: string[]
  valid: boolean
  /** invalid 成因（frontmatter 缺字段 / SKILL.md 缺失等）。 */
  reason?: string
}

/** `GET /api/skills/{name}`：SKILL.md 原文（前端渲染 markdown）+ attachments。 */
export interface SkillDetail {
  name: string
  /** 条目在仓但缺 SKILL.md（invalid）时为 null——诚实呈现，不是 404。 */
  text: string | null
  attachments: string[]
}

/** 一次 sync 对一个 backend 落点的报告（「仓 wins」语义的呈现层）。 */
export interface BackendSkillSyncReport {
  backend: string
  written: string[]
  overwritten: string[]
  deleted: string[]
  /** 名外条目计数（用户私产：服务端不读不导不动，只报数）。 */
  private_ignored: number
}

/** `POST /api/skills/sync` 的响应：逐 backend 报告 + 无落点 backend 名单。 */
export interface SkillsSyncResponse {
  reports: BackendSkillSyncReport[]
  no_placement: string[]
}

/** Error carrying the HTTP status so callers can branch on typed rejections. */
export class ApiError extends Error {
  readonly status: number
  /**
   * 机器可读拒绝码（unify-router-process-shape 2.2/2.3 的错误信封）；错误体
   * 未携带时为 null。调用方据此区分「业务拒绝（可交互兜底）」与「普通失败
   * （内联呈现）」。
   */
  readonly code: string | null
  /** 与 `code` 同行的数值载荷；缺失/非数值为 null。 */
  readonly count: number | null
  constructor(
    status: number,
    message: string,
    code: string | null = null,
    count: number | null = null,
  ) {
    super(message)
    this.status = status
    this.code = code
    this.count = count
  }
}

/**
 * 呈现用错误文本（webui-i18n-sweep 1.4）：取 `Error.message`，非 Error 值
 * 原样字符串化。替代裸 `String(err)`——后者走 `Error.prototype.toString`，
 * 会在中文消息前拼出英文 "Error: " 前缀，破坏界面语言一致性（后端消息
 * 正文保持透传，不翻译）。
 */
export function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

/**
 * 网络级失败（add-webui-allowed-roots D6）：请求根本没拿到 HTTP 响应——
 * 服务进程死了、连接被拒、DNS 失败——fetch 抛 TypeError。统一包装成
 * `NetworkError`，让视图能区分「后端拒绝（ApiError）」与「进程没了」。
 */
export class NetworkError extends Error {
  constructor(message = '无法连接服务器（服务可能未运行）') {
    super(message)
    this.name = 'NetworkError'
  }
}

/**
 * 401 全局处理器：受保护面（非豁免路径）拿到 401 即会话失效/未认证，宿主
 * 据此上 WS 闸并回到登录墙。登录/登出/探活自身失败不走这里（否则登录失败
 * 即循环跳转）。
 */
let onUnauthorized: (() => void) | null = null
export function setUnauthorizedHandler(handler: (() => void) | null): void {
  onUnauthorized = handler
}

/**
 * 登录门自身的端点：它们的 401 是**业务应答**（凭据错误等），不触发全局
 * 跳转。`/api/users*` **不**豁免——那里的 401 意味着会话过期，必须回登录页。
 */
export function isAuthExempt(path: string): boolean {
  return (
    path === '/api/auth/me' ||
    path === '/api/auth/login' ||
    path === '/api/auth/logout'
  )
}

/**
 * 统一通知拦截的豁免名单（add-webui-tiered-notices D4/4.1，注释互链
 * `openspec/changes/add-webui-tiered-notices`）——**唯一清单**。名单内的
 * 调用点都已有内联错误呈现（表单就地报错 / 列表自带重试态），拦截器跳过
 * 以免同一失败双弹；新增 API 调用点若失败已就地呈现，必须把它的 path 模式
 * 加进来（并注明调用点），否则会自动弹 warn。
 */
const NOTIFY_EXEMPT_PATHS: RegExp[] = [
  // 登录门（isAuthExempt 同名单）：登录/登出/探活自身失败就地呈现，且 401
  // 本就整体不入通知层（见 reportForNotice）。
  /^\/api\/auth\//,
  // Settings → Users 分区（失败一律内联呈现）。
  /^\/api\/users(\/|$)/,
  /^\/api\/env$/,
  /^\/api\/agents$/, // 新建会话对话框 / composer 目录（「目录不可用」内联态）
  /^\/api\/skills(\/|$)/,
  /^\/api\/providers(\/|$)/, // 含 /probe 抓模型（settings 表单内联）
  /^\/api\/provider-defaults$/, // settings + 新建会话对话框（目录不可用态）
  // composer 提交与回合内控制（composer / turn-stream / review-card 内联）。
  /^\/api\/sessions\/[^/]+\/(message|model|mode|cancel|pending|activate)/,
  /^\/api\/permissions\//, // review-card 应答（卡片内联重试）
  // dashboard / 列表加载与项目面（视图自带内联重试态 / 就地报错）。
  /^\/api\/summary$/,
  /^\/api\/sessions(\/|$)/, // 列表/详情加载（重试态）+ createSession 表单 +
  // switch/close/archive/restore（确认框内联）；activate 由调用方
  // fire-and-forget（失败不致命，占位保留）——全段豁免。
  /^\/api\/projects(\/|$)/, // rail 加载/增删/排序（内联 addError 等）
  /^\/api\/archive(\/|$)/,
  /^\/api\/fs\//, // folder-picker（内联错误态）
  // usage 视图（add-usage-statistics）：不可达空态 / 无数据空态都就地呈现，
  // 不再全局弹 warn。
  /^\/api\/usage\//,
]

/**
 * 影响面判级（spec「判级由前端按影响面裁定，HTTP 状态只是信号」）：拦截器
 * 只对**未豁免**的失败弹 warn——操作调用（非 GET）给「操作失败」文案，读
 * 给「加载失败」文案。当前视图面全部已豁免（各自内联），本规则先立、有源
 * 再接（proposal Non-goals 同款姿态）。
 */
function reportForNotice(method: string, path: string, message: string, status: number | null): void {
  if (status === 401) return // 401 由调用方/登录墙呈现，SHALL NOT 进入通知层
  if (NOTIFY_EXEMPT_PATHS.some((re) => re.test(path))) return
  const action = method === 'GET' ? '加载失败' : '操作失败'
  notify({
    level: 'warn',
    message: `${action}：${message}`,
    dedupeKey: `${method} ${path.split('?')[0]}`,
  })
}

/**
 * fetch 的唯一包装点：网络级失败（TypeError，无 HTTP 响应）转成
 * `NetworkError`；HTTP 响应（含 4xx/5xx）原样返回，由 `unwrap` 归一。
 * 网络级失败在转换前先过统一通知拦截（add-webui-tiered-notices 4.1）。
 */
async function doFetch(path: string, init?: RequestInit): Promise<Response> {
  try {
    return await fetch(path, init)
  } catch (e) {
    if (e instanceof TypeError) {
      const err = new NetworkError()
      reportForNotice(init?.method ?? 'GET', path, err.message, null)
      throw err
    }
    throw e
  }
}

async function unwrap<T>(resp: Response, path?: string, method = 'GET'): Promise<T> {
  if (resp.ok) return (await resp.json()) as T
  if (resp.status === 401 && onUnauthorized && path && !isAuthExempt(path)) onUnauthorized()
  let message = `HTTP ${resp.status}`
  let code: string | null = null
  let count: number | null = null
  /** Did the application answer with its own envelope? */
  let envelope = false
  try {
    // 错误体信封不钉死（unify-router-process-shape D4）：拒绝载荷可能是
    // 顶层 `{code, count}`，也可能是嵌套信封 `{error: {code, count}}`；
    // `error` 为字符串时仍是既有 message 语义。两处都找，缺失即 null。
    const body = (await resp.json()) as unknown
    if (typeof body === 'object' && body !== null) {
      const b = body as { error?: unknown; code?: unknown; count?: unknown }
      const inner =
        b.error !== null && typeof b.error === 'object'
          ? (b.error as { code?: unknown; count?: unknown })
          : b
      if (typeof inner.code === 'string') code = inner.code
      if (typeof inner.count === 'number') count = inner.count
      if (typeof b.error === 'string') {
        message = b.error
        envelope = true
      }
    }
  } catch {
    // non-JSON error body; keep the generic message
  }
  // Gateway-level failures (dev proxy / reverse proxy in front of a dead core)
  // carry no application envelope: they say "nothing is listening behind me",
  // which is the same fact as a refused connection. Reporting them as an
  // application rejection ("HTTP 502") hides that the core is gone.
  if (!envelope && (resp.status === 502 || resp.status === 503 || resp.status === 504)) {
    const err = new NetworkError(`无法连接服务器（服务可能未运行）：HTTP ${resp.status}`)
    if (path) reportForNotice(method, path, err.message, resp.status)
    throw err
  }
  if (path) reportForNotice(method, path, message, resp.status)
  throw new ApiError(resp.status, message, code, count)
}

async function get<T>(path: string): Promise<T> {
  return unwrap<T>(await doFetch(path, { headers: { accept: 'application/json' } }), path, 'GET')
}

/**
 * Build a request URL with a query string. One place owns query encoding
 * (URLSearchParams) so values containing `\`, `+`, `&`, CJK, … survive the
 * round trip (add-webui-picker-workdir-start). `null`/`undefined`/empty
 * values are omitted entirely — an absent param lets the server apply its
 * own default (e.g. browse-dirs' work root), unlike an empty string.
 */
export function withQuery(path: string, params: Record<string, string | null | undefined>): string {
  const qs = new URLSearchParams()
  for (const [key, value] of Object.entries(params)) {
    if (value) qs.set(key, value)
  }
  const query = qs.toString()
  return query ? `${path}?${query}` : path
}

async function post<T>(path: string, body?: unknown): Promise<T> {
  return unwrap<T>(
    await doFetch(path, {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        accept: 'application/json',
      },
      body: body === undefined ? '{}' : JSON.stringify(body),
    }),
    path,
    'POST',
  )
}

async function put<T>(path: string, body?: unknown): Promise<T> {
  return unwrap<T>(
    await doFetch(path, {
      method: 'PUT',
      headers: {
        'content-type': 'application/json',
        accept: 'application/json',
      },
      body: body === undefined ? '{}' : JSON.stringify(body),
    }),
    path,
    'PUT',
  )
}

async function del<T>(path: string): Promise<T> {
  return unwrap<T>(
    await doFetch(path, {
      method: 'DELETE',
      headers: { accept: 'application/json' },
    }),
    path,
    'DELETE',
  )
}

// Project registry namespace — defined first so `api.projects` can re-export it below.
const projects = {
  list: () => get<{ projects: Project[] }>('/api/projects'),
  // harden-core-channel-deployment 4.2/D7：本地降级路径的响应携带
  // `degraded: {cause}`（状态库路径无此字段）——前端据此就地提示
  // 「核心不可达，已写入本地注册表」。
  // add-remote-execution-node 8.1：`nodeId` 非空 = 注册到指定执行节点；
  // 缺省 = 本机节点（隐式，行为与既有注册一致）。远端路径由**该节点**判定。
  add: (path: string, nodeId?: string | null) =>
    post<Project & { degraded?: { cause: string } }>('/api/projects', {
      path,
      ...(nodeId ? { node_id: nodeId } : {}),
    }),
  /** 按稳定 id 移除项目（workbench-agent-wire-fix 2.5）。 */
  remove: async (id: string) =>
    unwrapText(
      await doFetch(`/api/projects/${encodeURIComponent(id)}/remove`, {
        method: 'POST',
      }),
      `/api/projects/${encodeURIComponent(id)}/remove`,
      'POST',
    ),
  reorder: (ids: string[]) =>
    post<{ projects: Project[] }>('/api/projects/reorder', { ids }),
  /**
   * 按稳定 id 重命名项目（fix-webui-qa-round9 3.1，project-session-actions）。
   * 服务端 trim；空名 / 纯空白 → 400（弹窗内联报错），未知 id → 404。
   */
  rename: (id: string, name: string) =>
    post<{ status: string; id: string; name: string }>(
      `/api/projects/${encodeURIComponent(id)}/rename`,
      { name },
    ),
  branch: (id: string) =>
    get<ProjectBranchInfo>(`/api/projects/${encodeURIComponent(id)}/branch`),
}

export const api = {
  // Auth（restore-webui-auth）：`me` 每种模式恒 200 且免登录门；login/logout
  // 只在 rbac 模式注册（其它模式 404，前端根本不调用）。
  authMe: () => get<AuthInfo>('/api/auth/me'),
  /** 请求体恰为 `{username, password}`；成功即下发 HttpOnly 会话 cookie。 */
  authLogin: (username: string, password: string) =>
    post<{ status: string; username: string }>('/api/auth/login', { username, password }),
  authLogout: () => post<{ status: string }>('/api/auth/logout'),

  // Users 管理（仅 rbac 模式注册，仅 root；越权 403、用户名占用 409、短密码
  // 400；最后启用的 root 与自我行由服务端拒绝）。密码/角色/启用变更与删除
  // 按需踢目标用户会话（服务端职责）。
  usersList: () => get<{ users: UserRecord[] }>('/api/users'),
  usersCreate: (username: string, password: string, role: Role) =>
    post<{ user: UserRecord }>('/api/users', { username, password, role }),
  usersSetPassword: (id: number, password: string) =>
    post<{ status: string }>(`/api/users/${id}/password`, { password }),
  usersSetRole: (id: number, role: Role) =>
    post<{ status: string }>(`/api/users/${id}/role`, { role }),
  usersSetEnabled: (id: number, enabled: boolean) =>
    post<{ status: string }>(`/api/users/${id}/enabled`, { enabled }),
  usersDelete: (id: number) => del<{ status: string }>(`/api/users/${id}`),

  // Reads
  summary: () => get<Summary>('/api/summary'),
  sessions: () => get<SessionList>('/api/sessions'),
  /**
   * Session detail（conversation-incremental-sync 2.1/D2）。`entriesAfter`
   * 给定 → 拼 `?entries_after=<n>`：响应结构不变，`entries` 只含
   * `position > n` 的条目（后端透传 `turns(key, n)`），status/pending 等
   * 其余字段照常随行；缺省 = 全量（现行为，老消费者零破坏）。
   */
  session: (encodedKey: string, entriesAfter?: number) =>
    get<SessionDetail>(
      withQuery(`/api/sessions/${encodedKey}`, {
        entries_after: entriesAfter === undefined ? undefined : String(entriesAfter),
      }),
    ),
  // （fix-webui-qa-round8 8.2）`settings()`（GET /api/settings）已删除：全仓
  // 无调用方（卡片配置面已随分区拆除）。
  about: () => get<About>('/api/about'),
  /**
   * 环境变量只读清单（split-env-vars-settings-section 1.1/2.1）：webui
   * 进程自身 env 的服务端策划清单，遮蔽在服务端完成——敏感项只回
   * `set` 布尔。纯 webui 面，core 不可达时照常工作。
   */
  env: () => get<{ items: EnvVarEntry[] }>('/api/env'),
  /** Agent catalog（唯一可用性真源；workbench-agent-wire-fix 3.2）。 */
  agents: () => get<{ agents: AgentKindInfo[] }>('/api/agents'),
  /**
   * agents 增删改（add-agent-settings-and-session-titles 4.1/5.3）：写经
   * core 状态库的 agents 域，免重启生效。create 需要完整 launch 定义；
   * update 是部分更新（只提交改动字段）；delete 即删（core 侧清项目默认
   * 引用）。`sebas` 是内置内核保留 id，一律拒绝。业务拒绝（已存在 409 /
   * 不存在 404 / 非法载荷 400）文案取响应 error 字段；core 不可达 503。
   */
  agentsCreate: (id: string, agent: AgentLaunchPayload) =>
    post<{ created: string }>('/api/agents', { id, ...agent }),
  agentsUpdate: (id: string, patch: Partial<AgentLaunchPayload>) =>
    put<{ updated: string }>(`/api/agents/${encodeURIComponent(id)}`, patch),
  agentsDelete: (id: string) =>
    del<{ deleted: string }>(`/api/agents/${encodeURIComponent(id)}`),
  /**
   * （add-agent-auto-install 3.1）一键安装已知 agent 配方：WebUI 后端以操作员
   * npm 把配方包装进 sebas 私有前缀，装完按需补一条 agents store 行。
   * `agent_created=false` = 该 id 已有定义（store 行或 config 种子），未改动。
   */
  agentInstall: (recipe: string) => post<AgentInstallResult>('/api/agents/install', { recipe }),
  /**
   * （add-usage-statistics 3.1 / add-local-usage-statistics 4.1）usage 时序
   * 聚合：`source` 选数据口径——`all`（缺省，本地 + router 尽力合并）、
   * `router`（既有反代语义）、`local`（core 本地账本）。`source=router` 且
   * router 不可达时服务端 503，`ApiError.code` 为 `"router_unreachable"`
   * （视图呈「router 不可达」空态）；`source=all` 的 router 缺席是 200 且
   * 载荷带 `router_cause`（局部警示，不是空态）。
   */
  usageTimeseries: (params: {
    granularity: 'day' | 'hour'
    days?: number
    tzOffset?: number
    source?: 'all' | 'router' | 'local'
  }) =>
    get<UsageTimeseries>(
      withQuery('/api/usage/timeseries', {
        granularity: params.granularity,
        days: params.days === undefined ? undefined : String(params.days),
        tz_offset: params.tzOffset === undefined ? undefined : String(params.tzOffset),
        source: params.source,
      }),
    ),

  // Skills 管理面（add-agent-skills 5.2）：仓 = webui 所在机器上的
  // agentskills 目录。webui 是「查看与移除的窗口，不是编辑器」——没有
  // create/edit 入口（spec 明令），创建与修改走 CLI / git / npx 后点刷新。
  skillsList: () => get<{ skills: SkillEntry[] }>('/api/skills'),
  skillDetail: (name: string) =>
    get<SkillDetail>(`/api/skills/${encodeURIComponent(name)}`),
  /** 只删仓；backend 里的副本在下次 sync 时清理（spec 语义，确认文案讲明）。 */
  skillsDelete: (name: string) =>
    del<{ status: string; name: string }>(`/api/skills/${encodeURIComponent(name)}`),
  skillsSync: () => post<SkillsSyncResponse>('/api/skills/sync'),

  // 任务中心（agent-task-center 3.x）：项目下的 beads 任务 CRUD/流转。
  // 错误由调用方就地呈现（path 已被 NOTIFY_EXEMPT_PATHS 的 /api/projects
  // 段豁免）：404 = 任务/项目不存在，409 = claim 撞他人认领，503 = bd 缺失。
  tasksList: (projectId: string, filter?: { status?: string; assignee?: string }) =>
    get<TaskListResponse>(
      withQuery(`/api/projects/${encodeURIComponent(projectId)}/tasks`, {
        status: filter?.status,
        assignee: filter?.assignee,
      }),
    ),
  taskShow: (projectId: string, taskId: string) =>
    get<BeadsIssue>(
      `/api/projects/${encodeURIComponent(projectId)}/tasks/${encodeURIComponent(taskId)}`,
    ),
  taskCreate: (
    projectId: string,
    opts: {
      title: string
      description?: string | null
      assignee?: string | null
      reviewer?: string | null
    },
  ) =>
    post<BeadsIssue>(`/api/projects/${encodeURIComponent(projectId)}/tasks`, {
      title: opts.title,
      description: opts.description ?? null,
      assignee: opts.assignee ?? null,
      reviewer: opts.reviewer ?? null,
    }),
  taskClaim: (projectId: string, taskId: string) =>
    post<BeadsIssue>(
      `/api/projects/${encodeURIComponent(projectId)}/tasks/${encodeURIComponent(taskId)}/claim`,
    ),
  taskRelease: (projectId: string, taskId: string) =>
    post<BeadsIssue>(
      `/api/projects/${encodeURIComponent(projectId)}/tasks/${encodeURIComponent(taskId)}/release`,
    ),
  taskAssign: (projectId: string, taskId: string, assignee: string) =>
    post<BeadsIssue>(
      `/api/projects/${encodeURIComponent(projectId)}/tasks/${encodeURIComponent(taskId)}/assign`,
      { assignee },
    ),
  /** 进入评审：`bd update --add-label in-review`（status 保持 in_progress）。 */
  taskReview: (projectId: string, taskId: string) =>
    post<BeadsIssue>(
      `/api/projects/${encodeURIComponent(projectId)}/tasks/${encodeURIComponent(taskId)}/review`,
    ),
  /** 关单：`reason: 'cancelled'` = 取消（服务端 reviewer 闸门照常生效）。 */
  taskClose: (projectId: string, taskId: string, reason?: string | null) =>
    post<BeadsIssue>(
      `/api/projects/${encodeURIComponent(projectId)}/tasks/${encodeURIComponent(taskId)}/close`,
      { reason: reason ?? null },
    ),
  taskComment: (projectId: string, taskId: string, text: string) =>
    post<BeadsComment>(
      `/api/projects/${encodeURIComponent(projectId)}/tasks/${encodeURIComponent(taskId)}/comment`,
      { text },
    ),
  /** 手动 Refresh：全量重载 + 事件游标重新基线（`bd dolt pull` 后的恢复面）。 */
  tasksRefresh: (projectId: string) =>
    post<TaskListResponse>(
      `/api/projects/${encodeURIComponent(projectId)}/tasks/refresh`,
    ),

  // Session mutations
  /**
   * Create a session（workbench-agent-wire-fix D2）：`agent` 必填（agent id
   * 或 "sebas"）；项目以 `project_id` 引用。会话创建后 agent 不可变。
   */
  createSession: (opts: {
    agent: string
    /** **必填**：会话必须从属于项目（无项目 = 无归属、无 rail 行、无状态面，
     * 服务端一律 400）。 */
    projectId: string
    prompt?: string | null
    model?: string | null
    /** 权限模式（add-agent-mode-selection）：`ask`/`edit`/`allow`/`auto`；
     * `null` = agent 默认行为（不发送 mode 字段）。 */
    mode?: string | null
    /**
     * （agent-task-center 6.1/8.5）推进的 beads 任务 id（任务详情页的「开
     * 一轮会话推进此任务」携带）；`null`/缺省 = 非任务会话（键照常上 wire
     * 为 null，服务端 serde default 收 None）。
     */
    taskId?: string | null
  }) =>
    post<{ key: string }>('/api/sessions', {
      prompt: opts.prompt ?? null,
      project_id: opts.projectId,
      agent: opts.agent,
      model: opts.model ?? null,
      // undefined = 未选 mode：JSON 序列化时整个键省略（服务端 serde default
      // 语义 = agent 默认行为），与"缺省不发送字段"的 wire 姿态一致。
      mode: opts.mode,
      // 非任务会话省略该键（协议演进规则 1：新字段带 serde 默认值，缺省不
      // 上 wire → 旧字节形状零变化）。
      ...(opts.taskId ? { task_id: opts.taskId } : {}),
    }),
  /** 中程切换会话模型（add-acp-model-selection）：`session/set_config_option`。 */
  setSessionModel: (encodedKey: string, modelId: string) =>
    post<{ status: string }>(`/api/sessions/${encodedKey}/model`, {
      model_id: modelId,
    }),
  /** 中程切换会话权限模式（add-agent-mode-selection）：接受与否经事件流反馈。 */
  setSessionMode: (encodedKey: string, mode: string) =>
    post<{ status: string }>(`/api/sessions/${encodedKey}/mode`, {
      mode,
    }),
  /**
   * （fix-webui-approval-restore-and-session-identity 1.2）待批审批读模型：
   * 打开/刷新会话时拉取一次，与 WS `permission.requested` 按 request_id
   * 幂等合并。未知会话 404（ApiError）；无泊车 = 空表。
   */
  sessionApprovals: (encodedKey: string) =>
    get<{ approvals: PendingApprovalInfo[] }>(
      `/api/sessions/${encodedKey}/approvals`,
    ),
  /**
   * （fix-webui-approval-restore-and-session-identity 5.1）设置/清空会话
   * label。`null` = 清空（行命名回退首条 prompt 预览 / 短 id）。
   */
  setSessionLabel: (encodedKey: string, label: string | null) =>
    post<{ status: string }>(`/api/sessions/${encodedKey}/label`, {
      label,
    }),
  /**
   * Answer a gated tool call (review card). Resolves `{status: "delivered"}`
   * when the pending request got the decision; rejects with `ApiError`
   * status 404 when no pending request carries that id (already answered,
   * timed out, or unknown).
   */
  answerPermission: (requestId: string, decision: PermissionDecision) =>
    post<{ status: string }>(`/api/permissions/${encodeURIComponent(requestId)}/answer`, {
      decision,
    }),
  sendMessage: (encodedKey: string, message: string) =>
    post<{ status: string }>(`/api/sessions/${encodedKey}/message`, { message }),
  /**
   * （workbench-interaction-polish 1.3/D5）中断会话在飞 turn：停止按钮走
   * 这里。类型化拒绝——未知 key 404、空闲会话 409（会话在但没有在飞
   * turn）、core 不可达 503；调用方经 callout 如实呈现。
   */
  cancelSession: (encodedKey: string) =>
    post<{ status: string }>(`/api/sessions/${encodedKey}/cancel`),
  /**
   * （workbench-turn-queue 6.2/D8）移除一个未开始的待生效提交；成功返回
   * 操作后的全量 pending（调用方据此对账，design D8）。拒绝类型化：未知
   * id 404 / 已开始 409 / 越优先 409 / 越界 400。
   */
  removePending: (encodedKey: string, pendingId: number) =>
    post<{ status: string; pending: PendingSubmission[] }>(
      `/api/sessions/${encodedKey}/pending/${pendingId}/remove`,
    ),
  /** （workbench-turn-queue 6.2/D8）在处置组内把提交重排到 to_index。 */
  movePending: (encodedKey: string, pendingId: number, toIndex: number) =>
    post<{ status: string; pending: PendingSubmission[] }>(
      `/api/sessions/${encodedKey}/pending/${pendingId}/move`,
      { to_index: toIndex },
    ),
  /** close 返回 discarded_pending（workbench-turn-queue 5.2）：随之丢弃的
   * 未执行待生效提交条数。 */
  closeSession: (encodedKey: string) =>
    post<{ status: string; active_session_key: string | null; discarded_pending: number }>(
      `/api/sessions/${encodedKey}/close`,
    ),
  switchSession: (encodedKey: string) =>
    post<{ status: string; redirect: string; active_session_key: string }>(
      `/api/sessions/${encodedKey}/switch`,
    ),
  /**
   * （workbench-live-conversation-flow 3.1）聚焦即拉起：无 prompt 拉起会话
   * 子进程（0-turn 占位 fresh、Dormant resume）。幂等——已活/在途返回
   * `already-running`；失败不致命（占位保留），调用方 fire-and-forget。
   */
  activateSession: (encodedKey: string) =>
    post<{ status: 'started' | 'already-running' }>(
      `/api/sessions/${encodedKey}/activate`,
    ),

  // Provider 管理（BFF → core 状态库）。
  // `model_aliases` 随本读面下发（composer 模型选择面的别名并入项）。
  providers: () =>
    get<{
      providers: ProviderAdmin[]
      config_providers?: ConfigSeededProvider[]
      model_aliases?: Record<string, ModelAliasEntry>
    }>('/api/providers'),
  /**
   * （workbench-conversation-view 4.1）默认 provider/model 预选数据。数据
   * 真源是 core 状态库（BFF 经状态 seam 读）；未设置 → 双 null；core 不可达
   * → 503（ApiError），调用方据此落到「目录不可用」显式态。
   */
  providerDefaults: () =>
    get<{ default_provider: string | null; default_model: string | null }>(
      '/api/provider-defaults',
    ),
  providerCreate: (payload: ProviderPayload) =>
    post<{ created: string }>('/api/providers', payload),
  providerUpdate: (name: string, payload: ProviderPayload) =>
    put<{ updated: string }>(`/api/providers/${encodeURIComponent(name)}`, payload),
  providerDelete: (name: string) =>
    del<{ deleted: string }>(`/api/providers/${encodeURIComponent(name)}`),
  /** 设默认 `(provider, model)`；`model` 省略 = 不钉模型（服务端存 null，
   *  解析时回落该行模型面首条）。 */
  providerDefaultsSet: (payload: { provider: string; model?: string }) =>
    put<{ default_provider: string; default_model: string | null }>(
      '/api/provider-defaults',
      payload,
    ),
  providerDefaultsClear: () =>
    del<{ default_provider: null; default_model: null }>('/api/provider-defaults'),
  /**
   * （add-fetch-models）从 provider 官方 base url 抓取 model id 列表。core
   * 只读 GET，**不落库**：返回的 ids 仅用于呈现，挑选某个 id 才是普通编辑
   * （providerUpdate）。失败抛 ApiError，message 是净化后的原因
   * （状态码/类别，绝无密钥材料）。
   */
  fetchProviderModels: (name: string) =>
    post<{ provider: string; models: string[] }>(
      `/api/providers/${encodeURIComponent(name)}/probe`,
    ),
  /**
   * 草稿行（**未落库**）抓模型：新建表单里先填端点与 key 就能拿到模型面，
   * 不必先猜一个 id 存进去再改。同一套校验与同一套请求头，**不写状态库**；
   * `fake://` 短路回场景模型清单。失败抛 ApiError，message 是净化后的原因
   * （状态码/类别，绝无密钥材料）。
   */
  probeDraft: (draft: { base_url: string; api_key?: string }) =>
    post<{ models: string[] }>('/api/providers/probe-draft', draft),
  /**
   * 单模型可用性检查（**库内行**）：向 `{base_url}/v1/messages` 发一次
   * `max_tokens: 1` 的最小回合，同时判定凭据与模型名。只读、不落库；结论恒
   * 200（诊断结果不是请求错误），失败分类见 {@link ModelCheckResult}。
   */
  checkProviderModel: (name: string, model: string) =>
    post<ModelCheckResult>(`/api/providers/${encodeURIComponent(name)}/check`, { model }),
  /** 草稿行（**未落库**）的单模型检查：打表单里那组端点与密钥，保存前验证。 */
  checkDraftModel: (draft: { base_url: string; api_key?: string; model: string }) =>
    post<ModelCheckResult>('/api/providers/check-draft', draft),

  // Project registry (Workbench left rail).
  projects,

  // Archive
  archiveList: () => get<ArchiveList>('/api/archive'),
  /** 归档会话的只读详情（对话快照；polish-workbench-walkthrough-ux 2.1）。 */
  archiveDetail: (encodedKey: string) =>
    get<ArchiveDetail>(`/api/archive/${encodedKey}`),
  archiveSession: (encodedKey: string) =>
    post<{ status: string; entry: ArchiveEntry }>(`/api/sessions/${encodedKey}/archive`),
  restoreSession: (encodedKey: string) =>
    post<{ status: string; entry: ArchiveEntry }>(`/api/sessions/${encodedKey}/restore`),

  // Filesystem
  fsBrowse: (path: string) =>
    get<FsBrowseResponse>(withQuery('/api/fs/browse', { path })),
  // root 省略（null/undefined/空串）→ 服务端默认 work root（拾取器即用此）。
  fsBrowseDirs: (path: string, root?: string | null) =>
    get<FsBrowseResponse>(withQuery('/api/fs/browse-dirs', { path, root: root ?? undefined })),
  /** Read one text file under the workspace root for the preview pane. */
  fsPreview: (path: string, root?: string | null) =>
    get<FsPreviewResponse>(withQuery('/api/fs/preview', { path, root: root ?? undefined })),
  /**
   * （add-webui-round7-gaps 3.1）在 `path`（父目录，browse-dirs 回显形态；
   * 空 = workspace root）下单层新建名为 `name` 的子目录。父须已存在（拒绝
   * mkdir -p 式批量）；越界/父缺失/非法名（空/`.`/`..`/分隔符）/同名均为
   * 类型化 400，`ApiError.message` 是中文原因，文件系统零副作用。
   */
  fsMkdir: (path: string, name: string) =>
    post<{ path: string; name: string; created: boolean }>('/api/fs/mkdir', { path, name }),
}

// ---- Project API ----

export interface Project {
  /** Stable wire id (`proj-<12hex>`); the raw path never travels the wire. */
  id: string
  path: string
  name: string
  /**
   * （add-remote-execution-node 8.1）项目所在的执行节点。项目身份是
   * `(节点, 路径)`：同一路径在两台机器上是两个项目。缺省/`local` = 主控本机。
   */
  node_id?: string
  /** 该项目最近一次创建会话所用 agent（composer 预选用）。 */
  default_agent?: string | null
  added_at: number
  branch?: string | null
  branch_at?: number
  /**
   * harden-core-channel-deployment D7: present only when the registry write
   * fell back to the local file because the core state store was
   * unreachable. Absent on the healthy state-store path and on 503s.
   */
  degraded?: { cause: string }
}

export interface ProjectBranchInfo {
  project_id: string
  branch: string | null
  accessible: boolean
}

// ---- 任务中心（agent-task-center）：beads issue 的只读投影 ----

/** beads issue 快照（`bd --json` 的公共子集；任务面只消费这些字段）。 */
export interface BeadsIssue {
  id: string
  title: string
  description?: string | null
  /** beads 原生 status：`open` / `in_progress` / `closed`。 */
  status: string
  assignee?: string | null
  /**
   * 后端 `#[serde(skip_serializing_if = "Vec::is_empty")]`：无标签任务在 wire
   * 上**没有该键**（不是空数组）——所有消费点必须 nullish 兜底。
   */
  labels?: string[]
  /** `reviewer` 存在 issue metadata 里（design D4）。 */
  metadata?: { reviewer?: string | null } | null
  /** `bd show --include-comments` 才携带评论正文。 */
  comments?: BeadsComment[]
  comment_count?: number | null
  created_at?: string | null
  updated_at?: string | null
  closed_at?: string | null
  /** `cancelled` = 取消关单（Done / Cancelled 分区据此区分）。 */
  close_reason?: string | null
}

/** 一条 beads 评论。 */
export interface BeadsComment {
  id: string
  issue_id: string
  author: string
  text: string
  created_at: string
}

export interface TaskListResponse {
  tasks: BeadsIssue[]
  /** 仅 Refresh 响应携带：事件游标的重置基线。 */
  last_seq?: number
}

/**
 * `task_updated` 推送载荷：journal 记录 + 完整 issue 快照。`issue` 缺省
 * = 该记录没有快照（前端保持本地值，等 Refresh 收敛）。
 */
export interface TaskUpdatedEvent {
  project_id: string
  seq: number
  op: string
  issue_id: string
  actor?: string | null
  issue?: BeadsIssue | null
  comment?: BeadsComment | null
}

/** One archived session entry. */
export interface ArchiveEntry {
  session_key: string
  project_path: string
  label: string
  archived_at: number
  retention_deadline: number
  /**
   * （fix-webui-approval-restore-and-session-identity 3.1，design D3）归档
   * 时刻的会话身份四项；旧条目（无字段）恢复时如实回退默认。
   */
  agent_kind?: string | null
  desired_mode?: string | null
  current_model?: string | null
  available_models?: string[] | null
  /**
   * （fix-webui-qa-round3 2.4 / D7）归档时刻的**操作者现用标签**（后端
   * round4 3.1 迁移位随快照落档）。History 条目展示以它优先——顶层的
   * `label` 是自动标题（首条 prompt 预览 / 短 id），改名后归档的会话若按
   * 它显示就会回退到旧自动标题（QA W1 实锤）。null/缺省（从未改名）回退
   * `label`。
   */
  operator_label?: string | null
}

/**
 * （fix-webui-approval-restore-and-session-identity 1.2）一条待批权限请求的
 * 读模型行——`GET /api/sessions/{key}/approvals` 的元素。与 WS 推送按
 * `request_id` 幂等合并，重建审批面不依赖是否收到过原始事件。
 */
export interface PendingApprovalInfo {
  request_id: string
  tool_name: string
  args: unknown
}

/** Response from GET /api/archive. */
export interface ArchiveList {
  archived_sessions: ArchiveEntry[]
  /** 启动迁移提示（polish-workbench-walkthrough-ux 1.2）：仅迁移发生时出现，前端转 toast。 */
  migration?: string
}

/** GET /api/archive/{key} 的响应：归档条目 + 归档时刻的对话快照（只读回看）。 */
export interface ArchiveDetail {
  entry: ArchiveEntry
  entries: ConversationEntryView[]
}

/** Response from GET /api/fs/browse-dirs. */
export interface FsBrowseResponse {
  path: string
  entries: { name: string; is_dir: boolean; has_subdirs?: boolean }[]
}

/** Response from GET /api/fs/preview. */
export interface FsPreviewResponse {
  path: string
  name: string
  text: string | null
  size: number
  truncated: boolean
  binary: boolean
}

async function unwrapText(resp: Response, path?: string, method = 'GET'): Promise<string> {
  if (resp.ok) return resp.text()
  if (resp.status === 401 && onUnauthorized && path && !isAuthExempt(path)) onUnauthorized()
  let message = `HTTP ${resp.status}`
  try {
    const body = (await resp.json()) as { error?: string }
    if (typeof body.error === 'string') message = body.error
  } catch {
    /* non-JSON error body */
  }
  if (path) reportForNotice(method, path, message, resp.status)
  throw new ApiError(resp.status, message)
}
