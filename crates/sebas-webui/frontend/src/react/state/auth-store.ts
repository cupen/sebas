/**
 * Auth store (restore-webui-auth). Owns the single `/api/auth/me` probe and
 * the login/logout transitions; a generation guard makes a slow probe harmless
 * after a newer login/logout.
 *
 * The probe reports a **mode** (`off` | `rbac` | `token`) instead of the old
 * boolean switch: `off` needs no session at all, `rbac` gates on a password
 * login, `token` rides on the HttpOnly cookie the server mints for
 * `GET /?token=…`. There is no first-run setup state — the server refuses to
 * start with a zero-user store.
 */

import type { AuthInfo, AuthMode } from '../../api/client.js'
import { createStore, Generation, type Store } from './store.js'

export type AuthStatus = 'unknown' | 'anonymous' | 'authenticated'

export interface AuthState {
  status: AuthStatus
  auth: AuthInfo | null
  loading: boolean
  error: string | null
}

export interface AuthApi {
  authMe: () => Promise<AuthInfo>
  authLogin: (username: string, password: string) => Promise<unknown>
  authLogout: () => Promise<unknown>
}

/**
 * `off` has no gate: the probe's `authenticated` flag is meaningless there, so
 * the workbench is reachable without any session (behaviour identical to an
 * unconfigured deployment).
 */
function statusOf(auth: AuthInfo): AuthStatus {
  if (auth.mode === 'off') return 'authenticated'
  return auth.authenticated ? 'authenticated' : 'anonymous'
}

const INITIAL: AuthState = {
  status: 'unknown',
  auth: null,
  loading: false,
  error: null,
}

export class AuthStore {
  readonly store: Store<AuthState>
  private readonly generation = new Generation()
  private readonly api: AuthApi

  constructor(api: AuthApi, initial: AuthState = INITIAL) {
    this.api = api
    this.store = createStore(initial)
  }

  getState(): AuthState {
    return this.store.getState()
  }

  subscribe(listener: (state: AuthState) => void): () => void {
    return this.store.subscribe(listener)
  }

  /**
   * The startup gate: exactly one `GET /api/auth/me` probe. Same wire call as
   * `refresh()` — named separately so the app's single boot probe reads as
   * such at the call site.
   */
  async boot(): Promise<AuthState> {
    return this.refresh()
  }

  /** Re-probe `/api/auth/me`; later probes win over earlier ones. */
  async refresh(): Promise<AuthState> {
    const token = this.generation.next()
    this.store.setState((prev) => ({ ...prev, loading: true, error: null }))
    try {
      const auth = await this.api.authMe()
      if (!this.generation.isCurrent(token)) return this.getState()
      return this.commit({ status: statusOf(auth), auth, loading: false, error: null })
    } catch (error) {
      if (!this.generation.isCurrent(token)) return this.getState()
      return this.commit({
        status: 'unknown',
        auth: null,
        loading: false,
        error: messageOf(error),
      })
    }
  }

  async login(username: string, password: string): Promise<AuthState> {
    const token = this.generation.next()
    this.store.setState((prev) => ({ ...prev, loading: true, error: null }))
    try {
      await this.api.authLogin(username, password)
      const auth = await this.api.authMe()
      if (!this.generation.isCurrent(token)) return this.getState()
      return this.commit({ status: statusOf(auth), auth, loading: false, error: null })
    } catch (error) {
      if (!this.generation.isCurrent(token)) return this.getState()
      // Commit the store error first, then rethrow the original ApiError so
      // the view can render its status-specific message inline (401/429/400).
      this.commit((prev) => ({ ...prev, loading: false, error: messageOf(error) }))
      throw error
    }
  }

  /**
   * Logout is rbac-only. The local session view is cleared even when the
   * request fails; the mode is preserved so the app keeps rendering the login
   * wall instead of falling back to the workbench.
   */
  async logout(): Promise<AuthState> {
    const token = this.generation.next()
    this.store.setState((prev) => ({ ...prev, loading: true, error: null }))
    try {
      await this.api.authLogout()
    } catch {
      /* a failed logout still clears the local session view */
    }
    if (!this.generation.isCurrent(token)) return this.getState()
    const mode: AuthMode = this.getState().auth?.mode ?? 'rbac'
    return this.commit({
      status: 'anonymous',
      auth: { mode, authenticated: false, username: null, role: null },
      loading: false,
      error: null,
    })
  }

  private commit(next: AuthState | ((prev: AuthState) => AuthState)): AuthState {
    this.store.setState(next)
    return this.getState()
  }
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}
