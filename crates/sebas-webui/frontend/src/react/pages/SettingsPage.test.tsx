import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { api, ApiError, type About, type AgentKindInfo, type ProviderAdmin, type UserRecord } from '../../api/client.js'
import {
  AboutPanel,
  AgentsPanel,
  EnvPanel,
  ModelsPanel,
  SettingsPage,
  UsersPanel,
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
    // auth 未配置（缺省 mode = off）：没有用户面可管理。
    expect(ids).not.toContain('users')
    expect(ids).not.toContain('aliases')
  })

  it('offers Users to root in rbac mode only', () => {
    expect(visibleSections('root', 'rbac').map((section) => section.id)).toContain('users')
    // token 模式不注册 `/api/users*`；非 root 角色无 users.manage。
    expect(visibleSections('root', 'token').map((section) => section.id)).not.toContain('users')
    expect(visibleSections('admin', 'rbac').map((section) => section.id)).not.toContain('users')
    expect(visibleSections('viewer', 'rbac').map((section) => section.id)).not.toContain('users')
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
      base_url: 'https://example.test',
      api_key_configured: true,
      models: ['deepseek-chat'],
      usable: true,
      reason: null,
    },
  ]

  const noDefaults = async () => ({ default_provider: null, default_model: null })

  it('shows the catalog but no write controls for members', async () => {
    render(<ModelsPanel role="member" load={async () => ({ providers })} loadDefaults={noDefaults} />)
    expect(await screen.findByText('openrouter')).toBeTruthy()
    expect(screen.getByText('deepseek-chat')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '删除' })).toBeNull()
    expect(screen.queryByRole('button', { name: '新建 provider' })).toBeNull()
  })

  function modelRows(): HTMLInputElement[] {
    return within(screen.getByRole('dialog')).getAllByLabelText('模型 id') as HTMLInputElement[]
  }

  function rowValues(): string[] {
    return modelRows().map((input) => input.value)
  }

  it('creates a provider from model rows with the four-field payload', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(screen.getByLabelText('API Key'), { target: { value: 'sk-p1' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'm1' } })
    fireEvent.click(screen.getByRole('button', { name: '添加模型' }))
    fireEvent.change(modelRows()[1]!, { target: { value: 'm2' } })
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        base_url: 'https://p1.test',
        api_key: 'sk-p1',
        models: ['m1', 'm2'],
        model_facts: {},
      }),
    )
  })

  it('submits rows in order and promotes a chosen row to the default', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'm1' } })
    fireEvent.click(screen.getByRole('button', { name: '添加模型' }))
    fireEvent.change(modelRows()[1]!, { target: { value: 'm2' } })
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '设为默认' }))
    expect(rowValues()).toEqual(['m2', 'm1'])
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({ models: ['m2', 'm1'] }),
      ),
    )
  })

  it('splits a pasted list into ordered rows and drops duplicates', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.paste(modelRows()[0]!, {
      clipboardData: { getData: () => 'm1, m2\nm3，m1' },
    })
    expect(rowValues()).toEqual(['m1', 'm2', 'm3'])
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith(expect.objectContaining({ models: ['m1', 'm2', 'm3'] })),
    )
  })

  it('splits a comma list typed into one row when the row loses focus', async () => {
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={vi.fn(async () => ({ models: [] }))}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: ' a , b ' } })
    fireEvent.blur(modelRows()[0]!)
    expect(rowValues()).toEqual(['a', 'b'])
  })

  it('adds a row on Enter and saves on Ctrl+Enter', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'm1' } })
    fireEvent.keyDown(modelRows()[0]!, { key: 'Enter' })
    await waitFor(() => expect(modelRows()).toHaveLength(2))
    fireEvent.change(modelRows()[1]!, { target: { value: 'm2' } })
    fireEvent.keyDown(modelRows()[1]!, { key: 'Enter', ctrlKey: true })
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        base_url: 'https://p1.test',
        api_key: '',
        models: ['m1', 'm2'],
        model_facts: {},
      }),
    )
  })

  it('validates name, endpoint shape and the model requirement in place', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    expect(create).not.toHaveBeenCalled()
    expect(screen.getByText('名称必填')).toBeTruthy()
    expect(screen.getByText(/Base URL 必填/)).toBeTruthy()

    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'ftp://p1.test' } })
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    expect(screen.getByText(/Base URL 需以/)).toBeTruthy()

    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    expect(screen.getByText(/真实端点至少需要一个模型 id/)).toBeTruthy()
    expect(create).not.toHaveBeenCalled()
  })

  it('edits an existing provider, probes its stored row and keeps the stored key', async () => {
    const update = vi.fn(async () => ({}))
    const probe = vi.fn(async () => ({ models: ['m9', 'm8'] }))
    const probeDraft = vi.fn(async () => ({ models: ['never'] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadDefaults={async () => ({ default_provider: 'openrouter', default_model: 'm1' })}
        update={update}
        fetchModels={probe}
        probeDraft={probeDraft}
      />,
    )
    expect(await screen.findByText(/默认：openrouter \/ m1/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: /编\s*辑/ }))
    fireEvent.click(screen.getByRole('button', { name: '从 URL 抓取模型' }))
    await waitFor(() => expect(probe).toHaveBeenCalledWith('openrouter'))
    expect(probeDraft).not.toHaveBeenCalled()
    await waitFor(() => expect(rowValues()).toEqual(['m9', 'm8']))
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('openrouter', {
        name: 'openrouter',
        base_url: 'https://example.test',
        api_key: '',
        models: ['m9', 'm8'],
        model_facts: {},
      }),
    )
  })

  it('dials the edited endpoint through the draft probe in edit mode', async () => {
    const probe = vi.fn(async () => ({ models: ['stored'] }))
    const probeDraft = vi.fn(async () => ({ models: ['draft-model'] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadDefaults={noDefaults}
        fetchModels={probe}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /编\s*辑/ }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://other.test' } })
    fireEvent.click(screen.getByRole('button', { name: '从 URL 抓取模型' }))
    await waitFor(() => expect(probeDraft).toHaveBeenCalledWith({ base_url: 'https://other.test' }))
    expect(probe).not.toHaveBeenCalled()
    await waitFor(() => expect(rowValues()).toEqual(['draft-model']))
  })

  it('clears the stored key through the explicit control', async () => {
    const update = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /编\s*辑/ }))
    expect(screen.getByText('已配置')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: '清空密钥' }))
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('openrouter', {
        name: 'openrouter',
        base_url: 'https://example.test',
        api_key: null,
        models: ['deepseek-chat'],
        model_facts: {},
      }),
    )
  })

  it('refuses to carry a stored key to a different host', async () => {
    const update = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /编\s*辑/ }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://other.test' } })
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    expect(update).not.toHaveBeenCalled()
    expect(screen.getByText(/已存密钥不会带到新端点/)).toBeTruthy()

    fireEvent.change(screen.getByLabelText('API Key'), { target: { value: 'sk-new' } })
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith(
        'openrouter',
        expect.objectContaining({ base_url: 'https://other.test', api_key: 'sk-new' }),
      ),
    )
  })

  it('hides the API Key input for a fake:// row and submits no key', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
        probeDraft={vi.fn(async () => ({ models: [] }))}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'fake-row' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'fake://' } })
    expect(screen.queryByLabelText('API Key')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'fake-row',
        base_url: 'fake://',
        models: [],
        model_facts: {},
      }),
    )
  })

  it('auto-fetches on base URL blur only while the model list is empty', async () => {
    const probeDraft = vi.fn(async () => ({ models: ['auto-1'] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    const baseUrl = screen.getByLabelText('Base URL')
    fireEvent.change(baseUrl, { target: { value: 'https://api.anthropic.com' } })
    fireEvent.blur(baseUrl)
    await waitFor(() =>
      expect(probeDraft).toHaveBeenCalledWith({ base_url: 'https://api.anthropic.com' }),
    )
    await waitFor(() => expect(rowValues()).toEqual(['auto-1']))
    expect(screen.getByText('已从 URL 抓取 1 个模型（保存后才写入）')).toBeTruthy()
    // 名称建议 + 列表已有内容后不再自动抓。
    expect((screen.getByLabelText('provider 名称') as HTMLInputElement).value).toBe('anthropic')
    fireEvent.blur(baseUrl)
    expect(probeDraft).toHaveBeenCalledTimes(1)
  })

  it('never lets an automatic fetch replace an edited list', async () => {
    const probeDraft = vi.fn(async () => ({ models: ['auto-1'] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(modelRows()[0]!, { target: { value: 'typed-m' } })
    const baseUrl = screen.getByLabelText('Base URL')
    fireEvent.change(baseUrl, { target: { value: 'https://p1.test' } })
    fireEvent.blur(baseUrl)
    await waitFor(() => expect(probeDraft).not.toHaveBeenCalled())
    expect(rowValues()).toEqual(['typed-m'])
  })

  it('reports an automatic fetch failure as a hint, not an error', async () => {
    const probeDraft = vi.fn(async () => {
      throw new ApiError(502, 'HTTP 404')
    })
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    const baseUrl = screen.getByLabelText('Base URL')
    fireEvent.change(baseUrl, { target: { value: 'https://p1.test' } })
    fireEvent.blur(baseUrl)
    await waitFor(() => expect(screen.getByText(/自动抓取失败：HTTP 404/)).toBeTruthy())
    expect(within(screen.getByRole('dialog')).queryByRole('alert')).toBeNull()
    expect(rowValues()).toEqual([''])
  })

  it('fetches from the draft base URL while creating and replaces the draft wholesale', async () => {
    const create = vi.fn(async () => ({}))
    const probeDraft = vi.fn(async () => ({ models: ['m2', 'm1', 'm2', ' '] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'typed-m' } })

    fireEvent.click(screen.getByRole('button', { name: '从 URL 抓取模型' }))
    await waitFor(() => expect(probeDraft).toHaveBeenCalledWith({ base_url: 'https://p1.test' }))
    // 草稿被整单替换：去重、保持抓取顺序；抓取本身不落库。
    await waitFor(() => expect(rowValues()).toEqual(['m2', 'm1']))
    expect(screen.getByText('已从 URL 抓取 2 个模型（保存后才写入）')).toBeTruthy()

    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        base_url: 'https://p1.test',
        api_key: '',
        models: ['m2', 'm1'],
        model_facts: {},
      }),
    )
  })

  it('sends only base_url and the typed key on a create-mode draft fetch', async () => {
    const probeDraft = vi.fn(async (_draft: { base_url: string; api_key?: string }) => ({
      models: ['m1'],
    }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(screen.getByLabelText('API Key'), { target: { value: 'sk-typed' } })
    fireEvent.click(screen.getByRole('button', { name: '从 URL 抓取模型' }))
    await waitFor(() =>
      expect(probeDraft).toHaveBeenCalledWith({ base_url: 'https://p1.test', api_key: 'sk-typed' }),
    )
    expect(Object.keys(probeDraft.mock.calls[0]![0]).sort()).toEqual(['api_key', 'base_url'])
  })

  it('renders no fetch entry without a usable base URL', async () => {
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={vi.fn(async () => ({ models: [] }))}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    expect(screen.queryByRole('button', { name: '从 URL 抓取模型' })).toBeNull()
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    expect(screen.getByRole('button', { name: '从 URL 抓取模型' })).toBeTruthy()
  })

  it('leaves the draft untouched and reports the sanitized reason when the fetch fails', async () => {
    const probeDraft = vi.fn(async () => {
      throw new ApiError(502, 'HTTP 404')
    })
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'typed-m' } })
    fireEvent.click(screen.getByRole('button', { name: '从 URL 抓取模型' }))

    const editor = screen.getByRole('dialog')
    await waitFor(() => expect(within(editor).getByRole('alert').textContent).toContain('HTTP 404'))
    // 失败绝不呈现成空列表：草稿原样保留。
    expect(rowValues()).toEqual(['typed-m'])
  })

  it('confirms before deleting a provider', async () => {
    const remove = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadDefaults={noDefaults}
        remove={remove}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /删\s*除/ }))
    expect(remove).not.toHaveBeenCalled()
    fireEvent.click(await screen.findByRole('button', { name: '确认删除' }))
    await waitFor(() => expect(remove).toHaveBeenCalledWith('openrouter'))
  })

  it('opens the editor when the row name is clicked', async () => {
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadDefaults={noDefaults}
      />,
    )
    fireEvent.click(await screen.findByText('openrouter'))
    const editor = await screen.findByRole('dialog')
    expect(within(editor).getByLabelText('Base URL')).toBeTruthy()
  })

  it('pins a chosen model when a provider serves several', async () => {
    const setDefault = vi.fn(async () => ({}))
    const multi: ProviderAdmin[] = [
      {
        name: 'multi',
        base_url: 'https://m.test',
        api_key_configured: false,
        models: ['a', 'b'],
        usable: true,
        reason: null,
      },
    ]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: multi })}
        loadDefaults={noDefaults}
        setDefault={setDefault}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /设为默认/ }))
    fireEvent.click(await screen.findByRole('menuitem', { name: 'b' }))
    await waitFor(() => expect(setDefault).toHaveBeenCalledWith({ provider: 'multi', model: 'b' }))
  })

  it('folds a long model list into a +N chip', async () => {
    const many: ProviderAdmin[] = [
      {
        name: 'many',
        base_url: 'https://m.test',
        api_key_configured: false,
        models: ['m1', 'm2', 'm3', 'm4', 'm5', 'm6', 'm7'],
        usable: true,
        reason: null,
      },
    ]
    render(
      <ModelsPanel
        role="member"
        load={async () => ({ providers: many })}
        loadDefaults={noDefaults}
      />,
    )
    expect(await screen.findByText('+2')).toBeTruthy()
    expect(screen.queryByText('m7')).toBeNull()
  })

  it('marks an unusable row with its reason and refuses to make it the default', async () => {
    const setDefault = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({
          providers: [
            {
              name: 'legacy',
              base_url: '',
              api_key_configured: false,
              models: [],
              usable: false,
              reason: '条目含未知字段 preset',
            },
          ],
        })}
        loadDefaults={noDefaults}
        setDefault={setDefault}
      />,
    )
    expect(await screen.findByText('legacy')).toBeTruthy()
    expect(screen.getByText('不可用')).toBeTruthy()
    expect(screen.getByText('条目含未知字段 preset')).toBeTruthy()
    expect((screen.getByRole('button', { name: /设为默认/ }) as HTMLButtonElement).disabled).toBe(
      true,
    )
    expect(setDefault).not.toHaveBeenCalled()
  })

  it('sets and clears the default selection through the write routes', async () => {
    let current: { default_provider: string | null; default_model: string | null } = {
      default_provider: null,
      default_model: null,
    }
    const setDefault = vi.fn(async (payload: { provider: string; model?: string }) => {
      current = { default_provider: payload.provider, default_model: 'deepseek-chat' }
      return {}
    })
    const clearDefault = vi.fn(async () => {
      current = { default_provider: null, default_model: null }
      return {}
    })
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadDefaults={async () => current}
        setDefault={setDefault}
        clearDefault={clearDefault}
      />,
    )
    expect(await screen.findByText('未设置默认')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: /设为默认/ }))
    await waitFor(() =>
      expect(setDefault).toHaveBeenCalledWith({
        provider: 'openrouter',
        model: 'deepseek-chat',
      }),
    )
    fireEvent.click(await screen.findByRole('button', { name: /清除默认/ }))
    await waitFor(() => expect(clearDefault).toHaveBeenCalled())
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
              base_url: 'https://seed.test',
              source: 'config',
              editable: false,
              also_in_store: false,
            },
          ],
        })}
        loadDefaults={noDefaults}
      />,
    )
    expect(await screen.findByText('seed')).toBeTruthy()
    expect(screen.getByText('config.toml · 只读')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /编\s*辑/ })).toBeNull()
  })

  function rowGroup(index: number): HTMLElement {
    return within(screen.getByRole('dialog')).getByRole('group', {
      name: `模型行 ${index + 1}`,
    })
  }

  function typeNumber(label: string, value: string): void {
    const input = within(screen.getByRole('dialog')).getByLabelText(label)
    fireEvent.change(input, { target: { value } })
    fireEvent.blur(input)
  }

  it('declares capabilities and token sizes per model and submits them as model_facts', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'm1' } })

    const first = rowGroup(0)
    expect(within(first).getByRole('button', { name: /文\s*本/ }).getAttribute('aria-pressed')).toBe(
      'false',
    )
    fireEvent.click(within(first).getByRole('button', { name: /文\s*本/ }))
    fireEvent.click(within(first).getByRole('button', { name: /视\s*觉/ }))
    expect(within(first).getByRole('button', { name: /视\s*觉/ }).getAttribute('aria-pressed')).toBe(
      'true',
    )
    expect(within(first).getByRole('button', { name: /视\s*频/ }).getAttribute('aria-pressed')).toBe(
      'false',
    )
    typeNumber('上下文窗口', '200000')
    typeNumber('最大输出', '64000')

    fireEvent.click(screen.getByRole('button', { name: '添加模型' }))
    fireEvent.change(modelRows()[1]!, { target: { value: 'm2' } })

    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          models: ['m1', 'm2'],
          model_facts: {
            m1: { text: true, vision: true, video: false, context_window: 200000, max_output_tokens: 64000 },
          },
        }),
      ),
    )
  })

  it('keeps the declared facts on the first id when a row splits', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'a, b' } })
    fireEvent.click(within(rowGroup(0)).getByRole('button', { name: /视\s*觉/ }))
    fireEvent.blur(modelRows()[0]!)
    expect(rowValues()).toEqual(['a', 'b'])

    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          models: ['a', 'b'],
          model_facts: { a: { text: false, vision: true, video: false } },
        }),
      ),
    )
  })

  it('gives the facts to the first id when a separator row is saved without splitting', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'a, b' } })
    fireEvent.click(within(rowGroup(0)).getByRole('button', { name: /视\s*觉/ }))
    fireEvent.keyDown(modelRows()[0]!, { key: 'Enter', ctrlKey: true })
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          models: ['a', 'b'],
          model_facts: { a: { text: false, vision: true, video: false } },
        }),
      ),
    )
  })

  it('prefills the editor with the stored facts and keeps them through a save', async () => {
    const update = vi.fn(async () => ({}))
    const withFacts: ProviderAdmin[] = [
      {
        ...providers[0]!,
        models: ['m1', 'm2'],
        model_facts: { m1: { text: true, vision: true, context_window: 200000 } },
      },
    ]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: withFacts })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /编\s*辑/ }))
    const first = rowGroup(0)
    expect(within(first).getByRole('button', { name: /视\s*觉/ }).getAttribute('aria-pressed')).toBe(
      'true',
    )
    expect(within(rowGroup(1)).getByRole('button', { name: /视\s*觉/ }).getAttribute('aria-pressed')).toBe(
      'false',
    )
    expect(within(first).getByLabelText('上下文窗口')).toHaveProperty('value', '200000')

    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith(
        'openrouter',
        expect.objectContaining({
          models: ['m1', 'm2'],
          model_facts: {
            m1: { text: true, vision: true, video: false, context_window: 200000 },
          },
        }),
      ),
    )
  })

  it('checks a stored row when nothing the check dials has changed', async () => {
    const checkModel = vi.fn(async () => ({
      model: 'deepseek-chat',
      ok: true,
      category: 'ok' as const,
      status: 200,
    }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadDefaults={noDefaults}
        checkModel={checkModel}
        checkDraftModel={vi.fn(async () => {
          throw new Error('draft check must not run')
        })}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /编\s*辑/ }))
    fireEvent.click(within(rowGroup(0)).getByRole('button', { name: '检查模型' }))
    await waitFor(() => expect(checkModel).toHaveBeenCalledWith('openrouter', 'deepseek-chat'))
    expect(await screen.findByText('可用')).toBeTruthy()
    expect(screen.getByText(/API Key 与模型名都正确/)).toBeTruthy()
  })

  it('checks the draft when the endpoint or key was edited and reports the category', async () => {
    const checkDraftModel = vi.fn(async () => ({
      model: 'm1',
      ok: false,
      category: 'auth' as const,
      status: 401,
    }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        create={vi.fn(async () => ({}))}
        probeDraft={vi.fn(async () => ({ models: [] }))}
        checkDraftModel={checkDraftModel}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(screen.getByLabelText('API Key'), { target: { value: 'sk-bad' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'm1' } })
    fireEvent.click(within(rowGroup(0)).getByRole('button', { name: '检查模型' }))
    await waitFor(() =>
      expect(checkDraftModel).toHaveBeenCalledWith({
        base_url: 'https://p1.test',
        api_key: 'sk-bad',
        model: 'm1',
      }),
    )
    expect(await screen.findByText('Key 无效')).toBeTruthy()

    // 改模型 id 即让结论失效：结论不该跟着旧名字留着。
    fireEvent.change(modelRows()[0]!, { target: { value: 'm2' } })
    expect(screen.queryByText('Key 无效')).toBeNull()
  })

  it('refuses to check a row without a model id or a usable endpoint', async () => {
    const checkDraftModel = vi.fn(async () => ({
      model: 'm1',
      ok: true,
      category: 'ok' as const,
    }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={vi.fn(async () => ({ models: [] }))}
        checkDraftModel={checkDraftModel}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    expect(
      within(rowGroup(0)).getByRole('button', { name: '检查模型' }).hasAttribute('disabled'),
    ).toBe(true)
    fireEvent.change(modelRows()[0]!, { target: { value: 'm1' } })
    fireEvent.click(within(rowGroup(0)).getByRole('button', { name: '检查模型' }))
    expect(await screen.findByText('先填 Base URL')).toBeTruthy()
    expect(checkDraftModel).not.toHaveBeenCalled()
  })

  it('reports an unreachable endpoint without pretending the key is wrong', async () => {
    const checkDraftModel = vi.fn(async () => ({
      model: 'm1',
      ok: false,
      category: 'unreachable' as const,
      status: null,
    }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadDefaults={noDefaults}
        probeDraft={vi.fn(async () => ({ models: [] }))}
        checkDraftModel={checkDraftModel}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://dead.test' } })
    fireEvent.change(modelRows()[0]!, { target: { value: 'm1' } })
    fireEvent.click(within(rowGroup(0)).getByRole('button', { name: '检查模型' }))
    expect(await screen.findByText('不可达')).toBeTruthy()
  })
})

describe('AgentsPanel', () => {
  const agents: AgentKindInfo[] = [
    { id: 'sebas', display: 'sebas', reachable: true },
    {
      id: 'opencode',
      display: 'opencode',
      display_raw: null,
      reachable: true,
      driver_raw: 'acp',
      path_raw: 'opencode',
      args: ['acp', '--flag'],
      work_dir: '/tmp/work',
      sessions_dir: null,
    },
  ]

  it('hides write controls from members and never offers builtin deletion', async () => {
    render(<AgentsPanel role="member" load={async () => ({ agents })} />)
    expect(await screen.findByText('内置 · sebas')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '新建 agent' })).toBeNull()
    expect(screen.queryByRole('button', { name: /删\s*除/ })).toBeNull()
  })

  it('creates an opencode agent with the real ACP launch payload', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <AgentsPanel
        role="admin"
        load={async () => ({ agents: [agents[0]!] })}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 agent' }))
    fireEvent.change(screen.getByLabelText('agent id'), { target: { value: 'mine' } })
    fireEvent.change(screen.getByLabelText('agent 显示名'), { target: { value: 'Mine' } })
    fireEvent.change(screen.getByLabelText('启动参数'), { target: { value: '--verbose' } })
    fireEvent.change(screen.getByLabelText('工作目录'), { target: { value: '/tmp/w' } })
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith('mine', {
        driver: 'acp',
        path: 'opencode',
        args: ['acp', '--verbose'],
        display: 'Mine',
        work_dir: '/tmp/w',
      }),
    )
  })

  it('edits an existing agent and preserves its launch shape', async () => {
    const update = vi.fn(async () => ({}))
    render(
      <AgentsPanel role="admin" load={async () => ({ agents })} update={update} />,
    )
    await screen.findByText('opencode')
    fireEvent.click(screen.getByRole('button', { name: /编\s*辑/ }))
    expect((screen.getByLabelText('agent id') as HTMLInputElement).disabled).toBe(true)
    fireEvent.change(screen.getByLabelText('agent 显示名'), { target: { value: 'Renamed' } })
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('opencode', {
        display: 'Renamed',
        args: ['acp', '--flag'],
        work_dir: '/tmp/work',
      }),
    )
  })

  it('opens a custom ACP agent with its stored argv and writes argv[0] back', async () => {
    const update = vi.fn(async () => ({}))
    const custom: AgentKindInfo = {
      id: 'mine',
      display: 'mine',
      display_raw: null,
      reachable: true,
      driver_raw: 'acp',
      path_raw: '/opt/bin/myagent',
      args: ['acp', '--flag'],
      work_dir: null,
      sessions_dir: null,
    }
    render(
      <AgentsPanel
        role="admin"
        load={async () => ({ agents: [agents[0]!, custom] })}
        update={update}
      />,
    )
    await screen.findByText('mine')
    fireEvent.click(screen.getByRole('button', { name: /编\s*辑/ }))
    // 命令框以存量 path + 参数预填（不是硬编码 opencode）；参数区为空，
    // 否则同一份参数会被写两遍。
    const command = screen.getByLabelText('ACP 命令') as HTMLInputElement
    expect(command.value).toBe('/opt/bin/myagent acp --flag')
    expect((screen.getByLabelText('启动参数') as HTMLInputElement).value).toBe('')
    fireEvent.change(command, { target: { value: '/opt/bin/other acp' } })
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('mine', {
        driver: 'acp',
        path: '/opt/bin/other',
        args: ['acp'],
        display: null,
        work_dir: null,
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

describe('UsersPanel (rbac root-only)', () => {
  const users: UserRecord[] = [
    {
      id: 1,
      username: 'root-op',
      role: 'root',
      enabled: true,
      created_at_unix: 1_700_000_000,
      updated_at_unix: 1_700_000_100,
    },
    {
      id: 2,
      username: 'bob',
      role: 'member',
      enabled: true,
      created_at_unix: 1_700_000_200,
      updated_at_unix: 1_700_000_300,
    },
  ]

  function mutate() {
    return {
      create: vi.fn(async () => ({})),
      role: vi.fn(async () => ({})),
      enabled: vi.fn(async () => ({})),
      password: vi.fn(async () => ({})),
      remove: vi.fn(async () => ({})),
    }
  }

  /** 用户行的容器（`<strong>` → 左列 → 行）。 */
  function rowOf(name: string): HTMLElement {
    const strong = screen.getByText(name)
    const row = strong.closest('div')?.parentElement
    expect(row).toBeTruthy()
    return row as HTMLElement
  }

  /** antd 在两个汉字之间插空格（`停 用`），按去空白文本取按钮。 */
  function buttonIn(row: HTMLElement, text: string): HTMLButtonElement {
    const hit = within(row)
      .getAllByRole('button')
      .find((button) => button.textContent?.replace(/\s+/g, '') === text)
    expect(hit, `row button ${text}`).toBeTruthy()
    return hit as HTMLButtonElement
  }

  it('lists users and disables the dangerous controls on the current user row', async () => {
    render(<UsersPanel username="root-op" load={async () => ({ users })} mutate={mutate()} />)
    expect(await screen.findByText('root-op')).toBeTruthy()
    expect(screen.getByText('bob')).toBeTruthy()

    // Self row: role select, enable/disable and delete are disabled (the
    // server answers 400 for self-demote / self-disable / self-delete).
    const selfRole = screen.getByLabelText('root-op 的角色') as HTMLInputElement
    expect(selfRole.disabled).toBe(true)
    const selfRow = rowOf('root-op')
    expect(buttonIn(selfRow, '删除').disabled).toBe(true)
    expect(buttonIn(selfRow, '停用').disabled).toBe(true)
    // Resetting one's own password stays available (not a self-lock).
    expect(buttonIn(selfRow, '重置密码').disabled).toBe(false)

    // Other rows stay fully operable.
    const otherRole = screen.getByLabelText('bob 的角色') as HTMLInputElement
    expect(otherRole.disabled).toBe(false)
    expect(buttonIn(rowOf('bob'), '删除').disabled).toBe(false)
  })

  it('creates a user with the {username, password, role} payload and gates short passwords', async () => {
    const m = mutate()
    render(<UsersPanel username="root-op" load={async () => ({ users })} mutate={m} />)
    await screen.findByText('bob')

    fireEvent.click(screen.getByRole('button', { name: '新建用户' }))
    fireEvent.change(screen.getByLabelText('新用户名'), { target: { value: ' carol ' } })
    fireEvent.change(screen.getByLabelText('新用户密码'), { target: { value: 'short' } })
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    // Client-side gate: no request leaves, the dialog stays open.
    expect(m.create).not.toHaveBeenCalled()
    expect(screen.getAllByText('密码至少需要 8 个字符').length).toBeGreaterThan(0)

    fireEvent.change(screen.getByLabelText('新用户密码'), { target: { value: 'longenough' } })
    fireEvent.click(screen.getByRole('button', { name: /创\s*建/ }))
    await waitFor(() => expect(m.create).toHaveBeenCalledWith('carol', 'longenough', 'member'))
  })

  it('drives role / enabled / delete / password mutations with the user id', async () => {
    const m = mutate()
    render(<UsersPanel username="root-op" load={async () => ({ users })} mutate={m} />)
    await screen.findByText('bob')

    const bobRow = rowOf('bob')
    fireEvent.click(buttonIn(bobRow, '停用'))
    await waitFor(() => expect(m.enabled).toHaveBeenCalledWith(2, false))

    fireEvent.click(buttonIn(bobRow, '删除'))
    const confirm = within(await screen.findByRole('dialog')).getByRole('button', {
      name: /删\s*除/,
    })
    fireEvent.click(confirm)
    await waitFor(() => expect(m.remove).toHaveBeenCalledWith(2))

    fireEvent.click(buttonIn(bobRow, '重置密码'))
    fireEvent.change(screen.getByLabelText('新密码'), { target: { value: 'brandnew1' } })
    fireEvent.click(screen.getByRole('button', { name: /保\s*存/ }))
    await waitFor(() => expect(m.password).toHaveBeenCalledWith(2, 'brandnew1'))
  })

  it('renders the Users section in the settings rail for a root in rbac mode', async () => {
    // 先清掉上一条用例写下的「上次分区」，避免挂载会真发请求的面板。
    localStorage.removeItem('lastSettingsSection')
    render(<SettingsPage role="root" username="root-op" authMode="rbac" />)
    const region = screen.getByRole('region', { name: '设置' })
    const nav = within(region).getByRole('complementary', { name: '设置分区' })
    expect(within(nav).getAllByRole('button').map((button) => button.textContent)).toContain('用户')
  })

  it('never mounts the users panel for an identity that cannot see the section', async () => {
    // A remembered `users` section must not fire GET /api/users when the
    // section is not offered (auth off / token / non-root).
    localStorage.setItem('lastSettingsSection', 'users')
    const usersList = vi.spyOn(api, 'usersList').mockResolvedValue({ users: [] })

    render(<SettingsPage role={null} username={null} />)
    await waitFor(() =>
      expect(screen.getByRole('region', { name: '设置' })).toBeTruthy(),
    )
    expect(usersList).not.toHaveBeenCalled()
    expect(screen.queryByText('仅 root 可见；服务端 403 仍是最终防线。')).toBeNull()

    usersList.mockRestore()
    localStorage.removeItem('lastSettingsSection')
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
