import { useEffect, useLayoutEffect, useMemo } from 'react'
import { Alert, Button } from 'antd'
import { api, setUnauthorizedHandler } from '../api/client.js'
import { sharedWs } from '../api/shared-ws.js'
import { AuthStore } from './state/auth-store.js'
import { SessionStore } from './state/session-store.js'
import { useStore } from './state/use-store.js'
import { LoginView } from './app/LoginView.js'
import { TokenHintView } from './app/TokenHintView.js'
import { Shell } from './app/Shell.js'
import styles from './app/auth.module.css'

/**
 * Strip `?token=` from the URL as soon as the app boots: the server mints the
 * HttpOnly session cookie on that first request, so keeping the token in the
 * address bar would only leak it into history and referrers. Other query
 * params and the hash survive.
 */
export function stripTokenQuery(): void {
  const params = new URLSearchParams(window.location.search)
  if (!params.has('token')) return
  params.delete('token')
  const query = params.toString()
  const url = `${window.location.pathname}${query ? `?${query}` : ''}${window.location.hash}`
  window.history.replaceState(window.history.state, '', url)
}

/**
 * Application root: auth gate, routes, notices and the workbench shell.
 *
 * The gate is driven by exactly one `GET /api/auth/me` probe (always 200,
 * exempt from the auth gate) which reports the mode:
 * - `off`   → the workbench, no role gating (behaviour unchanged);
 * - `rbac`  → login wall until authenticated, then the workbench;
 * - `token` → a hint page until the `/?token=` cookie exists, then the
 *   workbench as root.
 *
 * Unauthenticated states render neither `Shell` nor any protected request:
 * data loading and the WebSocket connection are gated on "off or
 * authenticated".
 *
 * Since the 5.3 cutover this is the only production entry — `index.html`
 * loads `src/react/main.tsx`, which mounts this tree against the same
 * HTTP/WS surface the Rust binary serves.
 */
export function App() {
  const auth = useMemo(
    () =>
      new AuthStore({
        authMe: api.authMe,
        authLogin: api.authLogin,
        authLogout: api.authLogout,
      }),
    [],
  )
  const sessions = useMemo(
    () =>
      new SessionStore({
        summary: api.summary,
        sessions: api.sessions,
        projects: () => api.projects.list(),
      }),
    [],
  )

  const status = useStore(auth.store, (state) => state.status)
  const loading = useStore(auth.store, (state) => state.loading)
  const error = useStore(auth.store, (state) => state.error)
  const info = useStore(auth.store, (state) => state.auth)

  // Before paint, before any probe resolves: the token never outlives the
  // first render of the app.
  useLayoutEffect(() => {
    stripTokenQuery()
  }, [])

  useEffect(() => {
    void auth.boot()
  }, [auth])

  useEffect(() => {
    setUnauthorizedHandler(() => {
      sharedWs.setAuthGated(true)
      void auth.refresh()
    })
    return () => setUnauthorizedHandler(null)
  }, [auth])

  // `off` reports `authenticated` too (no gate exists), so this single
  // condition covers "off or authenticated".
  const ready = status === 'authenticated'
  useEffect(() => {
    if (!ready) {
      sharedWs.setAuthGated(true)
      return
    }
    // Auth ready (or no auth at all): ungate and connect immediately — a
    // successful login must not wait out a backoff ladder.
    sharedWs.setAuthGated(false)
    sharedWs.reconnectNow()
  }, [ready])

  if (status === 'unknown') {
    // Probing: render nothing — never the Shell. A failed probe gets a
    // neutral retry surface so a dead backend is not a blank page.
    if (error !== null && !loading) {
      return (
        <div className={styles.screen}>
          <Alert
            type="error"
            showIcon
            title={`无法连接服务：${error}`}
            action={
              <Button size="small" onClick={() => void auth.refresh()}>
                重试
              </Button>
            }
            role="alert"
          />
        </div>
      )
    }
    return null
  }

  if (info === null) return null

  if (info.mode === 'off') {
    // No auth configured: no role, no identity — exactly today's behaviour.
    return <Shell sessions={sessions} role={null} username={null} authMode="off" />
  }

  if (info.authenticated) {
    return (
      <Shell
        sessions={sessions}
        role={info.role}
        // Token mode has no user identity (the request is root by virtue of
        // the token), so no username is shown.
        username={info.mode === 'token' ? null : info.username}
        authMode={info.mode}
        // Only rbac has a session to end — token mode registers no logout
        // endpoint and off mode has no session at all.
        {...(info.mode === 'rbac'
          ? {
              onLogout: async () => {
                await auth.logout()
              },
            }
          : {})}
      />
    )
  }

  if (info.mode === 'rbac') {
    return <LoginView login={(username, password) => auth.login(username, password)} />
  }

  return <TokenHintView />
}
