import { useMemo } from 'react'
import { api } from '../api/client.js'
import { SessionStore } from './state/session-store.js'
import { Shell } from './app/Shell.js'

/**
 * Application root: theme provider, notices and the workbench shell.
 *
 * lean-workbench-phase1（no login in this phase）删除了登录 / 首启设置页与
 * 鉴权闸：工作台直接挂载 Shell。服务端仍以 Host / 同源护栏兜底请求来源。
 *
 * Since the 5.3 cutover this is the only production entry — `index.html`
 * loads `src/react/main.tsx`, which mounts this tree against the same
 * HTTP/WS surface the Rust binary serves.
 */
export function App() {
  const sessions = useMemo(
    () =>
      new SessionStore({
        summary: api.summary,
        sessions: api.sessions,
        projects: () => api.projects.list(),
      }),
    [],
  )

  // 本阶段无角色/用户概念：null 表示「不按角色裁剪入口」，与既有
  // auth=false 单机形态的呈现一致。
  return <Shell sessions={sessions} role={null} username={null} />
}
