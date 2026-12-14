/**
 * Single-connection WebSocket client for `/ws`, usable from any view. It can
 * bind to a structural host (Lit's `addController` contract) or be
 * constructed with options only; React owns the same client through the
 * options form, so this module has no Lit import.
 *
 * Contract (add-ws-rpc-protocol — three-frame envelope, JSON codec first):
 * - every application-level frame is one of Request{id, method, params} /
 *   Response{id, result | error} / Notification{method, params} (snake_case
 *   fields, no other protocol-level fields); the codec seam below is the
 *   single place that touches the byte representation;
 * - server events arrive as Notifications whose `method` is the legacy
 *   dotted type (session.created / session.updated / session.removed /
 *   session.pending_dropped / session.turn_stalled / session.resync /
 *   config.updated / permission.requested / turn.append / core.reachability)
 *   and whose `params` is the legacy payload; subscribers receive the
 *   reconstituted `{type, ...payload}` event, so dispatch keys are unchanged;
 * - unknown methods are tolerated (ignored — forward compatibility);
 * - `request(method, params)` correlates the matching-id Response:
 *   10s timeout, immediate `not_connected` rejection when the socket is
 *   down (no queueing — reconnect convergence rides the existing refetch
 *   path), and every in-flight request is rejected on close;
 * - reconnect with exponential backoff after a drop (only for connections
 *   that had opened at least once; an upgrade that never opened — typical
 *   unauthenticated 401 — parks the client in a silent wait released by the
 *   auth gate or an explicit `reconnectNow`), and refetch the
 *   visible view's data afterwards (the `onReconnect` hook).
 */

import type { PendingSubmission, SessionUsage } from './client.js'

/**
 * （session-parallel-liveness-and-unread-polish 2.1/2.2，design D2）会话相位
 * 帧载荷：`session.created` 与 `session.updated` 同形，键每次帧必带——
 * 旧 `status` 人读字符串已删除，无「只在 true 时上 wire」的兼容保留。rail
 * 圆点/徽标、composer 提交控件、待执行栈全部从这一份帧事实真读，不做任何
 * `status_slug === 'working'` 之类的字符串等值回退，也不等 HTTP 详情轮询。
 *
 * （fix-webui-qa-defects-round5 6.3）载荷扩展 `label`（既有帧的载荷扩展，
 * 非新帧型）：操作者命名随每次帧如实下发——rail 据此把帧触发的行名重取
 * 收窄为「帧 label 与行已知 label 不一致才调度」，无关相位帧不再放大请求。
 *
 * （fix-webui-qa-findings DD1/DD2）载荷再扩展 `prompt_preview`：首条消息
 * 预览（锚定不随最新消息漂移）随帧下发——rail/dashboard 据此把行名与聚焦
 * 头部的命名变化就地补丁，回合产生的首条预览/自动标题免刷新上屏。
 */
export interface SessionPhaseFrame {
  /** 七词相位 starting|queued|working|done|failed|waiting|dormant。 */
  status_slug: string
  /** 回合占用（WORKING ∨ 泊车 ∨ spawn 窗口）的引擎事实，每帧必带。 */
  turn_engaged: boolean
  /** 可见回复段数（rail 徽标数据源），每帧必带。 */
  msg_count: number
  /** 待生效提交全量（投递序），每帧必带。 */
  pending: PendingSubmission[]
  /** 操作者命名；null = 未设置（行名回退预览/短 id），每帧必带。 */
  label: string | null
  /** 首条用户消息预览（DD1/DD2）；缺省 = 旧 core 不带（行名等全量收敛）。 */
  prompt_preview?: string | null
  /**
   * （add-webui-round7-gaps 1.1）累计 token 用量随帧下发：引擎对 UsageUpdate
   * 即发 Updated，会话头用量芯片随回合完成即时增长。缺省 = 旧 core 不带
   * （芯片等全量收敛）；null = 引擎尚无 usage 事件（未上报，不冒充 0）。
   */
  usage?: SessionUsage | null
}

export interface WsEvents {
  'session.created': SessionPhaseFrame & {
    type: 'session.created'
    session_id: string
  }
  'session.updated': SessionPhaseFrame & {
    type: 'session.updated'
    session_id: string
  }
  'session.removed': { type: 'session.removed'; session_id: string }
  /**
   * （workbench-turn-queue 5.2/7.3）会话终结时未执行的待生效提交，逐条
   * 列出。在 session.removed 帧之前到达；前端据此渲染一次性「未执行」
   * 提示。
   */
  'session.pending_dropped': {
    type: 'session.pending_dropped'
    session_id: string
    dropped: PendingSubmission[]
  }
  /**
   * （fix-pending-queue-liveness 2.2）某会话的停滞回合被看门狗强制收尾、
   * 队列已解除卡死。`released` = 释放的搁浅待执行提交条数。shell 据此弹
   * warn 分级通知（点名会话与条目数）。
   */
  'session.turn_stalled': {
    type: 'session.turn_stalled'
    session_id: string
    released: number
  }
  /**
   * （fix-webui-streaming-liveness 5.4/5.1，D6）重新同步信号：服务端检测到
   * 本连接的订阅落后（broadcast Lagged）或 core 通道重连给出快照重取信号时
   * 推送。无载荷——消费端清本地增量游标与流式缓冲后全量重取，不得因陈旧
   * 游标永久拒收增量。
   */
  'session.resync': { type: 'session.resync' }
  'config.updated': { type: 'config.updated' }
  /**
   * （workbench-live-conversation-flow 2.2）实时回合内容：同一合并窗内某
   * 会话追加的 transcript 条目（落库序、position 单调）。`seq` 是本帧最后
   * 一条的 position（去重锚）。纯增量补充——乱序/迟到/重复以快照重取收敛：
   * position ≤ 已知最大值 = 已见过，跳过。思考/工具条目不计未读（与
   * session-unread-badge 的计数口径一致）。
   */
  'turn.append': {
    type: 'turn.append'
    session_id: string
    entries: import('./client.js').ConversationEntryView[]
    seq: number
  }
  /**
   * A gated tool call awaits an operator decision (the review card).
   * `session_id` is the URL-safe encoded session key; `request_id` equals
   * the kernel's tool_use_id and is what `api.answerPermission` takes
   * back. `args` is the call's arguments verbatim (arbitrary JSON).
   */
  'permission.requested': {
    type: 'permission.requested'
    request_id: string
    session_id: string
    tool_name: string
    args: unknown
    reason: string
  }
  /**
   * （add-core-reachability-ws-push D3/D5）核心可达性翻转推送。params 与
   * `/api/summary` 的 `reachability` 段同形：可达只有 `{ok:true}`；不可达
   * 携带机器可读 `kind`（startup_failed | auth_rejected | disconnected）与
   * 原文 cause。横幅/提交门据此更新，kind 分文案、不靠 cause 字符串匹配。
   */
  'core.reachability': {
    type: 'core.reachability'
    ok: boolean
    kind?: 'startup_failed' | 'auth_rejected' | 'disconnected'
    cause?: string
  }
  /**
   * （agent-task-center 4.2/7.5）beads journal 的一条新记录：`issue` 是变更后
   * 的**完整快照**——前端直接替换本地任务状态，不做 `bd show` 回查。非
   * dotted 事件名（spec 原文词表）。
   */
  task_updated: {
    type: 'task_updated'
    project_id: string
    seq: number
    op: string
    issue_id: string
    actor?: string | null
    issue?: import('./client.js').BeadsIssue | null
    comment?: import('./client.js').BeadsComment | null
  }
  /**
   * （agent-task-center 4.2/7.5）订阅落后（丢帧）或需要收敛：前端全量重取
   * 该项目的任务列表（`tasksList`），不因陈旧游标永久缺失。
   */
  task_resync: { type: 'task_resync'; project_id: string }
}

export type WsEvent = WsEvents[keyof WsEvents]

/**
 * （add-core-reachability-ws-push D4）结构化核心可达性状态：`core.reachability`
 * 推送与 `core.reachability.get` 响应归一后的形状（`type` 标签不入状态）。
 * （fix-webui-realtime-state D3）由 `SessionStore` 独占持有：横幅与 composer
 * 提交门同读那一份状态，不再有第二条读取路径。
 */
export interface CoreReachabilityState {
  ok: boolean
  kind?: 'startup_failed' | 'auth_rejected' | 'disconnected'
  cause?: string
}

/** Known event type names; anything else arriving is ignored. */
const EVENTS = {
  'session.created': true,
  'session.updated': true,
  'session.removed': true,
  'session.pending_dropped': true,
  'session.turn_stalled': true,
  'session.resync': true,
  'config.updated': true,
  'permission.requested': true,
  'turn.append': true,
  'core.reachability': true,
  task_updated: true,
  task_resync: true,
}

export type WsEventHandler = (event: WsEvent) => void

// ---- Protocol layer (add-ws-rpc-protocol) --------------------------------

/** The `error` side of a Response: stable machine `code`, operator-facing
 * `message`. Mirrors the Rust `ws_rpc::RpcError`. */
export interface WsRpcErrorShape {
  code: string
  message: string
}

/** The three envelope frames in memory. `kind` is this side's discriminator
 * only — the wire carries no extra field (shapes are told apart by their
 * fields: id+method vs id+result/error vs bare method). */
export type WsFrame =
  | { kind: 'request'; id: number; method: string; params?: unknown }
  | { kind: 'response'; id: number; result?: unknown; error?: WsRpcErrorShape }
  | { kind: 'notification'; method: string; params?: unknown }

/** Rejection shape for `request()` failures: timeout, not_connected,
 * disconnect mid-flight, or the server's error Response verbatim. */
export class WsRpcError extends Error {
  constructor(
    public readonly code: string,
    message: string,
  ) {
    super(message)
    this.name = 'WsRpcError'
  }
}

/**
 * Codec seam (design D2): symmetric to the Rust `WsCodec` trait. Swapping
 * the implementation changes only the byte representation — frame
 * semantics, id correlation, and dispatch behavior stay put.
 */
export interface WsFrameCodec {
  encode(frame: WsFrame): string
  /** null = malformed or not one of the three shapes: callers ignore. */
  decode(raw: string): WsFrame | null
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}

function asRpcError(v: unknown): WsRpcErrorShape | undefined {
  if (isRecord(v) && typeof v.code === 'string' && typeof v.message === 'string') {
    return { code: v.code, message: v.message }
  }
  return undefined
}

/** JSON first implementation: snake_case fields; decode tolerates unknown
 * fields (forward compatibility) and returns null for anything that is not
 * one of the three frame shapes. */
export const jsonFrameCodec: WsFrameCodec = {
  encode(frame) {
    if (frame.kind === 'request') {
      return JSON.stringify({ id: frame.id, method: frame.method, params: frame.params ?? {} })
    }
    if (frame.kind === 'response') {
      // result 与 error 互斥：出错只带 error（构造侧保证，同 Rust 侧）。
      const raw: Record<string, unknown> = { id: frame.id }
      if (frame.error !== undefined) raw.error = frame.error
      else raw.result = frame.result
      return JSON.stringify(raw)
    }
    return JSON.stringify({ method: frame.method, params: frame.params ?? {} })
  },
  decode(raw) {
    let v: unknown
    try {
      v = JSON.parse(raw)
    } catch {
      return null // malformed frame: ignore, the channel is advisory
    }
    if (!isRecord(v)) return null
    const { id, method, params } = v
    if (typeof id === 'number' && Number.isFinite(id)) {
      if (typeof method === 'string') return { kind: 'request', id, method, params }
      if ('result' in v || 'error' in v) {
        return { kind: 'response', id, result: v.result, error: asRpcError(v.error) }
      }
      return null
    }
    if (typeof method === 'string') return { kind: 'notification', method, params }
    return null
  },
}

// ---- Client ---------------------------------------------------------------

interface PendingRequest {
  resolve: (result: unknown) => void
  reject: (err: WsRpcError) => void
  timer: ReturnType<typeof setTimeout>
}

export interface WsClientOptions {
  /** Called after a dropped connection has been re-established. */
  onReconnect?: () => void
  /**
   * Connection-state transitions (add-webui-allowed-roots D6): `true` on
   * open, `false` on an unintended close (user-driven closes are silent).
   * The shell listens to render the global disconnect banner.
   */
  onStateChange?: (connected: boolean) => void
  /** Base backoff in ms; doubles per failed attempt up to `maxBackoffMs`. */
  backoffMs?: number
  maxBackoffMs?: number
  /**
   * Frame codec (add-ws-rpc-protocol D2/D5); defaults to the JSON codec.
   */
  codec?: WsFrameCodec
  /** `request()` timeout window in ms; default 10s (design D5). */
  requestTimeoutMs?: number
  /** Overridable for tests. */
  socketFactory?: (url: string) => WebSocket
}

/**
 * Structural host seam (2.5): the client no longer imports Lit. Any host that
 * exposes `addController` can still drive it (Lit's reactive controller host
 * is structurally compatible); React callers just construct with options and
 * call `hostConnected()` themselves.
 */
export interface WsControllerHost {
  addController(controller: {
    hostConnected?: () => void
    hostDisconnected?: () => void
  }): void
}

function isWsHost(value: unknown): value is WsControllerHost {
  return (
    typeof value === 'object' &&
    value !== null &&
    typeof (value as { addController?: unknown }).addController === 'function'
  )
}

export class WsClient {
  private handlers = new Set<WsEventHandler>()
  private socket: WebSocket | null = null
  private attempts = 0
  private backoffMs: number
  private maxBackoffMs: number
  /** 是否曾成功打开过（打开过 → 断线重连走既有短退避梯）。 */
  private everOpened = false
  /**
   * （fix-webui-qa-round7 3c）连续「从未打开就关闭」的次数。已建立过的
   * 连接断线后允许这么多次未打开的重连尝试（瞬时故障自愈的容忍窗），
   * 超过即视作疑似凭据失效（升级持续被拒），复位 everOpened 收敛到
   * 静默等待——不无限急连。
   */
  private static readonly MAX_UNOPENED_RECONNECTS = 3
  private unopenedCloses = 0
  /**
   * （fix-webui-qa-round3 2.7 / D11）鉴权闸：true = 宿主声明当前未认证
   * （登录前 / 会话失效后），不再发起任何连接尝试（重连定时器就地取消，
   * onclose 也不再排重连）——spec「未认证客户端 SHALL NOT 发起重试风暴，
   * 至多做一次静默尝试」。认证就绪（宿主调用 false）即恢复连接姿态。
   */
  private authGated = false
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null
  private closedByUser = false
  private readonly onReconnect?: () => void
  private readonly onStateChange?: (connected: boolean) => void
  private readonly socketFactory: (url: string) => WebSocket
  private readonly codec: WsFrameCodec
  private readonly requestTimeoutMs: number
  /** In-flight `request()`s by id; rejected on timeout / close. */
  private pending = new Map<number, PendingRequest>()
  private nextId = 1

  constructor(host: WsControllerHost, options?: WsClientOptions)
  constructor(options?: WsClientOptions)
  constructor(hostOrOptions: WsControllerHost | WsClientOptions = {}, maybeOptions?: WsClientOptions) {
    let host: WsControllerHost | null = null
    let options: WsClientOptions
    if (isWsHost(hostOrOptions)) {
      host = hostOrOptions
      options = maybeOptions ?? {}
    } else {
      options = hostOrOptions
    }
    this.backoffMs = options.backoffMs ?? 500
    this.maxBackoffMs = options.maxBackoffMs ?? 15_000
    this.onReconnect = options.onReconnect
    this.onStateChange = options.onStateChange
    this.socketFactory = options.socketFactory ?? ((url) => new WebSocket(url))
    this.codec = options.codec ?? jsonFrameCodec
    this.requestTimeoutMs = options.requestTimeoutMs ?? 10_000
    // Register only after every field above is initialised: a host may invoke
    // `hostConnected()` synchronously from `addController`, which connects.
    host?.addController(this)
  }

  hostConnected(): void {
    this.connect()
  }

  hostDisconnected(): void {
    this.closedByUser = true
    if (this.reconnectTimer) clearTimeout(this.reconnectTimer)
    this.failPending('disconnected', 'client disconnected with requests in flight')
    this.socket?.close()
    this.socket = null
  }

  subscribe(handler: WsEventHandler): () => void {
    this.handlers.add(handler)
    return () => this.handlers.delete(handler)
  }

  get connected(): boolean {
    return this.socket?.readyState === WebSocket.OPEN
  }

  /**
   * add-ws-rpc-protocol D5: send a Request and complete with the
   * matching-id Response's `result`. Honest rejection semantics: no
   * queueing while disconnected (`not_connected`), a 10s timeout window,
   * and batch rejection of every in-flight request when the socket closes.
   * Responses may arrive in any order — correlation is by id.
   */
  request(method: string, params?: unknown): Promise<unknown> {
    const socket = this.socket
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      return Promise.reject(
        new WsRpcError('not_connected', `not connected: cannot call ${method}`),
      )
    }
    const id = this.nextId++
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id)
        reject(
          new WsRpcError(
            'timeout',
            `request ${method} (id ${id}) timed out after ${this.requestTimeoutMs}ms`,
          ),
        )
      }, this.requestTimeoutMs)
      this.pending.set(id, { resolve, reject, timer })
      try {
        socket.send(this.codec.encode({ kind: 'request', id, method, params }))
      } catch {
        clearTimeout(timer)
        this.pending.delete(id)
        reject(new WsRpcError('not_connected', `send failed: cannot call ${method}`))
      }
    })
  }

  /**
   * （fix-webui-qa-round3 2.7 / D11）鉴权闸。宿主（app-shell）从
   * `/api/auth/me` 探得未认证（登录页/首启设置页/会话失效跳登录）时置
   * true：未在途的连接不再发起、排定的重连就地取消；置 false（认证就绪）
   * 即恢复既有连接姿态（等价 reconnectNow）。
   *
   * （fix-webui-qa-round11 3.2，D4/B-6）置 true 时**主动关闭已建立的连接**：
   * /ws 的鉴权只在升级时校验，服务端不会因会话注销而掐断已打开的 socket
   * ——spec「登出即断开：现有 /ws 连接关闭，且不再自动重连」由闸侧收口；
   * onclose 的 scheduleReconnect 在闸下静默，不产生重连。
   */
  setAuthGated(gated: boolean): void {
    this.authGated = gated
    if (gated) {
      if (this.reconnectTimer) {
        clearTimeout(this.reconnectTimer)
        this.reconnectTimer = null
      }
      this.socket?.close()
      return
    }
    this.reconnectNow()
  }

  /** Reject and drop every in-flight request (timeout entries included). */
  private failPending(code: string, message: string): void {
    for (const pending of this.pending.values()) {
      clearTimeout(pending.timer)
      pending.reject(new WsRpcError(code, message))
    }
    this.pending.clear()
  }

  /**
   * fix-webui-mobile-polish：跳过重连退避立即发起连接（未连接时；已连接/
   * 用户关闭则为 no-op）。认证就绪的瞬间调用——登录前 /ws 的认证拒绝让
   * 退避爬到最长 15s，不收敛的话「服务器断开」横幅会在工作台上驻留到
   * 下一轮退避。
   */
  reconnectNow(): void {
    if (this.closedByUser || this.authGated || this.connected || this.socket) return
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
    this.connect()
  }

  private connect(): void {
    // （fix-webui-qa-round3 2.7 / D11）闸下不连：未认证态不再产生新的 401
    // 升级尝试（spec「至多做一次静默尝试」——模块装载的那次急连算一次）。
    if (this.authGated || this.socket) return
    const proto = location.protocol === 'https:' ? 'wss://' : 'ws://'
    const socket = this.socketFactory(`${proto}${location.host}/ws`)
    this.socket = socket
    let openedThisSocket = false

    socket.onopen = () => {
      openedThisSocket = true
      this.unopenedCloses = 0
      const wasRetry = this.attempts > 0
      this.attempts = 0
      // D11：首次成功打开后，断线重连才回到既有短退避梯——登录前的 401
      // 拒绝序列永远走不到这条线。
      this.everOpened = true
      this.onStateChange?.(true)
      if (wasRetry) this.onReconnect?.()
    }

    socket.onmessage = (msg) => {
      const frame = this.codec.decode(String(msg.data))
      if (!frame) return // malformed / non-frame: ignore, the channel is advisory
      if (frame.kind === 'notification') {
        // D4：method 当作既有 type 分发——订阅 handler 集合与分发 key 不变，
        // 各视图零改动。未知 method 容忍（忽略）。
        if (!(frame.method in EVENTS)) return
        const params = frame.params
        const event = {
          type: frame.method,
          ...(isRecord(params) ? params : {}),
        } as WsEvent
        for (const handler of this.handlers) handler(event)
        return
      }
      if (frame.kind === 'response') {
        // 迟到（已超时）或未知 id 的 Response 直接忽略。
        const pending = this.pending.get(frame.id)
        if (!pending) return
        this.pending.delete(frame.id)
        clearTimeout(pending.timer)
        if (frame.error) pending.reject(new WsRpcError(frame.error.code, frame.error.message))
        else pending.resolve(frame.result)
      }
      // Requests server → client are not part of the protocol: ignored.
    }

    socket.onclose = () => {
      this.socket = null
      // D5：断线批量拒付在途请求——诚实优于悬挂。
      this.failPending('disconnected', 'connection lost with requests in flight')
      // （fix-webui-qa-round7 3c）会话失效收敛：曾打开过的连接断线后，未
      // 打开过的重连尝试允许至多 MAX_UNOPENED_RECONNECTS 次（瞬时故障的
      // 自愈容忍窗），超过即视作疑似凭据失效（升级持续被拒），复位
      // everOpened 收敛到静默等待——不无限急连。真掉线自愈（重连成功
      // 打开）在容忍窗内不受影响。
      if (!openedThisSocket) this.unopenedCloses += 1
      else this.unopenedCloses = 0
      if (this.unopenedCloses > WsClient.MAX_UNOPENED_RECONNECTS) this.everOpened = false
      if (this.closedByUser) return
      // （restore-webui-auth）未认证的升级被拒（典型 401：socket 从未打开）
      // 与鉴权闸主动关闭（登出/会话失效）都**不亮断连横幅**——未认证态本就
      // 没有连接可言，横幅只会把「该登录了」说成「服务器断了」。WS API 拿不
      // 到升级拒绝的 HTTP 状态码，故以「从未打开过」为疑似判据（与
      // scheduleReconnect 的静默等待同一口径）。已建立过的连接掉线照旧上报。
      if (openedThisSocket && !this.authGated) this.onStateChange?.(false)
      this.scheduleReconnect()
    }

    socket.onerror = () => {
      // onclose follows; nothing to do here beyond avoiding unhandled logs.
    }
  }

  private scheduleReconnect(): void {
    // （fix-webui-qa-round3 2.7 / D11）未认证闸下静默。
    // （fix-webui-qa-round7 3.1，webui-ws-rpc D3）升级失败（close 且
    // everOpened=false，典型为未认证 401）视作疑似未认证：**不排任何重连
    // 定时器**，进入静默等待态——WS API 拿不到升级拒绝的 HTTP 状态码，只有
    // close 事件可观测，故以「从未打开过」为疑似判据。等待的解除复用既有
    // 鉴权闸路径：登录成功 / 会话恢复时宿主 setAuthGated(false)（内含
    // reconnectNow）立即发起一次尝试；操作者显式 reconnectNow() 同样放行。
    // 「曾打开过 → 指数退避」的断线自愈语义不动。
    if (this.authGated || this.closedByUser) return
    if (!this.everOpened) return
    const delay = Math.min(this.backoffMs * 2 ** this.attempts, this.maxBackoffMs)
    this.attempts += 1
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null
      this.connect()
    }, delay)
  }
}
