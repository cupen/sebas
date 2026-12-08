/**
 * Wire shapes of the api client's mutation endpoints, asserted against a
 * stubbed fetch so the exact request body is pinned (the review-card loop
 * depends on the backend's nested `{"decision": <PermissionDecision>}`
 * shape — see session_backend.rs `PermissionDecision`).
 */

import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  api,
  ApiError,
  isAuthExempt,
  NetworkError,
  parseBackendHint,
  setUnauthorizedHandler,
  withQuery,
} from './client.js'
import { resetNotices, subscribeNotices, type NoticeState } from '../notify.js'

const fetchMock = vi.fn()

function okResponse(body: unknown): Response {
  return { ok: true, json: async () => body } as unknown as Response
}

function errorResponse(status: number, body: unknown): Response {
  return { ok: false, status, json: async () => body } as unknown as Response
}

afterEach(() => {
  vi.unstubAllGlobals()
  fetchMock.mockReset()
})

describe('api wire shapes', () => {
  it('answerPermission posts the internally-tagged decision to the answer route', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ status: 'delivered' }))

    await api.answerPermission('toolu_01ABC', { decision: 'allow_once' })

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/permissions/toolu_01ABC/answer')
    expect(init.method).toBe('POST')
    expect(JSON.parse(String(init.body))).toEqual({ decision: { decision: 'allow_once' } })
  })

  it('answerPermission carries the escalate reason on the wire', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ status: 'delivered' }))

    await api.answerPermission('toolu_2', { decision: 'escalate', reason: 'need network once' })

    const [, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(JSON.parse(String(init.body))).toEqual({
      decision: { decision: 'escalate', reason: 'need network once' },
    })
  })

  it('answerPermission rejects with ApiError 404 when nothing is pending', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(
      errorResponse(404, { error: 'no pending permission request with that id' }),
    )

    const err = await api.answerPermission('gone', { decision: 'deny' }).catch((e) => e)
    expect(err).toBeInstanceOf(ApiError)
    expect((err as ApiError).status).toBe(404)
  })

  it('createSession forwards prompt, project_id and the agent id (D2 wire)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ key: 'oc_k' }))

    await api.createSession({ prompt: 'do things', projectId: 'proj-abc123def456', agent: 'sebas' })

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/sessions')
    expect(JSON.parse(String(init.body))).toEqual({
      prompt: 'do things',
      project_id: 'proj-abc123def456',
      agent: 'sebas',
      model: null,
    })

    // 「会话必须从属于项目」：project_id 必填且恒随 wire 下发——没有
    // 「省略 = inbox」这条路径（服务端无项目一律 400）。
    await api.createSession({ prompt: 'another task', projectId: 'proj-9', agent: 'claudecode' })
    const [, init2] = fetchMock.mock.calls[1] as [string, RequestInit]
    expect(JSON.parse(String(init2.body))).toEqual({
      prompt: 'another task',
      project_id: 'proj-9',
      agent: 'claudecode',
      model: null,
    })
  })

  it('cancelSession posts to the cancel route and surfaces typed rejections (1.3/D5)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ status: 'cancelled' }))

    await api.cancelSession('oc_x%00')

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/sessions/oc_x%00/cancel')
    expect(init.method).toBe('POST')

    // 类型化拒绝原样上抛（空闲 409 / 未知 404 / core 不可达 503）。
    fetchMock.mockResolvedValue(
      errorResponse(409, { error: '会话空闲（无在飞回复，无需取消）: oc_x%00' }),
    )
    const err = await api.cancelSession('oc_x%00').catch((e) => e)
    expect(err).toBeInstanceOf(ApiError)
    expect((err as ApiError).status).toBe(409)
    expect((err as ApiError).message).toContain('空闲')
  })

  it('parseBackendHint treats a bare acp as the default agent', () => {
    expect(parseBackendHint('acp')).toEqual({ driver: 'acp' })
  })

  it('parseBackendHint splits acp:<kind> into driver + slug', () => {
    expect(parseBackendHint('acp:gemini')).toEqual({ driver: 'acp', slug: 'gemini' })
  })

  it('parseBackendHint recognises sebas', () => {
    expect(parseBackendHint('sebas')).toEqual({ driver: 'sebas' })
  })

  it('agentInstall posts {recipe} to /api/agents/install (add-agent-auto-install 3.1)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(
      okResponse({
        installed: true,
        path: '/tmp/sebas/agent-tools/claude/bin/claude',
        version: '9.9.9',
        agent_created: true,
      }),
    )

    const res = await api.agentInstall('claude')

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/agents/install')
    expect(init.method).toBe('POST')
    expect(JSON.parse(String(init.body))).toEqual({ recipe: 'claude' })
    expect(res.agent_created).toBe(true)
    expect(res.path).toContain('agent-tools/claude')
  })
})

/**
 * Auth + users wire shapes（restore-webui-auth）：请求体逐字钉死，响应形状与
 * 服务端契约对齐（`me` 三态恒 200；login/logout 与 `/api/users*` 只在 rbac
 * 模式注册）。
 */
describe('auth wire shapes', () => {
  it('authMe GETs /api/auth/me and returns the tri-state mode payload', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(
      okResponse({ mode: 'token', authenticated: true, username: null, role: 'root' }),
    )

    const info = await api.authMe()

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/auth/me')
    expect(init.method).toBeUndefined()
    expect(info).toEqual({ mode: 'token', authenticated: true, username: null, role: 'root' })
  })

  it('authLogin posts exactly {username, password}', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ status: 'ok', username: 'op' }))

    await api.authLogin('op', 'secret')

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/auth/login')
    expect(init.method).toBe('POST')
    expect(JSON.parse(String(init.body))).toEqual({ username: 'op', password: 'secret' })
  })

  it('authLogout posts to /api/auth/logout with no credentials on the wire', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ status: 'ok' }))

    await api.authLogout()

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('/api/auth/logout')
    expect(init.method).toBe('POST')
    expect(JSON.parse(String(init.body))).toEqual({})
  })

  it('users requests carry the exact routes and bodies', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ users: [], user: { id: 1 }, status: 'ok' }))

    await api.usersList()
    await api.usersCreate('op', 'secret123', 'admin')
    await api.usersSetPassword(7, 'newsecret')
    await api.usersSetRole(7, 'viewer')
    await api.usersSetEnabled(7, false)
    await api.usersDelete(7)

    const calls = fetchMock.mock.calls as [string, RequestInit][]
    expect(calls.map(([url]) => url)).toEqual([
      '/api/users',
      '/api/users',
      '/api/users/7/password',
      '/api/users/7/role',
      '/api/users/7/enabled',
      '/api/users/7',
    ])
    expect(calls.map(([, init]) => init.method ?? 'GET')).toEqual([
      'GET',
      'POST',
      'POST',
      'POST',
      'POST',
      'DELETE',
    ])
    expect(JSON.parse(String(calls[1]![1].body))).toEqual({
      username: 'op',
      password: 'secret123',
      role: 'admin',
    })
    expect(JSON.parse(String(calls[2]![1].body))).toEqual({ password: 'newsecret' })
    expect(JSON.parse(String(calls[3]![1].body))).toEqual({ role: 'viewer' })
    expect(JSON.parse(String(calls[4]![1].body))).toEqual({ enabled: false })
    expect(calls[5]![1].body).toBeUndefined()
  })

  it('usersCreate resolves the {user} envelope the server answers with (201)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    const user = {
      id: 3,
      username: 'op',
      role: 'member',
      enabled: true,
      created_at_unix: 1,
      updated_at_unix: 2,
    }
    fetchMock.mockResolvedValue(okResponse({ user }))

    await expect(api.usersCreate('op', 'secret123', 'member')).resolves.toEqual({ user })
  })
})

describe('401 handling (restore-webui-auth)', () => {
  afterEach(() => setUnauthorizedHandler(null))

  it('isAuthExempt covers the three auth endpoints and nothing else', () => {
    expect(isAuthExempt('/api/auth/me')).toBe(true)
    expect(isAuthExempt('/api/auth/login')).toBe(true)
    expect(isAuthExempt('/api/auth/logout')).toBe(true)
    // A 401 on the users surface means the session expired: it must trigger
    // the login wall, so it is NOT exempt.
    expect(isAuthExempt('/api/users')).toBe(false)
    expect(isAuthExempt('/api/users/7/role')).toBe(false)
    expect(isAuthExempt('/api/summary')).toBe(false)
  })

  it('fires the unauthorized handler for a protected 401', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(401, { error: 'login required' }))
    const handler = vi.fn()
    setUnauthorizedHandler(handler)

    await api.summary().catch(() => undefined)
    expect(handler).toHaveBeenCalledTimes(1)
  })

  it('does not fire it for the auth endpoints themselves (no login loop)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(401, { error: 'Invalid username or password.' }))
    const handler = vi.fn()
    setUnauthorizedHandler(handler)

    await api.authLogin('op', 'bad').catch(() => undefined)
    await api.authMe().catch(() => undefined)
    expect(handler).not.toHaveBeenCalled()
  })

  it('fires it for a 401 on the users surface (session expired mid-use)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(401, { error: 'login required' }))
    const handler = vi.fn()
    setUnauthorizedHandler(handler)

    await api.usersList().catch(() => undefined)
    expect(handler).toHaveBeenCalledTimes(1)
  })

  it('does not fire it for non-401 rejections', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(403, { error: 'forbidden' }))
    const handler = vi.fn()
    setUnauthorizedHandler(handler)

    await api.usersList().catch(() => undefined)
    expect(handler).not.toHaveBeenCalled()
  })
})

describe('withQuery (add-webui-picker-workdir-start)', () => {
  it('URLSearchParams-encodes backslashes, verbatim prefixes and CJK', () => {
    expect(withQuery('/api/fs/browse-dirs', { path: '\\\\?\\D:\\目录' })).toBe(
      '/api/fs/browse-dirs?path=%5C%5C%3F%5CD%3A%5C%E7%9B%AE%E5%BD%95',
    )
  })

  it('encodes + and & that a hand-rolled template risks', () => {
    expect(withQuery('/x', { path: 'a+b&c=d' })).toBe('/x?path=a%2Bb%26c%3Dd')
  })

  it('omits empty/null/undefined values so the server default applies', () => {
    expect(withQuery('/api/fs/browse-dirs', { path: '', root: null, keep: 'v' })).toBe(
      '/api/fs/browse-dirs?keep=v',
    )
  })

  it('fsBrowseDirs omits root when unset (server work-dir default)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ path: 'X:\\', entries: [] }))
    await api.fsBrowseDirs('')
    const url = fetchMock.mock.calls[0][0] as string
    expect(url).toBe('/api/fs/browse-dirs')
  })

  it('fsBrowseDirs sends an explicit root when given', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(okResponse({ path: 'X:\\w', entries: [] }))
    await api.fsBrowseDirs('sub', 'X:\\w')
    const url = fetchMock.mock.calls[0][0] as string
    expect(url.startsWith('/api/fs/browse-dirs?')).toBe(true)
    expect(url).toContain('root=X%3A%5Cw')
  })
})

describe('network-level failures', () => {
  it('wraps a fetch TypeError into a distinguishable NetworkError', async () => {
    // add-webui-allowed-roots D6：服务进程死亡时 fetch 抛 TypeError（无
    // HTTP 响应），client 统一转成 NetworkError，视图据此区分「后端拒绝」
    // 与「进程没了」。
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockRejectedValue(new TypeError('Failed to fetch'))

    const err = await api.sessions().catch((e) => e)
    expect(err).toBeInstanceOf(NetworkError)
    expect((err as Error).name).toBe('NetworkError')
    expect(err).not.toBeInstanceOf(ApiError)
  })

  it('keeps ApiError for HTTP error responses (no conflation)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(503, { error: 'backend down' }))

    const err = await api.sessions().catch((e) => e)
    expect(err).toBeInstanceOf(ApiError)
    expect((err as ApiError).status).toBe(503)
  })

  it('reports a gateway 502 without an application envelope as NetworkError', async () => {
    // The dev/reverse proxy answers 502 with an HTML body when the core process
    // behind it is gone. There is no application envelope, so the fact is
    // "nothing is listening behind the gateway" — the same class as a refused
    // connection, not an application rejection ("HTTP 502").
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue({
      ok: false,
      status: 502,
      json: async () => {
        throw new SyntaxError('Unexpected token <')
      },
    } as unknown as Response)

    const err = await api.about().catch((e) => e)
    expect(err).toBeInstanceOf(NetworkError)
    expect((err as Error).message).toContain('无法连接服务器')
    expect((err as Error).message).toContain('502')
  })

  it('keeps an enveloped 5xx as ApiError even with a gateway status', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(503, { error: 'no watchdog adapter' }))

    const err = await api.about().catch((e) => e)
    expect(err).toBeInstanceOf(ApiError)
    expect((err as ApiError).message).toBe('no watchdog adapter')
  })
})

/**
 * 统一通知拦截（add-webui-tiered-notices 4.1）：未豁免必弹 / 豁免不弹 /
 * 401 不入层。观察面是 notify store（client 与测试共享同一模块实例）。
 */
describe('unified notice interception (add-webui-tiered-notices 4.1)', () => {
  const seen: NoticeState[] = []
  const unsub = subscribeNotices((s) => seen.push(s))

  beforeEach(() => {
    resetNotices()
  })

  afterAll(() => {
    unsub()
  })

  it('auto-notifies a warn for a failing NON-exempt call (network level)', async () => {
    // /api/about 当前无调用方（about 视图已退休）：规范上的未豁免样例。
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockRejectedValue(new TypeError('Failed to fetch'))

    await api.about().catch(() => undefined)
    expect(seen[seen.length - 1].items).toHaveLength(1)
    const item = seen[seen.length - 1].items[0]
    expect(item.level).toBe('warn')
    expect(item.message).toContain('加载失败')
    expect(item.message).toContain('无法连接服务器')
    expect(item.dedupeKey).toBe('GET /api/about')
  })

  it('auto-notifies a warn for a 5xx on a NON-exempt call, deduped per endpoint', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(503, { error: 'backend down' }))

    await api.about().catch(() => undefined)
    await api.about().catch(() => undefined) // 去重窗口内：不重复弹
    expect(seen[seen.length - 1].items).toHaveLength(1)
    expect(seen[seen.length - 1].items[0].message).toContain('backend down')
  })

  it('does not notify for exempt call points (dashboard/list loads)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(503, { error: 'backend down' }))

    // 列表加载（内联重试态）与 settings 表单（就地呈现）都在豁免名单。
    await api.sessions().catch(() => undefined)
    await api.summary().catch(() => undefined)
    expect(seen[seen.length - 1].items).toHaveLength(0)
  })

  it('does not notify for exempt call points (composer submit path)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(504, { error: 'gateway timeout' }))

    await api.sendMessage('oc_x', 'hello').catch(() => undefined)
    expect(seen[seen.length - 1].items).toHaveLength(0)
  })

  it('does not notify for exempt call points (skills store surface, add-agent-skills 5.2)', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(503, { error: 'backend down' }))

    // skills 管理面四个调用点（settings-modal Skills 分区全部内联呈现失败）。
    await api.skillsList().catch(() => undefined)
    await api.skillDetail('beads').catch(() => undefined)
    await api.skillsDelete('beads').catch(() => undefined)
    await api.skillsSync().catch(() => undefined)
    expect(seen[seen.length - 1].items).toHaveLength(0)
  })

  it('never lets a 401 into the notice layer', async () => {
    vi.stubGlobal('fetch', fetchMock)
    fetchMock.mockResolvedValue(errorResponse(401, { error: 'login required' }))

    const err = await api.about().catch((e) => e)
    expect(err).toBeInstanceOf(ApiError)
    expect((err as ApiError).status).toBe(401)
    expect(seen[seen.length - 1].items).toHaveLength(0)
  })
})
