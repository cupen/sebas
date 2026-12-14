/**
 * Project/session store (2.6): summary counters, the session list, and the
 * project registry. One generation per refresh so a slow snapshot cannot
 * overwrite a newer one; live phase frames patch the same state in place.
 *
 * （fix-webui-realtime-state D2）会话帧的**扇出**归本 store：store 自己订阅
 * 共享 WS 客户端，视图只订阅 store 快照。解析 `permission.requested` 的会话
 * 键时读的是 store 当前行集，不存在 effect 闭包里的过期列表。
 *
 * （D3）核心可达性归一为一份状态：`core.reachability` 推送与
 * `core.reachability.get` 主动查询同源写入，summary 的 reachability 段只在
 * 尚无该状态时作首屏初值。
 *
 * （D4）无载荷的 `session.resync` 在这里重取会话列表（聚焦会话的详情与审批
 * 读模型由会话面板重取）。
 *
 * （D5）在途快照被实时帧作废后重新收敛：重排一次（同窗口去重），并对连续
 * 帧设上限——超过上限即带帧叠加提交，持续帧不得无限期饿死刷新。
 */

import type {
  Project,
  ReachabilityInfo,
  SessionList,
  SessionRow,
  SessionSummary,
  Summary,
} from '../../api/client.js'
import { sharedWs } from '../../api/shared-ws.js'
import type { SessionPhaseFrame, WsEvent } from '../../api/ws.js'
import { createStore, Generation, type Store } from './store.js'

export interface SessionState {
  loading: boolean
  error: string | null
  summary: Summary | null
  list: SessionList | null
  projects: Project[]
  loadedAt: number | null
  /**
   * （D3）归一后的核心可达性：横幅与 composer 提交门同读这一份。null =
   * 尚无事实（首屏 summary 未到、主动查询未通——提交门按可达处理）。
   */
  reachability: ReachabilityInfo | null
  /** `/ws` 连接态（`sebas:ws-state` 的 store 侧订阅）；null = 尚未报告。 */
  connected: boolean | null
}

export interface SessionApi {
  summary: () => Promise<Summary>
  sessions: () => Promise<SessionList>
  projects: () => Promise<{ projects: Project[] }>
}

/**
 * 会话帧订阅 + RPC 请求的最小端口（默认实现是共享 WS 客户端）。注入点让
 * store 单测能直接驱动帧，不必起连接。
 */
export interface SessionRealtimePort {
  subscribe(listener: (event: WsEvent) => void): () => void
  request(method: string, params?: unknown): Promise<unknown>
}

const sharedRealtime: SessionRealtimePort = {
  subscribe: (listener) => sharedWs.subscribe(listener),
  request: (method, params) => sharedWs.request(method, params),
}

/** 相位帧（created / updated 同形）在 store 内的完整类型。 */
type PhaseFrameEvent = SessionPhaseFrame & {
  type: 'session.created' | 'session.updated'
  session_id: string
}

const EMPTY: SessionState = {
  loading: false,
  error: null,
  summary: null,
  list: null,
  projects: [],
  loadedAt: null,
  reachability: null,
  connected: null,
}

/**
 * 在途快照被帧作废后最多重排的次数；超过即「带帧叠加提交」（帧事实盖在
 * 快照之上），保证持续高频帧下快照仍在有限时间内提交。
 */
const MAX_RECONVERGE_ATTEMPTS = 3

/** 同窗口去重的重排时刻（微任务后一次宏任务：合并同批帧）。 */
const RECONVERGE_DELAY_MS = 0

/**
 * （D2）`permission.requested` 的会话键解析：部分后端携带 ChannelKey JSON
 * 文本，rail 行的键是规范编码形式。两种形状都要能落到同一行。
 */
export function resolveSessionKey(raw: string, rows: readonly SessionRow[]): string {
  if (rows.some((row) => row.encoded_key === raw)) return raw
  let reference: string | null = null
  try {
    const parsed: unknown = JSON.parse(raw)
    if (typeof parsed === 'object' && parsed !== null) {
      const value = (parsed as { reference?: unknown }).reference
      if (typeof value === 'string') reference = value
    }
  } catch {
    /* already an encoded key */
  }
  const hit = reference ? rows.find((row) => row.encoded_key.endsWith(reference!)) : undefined
  return hit?.encoded_key ?? raw
}

export class SessionStore {
  readonly store: Store<SessionState>
  private readonly generation = new Generation()
  private readonly api: SessionApi
  private readonly realtime: SessionRealtimePort
  private readonly disposers: Array<() => void> = []
  /** Frames that arrived before the first list snapshot (cold-load race). */
  private readonly pendingPhases = new Map<string, PhaseFrameEvent>()
  private readonly waitingKeys = new Set<string>()
  /** 在途快照是否被实时帧（相位帧 / 等待标记）作废。 */
  private frameInvalidated = false
  /** 连续被帧作废的重排次数（成功提交或逃逸提交后归零）。 */
  private reconvergeAttempts = 0
  private reconvergeTimer: ReturnType<typeof setTimeout> | null = null

  constructor(api: SessionApi, options?: { realtime?: SessionRealtimePort }) {
    this.api = api
    this.realtime = options?.realtime ?? sharedRealtime
    this.store = createStore(EMPTY)
    // （D2）扇出下沉：store 自己订阅会话帧，视图不再解析帧。
    this.disposers.push(this.realtime.subscribe((event) => this.applyEvent(event)))
    if (typeof window !== 'undefined') {
      // （D6）原 app-shell 的两条 window 事件改为 store 订阅：重连后的重取与
      // 连接态都归这里，布局组件只订阅快照。
      const onState = (event: Event): void => {
        const detail = (event as CustomEvent<{ connected?: unknown }>).detail
        this.setConnected(detail?.connected === true)
      }
      const onRefetch = (): void => {
        this.invalidate()
        void this.refresh()
      }
      window.addEventListener('sebas:ws-state', onState)
      window.addEventListener('sebas:refetch', onRefetch)
      this.disposers.push(() => {
        window.removeEventListener('sebas:ws-state', onState)
        window.removeEventListener('sebas:refetch', onRefetch)
      })
    }
  }

  /** Detach from the WS client and window events (tests / unmount). */
  dispose(): void {
    if (this.reconvergeTimer !== null) {
      clearTimeout(this.reconvergeTimer)
      this.reconvergeTimer = null
    }
    for (const off of this.disposers.splice(0)) off()
  }

  getState(): SessionState {
    return this.store.getState()
  }

  subscribe(listener: (state: SessionState) => void): () => void {
    return this.store.subscribe(listener)
  }

  /** Load the three independent projections; only the newest batch commits. */
  async refresh(): Promise<SessionState> {
    const token = this.generation.next()
    this.frameInvalidated = false
    this.store.setState((prev) => ({ ...prev, loading: true, error: null }))
    try {
      const [summary, list, projects] = await Promise.all([
        this.api.summary(),
        this.api.sessions(),
        this.api.projects(),
      ])
      if (!this.generation.isCurrent(token)) {
        // （D5）被实时帧作废：排一次重排（同窗口去重）。连续帧耗尽上限时
        // 带帧叠加提交——帧事实盖在快照之上，快照仍有界收敛。
        if (this.frameInvalidated) {
          if (this.reconvergeAttempts >= MAX_RECONVERGE_ATTEMPTS) {
            this.commit(summary, list, projects)
            this.reconvergeAttempts = 0
          } else {
            this.reconvergeAttempts += 1
            this.scheduleReconverge()
          }
        }
        return this.getState()
      }
      this.reconvergeAttempts = 0
      this.commit(summary, list, projects)
      return this.getState()
    } catch (error) {
      if (!this.generation.isCurrent(token)) {
        // A newer refresh owns the outcome; a frame-driven discard still has
        // to converge, so keep the same bounded re-schedule (a failing fetch
        // must not loop forever either).
        if (this.frameInvalidated && this.reconvergeAttempts < MAX_RECONVERGE_ATTEMPTS) {
          this.reconvergeAttempts += 1
          this.scheduleReconverge()
        }
        return this.getState()
      }
      this.store.setState((prev) => ({
        ...prev,
        loading: false,
        error: error instanceof Error ? error.message : String(error),
      }))
      return this.getState()
    }
  }

  private commit(summary: Summary, list: SessionList, projects: { projects: Project[] }): void {
    this.store.setState((prev) => ({
      ...prev,
      loading: false,
      error: null,
      summary,
      // （D3）summary 的 reachability 只作首屏初值：已有推送/查询事实时
      // 不被快照回写覆盖。
      reachability: prev.reachability ?? summary.reachability ?? null,
      list: { ...list, recent_sessions: this.overlayRows(list.recent_sessions) },
      projects: projects.projects,
      loadedAt: Date.now(),
    }))
  }

  /** One bounded re-schedule per window; frames do not stack retries. */
  private scheduleReconverge(): void {
    if (this.reconvergeTimer !== null) return
    this.reconvergeTimer = setTimeout(() => {
      this.reconvergeTimer = null
      void this.refresh()
    }, RECONVERGE_DELAY_MS)
  }

  /** Invalidate in-flight loads; the next `refresh()` starts a new generation. */
  invalidate(): void {
    this.generation.next()
  }

  /** （D2）会话域的帧扇出：视图不再自己 switch 帧型。 */
  private applyEvent(event: WsEvent): void {
    switch (event.type) {
      case 'session.created':
      case 'session.updated':
        this.applyPhaseFrame(event)
        break
      case 'session.removed':
        this.applyRemoved(event.session_id)
        break
      case 'permission.requested':
        // （D2）键解析读 store 当前行集：挂载后新建的会话也能点亮徽标。
        this.markWaiting(resolveSessionKey(event.session_id, this.rows()))
        break
      case 'session.resync':
        // （D4）帧无载荷：丢帧影响的不只是转录，会话行计数与相位同样要
        // 收敛——这里重取列表/summary，聚焦会话由面板重取详情与审批。
        void this.refresh()
        break
      case 'config.updated':
        void this.refresh()
        break
      case 'core.reachability':
        // （D3）横幅与提交门同读这一份：推送即翻转，不等 summary 刷新。
        this.setReachability(
          event.ok ? { ok: true } : { ok: false, kind: event.kind, cause: event.cause },
        )
        break
      default:
        break
    }
  }

  private rows(): readonly SessionRow[] {
    return this.getState().list?.recent_sessions ?? []
  }

  /**
   * Re-apply frames that arrived before the list was available (or while the
   * snapshot was in flight), then drop them. A later phase frame always
   * supersedes an optimistic waiting mark.
   */
  private overlayRows(rows: SessionRow[]): SessionRow[] {
    const next = rows.map((row) => {
      const frame = this.pendingPhases.get(row.encoded_key)
      let patched = frame ? patchRow(row, frame) : row
      if (this.waitingKeys.has(row.encoded_key)) {
        patched = {
          ...patched,
          status: 'waiting',
          status_label: 'waiting',
          status_slug: 'waiting',
        }
      }
      return patched
    })
    // Sessions created while the snapshot was in flight are newer than it.
    const created = [...this.pendingPhases.values()].filter(
      (frame) => !rows.some((row) => row.encoded_key === frame.session_id),
    )
    this.pendingPhases.clear()
    this.waitingKeys.clear()
    return created.length === 0
      ? next
      : [...created.reverse().map(rowFromFrame), ...next]
  }

  /**
   * Patch from a live session phase frame. The row shape stays whatever the
   * server sent; we only merge the frame-owned facts that the rail uses.
   */
  applyPhaseFrame(frame: PhaseFrameEvent): void {
    // Keep the frame so a snapshot commit that is already in flight cannot
    // overwrite it (the frame is newer than the fetch).
    this.pendingPhases.set(frame.session_id, frame)
    const state = this.getState()
    const list = state.list
    if (list === null) return
    // Live phase frames are newer than any snapshot fetch already in flight:
    // invalidate that response so it cannot overwrite the frame status later.
    this.generation.next()
    this.frameInvalidated = true
    this.store.setState((prev) => ({ ...prev, loading: false }))
    this.waitingKeys.delete(frame.session_id)
    const rows = list.recent_sessions.map((row) =>
      row.encoded_key === frame.session_id ? patchRow(row, frame) : row,
    )
    const present = rows.some((row) => row.encoded_key === frame.session_id)
    const nextRows = present ? rows : [rowFromFrame(frame), ...rows]
    this.store.setState((prev) => ({ ...prev, list: { ...list, recent_sessions: nextRows } }))
  }

  /** Optimistic `waiting` projection when a gate parks outside a phase frame. */
  markWaiting(sessionKey: string): void {
    const list = this.getState().list
    if (list === null) {
      this.waitingKeys.add(sessionKey)
      return
    }
    this.generation.next()
    this.frameInvalidated = true
    this.store.setState((prev) => ({
      ...prev,
      loading: false,
      list: {
        ...list,
        recent_sessions: list.recent_sessions.map((row) =>
          row.encoded_key === sessionKey
            ? { ...row, status: 'waiting', status_label: 'waiting', status_slug: 'waiting' }
            : row,
        ),
      },
    }))
  }

  applyRemoved(sessionKey: string): void {
    // A removed session must not be resurrected by a buffered frame at the
    // next snapshot commit.
    this.pendingPhases.delete(sessionKey)
    this.waitingKeys.delete(sessionKey)
    const list = this.getState().list
    if (list === null) return
    this.store.setState((prev) => ({
      ...prev,
      list: {
        ...list,
        recent_sessions: list.recent_sessions.filter((row) => row.encoded_key !== sessionKey),
        total_sessions: Math.max(0, list.total_sessions - 1),
      },
    }))
  }

  /** Focused session from a deep link, if the summary already knows it. */
  focusedSession(): SessionSummary | null {
    return this.getState().summary?.active_session ?? null
  }

  /** （D3）主动查询可达性（连接建立时）；与推送写同一份状态。 */
  async probeReachability(): Promise<void> {
    try {
      const payload = (await this.realtime.request('core.reachability.get')) as
        | ReachabilityInfo
        | undefined
      if (payload === undefined || typeof payload.ok !== 'boolean') return
      this.setReachability(
        payload.ok ? { ok: true } : { ok: false, kind: payload.kind, cause: payload.cause },
      )
    } catch {
      /* not connected yet; the push covers the transition */
    }
  }

  private setReachability(next: ReachabilityInfo): void {
    const prev = this.getState().reachability
    if (
      prev !== null &&
      prev.ok === next.ok &&
      prev.kind === next.kind &&
      prev.cause === next.cause
    ) {
      return
    }
    const snapshot = next.ok ? { ok: true } : { ok: false, kind: next.kind, cause: next.cause }
    this.store.setState((state) => ({ ...state, reachability: snapshot }))
  }

  private setConnected(connected: boolean): void {
    if (this.getState().connected === connected) return
    this.store.setState((state) => ({ ...state, connected }))
    if (connected) void this.probeReachability()
  }
}

/** A row synthesized from a phase frame for a session the snapshot lacks. */
function rowFromFrame(frame: PhaseFrameEvent): SessionRow {
  return {
    encoded_key: frame.session_id,
    thread_id: null,
    session_id: null,
    session_id_short: null,
    status: frame.status_slug,
    status_label: frame.status_slug,
    status_slug: frame.status_slug as SessionRow['status_slug'],
    status_glyph: '',
    last_active: '',
    last_active_unix: 0,
    is_active: frame.status_slug !== 'dormant',
    project_id: null,
    prompt_preview: frame.prompt_preview ?? null,
    label: frame.label,
    msg_count: frame.msg_count,
    current_model: null,
    available_models: null,
    agent_kind: null,
    pending_count: frame.pending.length,
    turn_engaged: frame.turn_engaged,
    desired_mode: 'ask',
  } satisfies SessionRow
}

function patchRow(row: SessionRow, frame: SessionPhaseFrame): SessionRow {
  return {
    ...row,
    status_slug: frame.status_slug as SessionRow['status_slug'],
    status: frame.status_slug,
    status_label: frame.status_slug,
    msg_count: frame.msg_count,
    label: frame.label,
    prompt_preview: frame.prompt_preview ?? row.prompt_preview,
    pending_count: frame.pending.length,
    turn_engaged: frame.turn_engaged,
    usage: frame.usage ?? row.usage,
  }
}
