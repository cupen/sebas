import { describe, expect, it, vi } from 'vitest'
import type { AuthInfo } from '../../api/client.js'
import { AuthStore, type AuthApi } from './auth-store.js'

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function auth(patch: Partial<AuthInfo> = {}): AuthInfo {
  return { mode: 'rbac', authenticated: false, username: null, role: null, ...patch }
}

function api(overrides: Partial<AuthApi> = {}): AuthApi {
  return {
    authMe: vi.fn(async () => auth({ authenticated: true, username: 'op', role: 'root' })),
    authLogin: vi.fn(async () => ({})),
    authLogout: vi.fn(async () => ({})),
    ...overrides,
  }
}

describe('AuthStore', () => {
  it('derives anonymous / authenticated from /auth/me per mode', async () => {
    await expect(
      new AuthStore(api({ authMe: async () => auth({ mode: 'rbac' }) })).boot(),
    ).resolves.toMatchObject({ status: 'anonymous' })

    await expect(
      new AuthStore(
        api({ authMe: async () => auth({ authenticated: true, username: 'op', role: 'member' }) }),
      ).boot(),
    ).resolves.toMatchObject({ status: 'authenticated' })

    // off: no gate exists, so `authenticated: false` still means "workbench".
    await expect(
      new AuthStore(api({ authMe: async () => auth({ mode: 'off' }) })).boot(),
    ).resolves.toMatchObject({ status: 'authenticated' })
  })

  it('reports the token mode unauthenticated state without inventing a role', async () => {
    const state = await new AuthStore(
      api({ authMe: async () => auth({ mode: 'token' }) }),
    ).boot()
    expect(state).toMatchObject({
      status: 'anonymous',
      auth: { mode: 'token', authenticated: false, username: null, role: null },
    })
  })

  it('boot probes /auth/me exactly once', async () => {
    const authMe = vi.fn(async () => auth({ authenticated: true, username: 'op', role: 'root' }))
    const store = new AuthStore(api({ authMe }))
    await store.boot()
    expect(authMe).toHaveBeenCalledTimes(1)
    expect(store.getState()).toMatchObject({ status: 'authenticated', loading: false })
  })

  it('probes, toggles loading, and re-probes after login', async () => {
    const probe = deferred<AuthInfo>()
    const login = vi.fn(async () => ({}))
    const store = new AuthStore(
      api({
        authMe: vi
          .fn()
          .mockImplementationOnce(() => probe.promise)
          .mockResolvedValueOnce(auth({ authenticated: true, username: 'op', role: 'admin' })),
        authLogin: login,
      }),
    )
    const pending = store.refresh()
    expect(store.getState().loading).toBe(true)
    probe.resolve(auth())
    await pending
    expect(store.getState()).toMatchObject({ status: 'anonymous', loading: false })

    await store.login('op', 'secret')
    expect(login).toHaveBeenCalledWith('op', 'secret')
    expect(store.getState()).toMatchObject({
      status: 'authenticated',
      loading: false,
      auth: { username: 'op', role: 'admin' },
    })
  })

  it('keeps the previous status, commits the error and rethrows when login fails', async () => {
    const store = new AuthStore(
      api({
        authMe: async () => auth(),
        authLogin: async () => {
          throw new Error('bad password')
        },
      }),
    )
    await store.refresh()
    expect(store.getState().status).toBe('anonymous')
    await expect(store.login('op', 'wrong')).rejects.toThrow('bad password')
    expect(store.getState()).toMatchObject({
      status: 'anonymous',
      error: 'bad password',
      loading: false,
    })
  })

  it('surfaces a failed probe as unknown with the cause (never as authenticated)', async () => {
    const store = new AuthStore(
      api({
        authMe: async () => {
          throw new Error('connection refused')
        },
      }),
    )
    const state = await store.boot()
    expect(state).toEqual({
      status: 'unknown',
      auth: null,
      loading: false,
      error: 'connection refused',
    })
  })

  it('ignores a stale probe after a newer refresh', async () => {
    const first = deferred<AuthInfo>()
    const second = deferred<AuthInfo>()
    const me = vi
      .fn()
      .mockImplementationOnce(() => first.promise)
      .mockImplementationOnce(() => second.promise)
    const store = new AuthStore(api({ authMe: me }))

    const a = store.refresh()
    const b = store.refresh()
    second.resolve(auth({ authenticated: true, username: 'new', role: 'root' }))
    await b
    first.resolve(auth({ mode: 'off' }))
    await a
    expect(store.getState()).toMatchObject({
      status: 'authenticated',
      auth: { username: 'new' },
    })
  })

  it('clears the local session view even when logout I/O fails, keeping the mode', async () => {
    const store = new AuthStore(
      api({
        authLogout: async () => {
          throw new Error('network down')
        },
      }),
    )
    await store.refresh()
    const state = await store.logout()
    expect(state).toEqual({
      status: 'anonymous',
      auth: { mode: 'rbac', authenticated: false, username: null, role: null },
      loading: false,
      error: null,
    })
  })
})
