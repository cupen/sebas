import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  api,
  ApiError,
  type About,
  type AgentKindInfo,
  type ProviderAdmin,
  type ProviderPayload,
  type ProviderPreset,
  type UserRecord,
} from '../../api/client.js'
import {
  AboutPanel,
  AgentsPanel,
  EnvPanel,
  kernelAvailability,
  ModelsPanel,
  replaceDraftModels,
  SettingsPage,
  UsersPanel,
  visibleSections,
} from './SettingsPage.js'
import styles from './settings.module.css'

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
      base_url_anthropic: 'https://example.test',
      base_url_openai_chat: null,
      base_url_openai_responses: null,
      api_key_env: 'OPENROUTER_KEY',
      api_key_configured: true,
      models: [{ id: 'deepseek-chat', tags: [] }],
    },
  ]

  const presets: ProviderPreset[] = [
    {
      name: 'glm',
      base_url_anthropic: 'https://open.bigmodel.cn/api/anthropic',
      base_url_openai_chat: null,
      base_url_openai_responses: null,
      api_key_env: 'GLM_KEY',
      models: [
        { id: 'glm-4', tags: [] },
        { id: 'glm-4v', tags: ['vision'] },
      ],
    },
  ]

  const noDefaults = async () => ({ default_provider: null, default_model: null })

  /** 回车提交底部添加输入（逗号/换行批量）。 */
  function addModels(text: string): void {
    const box = screen.getByLabelText('添加模型')
    fireEvent.change(box, { target: { value: text } })
    fireEvent.keyDown(box, { key: 'Enter' })
  }

  /** antd 下拉项：同名文本在表单里另有出处（条目行、已选标签），按选项容器取。 */
  function dropdownOption(text: string): HTMLElement {
    const hit = screen
      .getAllByText(text)
      .find((node) => node.closest('.ant-select-item-option') !== null)
    expect(hit, `dropdown option ${text}`).toBeTruthy()
    return hit as HTMLElement
  }

  /** Modal 主按钮（antd 在两个汉字之间插空格）。 */
  const createButton = /^\s*创\s*建\s*$/
  const saveButton = /^\s*保\s*存\s*$/

  it('shows the catalog but no delete control for members', async () => {
    render(
      <ModelsPanel
        role="member"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={noDefaults}
      />,
    )
    expect(await screen.findByText('openrouter')).toBeTruthy()
    expect(screen.getByText('deepseek-chat')).toBeTruthy()
    expect(screen.queryByRole('button', { name: '删除' })).toBeNull()
    expect(screen.queryByRole('button', { name: '新建 provider' })).toBeNull()
  })

  it('creates a custom provider from one base URL and dynamic model entries', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    // 字段集：名称 / API Key / 一个 Base URL / 模型条目 / 默认模型；OpenAI 两槽
    // 与 protocol 不是用户输入，高级区默认折叠。
    expect(screen.getByLabelText('provider 名称')).toBeTruthy()
    expect(screen.getByLabelText('API Key')).toBeTruthy()
    expect(screen.getAllByLabelText('Base URL')).toHaveLength(1)
    expect(screen.getByLabelText('添加模型')).toBeTruthy()
    expect(screen.getByLabelText('默认模型')).toBeTruthy()
    expect(screen.queryByLabelText('OpenAI base URL')).toBeNull()
    expect(screen.queryByLabelText('OpenAI Responses base URL')).toBeNull()
    expect(screen.queryByLabelText('协议')).toBeNull()
    expect(screen.queryByLabelText('密钥环境变量')).toBeNull()

    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    addModels('m1')
    addModels('m2, m3')
    fireEvent.click(screen.getByRole('button', { name: createButton }))
    // 顺序即请求顺序；未编辑的键（api_key / api_key_env / default_model）不发。
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        base_url_anthropic: 'https://p1.test',
        models: [
          { id: 'm1', tags: [] },
          { id: 'm2', tags: [] },
          { id: 'm3', tags: [] },
        ],
      }),
    )
  })

  it('offers only name, key and default model for a preset and sends no URL or models', async () => {
    const create = vi.fn(async (_payload: ProviderPayload) => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.mouseDown(screen.getByRole('combobox', { name: '内置 preset' }))
    fireEvent.click(dropdownOption('glm'))
    // 名称默认 = preset 名；Base URL 与模型目录不渲染（preset 行从代码表解析）。
    expect((screen.getByLabelText('provider 名称') as HTMLInputElement).value).toBe('glm')
    expect(screen.queryByLabelText('Base URL')).toBeNull()
    expect(screen.queryByLabelText('添加模型')).toBeNull()
    expect(screen.queryByLabelText('密钥环境变量')).toBeNull()
    expect(screen.getByLabelText('API Key')).toBeTruthy()
    expect(screen.getByLabelText('默认模型')).toBeTruthy()

    fireEvent.change(screen.getByLabelText('API Key'), { target: { value: 'sk-glm' } })
    fireEvent.change(screen.getByLabelText('默认模型'), { target: { value: 'glm-4v' } })
    fireEvent.click(screen.getByRole('button', { name: createButton }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'glm',
        preset: 'glm',
        api_key: 'sk-glm',
        default_model: 'glm-4v',
      }),
    )
    const payload = create.mock.calls[0]![0]
    expect(payload).not.toHaveProperty('base_url_anthropic')
    expect(payload).not.toHaveProperty('models')
  })

  it('offers the draft model entries as default-model options plus a free-text value', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    addModels('m1')
    addModels('m2')
    fireEvent.mouseDown(screen.getByLabelText('默认模型'))
    expect(dropdownOption('m1')).toBeTruthy()
    expect(dropdownOption('m2')).toBeTruthy()
    // 自定义值原样提交。
    fireEvent.change(screen.getByLabelText('默认模型'), { target: { value: 'zzz' } })
    fireEvent.click(screen.getByRole('button', { name: createButton }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        models: [
          { id: 'm1', tags: [] },
          { id: 'm2', tags: [] },
        ],
        default_model: 'zzz',
      }),
    )
  })

  it('sends no default model when it is left empty and says the first entry is used', async () => {
    const create = vi.fn(async (_payload: ProviderPayload) => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    expect(screen.getByText('留空 = 使用模型列表的第一条。')).toBeTruthy()
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    addModels('m1')
    fireEvent.click(screen.getByRole('button', { name: createButton }))
    await waitFor(() => expect(create).toHaveBeenCalledTimes(1))
    expect(create.mock.calls[0]![0]).not.toHaveProperty('default_model')
  })

  it('edits an existing provider sending only the edited fields', async () => {
    const update = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /编\s*辑/ }))
    // 密钥不回显；空提交不带 api_key；高级区折叠不带 api_key_env。
    expect((screen.getByLabelText('API Key') as HTMLInputElement).value).toBe('')
    fireEvent.change(screen.getByLabelText('默认模型'), { target: { value: 'm2' } })
    fireEvent.click(screen.getByRole('button', { name: saveButton }))
    await waitFor(() => expect(update).toHaveBeenCalledWith('openrouter', { default_model: 'm2' }))
  })

  it('clears a stored key only when explicitly asked', async () => {
    const update = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /编\s*辑/ }))
    fireEvent.click(screen.getByRole('button', { name: '清除已保存的 key' }))
    fireEvent.click(screen.getByRole('button', { name: saveButton }))
    await waitFor(() => expect(update).toHaveBeenCalledWith('openrouter', { api_key: null }))
  })

  it('submits api_key_env only once the advanced disclosure is opened', async () => {
    const update = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: /编\s*辑/ }))
    expect(screen.queryByLabelText('密钥环境变量')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /高\s*级/ }))
    const env = screen.getByLabelText('密钥环境变量') as HTMLInputElement
    expect(env.value).toBe('OPENROUTER_KEY')
    fireEvent.change(env, { target: { value: 'OTHER_KEY' } })
    fireEvent.click(screen.getByRole('button', { name: saveButton }))
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('openrouter', { api_key_env: 'OTHER_KEY' }),
    )
  })

  it('adds, tags and removes model entries and reports duplicates and blanks inline', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets: [] })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    addModels('m1')
    addModels('m2')
    addModels('m1')
    expect(screen.getByText('模型 id 重复：m1')).toBeTruthy()
    addModels('   ')
    expect(screen.getByText('请输入模型 id')).toBeTruthy()
    fireEvent.click(screen.getByRole('switch', { name: 'm1 vision' }))
    fireEvent.click(screen.getByRole('button', { name: '删除模型 m2' }))
    fireEvent.click(screen.getByRole('button', { name: createButton }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        models: [{ id: 'm1', tags: ['vision'] }],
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
        loadDefaults={noDefaults}
      />,
    )
    expect(await screen.findByText('seed')).toBeTruthy()
    expect(screen.getByText('config.toml · 只读')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /编\s*辑/ })).toBeNull()
  })
})

describe('replaceDraftModels', () => {
  it('dedupes fetched ids and keeps the manual tags of surviving entries', () => {
    const next = replaceDraftModels(
      [
        { id: 'm1', tags: ['vision'] },
        { id: 'gone', tags: ['audio'] },
      ],
      ['m2', 'm1', 'm2', ' m1 ', ''],
    )
    expect(next).toEqual([
      { id: 'm2', tags: [] },
      { id: 'm1', tags: ['vision'] },
    ])
  })
})

describe('kernelAvailability（7.1 一处纯函数，表单与列表共用）', () => {
  const presets: ProviderPreset[] = [
    {
      name: 'glm',
      base_url_anthropic: 'https://open.bigmodel.cn/api/anthropic',
      base_url_openai_chat: null,
      base_url_openai_responses: null,
      api_key_env: 'GLM_KEY',
      models: [],
    },
    {
      name: 'openai',
      base_url_anthropic: null,
      base_url_openai_chat: 'https://api.openai.com/v1',
      base_url_openai_responses: null,
      api_key_env: 'OPENAI_KEY',
      models: [],
    },
  ]

  it('names a missing endpoint', () => {
    const result = kernelAvailability(
      { preset: null, baseUrlAnthropic: '', credential: true, protocol: null },
      presets,
    )
    expect(result.ok).toBe(false)
    expect(result.gaps).toEqual(['endpoint'])
    expect(result.text).toContain('缺少 Anthropic 端点')
  })

  it('names a missing credential', () => {
    const result = kernelAvailability(
      { preset: null, baseUrlAnthropic: 'https://x.test', credential: false, protocol: null },
      presets,
    )
    expect(result.ok).toBe(false)
    expect(result.gaps).toEqual(['credential'])
    expect(result.text).toContain('缺少凭据')
  })

  it('reports an openai-pinned protocol as unusable', () => {
    const result = kernelAvailability(
      { preset: null, baseUrlAnthropic: 'https://x.test', credential: true, protocol: 'openai' },
      presets,
    )
    expect(result.ok).toBe(false)
    expect(result.gaps).toEqual(['protocol'])
    expect(result.text).toContain('openai')
  })

  it('counts a fake provider as available without endpoint or credential', () => {
    const result = kernelAvailability(
      { preset: null, baseUrlAnthropic: '', credential: false, protocol: 'fake' },
      presets,
    )
    expect(result).toEqual({ ok: true, gaps: [], text: '' })
  })

  it('falls back to the preset code table for the endpoint', () => {
    expect(
      kernelAvailability({ preset: 'glm', baseUrlAnthropic: null, credential: true }, presets).ok,
    ).toBe(true)
    // preset 代码表没有 Anthropic 槽 → 仍然缺端点。
    const noSlot = kernelAvailability(
      { preset: 'openai', baseUrlAnthropic: null, credential: true },
      presets,
    )
    expect(noSlot.gaps).toEqual(['endpoint'])
  })
})

describe('ModelsPanel — 内核徽标 / 抓取 / fake 门 / 校验（revamp-provider-editor 棒 3）', () => {
  const presets: ProviderPreset[] = [
    {
      name: 'glm',
      base_url_anthropic: 'https://open.bigmodel.cn/api/anthropic',
      base_url_openai_chat: null,
      base_url_openai_responses: null,
      api_key_env: 'GLM_KEY',
      models: [
        { id: 'glm-4', tags: [] },
        { id: 'glm-4v', tags: ['vision'] },
      ],
    },
  ]

  const noDefaults = async () => ({ default_provider: null, default_model: null })

  /** 草稿探测载荷（与 `api.probeDraft` 同形；绝不携带 `api_key_env`）。 */
  type DraftProbe = { base_url: string; api_key?: string; protocol?: string }

  function addModels(text: string): void {
    const box = screen.getByLabelText('添加模型')
    fireEvent.change(box, { target: { value: text } })
    fireEvent.keyDown(box, { key: 'Enter' })
  }

  /** antd 下拉项：同名文本在表单里另有出处，按选项容器取。 */
  function dropdownOption(text: string): HTMLElement {
    const hit = screen
      .getAllByText(text)
      .find((node) => node.closest('.ant-select-item-option') !== null)
    expect(hit, `dropdown option ${text}`).toBeTruthy()
    return hit as HTMLElement
  }

  const createButton = /^\s*创\s*建\s*$/
  const saveButton = /^\s*保\s*存\s*$/
  const fetchButton = '从 URL 抓取模型'
  const fakeSwitch = '测试用：进程内 fake provider'

  function row(name: string): HTMLElement {
    return screen.getByText(name).closest('div')?.parentElement as HTMLElement
  }

  it('reports kernel availability on the row and in the editor without blocking the save', async () => {
    const update = vi.fn(async () => ({}))
    const providers: ProviderAdmin[] = [
      {
        name: 'urlless',
        base_url_anthropic: null,
        base_url_openai_chat: null,
        base_url_openai_responses: null,
        api_key_env: null,
        api_key_configured: false,
        models: [{ id: 'm1', tags: [] }],
      },
    ]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    // 列表行：徽标 + 写明缺失项（端点与凭据都缺）。
    const line = await screen.findByText('urlless')
    const listRow = line.closest('div')?.parentElement as HTMLElement
    expect(within(listRow).getByText('内核不可解析')).toBeTruthy()
    expect(within(listRow).getByText(/缺少 Anthropic 端点/)).toBeTruthy()
    expect(within(listRow).getByText(/缺少凭据/)).toBeTruthy()

    fireEvent.click(within(listRow).getByRole('button', { name: /编\s*辑/ }))
    const editor = screen.getByRole('dialog')
    expect(within(editor).getByText('内核不可解析')).toBeTruthy()
    expect(within(editor).getByText(/仍可保存/)).toBeTruthy()

    // 报告不阻塞保存。
    fireEvent.click(within(editor).getByRole('button', { name: saveButton }))
    await waitFor(() => expect(update).toHaveBeenCalledWith('urlless', {}))
  })

  it('shows an available badge when endpoint and credential are both present', async () => {
    const providers: ProviderAdmin[] = [
      {
        name: 'ok-provider',
        base_url_anthropic: 'https://ok.test',
        base_url_openai_chat: null,
        base_url_openai_responses: null,
        api_key_env: null,
        api_key_configured: true,
        models: [],
      },
    ]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
      />,
    )
    const listRow = (await screen.findByText('ok-provider')).closest('div')
      ?.parentElement as HTMLElement
    expect(within(listRow).getByText('内核可用')).toBeTruthy()
  })

  it('fetches from the draft base URL while creating and replaces the draft wholesale', async () => {
    const create = vi.fn(async () => ({}))
    const probeDraft = vi.fn(async () => ({ models: ['m2', 'm1', 'm2'] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        create={create}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    addModels('m1')
    fireEvent.click(screen.getByRole('switch', { name: 'm1 vision' }))

    fireEvent.click(screen.getByRole('button', { name: fetchButton }))
    await waitFor(() =>
      expect(probeDraft).toHaveBeenCalledWith({ base_url: 'https://p1.test' }),
    )
    // 草稿被整体替换：m1 幸存（保留 vision），m2 新增，顺序即抓取顺序。
    await waitFor(() => expect(screen.getByRole('button', { name: '删除模型 m2' })).toBeTruthy())

    // 保存才落库。
    fireEvent.click(screen.getByRole('button', { name: createButton }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        base_url_anthropic: 'https://p1.test',
        models: [
          { id: 'm2', tags: [] },
          { id: 'm1', tags: ['vision'] },
        ],
      }),
    )
  })

  it('renders no fetch entry without a usable base URL', async () => {
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        probeDraft={vi.fn(async () => ({ models: [] }))}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    expect(screen.queryByRole('button', { name: fetchButton })).toBeNull()
  })

  it('leaves the draft untouched and reports the sanitized reason when the fetch fails', async () => {
    const probeDraft = vi.fn(async () => {
      throw new ApiError(502, 'fetch_models: 上游抓取失败: HTTP 404')
    })
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    addModels('m1')
    fireEvent.click(screen.getByRole('button', { name: fetchButton }))

    const editor = screen.getByRole('dialog')
    await waitFor(() =>
      expect(within(editor).getByRole('alert').textContent).toContain('上游抓取失败'),
    )
    // 草稿原样保留（失败绝不呈现成空列表）。
    expect(within(editor).getByRole('button', { name: '删除模型 m1' })).toBeTruthy()
  })

  it('uses the stored probe while editing and reports only the count for a preset row', async () => {
    const update = vi.fn(async (_name: string, _payload: ProviderPayload) => ({}))
    const fetchModels = vi.fn(async () => ({ models: ['up-1', 'up-2'] }))
    const providers: ProviderAdmin[] = [
      {
        name: 'glm',
        preset: 'glm',
        base_url_anthropic: 'https://open.bigmodel.cn/api/anthropic',
        base_url_openai_chat: null,
        base_url_openai_responses: null,
        api_key_env: 'GLM_KEY',
        api_key_configured: true,
        models: [{ id: 'glm-4', tags: [] }],
      },
    ]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        update={update}
        fetchModels={fetchModels}
      />,
    )
    await screen.findByText('glm')
    fireEvent.click(within(row('glm')).getByRole('button', { name: /编\s*辑/ }))

    const editor = screen.getByRole('dialog')
    // preset 行没有可编辑的模型列表，但抓取入口仍在（连通性检查）。
    expect(within(editor).queryByLabelText('添加模型')).toBeNull()
    fireEvent.click(within(editor).getByRole('button', { name: fetchButton }))
    await waitFor(() => expect(fetchModels).toHaveBeenCalledWith('glm'))
    await waitFor(() =>
      expect(within(editor).getByText(/上游返回 2 个模型/)).toBeTruthy(),
    )
    // 没有任何列表被改动：保存载荷不含 models。
    fireEvent.click(within(editor).getByRole('button', { name: saveButton }))
    await waitFor(() => expect(update).toHaveBeenCalledWith('glm', {}))
    expect(update.mock.calls[0]![1]).not.toHaveProperty('models')
  })

  it('sends no api_key_env on a custom create-mode draft fetch, only base_url and the typed key', async () => {
    const probeDraft = vi.fn(async (_draft: DraftProbe) => ({ models: ['m1'] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.change(screen.getByLabelText('API Key'), { target: { value: 'sk-typed' } })
    // 高级区填了 env 名也不会进草稿探测载荷——按名字读进程环境等于把凭据送到
    // 客户端指定的 URL；界面如实说明这一点。
    fireEvent.click(screen.getByRole('button', { name: /高\s*级/ }))
    fireEvent.change(screen.getByLabelText('密钥环境变量'), { target: { value: 'SECRET_ENV' } })
    expect(screen.getByText(/草稿抓取只用上面填的 API Key/)).toBeTruthy()

    fireEvent.click(screen.getByRole('button', { name: fetchButton }))
    await waitFor(() =>
      expect(probeDraft).toHaveBeenCalledWith({ base_url: 'https://p1.test', api_key: 'sk-typed' }),
    )
    expect(probeDraft.mock.calls[0]![0]).not.toHaveProperty('api_key_env')
  })

  it('sends no api_key_env on a preset-derived create-mode draft fetch', async () => {
    const probeDraft = vi.fn(async (_draft: DraftProbe) => ({ models: ['glm-4'] }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.mouseDown(screen.getByRole('combobox', { name: '内置 preset' }))
    fireEvent.click(dropdownOption('glm'))
    // preset 代码表的 env 名同样不进载荷（该 preset 的 api_key_env = GLM_KEY）。
    fireEvent.click(screen.getByRole('button', { name: fetchButton }))
    await waitFor(() =>
      expect(probeDraft).toHaveBeenCalledWith({
        base_url: 'https://open.bigmodel.cn/api/anthropic',
      }),
    )
    expect(probeDraft.mock.calls[0]![0]).not.toHaveProperty('api_key_env')
  })

  it('renders no fake control when the workbench does not report the entry as enabled', async () => {
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    expect(screen.queryByLabelText('测试用：进程内 fake provider')).toBeNull()
  })

  it('stores only protocol = "fake" when the gated control is enabled', async () => {
    const create = vi.fn(async (_payload: ProviderPayload) => ({}))
    const probeDraft = vi.fn(async () => ({
      models: ['test', 'test/text', 'test/long'],
    }))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets, fake_entry_enabled: true })}
        loadDefaults={noDefaults}
        create={create}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'fakey' } })
    fireEvent.click(screen.getByRole('switch', { name: '测试用：进程内 fake provider' }))

    // 开启后 URL / 凭据 / 模型条目 / 默认模型都不渲染。
    expect(screen.queryByLabelText('Base URL')).toBeNull()
    expect(screen.queryByLabelText('API Key')).toBeNull()
    expect(screen.queryByLabelText('添加模型')).toBeNull()
    expect(screen.queryByLabelText('默认模型')).toBeNull()
    expect(screen.getByText('内核可用')).toBeTruthy()

    // 抓取按钮回场景清单（零网络：走草稿探测的 fake 分支）。
    fireEvent.click(screen.getByRole('button', { name: fetchButton }))
    await waitFor(() =>
      expect(probeDraft).toHaveBeenCalledWith({ base_url: '', protocol: 'fake' }),
    )
    await waitFor(() => expect(screen.getByText(/场景模型清单（3 个）/)).toBeTruthy())

    fireEvent.click(screen.getByRole('button', { name: createButton }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({ name: 'fakey', protocol: 'fake' }),
    )
    const payload = create.mock.calls[0]![0]
    expect(payload).not.toHaveProperty('base_url_anthropic')
    expect(payload).not.toHaveProperty('api_key')
    expect(payload).not.toHaveProperty('models')
  })

  it('clears every stored endpoint and credential when the fake switch is turned on while editing', async () => {
    const update = vi.fn(async (_name: string, _payload: ProviderPayload) => ({}))
    const providers: ProviderAdmin[] = [
      {
        name: 'legacy',
        base_url_anthropic: 'https://legacy.test',
        base_url_openai_chat: 'https://legacy.test/v1',
        base_url_openai_responses: 'https://legacy.test/v1/responses',
        api_key_env: 'LEGACY_KEY',
        api_key_configured: true,
        models: [{ id: 'm1', tags: [] }],
      },
    ]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets, fake_entry_enabled: true })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    await screen.findByText('legacy')
    fireEvent.click(within(row('legacy')).getByRole('button', { name: /编\s*辑/ }))
    const editor = screen.getByRole('dialog')
    fireEvent.click(within(editor).getByRole('switch', { name: fakeSwitch }))
    fireEvent.click(within(editor).getByRole('button', { name: saveButton }))

    // PUT 是 merge：存量键必须逐个显式清空，漏一个就留在 fake 行上。
    await waitFor(() =>
      expect(update).toHaveBeenCalledWith('legacy', {
        protocol: 'fake',
        base_url_anthropic: '',
        base_url_openai_chat: '',
        base_url_openai_responses: '',
        api_key: null,
        api_key_env: '',
      }),
    )
    expect(update.mock.calls[0]![1]).not.toHaveProperty('preset')
  })

  it('clears a stored preset when the fake switch is turned on while editing a preset row', async () => {
    const update = vi.fn(async (_name: string, _payload: ProviderPayload) => ({}))
    const providers: ProviderAdmin[] = [
      {
        name: 'glm',
        preset: 'glm',
        base_url_anthropic: null,
        base_url_openai_chat: null,
        base_url_openai_responses: null,
        api_key_env: null,
        api_key_configured: false,
        models: [],
      },
    ]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets, fake_entry_enabled: true })}
        loadDefaults={noDefaults}
        update={update}
      />,
    )
    await screen.findByText('glm')
    fireEvent.click(within(row('glm')).getByRole('button', { name: /编\s*辑/ }))
    const editor = screen.getByRole('dialog')
    fireEvent.click(within(editor).getByRole('switch', { name: fakeSwitch }))
    fireEvent.click(within(editor).getByRole('button', { name: saveButton }))

    await waitFor(() => expect(update).toHaveBeenCalledTimes(1))
    const payload = update.mock.calls[0]![1]
    expect(payload.protocol).toBe('fake')
    // preset 会把代码表端点与 env 名带回行上——fake 行必须显式清掉。
    expect(payload.preset).toBe('')
  })

  it('counts a create-from-preset draft as credentialed when the preset reports api_key_env_set', async () => {
    const envPresets: ProviderPreset[] = [{ ...presets[0]!, api_key_env_set: true }]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets: envPresets })}
        loadDefaults={noDefaults}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.mouseDown(screen.getByRole('combobox', { name: '内置 preset' }))
    fireEvent.click(dropdownOption('glm'))

    // 没有明文 key，但内核会解析该 preset 的 env：徽标不点名凭据，也没有警告。
    const editor = screen.getByRole('dialog')
    expect(within(editor).getByText('内核可用')).toBeTruthy()
    expect(within(editor).queryByText(/缺少凭据/)).toBeNull()
  })

  it('names the credential gap for a preset draft when api_key_env_set is false or absent', async () => {
    const variants: ProviderPreset[][] = [[{ ...presets[0]!, api_key_env_set: false }], presets]
    for (const variant of variants) {
      render(
        <ModelsPanel
          role="admin"
          load={async () => ({ providers: [] })}
          loadPresets={async () => ({ presets: variant })}
          loadDefaults={noDefaults}
        />,
      )
      fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
      fireEvent.mouseDown(screen.getByRole('combobox', { name: '内置 preset' }))
      fireEvent.click(dropdownOption('glm'))

      const editor = screen.getByRole('dialog')
      expect(within(editor).getByText('内核不可解析')).toBeTruthy()
      expect(within(editor).getByText(/缺少凭据（没有已保存的 key/)).toBeTruthy()
      expect(within(editor).getByText(/缺少凭据：没有 API Key/)).toBeTruthy()
      cleanup()
    }
  })

  it('warns without blocking: an empty URL and no credential still save', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('默认模型'), { target: { value: 'ghost' } })
    const editor = screen.getByRole('dialog')
    expect(within(editor).getByText(/未填写 Base URL/)).toBeTruthy()
    expect(within(editor).getByText(/缺少凭据：没有 API Key/)).toBeTruthy()
    expect(within(editor).getByText(/默认模型 ghost 不在模型列表里/)).toBeTruthy()

    fireEvent.click(within(editor).getByRole('button', { name: createButton }))
    await waitFor(() => expect(create).toHaveBeenCalledTimes(1))
    // 保存后面板如实带上警告（编辑器已关闭）。
    await waitFor(() => expect(screen.getByText(/警告：/)).toBeTruthy())
  })

  it('warns on a malformed URL and on duplicate model ids without blocking', async () => {
    const create = vi.fn(async () => ({}))
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('provider 名称'), { target: { value: 'p1' } })
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'ftp://p1.test' } })
    expect(screen.getByText(/Base URL 不是 http\(s\) 地址/)).toBeTruthy()

    // 重复 id 由添加输入就地拦下（整批不落草稿）；这里再验证保存仍可发生。
    addModels('m1')
    addModels('m1')
    expect(screen.getByText('模型 id 重复：m1')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: createButton }))
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith({
        name: 'p1',
        base_url_anthropic: 'ftp://p1.test',
        models: [{ id: 'm1', tags: [] }],
      }),
    )
  })

  it('rejects a missing name and a duplicate name without any request', async () => {
    const create = vi.fn(async () => ({}))
    const providers: ProviderAdmin[] = [
      {
        name: 'taken',
        base_url_anthropic: 'https://taken.test',
        base_url_openai_chat: null,
        base_url_openai_responses: null,
        api_key_env: null,
        api_key_configured: true,
        models: [],
      },
    ]
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        create={create}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    const editor = screen.getByRole('dialog')
    fireEvent.click(within(editor).getByRole('button', { name: createButton }))
    expect(within(editor).getByRole('alert').textContent).toContain('provider 名称必填')

    fireEvent.change(within(editor).getByLabelText('provider 名称'), {
      target: { value: 'taken' },
    })
    fireEvent.click(within(editor).getByRole('button', { name: createButton }))
    expect(within(editor).getByRole('alert').textContent).toContain('provider 名称已存在：taken')
    expect(create).not.toHaveBeenCalled()
  })

  it('keeps a long probe error fully readable instead of clipping it to one line', async () => {
    const longCause =
      'fetch_models: provider p1 上游抓取失败: dial tcp 127.0.0.1:1: connect: connection refused ' +
      'while negotiating anthropic /v1/models handshake (retry budget exhausted after 3 attempts, ' +
      'last error: EOF before response headers, upstream alert certificate expired)'
    const probeDraft = vi.fn(async () => {
      throw new ApiError(502, longCause)
    })
    render(
      <ModelsPanel
        role="admin"
        load={async () => ({ providers: [] })}
        loadPresets={async () => ({ presets })}
        loadDefaults={noDefaults}
        probeDraft={probeDraft}
      />,
    )
    fireEvent.click(await screen.findByRole('button', { name: '新建 provider' }))
    fireEvent.change(screen.getByLabelText('Base URL'), { target: { value: 'https://p1.test' } })
    fireEvent.click(screen.getByRole('button', { name: fetchButton }))

    const editor = screen.getByRole('dialog')
    const alert = await within(editor).findByRole('alert')
    // 整段原因（含尾段）都在文本里，没有被截断成一行摘要。
    expect(alert.textContent).toContain(longCause.slice(-40))
    // 承载「任意点可断 + 正常换行」契约的类（settings.module.css .probeError）。
    expect(alert.className).toContain(styles.probeError)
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
