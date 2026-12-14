import { describe, expect, it, vi } from 'vitest'
import type {
  Project,
  SessionList,
  SessionRow,
  SessionSummary,
  Summary,
} from '../../api/client.js'
import type { SessionPhaseFrame, WsEvent } from '../../api/ws.js'
import { SessionStore, type SessionApi, type SessionRealtimePort } from './session-store.js'

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((res) => {
    resolve = res
  })
  return { promise, resolve }
}

/** In-memory stand-in for the shared WS client (frames + reachability RPC). */
function realtime(): {
  port: SessionRealtimePort
  emit: (event: WsEvent) => void
  request: ReturnType<typeof vi.fn>
  subscribeCalls: number
} {
  const handlers = new Set<(event: WsEvent) => void>()
  const request = vi.fn(async () => ({ ok: true }))
  let subscribeCalls = 0
  const port: SessionRealtimePort = {
    subscribe: (handler) => {
      subscribeCalls += 1
      handlers.add(handler)
      return () => {
        handlers.delete(handler)
      }
    },
    request,
  }
  return {
    port,
    emit: (event) => {
      for (const handler of [...handlers]) handler(event)
    },
    request,
    get subscribeCalls() {
      return subscribeCalls
    },
  }
}

/** Let queued renders/reconverge timers and promise jobs settle. */
function flush(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0))
}

function row(patch: Partial<SessionRow> = {}): SessionRow {
  return {
    encoded_key: 'oc_1',
    thread_id: null,
    session_id: 's1',
    session_id_short: 's1',
    status: 'working',
    status_label: 'working',
    status_slug: 'working',
    status_glyph: '●',
    last_active: 'now',
    last_active_unix: 1,
    is_active: true,
    project_id: null,
    prompt_preview: 'hello',
    label: null,
    msg_count: 3,
    current_model: null,
    available_models: null,
    agent_kind: null,
    pending_count: 0,
    turn_engaged: true,
    desired_mode: 'ask',
    ...patch,
  } as unknown as SessionRow
}

function summary(patch: Partial<Summary> = {}): Summary {
  return {
    active_count: 1,
    dormant_count: 0,
    spawning_count: 0,
    total_sessions: 1,
    uptime: '1m',
    recent_sessions: [row()],
    active_session: null,
    active_session_key: 'oc_1',
    reachability: {} as Summary['reachability'],
    ...patch,
  }
}

function list(rows: SessionRow[], patch: Partial<SessionList> = {}): SessionList {
  return {
    recent_sessions: rows,
    active_count: 1,
    dormant_count: 0,
    spawning_count: 0,
    total_sessions: rows.length,
    active_session_key: rows[0]?.encoded_key ?? null,
    ...patch,
  }
}

function api(overrides: Partial<SessionApi> = {}): SessionApi {
  return {
    summary: vi.fn(async () => summary()),
    sessions: vi.fn(async () => list([row()])),
    projects: vi.fn(async () => ({ projects: [] as Project[] })),
    ...overrides,
  }
}

type PhasePatch = Partial<
  SessionPhaseFrame & { type: 'session.created' | 'session.updated'; session_id: string }
>

function frame(patch: PhasePatch = {}): SessionPhaseFrame & {
  type: 'session.created' | 'session.updated'
  session_id: string
} {
  return {
    type: 'session.updated',
    session_id: 'oc_1',
    status_slug: 'done',
    turn_engaged: false,
    msg_count: 7,
    pending: [],
    label: 'renamed',
    prompt_preview: 'preview',
    ...patch,
  }
}

describe('SessionStore', () => {
  it('loads summary, sessions and projects in one commit', async () => {
    const projects: Project[] = [
      { id: 'proj-1', path: '/p', name: 'p', added_at: 1 },
    ]
    const store = new SessionStore(
      api({
        summary: async () => summary({ total_sessions: 4 }),
        sessions: async () => list([row({ encoded_key: 'oc_1' }), row({ encoded_key: 'oc_2' })]),
        projects: async () => ({ projects }),
      }),
    )
    const state = await store.refresh()
    expect(state.loading).toBe(false)
    expect(state.summary?.total_sessions).toBe(4)
    expect(state.list?.recent_sessions.map((r) => r.encoded_key)).toEqual(['oc_1', 'oc_2'])
    expect(state.projects).toEqual(projects)
    expect(state.loadedAt).not.toBeNull()
  })

  it('reports errors and clears loading', async () => {
    const store = new SessionStore(
      api({
        sessions: async () => {
          throw new Error('sessions unavailable')
        },
      }),
    )
    const state = await store.refresh()
    expect(state).toMatchObject({ loading: false, error: 'sessions unavailable' })
    expect(state.list).toBeNull()
  })

  it('only the newest refresh commits', async () => {
    const slowSummary = deferred<Summary>()
    const slowSessions = deferred<SessionList>()
    const slowProjects = deferred<{ projects: Project[] }>()
    const fastSummary = deferred<Summary>()
    const fastSessions = deferred<SessionList>()
    const fastProjects = deferred<{ projects: Project[] }>()
    const calls = [
      [slowSummary, slowSessions, slowProjects],
      [fastSummary, fastSessions, fastProjects],
    ] as const
    let round = 0
    const store = new SessionStore({
      summary: () => calls[round]![0].promise,
      sessions: () => calls[round]![1].promise,
      projects: () => calls[round]![2].promise,
      ...{},
    })
    const slow = store.refresh()
    round = 1
    const fast = store.refresh()
    fastSummary.resolve(summary({ total_sessions: 2 }))
    fastSessions.resolve(list([row({ encoded_key: 'new' })], { total_sessions: 1 }))
    fastProjects.resolve({ projects: [] })
    await fast
    slowSummary.resolve(summary({ total_sessions: 99 }))
    slowSessions.resolve(list([row({ encoded_key: 'old' })], { total_sessions: 99 }))
    slowProjects.resolve({ projects: [] })
    await slow
    expect(store.getState().summary?.total_sessions).toBe(2)
    expect(store.getState().list?.recent_sessions[0]?.encoded_key).toBe('new')
  })

  it('patches a row from a live phase frame and inserts unknown sessions', async () => {
    const store = new SessionStore(api())
    await store.refresh()

    store.applyPhaseFrame(frame())
    const patched = store.getState().list!.recent_sessions[0]!
    expect(patched).toMatchObject({
      status_slug: 'done',
      msg_count: 7,
      label: 'renamed',
      pending_count: 0,
      turn_engaged: false,
    })

    store.applyPhaseFrame(frame({ session_id: 'oc_new', type: 'session.created' }))
    const rows = store.getState().list!.recent_sessions
    expect(rows).toHaveLength(2)
    expect(rows[0]!.encoded_key).toBe('oc_new')
  })

  it('removes a session and floors the total at zero', async () => {
    const store = new SessionStore(
      api({ sessions: async () => list([row()], { total_sessions: 0 }) }),
    )
    await store.refresh()
    store.applyRemoved('oc_1')
    expect(store.getState().list).toMatchObject({
      recent_sessions: [],
      total_sessions: 0,
    })
  })

  it('subscribes the frame fan-out once and never refetches on a list change', async () => {
    const rt = realtime()
    const sessions = vi.fn(async () => list([row()]))
    const store = new SessionStore(api({ sessions }), { realtime: rt.port })
    await store.refresh()

    rt.emit(frame())
    await store.refresh()

    // （D2）帧订阅是 store 的构造期事实：列表变化不重订阅、也不重发 refresh。
    expect(rt.subscribeCalls).toBe(1)
    expect(sessions).toHaveBeenCalledTimes(2)
    expect(store.getState().list!.recent_sessions[0]!.msg_count).toBe(7)
    store.dispose()
  })

  it('lights the waiting badge for a session created after the list loaded', async () => {
    const rt = realtime()
    const store = new SessionStore(api(), { realtime: rt.port })
    await store.refresh()
    rt.emit(frame({ type: 'session.created', session_id: 'oc_new' }))
    rt.emit({
      type: 'permission.requested',
      request_id: 'r1',
      session_id: 'oc_new',
      tool_name: 'bash',
      args: {},
      reason: '',
    })

    const created = store.getState().list!.recent_sessions.find((row) => row.encoded_key === 'oc_new')
    expect(created?.status_slug).toBe('waiting')
    store.dispose()
  })

  it('resolves a ChannelKey-shaped request id against the current rows', async () => {
    const rt = realtime()
    const store = new SessionStore(api(), { realtime: rt.port })
    await store.refresh()
    rt.emit({
      type: 'permission.requested',
      request_id: 'r2',
      session_id: JSON.stringify({ reference: 'oc_1' }),
      tool_name: 'bash',
      args: {},
      reason: '',
    })
    expect(store.getState().list!.recent_sessions[0]!.status_slug).toBe('waiting')
    store.dispose()
  })

  it('refetches the list on session.resync so non-focused rows converge', async () => {
    const rt = realtime()
    let round = 0
    const store = new SessionStore(
      api({
        sessions: async () =>
          round++ === 0 ? list([row({ msg_count: 3, status_slug: 'working' })]) : list([row({ msg_count: 9, status_slug: 'done' })]),
      }),
      { realtime: rt.port },
    )
    await store.refresh()
    expect(store.getState().list!.recent_sessions[0]!.msg_count).toBe(3)

    rt.emit({ type: 'session.resync' })
    await flush()
    const converged = store.getState().list!.recent_sessions[0]!
    expect(converged.msg_count).toBe(9)
    expect(converged.status_slug).toBe('done')
    store.dispose()
  })

  it('reconverges when a phase frame invalidates an in-flight snapshot', async () => {
    const rt = realtime()
    const pending = deferred<SessionList>()
    let round = 0
    const sessions = vi.fn(async () => {
      round += 1
      if (round === 2) return pending.promise
      if (round === 1) return list([row({ status_slug: 'working', msg_count: 3 })])
      return list([row({ status_slug: 'done', msg_count: 9 })])
    })
    const store = new SessionStore(api({ sessions }), { realtime: rt.port })
    await store.refresh()

    const inFlight = store.refresh()
    // 快照在途时来相位帧：帧更新，快照被作废。
    rt.emit(frame({ status_slug: 'done', msg_count: 9 }))
    pending.resolve(list([row({ status_slug: 'working', msg_count: 3 })]))
    await inFlight
    await flush()

    // 作废后重新收敛：排了一次新快照，不停留在旧值。
    expect(sessions).toHaveBeenCalledTimes(3)
    const rowState = store.getState().list!.recent_sessions[0]!
    expect(rowState.status_slug).toBe('done')
    expect(rowState.msg_count).toBe(9)
    store.dispose()
  })

  it('commits the snapshot under continuous frames instead of starving', async () => {
    const rt = realtime()
    let fetches = 0
    const summaryApi = vi.fn(async () => {
      fetches += 1
      // 装载后的每次快照请求在途时都来一条相位帧：世代令牌被推进。
      if (fetches > 1) rt.emit(frame({ msg_count: fetches }))
      return summary({ reachability: { ok: true } })
    })
    const store = new SessionStore(api({ summary: summaryApi }), { realtime: rt.port })
    await store.refresh()
    void store.refresh()
    for (let tick = 0; tick < 12; tick += 1) await flush()

    expect(store.getState().loading).toBe(false)
    expect(store.getState().list).not.toBeNull()
    // 有界收敛：初始一次 + 重排上限内提交，帧不得无限期作废快照。
    expect(summaryApi.mock.calls.length).toBeGreaterThan(1)
    expect(summaryApi.mock.calls.length).toBeLessThanOrEqual(5)
    store.dispose()
  })

  it('keeps one normalized reachability state: push wins over the summary seed', async () => {
    const rt = realtime()
    const store = new SessionStore(api({ summary: async () => summary({ reachability: { ok: true } }) }), {
      realtime: rt.port,
    })
    await store.refresh()
    expect(store.getState().reachability).toEqual({ ok: true })

    rt.emit({ type: 'core.reachability', ok: false, kind: 'disconnected', cause: 'down' })
    expect(store.getState().reachability).toEqual({
      ok: false,
      kind: 'disconnected',
      cause: 'down',
    })

    // summary 仍报可达：推送事实不被快照回写覆盖（单一事实源）。
    await store.refresh()
    expect(store.getState().reachability).toEqual({
      ok: false,
      kind: 'disconnected',
      cause: 'down',
    })

    rt.emit({ type: 'core.reachability', ok: true })
    expect(store.getState().reachability).toEqual({ ok: true })
    store.dispose()
  })

  it('leaves reachability untouched when the summary request fails', async () => {
    const rt = realtime()
    let failing = false
    const store = new SessionStore(
      api({
        summary: async () => {
          if (failing) throw new Error('summary down')
          return summary({ reachability: { ok: true } })
        },
      }),
      { realtime: rt.port },
    )
    await store.refresh()
    failing = true
    const state = await store.refresh()

    expect(state.error).toBe('summary down')
    expect(state.reachability).toEqual({ ok: true })
    store.dispose()
  })

  it('carries the connection and refetch signals as store subscriptions', async () => {
    const rt = realtime()
    let round = 0
    const store = new SessionStore(
      api({
        sessions: async () =>
          round++ === 0 ? list([row({ msg_count: 1 })]) : list([row({ msg_count: 42 })]),
      }),
      { realtime: rt.port },
    )
    await store.refresh()

    window.dispatchEvent(new CustomEvent('sebas:ws-state', { detail: { connected: true } }))
    expect(store.getState().connected).toBe(true)
    await flush()
    expect(rt.request).toHaveBeenCalledWith('core.reachability.get')

    window.dispatchEvent(new CustomEvent('sebas:refetch'))
    await flush()
    expect(store.getState().list!.recent_sessions[0]!.msg_count).toBe(42)
    store.dispose()
  })

  it('does not resurrect a removed session from a buffered frame', async () => {
    const rt = realtime()
    let round = 0
    const store = new SessionStore(
      api({ sessions: async () => (round++ === 0 ? list([row()]) : list([])) }),
      { realtime: rt.port },
    )
    await store.refresh()
    rt.emit(frame())
    rt.emit({ type: 'session.removed', session_id: 'oc_1' })
    expect(store.getState().list!.recent_sessions).toHaveLength(0)

    await store.refresh()
    expect(store.getState().list!.recent_sessions).toHaveLength(0)
    store.dispose()
  })

  it('exposes the focused session from the summary', async () => {
    const active = { encoded_key: 'oc_1' } as unknown as SessionSummary
    const store = new SessionStore(api({ summary: async () => summary({ active_session: active }) }))
    expect(store.focusedSession()).toBeNull()
    await store.refresh()
    expect(store.focusedSession()).toBe(active)
  })
})
