// @vitest-environment jsdom
/**
 * App 启动闸（restore-webui-auth）：**一次** `GET /api/auth/me` 探测决定五态
 * 渲染，并钉住两条安全约束——
 * 1. 未认证态（rbac 登录页 / token 提示页）不发任何受保护请求、不建 WS；
 * 2. 启动即用 `history.replaceState` 清掉 `?token=`，令牌不留在地址栏/历史里。
 */
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { AuthInfo } from '../api/client.js'
import type { SessionStore } from './state/session-store.js'

const mocks = vi.hoisted(() => ({
  authMe: vi.fn(),
  authLogin: vi.fn(),
  authLogout: vi.fn(),
  summary: vi.fn(),
  sessions: vi.fn(),
  projects: vi.fn(),
  setUnauthorizedHandler: vi.fn(),
  ws: {
    setAuthGated: vi.fn(),
    reconnectNow: vi.fn(),
    subscribe: vi.fn(() => () => {}),
    request: vi.fn(),
  },
  shellProps: [] as Record<string, unknown>[],
}))

vi.mock('../api/client.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../api/client.js')>()
  return {
    ...actual,
    api: {
      ...actual.api,
      authMe: mocks.authMe,
      authLogin: mocks.authLogin,
      authLogout: mocks.authLogout,
      summary: mocks.summary,
      sessions: mocks.sessions,
      projects: { list: mocks.projects },
    },
    setUnauthorizedHandler: mocks.setUnauthorizedHandler,
  }
})

vi.mock('../api/shared-ws.js', () => ({ sharedWs: mocks.ws }))

// Shell 的替身：如实复刻「挂载即拉数据」这一条（真实 Shell 的 mount 效果），
// 这样「未认证态零受保护请求」才是一条真断言而不是空转。
vi.mock('./app/Shell.js', async () => {
  const { useEffect } = await import('react')
  return {
    Shell: (props: Record<string, unknown>) => {
      mocks.shellProps.push(props)
      useEffect(() => {
        void (props.sessions as SessionStore).refresh()
      }, [props.sessions])
      return (
        <div
          data-testid="shell"
          data-role={String(props.role)}
          data-username={String(props.username)}
          data-mode={String(props.authMode)}
        />
      )
    },
  }
})

const { App } = await import('./App.js')

function info(patch: Partial<AuthInfo> = {}): AuthInfo {
  return { mode: 'rbac', authenticated: false, username: null, role: null, ...patch }
}

function protectedCalls(): number {
  return (
    mocks.summary.mock.calls.length +
    mocks.sessions.mock.calls.length +
    mocks.projects.mock.calls.length
  )
}

beforeEach(() => {
  window.history.replaceState({}, '', '/')
  mocks.summary.mockResolvedValue({
    active_count: 0,
    dormant_count: 0,
    spawning_count: 0,
    total_sessions: 0,
    uptime: '1h',
    recent_sessions: [],
    active_session: null,
    active_session_key: null,
    reachability: { ok: true },
  })
  mocks.sessions.mockResolvedValue({
    recent_sessions: [],
    active_count: 0,
    dormant_count: 0,
    spawning_count: 0,
    total_sessions: 0,
    active_session_key: null,
  })
  mocks.projects.mockResolvedValue({ projects: [] })
})

afterEach(() => {
  cleanup()
  vi.clearAllMocks()
  mocks.shellProps.length = 0
  window.history.replaceState({}, '', '/')
})

describe('App boot gate', () => {
  it('probes /api/auth/me exactly once and renders nothing while probing', async () => {
    let resolve!: (value: AuthInfo) => void
    mocks.authMe.mockReturnValue(
      new Promise<AuthInfo>((res) => {
        resolve = res
      }),
    )

    render(<App />)

    // Probing: no Shell, no login form, no protected request, WS gated.
    expect(screen.queryByTestId('shell')).toBeNull()
    expect(screen.queryByLabelText('用户名')).toBeNull()
    expect(mocks.authMe).toHaveBeenCalledTimes(1)
    expect(protectedCalls()).toBe(0)
    expect(mocks.ws.setAuthGated).toHaveBeenCalledWith(true)

    resolve(info({ mode: 'off' }))
    await screen.findByTestId('shell')
    expect(mocks.authMe).toHaveBeenCalledTimes(1)
  })

  it('off: renders the workbench with no role and no identity, WS ungated', async () => {
    mocks.authMe.mockResolvedValue(info({ mode: 'off' }))

    render(<App />)

    const shell = await screen.findByTestId('shell')
    expect(shell.getAttribute('data-role')).toBe('null')
    expect(shell.getAttribute('data-username')).toBe('null')
    expect(shell.getAttribute('data-mode')).toBe('off')
    await waitFor(() => expect(protectedCalls()).toBeGreaterThan(0))
    expect(mocks.ws.setAuthGated).toHaveBeenLastCalledWith(false)
    expect(mocks.ws.reconnectNow).toHaveBeenCalled()
    // off has no session at all: no logout hook is offered.
    expect(mocks.shellProps.at(-1)?.onLogout).toBeUndefined()
  })

  it('rbac unauthenticated: login wall, zero protected requests, no socket', async () => {
    mocks.authMe.mockResolvedValue(info({ mode: 'rbac' }))

    render(<App />)

    expect(await screen.findByLabelText('用户名')).toBeTruthy()
    expect(screen.queryByTestId('shell')).toBeNull()
    expect(protectedCalls()).toBe(0)
    expect(mocks.ws.setAuthGated).toHaveBeenLastCalledWith(true)
    expect(mocks.ws.reconnectNow).not.toHaveBeenCalled()
  })

  it('rbac authenticated: workbench with the reported identity and a logout control', async () => {
    mocks.authMe.mockResolvedValue(
      info({ mode: 'rbac', authenticated: true, username: 'op', role: 'admin' }),
    )

    render(<App />)

    const shell = await screen.findByTestId('shell')
    expect(shell.getAttribute('data-role')).toBe('admin')
    expect(shell.getAttribute('data-username')).toBe('op')
    expect(shell.getAttribute('data-mode')).toBe('rbac')
    expect(mocks.shellProps.at(-1)?.onLogout).toBeTypeOf('function')
    expect(mocks.ws.setAuthGated).toHaveBeenLastCalledWith(false)
    expect(mocks.ws.reconnectNow).toHaveBeenCalled()
  })

  it('token unauthenticated: hint page, no paste box, no Shell, no socket', async () => {
    mocks.authMe.mockResolvedValue(info({ mode: 'token' }))

    render(<App />)

    const hint = await screen.findByTestId('token-hint-url')
    expect(hint.textContent).toContain('/?token=<SEBAS_WEBUI_TOKEN>')
    expect(hint.textContent).toContain(window.location.origin)
    expect(screen.queryByTestId('shell')).toBeNull()
    expect(screen.queryByLabelText('密码')).toBeNull()
    expect(protectedCalls()).toBe(0)
    expect(mocks.ws.setAuthGated).toHaveBeenLastCalledWith(true)
    expect(mocks.ws.reconnectNow).not.toHaveBeenCalled()
  })

  it('token authenticated: workbench as the reported role with no username', async () => {
    mocks.authMe.mockResolvedValue(
      info({ mode: 'token', authenticated: true, username: null, role: 'root' }),
    )

    render(<App />)

    const shell = await screen.findByTestId('shell')
    expect(shell.getAttribute('data-role')).toBe('root')
    expect(shell.getAttribute('data-username')).toBe('null')
    expect(shell.getAttribute('data-mode')).toBe('token')
    // Token mode registers no logout endpoint: no logout hook is offered.
    expect(mocks.shellProps.at(-1)?.onLogout).toBeUndefined()
    expect(mocks.ws.setAuthGated).toHaveBeenLastCalledWith(false)
  })

  it('a failed probe never renders the Shell (neutral retry surface instead)', async () => {
    mocks.authMe.mockRejectedValue(new Error('无法连接服务器'))

    render(<App />)

    expect(await screen.findByRole('alert')).toBeTruthy()
    expect(screen.queryByTestId('shell')).toBeNull()
    expect(protectedCalls()).toBe(0)
  })

  it('registers a global 401 handler that gates the socket and re-probes', async () => {
    mocks.authMe.mockResolvedValue(info({ mode: 'off' }))
    render(<App />)
    await screen.findByTestId('shell')

    const handler = mocks.setUnauthorizedHandler.mock.calls.at(-1)?.[0] as () => void
    expect(handler).toBeTypeOf('function')
    mocks.authMe.mockClear()
    handler()
    expect(mocks.ws.setAuthGated).toHaveBeenLastCalledWith(true)
    await waitFor(() => expect(mocks.authMe).toHaveBeenCalledTimes(1))
  })
})

describe('token query stripping', () => {
  it('removes ?token= from the URL on boot and keeps other params', async () => {
    window.history.replaceState({}, '', '/?token=s3cret&tab=tasks#frag')
    mocks.authMe.mockResolvedValue(info({ mode: 'token' }))

    render(<App />)
    await screen.findByTestId('token-hint-url')

    expect(window.location.search).toBe('?tab=tasks')
    expect(window.location.hash).toBe('#frag')
    expect(window.location.href).not.toContain('s3cret')
  })

  it('leaves a token-free URL untouched', async () => {
    window.history.replaceState({}, '', '/?tab=tasks')
    mocks.authMe.mockResolvedValue(info({ mode: 'off' }))

    render(<App />)
    await screen.findByTestId('shell')

    expect(window.location.search).toBe('?tab=tasks')
  })
})
