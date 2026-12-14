// @vitest-environment happy-dom
/**
 * 可达性单一事实源（fix-webui-realtime-state 3.1/3.2，design D3）。
 *
 * 验收合同：「fatal 横幅与 composer 提交门在同一时刻反映该状态，不等待
 * 下一次 summary 刷新」以及「恢复可达时同步解除」。本用例经 store 的帧订阅
 * 推入一条 `core.reachability`，断言横幅（notice 层的 fatal 锁屏）与提交门
 * 由同一份状态同帧翻转、同帧解除。
 */
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const wsFake = vi.hoisted(() => ({
  subscribe: (_handler: (event: unknown) => void) => () => {},
  request: async (_method: string, _params?: unknown) => ({ ok: true }),
  setAuthGated: (_gated: boolean) => {},
  reconnectNow: () => {},
}))
vi.mock('../../api/shared-ws.js', () => ({ sharedWs: wsFake }))

import {
  api,
  type SessionDetail,
  type SessionList,
  type SessionRow,
  type Summary,
} from '../../api/client.js'
import type { WsEvent } from '../../api/ws.js'
import { resetNotices } from '../../notify.js'
import { SessionStore } from '../state/session-store.js'
import { Shell } from './Shell.js'

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  window.history.replaceState({}, '', '/')
})

beforeEach(() => {
  resetNotices()
  vi.stubGlobal(
    'matchMedia',
    (query: string) =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
        dispatchEvent: () => false,
      }) as MediaQueryList,
  )
})

const row: SessionRow = {
  encoded_key: 'oc_live',
  thread_id: null,
  session_id: 's-live',
  session_id_short: 's-live',
  status: 'done',
  status_label: 'done',
  status_slug: 'done',
  status_glyph: '',
  last_active: '',
  last_active_unix: 1_700_000_000,
  is_active: false,
  project_id: null,
  prompt_preview: '实时状态',
  label: null,
  msg_count: 1,
  current_model: null,
  available_models: null,
  agent_kind: 'claude',
  pending_count: 0,
  turn_engaged: false,
  desired_mode: 'ask',
}

const detail: SessionDetail = {
  chat_id: 'c1',
  thread_id: null,
  session_id: 's-live',
  status: 'done',
  status_label: 'done',
  status_slug: 'done',
  status_glyph: '',
  entries: [
    { position: 0, kind: 'prompt', element_type: 'markdown', content: '你好', created_at_unix: 0 },
  ],
  msg_id: null,
  last_active: '',
  encoded_key: 'oc_live',
  msg_count: 1,
  current_model: null,
  available_models: null,
  agent_kind: 'claude',
  desired_mode: 'ask',
  pending: [],
  turn_engaged: false,
}

function summary(): Summary {
  return {
    active_count: 0,
    dormant_count: 1,
    spawning_count: 0,
    total_sessions: 1,
    uptime: '1h',
    recent_sessions: [row],
    active_session: null,
    active_session_key: null,
    reachability: { ok: true },
  }
}

function list(): SessionList {
  return {
    recent_sessions: [row],
    active_count: 0,
    dormant_count: 1,
    spawning_count: 0,
    total_sessions: 1,
    active_session_key: null,
  }
}

describe('Shell reachability single source', () => {
  it('flips the fatal banner and the composer gate together, then releases both', async () => {
    window.history.replaceState({}, '', '/sessions/oc_live')
    vi.spyOn(api, 'agents').mockResolvedValue({
      agents: [{ id: 'claude', display: 'Claude', reachable: true }],
    } as never)
    vi.spyOn(api, 'archiveList').mockResolvedValue({ archived_sessions: [] } as never)
    vi.spyOn(api, 'session').mockResolvedValue(detail)
    vi.spyOn(api, 'sessionApprovals').mockResolvedValue({ approvals: [] } as never)
    vi.spyOn(api, 'providers').mockResolvedValue({ providers: [], model_aliases: [] } as never)
    vi.spyOn(api, 'providerDefaults').mockResolvedValue(null as never)

    const handlers = new Set<(event: WsEvent) => void>()
    const sessions = new SessionStore(
      {
        summary: async () => summary(),
        sessions: async () => list(),
        projects: async () => ({ projects: [] }),
      },
      {
        realtime: {
          subscribe: (handler) => {
            handlers.add(handler)
            return () => {
              handlers.delete(handler)
            }
          },
          request: async () => ({ ok: true }),
        },
      },
    )
    await sessions.refresh()

    render(<Shell sessions={sessions} role={null} username={null} />)
    await screen.findByTestId('workbench-session')
    fireEvent.change(screen.getByLabelText('输入消息'), { target: { value: '继续' } })

    const submit = (): HTMLButtonElement =>
      screen.getByRole('button', { name: /^发\s*送$/ }) as HTMLButtonElement
    await waitFor(() => expect(submit().disabled).toBe(false))
    expect(screen.queryByRole('alertdialog', { name: '核心不可达' })).toBeNull()

    // 推送翻转：横幅与提交门同一时刻反映，不等待 summary 刷新。
    for (const handler of [...handlers]) {
      handler({ type: 'core.reachability', ok: false, kind: 'disconnected', cause: 'down' })
    }
    await waitFor(() => expect(screen.getByRole('alertdialog', { name: '核心不可达' })).toBeTruthy())
    expect(submit().disabled).toBe(true)

    // 恢复可达：两端同时解除（不出现一端仍被禁用）。
    for (const handler of [...handlers]) handler({ type: 'core.reachability', ok: true })
    await waitFor(() =>
      expect(screen.queryByRole('alertdialog', { name: '核心不可达' })).toBeNull(),
    )
    await waitFor(() => expect(submit().disabled).toBe(false))
    sessions.dispose()
  })
})
