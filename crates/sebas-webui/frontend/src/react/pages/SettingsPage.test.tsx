import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { About, AgentKindInfo, ProviderAdmin } from '../../api/client.js'
import {
  AboutPanel,
  AgentsPanel,
  EnvPanel,
  ModelsPanel,
  SettingsPage,
  visibleSections,
} from './SettingsPage.js'

afterEach(cleanup)

const about: About = {
  uptime: '1h',
  version: '0.1.0',
  build_time: '2026-11-08 12:00',
  git_branch: 'feat/react-webui-redesign',
  git_hash: 'abc1234',
  rustc: { state: 'ok', version: 'rustc 1.90.0' },
  rustc_required: '1.85',
  router_listen: '127.0.0.1:9797',
  provider_count: 2,
  default_agent_kind: 'codex',
}

describe('settings section visibility', () => {
  it('offers only the surviving phase-1 sections', () => {
    const ids = visibleSections('root').map((section) => section.id)
    expect(ids).toEqual(['general', 'appearance', 'models', 'agents', 'skills', 'env', 'about'])
    expect(ids).not.toContain('services')
    expect(ids).not.toContain('users')
    expect(ids).not.toContain('aliases')
  })
})

describe('AboutPanel', () => {
  it('renders real about values and an honest toolchain state', async () => {
    render(<AboutPanel load={async () => about} />)
    expect(await screen.findByText('0.1.0')).toBeTruthy()
    expect(screen.getByText('feat/react-webui-redesign · abc1234')).toBeTruthy()
    expect(screen.getByText(/rustc 1.90.0/)).toBeTruthy()
  })
})

describe('ModelsPanel', () => {
  const providers: ProviderAdmin[] = [
    {
      name: 'openrouter',
      base_url_anthropic: 'https://example.test',
      base_url_openai_chat: null,
      base_url_openai_responses: null,
      api_key_env: 'OPENROUTER_KEY',
      api_key_configured: true,
      models: [{ id: 'deepseek-chat', tags: [] }],
    },
  ]

  it('shows the catalog but no delete control for members', async () => {
    render(
      <ModelsPanel
        role="member"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={async () => ({ default_provider: null, default_model: null })}
      />,
    )
    expect(await screen.findByText('openrouter')).toBeTruthy()
    expect(screen.getByText('deepseek-chat')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '删除' })).toBeNull()
    expect(screen.queryByRole('button', { name: '新建 provider' })).toBeNull()
  })

  it('creates a provider with the real payload shape', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={async () => ({ default_provider: null, default_model: null })}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Anthropic base URL'), {
      target: { value: 'https://p1.test' },
    })
    fireEvent.change(screen.getByLabelText('模型列表'), { target: { value: 'm1, m2' } })
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        base_url_anthropic: 'https://p1.test',
        models: [
          { id: 'm1', tags: [] },
          { id: 'm2', tags: [] },
        ],
      }),
    )
  })

  it('edits an existing provider and probes its model list', async () => {
    const update = vi.fn(async () => ({}))
    const probe = vi.fn(async () => ({ models: ['m9', 'm8'] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={async () => ({ default_provider: 'openrouter', default_model: 'm1' })}
        update={update}
        fetchModels={probe}
      />,
    )
    expect(await screen.findByText(/默认：openrouter \/ m1/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: /编\s*辑/ }))
    fireEvent.change(screen.getByLabelText('默认模型'), { target: { value: 'm2' } })
    fireEvent.click(screen.getByRole('button', { name: '抓取模型列表' }))
    await waitFor(() => expect(probe).toHaveBeenCalledWith('openrouter'))
    await waitFor(() =>
      expect((screen.getByLabelText('模型列表') as HTMLTextAreaElement).value).toBe('m9, m8'),
    )
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('openrouter', {
        name: 'openrouter',
        base_url_anthropic: 'https://example.test',
        api_key_env: 'OPENROUTER_KEY',
        default_model: 'm2',
        models: [
          { id: 'm9', tags: [] },
          { id: 'm8', tags: [] },
        ],
      }),
    )
  })

  it('renders config-seeded providers as read-only', async () => {
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({
          providers: [],
          config_providers: [
            {
              name: 'seed',
              base_url_anthropic: 'https://seed.test',
              base_url_openai_chat: null,
              base_url_openai_responses: null,
              source: 'config',
              editable: false,
              also_in_store: false,
            },
          ],
        })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={async () => ({ default_provider: null, default_model: null })}
      />,
    )
    expect(await screen.findByText('seed')).toBeTruthy()
    expect(screen.getByText('config.toml · 只读')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /编\s*辑/ })).toBeNull()
  })
})

describe('AgentsPanel', () => {
  const agents: AgentKindInfo[] = [
    { id: 'native', display: 'PI', reachable: true },
    {
      id: 'claude',
      display: 'claude',
      display_raw: null,
      reachable: true,
      driver_raw: 'claude',
      path_raw: 'claude',
      args: ['--flag'],
      work_dir: '/tmp/work',
      sessions_dir: null,
    },
  ]

  it('hides write controls from members and never offers native deletion', async () => {
    render(<AgentsPanel role="member" load={async () => ({ agents })} />)
    expect(await screen.findByText('内置 · PI')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '新建 agent' })).toBeNull()
    expect(screen.queryByRole('button', { name: /删\s*除/ })).toBeNull()
  })

  it('creates a claude agent with the real launch payload', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <AgentsPanel
        role="admin"
        load={async () => ({ agents: [agents[0]!] })}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 agent' }))
    fireEvent.change(screen.getByLabelText('agent id'), { target: { value: 'myclaude' } })
    fireEvent.change(screen.getByLabelText('agent 显示名'), { target: { value: 'Mine' } })
    fireEvent.change(screen.getByLabelText('启动参数'), { target: { value: '--verbose' } })
    fireEvent.change(screen.getByLabelText('工作目录'), { target: { value: '/tmp/w' } })
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith('myclaude', {
        driver: 'claude',
        path: 'claude',
        args: ['--verbose'],
        display: 'Mine',
        work_dir: '/tmp/w',
        sessions_dir: null,
      }),
    )
  })

  it('edits an existing agent and preserves its launch shape', async () => {
    const update = vi.fn(async () => ({}))
    render(
      <AgentsPanel role="admin" load={async () => ({ agents })} update={update} />,
    )
    await screen.findByText('claude')
    fireEvent.click(screen.getByRole('button', { name: /编\s*辑/ }))
    expect((screen.getByLabelText('agent id') as HTMLInputElement).disabled).toBe(true)
    fireEvent.change(screen.getByLabelText('agent 显示名'), { target: { value: 'Renamed' } })
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('claude', {
        display: 'Renamed',
        args: ['--flag'],
        work_dir: '/tmp/work',
        sessions_dir: null,
      }),
    )
  })
})

describe('SettingsPage window body', () => {
  it('renders the section rail and puts focus on the active section', async () => {
    render(<SettingsPage role={null} username={null} />)
    const region = screen.getByRole('region', { name: '设置' })
    const nav = within(region).getByRole('complementary', { name: '设置分区' })
    expect(within(nav).getAllByRole('button').map((button) => button.textContent)).toEqual([
      '通用',
      '外观',
      '模型',
      'Agent',
      '技能',
      '环境变量',
      '关于',
    ])
    // The window chrome owns close/Esc; the body must not duplicate them.
    expect(within(region).queryByRole('button', { name: '关闭设置' })).toBeNull()
    await waitFor(() =>
      expect(document.activeElement?.textContent).toBe('通用'),
    )
  })

  it('switches sections on click and marks the active entry', () => {
    render(<SettingsPage role={null} username={null} />)
    const region = screen.getByRole('region', { name: '设置' })
    const models = within(region).getByRole('button', { name: '模型' })
    fireEvent.click(models)
    expect(models.getAttribute('aria-current')).toBe('page')
    expect(within(region).getByRole('button', { name: '通用' }).getAttribute('aria-current')).toBeNull()
    expect(within(region).getByText('Provider 目录；凭据只显示是否已配置，config.toml 行为只读。')).toBeTruthy()
  })
})

describe('EnvPanel', () => {
  it('masks sensitive values and labels undefined state honestly', async () => {
    render(
      <EnvPanel
        load={async () => ({
          items: [
            {
              name: 'SEBAS_HOME',
              what: 'home',
              kind: 'plain',
              value: '/tmp/home',
            },
            {
              name: 'SECRET',
              what: 'token',
              kind: 'set_unset',
              value: null,
              set: true,
            },
            {
              name: 'UNKNOWN',
              what: 'token',
              kind: 'set_unset',
              value: null,
            },
          ],
        })}
      />,
    )
    expect(await screen.findByText('/tmp/home')).toBeTruthy()
    expect(screen.getByText('已设置（已遮蔽）')).toBeTruthy()
    expect(screen.getByText('无法确定')).toBeTruthy()
    expect(screen.queryByText('hunter2')).toBeNull()
  })
})
