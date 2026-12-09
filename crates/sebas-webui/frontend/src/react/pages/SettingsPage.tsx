import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import {
  Alert,
  AutoComplete,
  Button,
  Card,
  Empty,
  Input,
  Modal,
  Select,
  Space,
  Spin,
  Switch,
  Tag,
  Typography,
} from 'antd'
import {
  api,
  errorText,
  ROLES,
  type About,
  type AgentKindInfo,
  type AgentLaunchPayload,
  type AuthMode,
  type ConfigSeededProvider,
  type EnvVarEntry,
  type ModelCapability,
  type ProviderAdmin,
  type ProviderModelEntry,
  type ProviderPayload,
  type ProviderPreset,
  type Role,
  type SkillDetail,
  type SkillEntry,
  type SkillsSyncResponse,
  type UserRecord,
} from '../../api/client.js'
import {
  canManageAgents,
  canManageProviders,
  canManageSkills,
  canManageUsers,
} from '../../views/role-visibility.js'
import { renderMarkdown } from '../../components/markdown.js'
import { stripFrontmatter } from '../../views/skill-frontmatter.js'
import {
  readLastSettingsSection,
  writeLastSettingsSection,
  type SettingsSectionId as StoredSectionId,
} from '../boundary/preferences.js'
import { useThemeMode } from '../theme/ThemeProvider.js'
import styles from './settings.module.css'

export type SettingsSectionId =
  | 'general'
  | 'appearance'
  | 'users'
  | 'models'
  | 'agents'
  | 'skills'
  | 'env'
  | 'about'

interface SectionDef {
  id: SettingsSectionId
  label: string
  /** `mode` 缺省 = `off`（auth 未配置）：Users 分区只在 rbac 模式存在。 */
  visible: (role: Role | null, mode: AuthMode) => boolean
}

export const SETTINGS_SECTIONS: readonly SectionDef[] = [
  { id: 'general', label: '通用', visible: () => true },
  { id: 'appearance', label: '外观', visible: () => true },
  // 用户管理面只在 rbac 模式注册（off / token 下 `/api/users*` 是 404）。
  {
    id: 'users',
    label: '用户',
    visible: (role, mode) => mode === 'rbac' && canManageUsers(role),
  },
  { id: 'models', label: '模型', visible: () => true },
  { id: 'agents', label: 'Agent', visible: () => true },
  { id: 'skills', label: '技能', visible: () => true },
  { id: 'env', label: '环境变量', visible: () => true },
  { id: 'about', label: '关于', visible: () => true },
]

export function visibleSections(role: Role | null, mode: AuthMode = 'off'): SectionDef[] {
  return SETTINGS_SECTIONS.filter((section) => section.visible(role, mode))
}

/** Persisted section vocabulary ↔ this panel's ids. */
const REMEMBERED_TO_SECTION: Record<string, SettingsSectionId> = {
  generic: 'general',
  appearance: 'appearance',
  users: 'users',
  models: 'models',
  agents: 'agents',
  skills: 'skills',
  'env-vars': 'env',
  about: 'about',
}

/**
 * Section remembered from the previous visit. Unknown/legacy values (e.g. the
 * pre-rename `settings`) fall back to General instead of an empty panel.
 */
function rememberedSection(): SettingsSectionId | null {
  return REMEMBERED_TO_SECTION[readLastSettingsSection()] ?? null
}

function writeRememberedSection(section: SettingsSectionId): void {
  const entry = Object.entries(REMEMBERED_TO_SECTION).find(([, id]) => id === section)
  writeLastSettingsSection((entry?.[0] ?? 'generic') as StoredSectionId)
}

export interface SettingsPageProps {
  role: Role | null
  username: string | null
  /** `/api/auth/me` 报告的模式；缺省 = `off`（无用户管理面）。 */
  authMode?: AuthMode
}

/**
 * Settings workspace: the floating window's body (sections without a dedicated
 * URL, 3.6). The window chrome (title, close, Esc) belongs to the shell Modal;
 * this component only owns the section navigation and the section content so
 * the workbench underneath keeps its session and draft.
 */
export function SettingsPage({ role, username, authMode = 'off' }: SettingsPageProps) {
  const sections = visibleSections(role, authMode)
  const remembered = rememberedSection()
  const [active, setActive] = useState<SettingsSectionId>(
    remembered ?? sections[0]?.id ?? 'general',
  )
  const [visited, setVisited] = useState<ReadonlySet<SettingsSectionId>>(
    () => new Set([remembered ?? sections[0]?.id ?? 'general']),
  )
  const initialNavFocus = useRef<HTMLButtonElement | null>(null)
  const focusPending = useRef(true)

  // A remembered section can be invisible for the current identity (a root
  // who visited Users earlier, then a member — or an auth-less deployment —
  // opens the same browser). Such a panel must not mount at all: mounting it
  // would fire `GET /api/users` (404/403) from a section that is not offered.
  const usersVisible = sections.some((section) => section.id === 'users')

  // Keyboard-first entry: the dialog itself is not a useful stop, so the
  // active section button takes focus once the window has mounted. Deferred a
  // tick because AntD focuses its own panel first.
  useEffect(() => {
    if (!focusPending.current) return
    focusPending.current = false
    const timer = window.setTimeout(() => initialNavFocus.current?.focus(), 0)
    return () => window.clearTimeout(timer)
  }, [])

  useEffect(() => {
    if (!sections.some((section) => section.id === active)) {
      setActive(sections[0]?.id ?? 'general')
    }
  }, [sections, active])

  function open(section: SettingsSectionId): void {
    setActive(section)
    setVisited((prev) => new Set(prev).add(section))
    writeRememberedSection(section)
  }

  return (
    <section className={styles.workspace} aria-label="设置">
      <aside className={styles.nav} aria-label="设置分区">
        <nav>
          {sections.map((section) => (
            <button
              key={section.id}
              ref={active === section.id ? initialNavFocus : undefined}
              type="button"
              className={styles.navItem}
              aria-current={active === section.id ? 'page' : undefined}
              onClick={() => open(section.id)}
            >
              {section.label}
            </button>
          ))}
        </nav>
        <Typography.Text type="secondary" className={styles.navFoot}>
          {username ?? '未登录'} · {role ?? '免登录'}
        </Typography.Text>
      </aside>

      <div className={styles.content}>
        {visited.has('general') ? <Panel hidden={active !== 'general'}><GeneralPanel /></Panel> : null}
        {visited.has('appearance') ? <Panel hidden={active !== 'appearance'}><AppearancePanel /></Panel> : null}
        {visited.has('users') && usersVisible ? <Panel hidden={active !== 'users'}><UsersPanel username={username} /></Panel> : null}
        {visited.has('models') ? <Panel hidden={active !== 'models'}><ModelsPanel role={role} /></Panel> : null}
        {visited.has('agents') ? <Panel hidden={active !== 'agents'}><AgentsPanel role={role} /></Panel> : null}
        {visited.has('skills') ? <Panel hidden={active !== 'skills'}><SkillsPanel role={role} /></Panel> : null}
        {visited.has('env') ? <Panel hidden={active !== 'env'}><EnvPanel /></Panel> : null}
        {visited.has('about') ? <Panel hidden={active !== 'about'}><AboutPanel /></Panel> : null}
      </div>
    </section>
  )
}

function Panel({ hidden, children }: { hidden: boolean; children: ReactNode }) {
  return (
    <div className={styles.panel} hidden={hidden}>
      {children}
    </div>
  )
}

function SectionHead({ title, hint }: { title: string; hint?: string }) {
  return (
    <header className={styles.head}>
      <Typography.Title level={4}>{title}</Typography.Title>
      {hint ? <Typography.Paragraph type="secondary">{hint}</Typography.Paragraph> : null}
    </header>
  )
}

function LoadError({ message }: { message: string }) {
  return <Alert type="error" showIcon title={`加载失败：${message}`} role="alert" />
}

// ─── General / About ────────────────────────────────────────────────────────

/** General holds preferences; there is nothing configurable on this surface yet. */
export function GeneralPanel() {
  return (
    <>
      <SectionHead title="通用" hint="通用偏好将在后续版本提供。" />
      <Typography.Paragraph type="secondary">
        暂无通用偏好。语言切换等其它偏好以后会在这里提供。
      </Typography.Paragraph>
    </>
  )
}

/** About = instance facts and build truth from `/api/about` (blueprint §4.4). */
export function AboutPanel({ load = api.about }: { load?: () => Promise<About> }) {
  const [about, setAbout] = useState<About | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    let cancelled = false
    load()
      .then((value) => {
        if (!cancelled) setAbout(value)
      })
      .catch((failure: unknown) => {
        if (!cancelled) setError(errorText(failure))
      })
    return () => {
      cancelled = true
    }
  }, [load])
  return (
    <>
      <SectionHead title="关于" hint="实例与构建信息，全部来自 /api/about 真值。" />
      {error !== null ? <LoadError message={error} /> : null}
      {about === null && error === null ? <Spin /> : null}
      {about !== null ? (
        <Card variant="borderless">
          <dl className={styles.facts}>
            <dt>版本</dt><dd>{about.version}</dd>
            <dt>运行时长</dt><dd>{about.uptime}</dd>
            <dt>构建时间</dt><dd>{about.build_time}</dd>
            <dt>Git</dt><dd>{about.git_branch} · {about.git_hash}</dd>
            <dt>默认 agent</dt><dd>{about.default_agent_kind}</dd>
            <dt>router</dt><dd>{about.router_listen ?? '未监听'}</dd>
            <dt>provider 数</dt><dd>{about.provider_count}</dd>
            <dt>Rust</dt>
            <dd>
              {about.rustc.state === 'ok'
                ? about.rustc.version ?? 'ok'
                : `${about.rustc.state}${about.rustc.cause ? `：${about.rustc.cause}` : ''}`}
              （要求 {about.rustc_required}）
            </dd>
          </dl>
        </Card>
      ) : null}
    </>
  )
}

// ─── Appearance ─────────────────────────────────────────────────────────────

function AppearancePanel() {
  const { mode, resolved, setMode } = useThemeMode()
  return (
    <>
      <SectionHead title="外观" hint="立即生效，只保存在当前浏览器。" />
      <Space wrap>
        {[
          { value: 'system', label: '跟随系统' },
          { value: 'light', label: '浅色' },
          { value: 'dark', label: '深色' },
        ].map((option) => (
          <Button
            key={option.value}
            type={mode === option.value ? 'primary' : 'default'}
            aria-pressed={mode === option.value}
            onClick={() => setMode(option.value as 'system' | 'light' | 'dark')}
          >
            {option.label}
          </Button>
        ))}
      </Space>
      <Typography.Paragraph type="secondary" className={styles.hint}>
        当前解析为{resolved === 'light' ? '浅色' : '深色'}。
      </Typography.Paragraph>
    </>
  )
}

// ─── Users ──────────────────────────────────────────────────────────────────

/** Minimum password length enforced client-side before any POST (server 400 too). */
export const MIN_PASSWORD_LENGTH = 8
export const WEAK_PASSWORD_TEXT = '密码至少需要 8 个字符'
/** Self-lock guard copy: a row acting on itself is disabled AND explains why. */
export const SELF_LOCK_TITLE = '不能对自己行执行该操作（自锁防护）'

/**
 * Users 分区（rbac 模式 + root 专用）。服务端是最终防线：越权 403、用户名
 * 占用 409、短密码 400、最后启用的 root 与自我行的改角色/停用/删除 400。
 * 自我行的危险控件在此就地禁用（自锁防护），改密不属危险操作。
 */
export function UsersPanel({
  username,
  load = api.usersList,
  mutate = {
    create: api.usersCreate,
    role: api.usersSetRole,
    enabled: api.usersSetEnabled,
    password: api.usersSetPassword,
    remove: api.usersDelete,
  },
}: {
  username: string | null
  load?: () => Promise<{ users: UserRecord[] }>
  mutate?: {
    create: (username: string, password: string, role: Role) => Promise<unknown>
    role: (id: number, role: Role) => Promise<unknown>
    enabled: (id: number, enabled: boolean) => Promise<unknown>
    password: (id: number, password: string) => Promise<unknown>
    remove: (id: number) => Promise<unknown>
  }
}) {
  const [users, setUsers] = useState<UserRecord[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [action, setAction] = useState<{ ok: boolean; text: string } | null>(null)
  const [createOpen, setCreateOpen] = useState(false)
  const [form, setForm] = useState({ username: '', password: '', role: 'member' as Role })
  const [createError, setCreateError] = useState<string | null>(null)
  const [reset, setReset] = useState<UserRecord | null>(null)
  const [password, setPassword] = useState('')
  const [remove, setRemove] = useState<UserRecord | null>(null)
  const [busy, setBusy] = useState(false)

  async function reload(): Promise<void> {
    try {
      const response = await load()
      setUsers(response.users)
      setError(null)
    } catch (failure) {
      setError(errorText(failure))
    }
  }
  useEffect(() => {
    void reload()
    // reload 依赖 load 这一注入点；`load` 的身份稳定时不会重复拉取。
  }, [load])

  async function act(text: string, run: () => Promise<unknown>): Promise<void> {
    setBusy(true)
    setAction(null)
    try {
      await run()
      setAction({ ok: true, text })
      await reload()
    } catch (failure) {
      setAction({ ok: false, text: errorText(failure) })
    } finally {
      setBusy(false)
    }
  }

  function openCreate(): void {
    setCreateError(null)
    setCreateOpen(true)
  }

  /**
   * Client-side gate: a too-short password never reaches the API. The server
   * still validates (defense in depth), but firing a request the operator can
   * only fix from a 400 wastes a round trip — and the dialog stays open.
   */
  function submitCreate(): void {
    const name = form.username.trim()
    if (form.password.length < MIN_PASSWORD_LENGTH) {
      // One message, in place: the dialog stays open and no request leaves.
      // The settings-level action slot carries it too (the dialog is portaled
      // away from the region, so the operator sees it wherever they look).
      setCreateError(WEAK_PASSWORD_TEXT)
      setAction({ ok: false, text: WEAK_PASSWORD_TEXT })
      return
    }
    setCreateError(null)
    void act('用户已创建', async () => {
      await mutate.create(name, form.password, form.role)
      setCreateOpen(false)
      setForm({ username: '', password: '', role: 'member' })
    })
  }

  return (
    <>
      <SectionHead title="用户" hint="仅 root 可见；服务端 403 仍是最终防线。" />
      <Space>
        <Button onClick={openCreate}>新建用户</Button>
      </Space>
      {error !== null ? <LoadError message={error} /> : null}
      {action !== null ? (
        <Alert type={action.ok ? 'success' : 'error'} showIcon title={action.text} />
      ) : null}
      {users === null && error === null ? <Spin /> : null}
      {users?.length === 0 ? <Empty description="还没有用户" /> : null}
      {users?.map((user) => {
        const self = username !== null && user.username === username
        return (
          <div key={user.id} className={styles.row}>
            <div>
              <strong>{user.username}</strong>{' '}
              <Tag>{user.role}</Tag>
              <span className={styles.meta}>
                {user.enabled ? '已启用' : '已禁用'} · 创建于{' '}
                {new Date(user.created_at_unix * 1000).toLocaleDateString('zh-CN')}
              </span>
            </div>
            <Space wrap>
              <Select
                size="small"
                aria-label={`${user.username} 的角色`}
                value={user.role}
                disabled={busy || self}
                title={self ? SELF_LOCK_TITLE : undefined}
                options={ROLES.map((role) => ({ value: role, label: role }))}
                onChange={(role) =>
                  void act(`${user.username} 角色更新`, () => mutate.role(user.id, role))
                }
              />
              <Button
                size="small"
                disabled={busy || self}
                title={self ? SELF_LOCK_TITLE : undefined}
                onClick={() =>
                  void act(user.enabled ? '已停用用户' : '已启用用户', () =>
                    mutate.enabled(user.id, !user.enabled),
                  )
                }
              >
                {user.enabled ? '停用' : '启用'}
              </Button>
              <Button size="small" disabled={busy} onClick={() => setReset(user)}>
                重置密码
              </Button>
              <Button
                size="small"
                danger
                disabled={busy || self}
                title={self ? SELF_LOCK_TITLE : undefined}
                onClick={() => setRemove(user)}
              >
                删除
              </Button>
            </Space>
          </div>
        )
      })}

      <Modal
        open={createOpen}
        title="新建用户"
        okText="创建"
        cancelText="取消"
        confirmLoading={busy}
        onCancel={() => setCreateOpen(false)}
        onOk={submitCreate}
      >
        <Space orientation="vertical" className={styles.form}>
          <Input
            aria-label="新用户名"
            placeholder="用户名"
            value={form.username}
            onChange={(event) => setForm({ ...form, username: event.target.value })}
          />
          <Input.Password
            aria-label="新用户密码"
            placeholder="密码（至少 8 个字符）"
            value={form.password}
            onChange={(event) => {
              setForm({ ...form, password: event.target.value })
              setCreateError(null)
            }}
          />
          {createError !== null ? <Alert type="error" showIcon title={createError} /> : null}
          <Select
            aria-label="新用户角色"
            value={form.role}
            options={ROLES.map((role) => ({ value: role, label: role }))}
            onChange={(role) => setForm({ ...form, role })}
          />
        </Space>
      </Modal>

      <Modal
        open={remove !== null}
        title="删除用户"
        okText="删除"
        okButtonProps={{ danger: true }}
        cancelText="取消"
        confirmLoading={busy}
        onCancel={() => setRemove(null)}
        onOk={() =>
          void act('已删除用户', async () => {
            if (remove !== null) await mutate.remove(remove.id)
            setRemove(null)
          })
        }
      >
        <Typography.Paragraph>
          删除用户「{remove?.username ?? ''}」后其凭据立即失效，且不可恢复。确定删除？
        </Typography.Paragraph>
      </Modal>

      <Modal
        open={reset !== null}
        title={`重置密码：${reset?.username ?? ''}`}
        okText="保存"
        cancelText="取消"
        confirmLoading={busy}
        onCancel={() => setReset(null)}
        onOk={() =>
          void act('密码已重置', async () => {
            if (reset !== null) await mutate.password(reset.id, password)
            setReset(null)
            setPassword('')
          })
        }
      >
        <Input.Password
          aria-label="新密码"
          value={password}
          onChange={(event) => setPassword(event.target.value)}
        />
      </Modal>
    </>
  )
}

// ─── Models ─────────────────────────────────────────────────────────────────

/** 条目行可勾选的能力标记（`text` 隐含于每个条目，不在 wire 上）。 */
const CAPABILITY_TAGS: readonly ModelCapability[] = ['vision', 'audio', 'video']

interface ProviderForm {
  mode: 'create' | 'edit'
  name: string
  preset: string | null
  /** 唯一的 Base URL（Anthropic Messages 端点）；preset 行不渲染。 */
  baseUrl: string
  /** 明文 key：编辑态永不回显，留空 = 保留已保存的 key。 */
  apiKey: string
  /** 显式清除已保存的 key（载荷发 `api_key: null`）。 */
  clearKey: boolean
  /** 高级区是否展开；折叠 = `api_key_env` 不进载荷。 */
  advancedOpen: boolean
  keyEnv: string
  defaultModel: string
  models: ProviderModelEntry[]
  /** 「测试用：进程内 fake provider」开关（9.1）：开启时只存 `protocol = "fake"`。 */
  fake: boolean
  /** 编辑态的 store 行基线：diff 出「用户实际编辑过的键」。 */
  stored: ProviderAdmin | null
}

function emptyProviderForm(): ProviderForm {
  return {
    mode: 'create',
    name: '',
    preset: null,
    baseUrl: '',
    apiKey: '',
    clearKey: false,
    advancedOpen: false,
    keyEnv: '',
    defaultModel: '',
    models: [],
    fake: false,
    stored: null,
  }
}

/** `protocol = "fake"` 判定（与后端 `is_fake_protocol` 同词表：trim + 忽略大小写）。 */
function isFakeProtocol(protocol: string | null | undefined): boolean {
  return (protocol ?? '').trim().toLowerCase() === 'fake'
}

function sameTags(a: readonly ModelCapability[], b: readonly ModelCapability[]): boolean {
  if (a.length !== b.length) return false
  const sorted = [...b].sort()
  return [...a].sort().every((tag, index) => tag === sorted[index])
}

/** 模型目录等价（顺序敏感——顺序即请求顺序；tag 集合比较）。 */
function sameModels(a: readonly ProviderModelEntry[], b: readonly ProviderModelEntry[]): boolean {
  if (a.length !== b.length) return false
  return a.every((entry, index) => {
    const other = b[index]
    return other !== undefined && entry.id === other.id && sameTags(entry.tags, other.tags)
  })
}

/**
 * （revamp-provider-editor 6.2）抓取结果整体替换草稿：按 id 去重（首次出现
 * 为准），id 幸存的条目保留手动能力标记，新 id 只有隐含 text。
 */
export function replaceDraftModels(
  current: readonly ProviderModelEntry[],
  fetched: readonly string[],
): ProviderModelEntry[] {
  const tags = new Map(current.map((entry) => [entry.id, entry.tags]))
  const seen = new Set<string>()
  const next: ProviderModelEntry[] = []
  for (const raw of fetched) {
    const id = raw.trim()
    if (id === '' || seen.has(id)) continue
    seen.add(id)
    next.push({ id, tags: tags.get(id) ?? [] })
  }
  return next
}

/** 内核可用性的缺失项词表（revamp-provider-editor 7.1）。 */
export type KernelGap = 'endpoint' | 'credential' | 'protocol'

export interface KernelAvailability {
  ok: boolean
  gaps: KernelGap[]
  /** 写明缺失项的一句话；可用时为空串。 */
  text: string
}

/** 判定输入：列表行与编辑器草稿共用（同一处规则，7.1）。 */
export interface KernelAvailabilityInput {
  /** 派生 preset 名；缺省/null = 自定义行。 */
  preset?: string | null
  /** 行/草稿自己的 Anthropic 端点。 */
  baseUrlAnthropic?: string | null
  /** 凭据是否具备：列表用后端 `api_key_configured`；草稿用「填了明文 key 或 env 名」。 */
  credential: boolean
  protocol?: string | null
}

const KERNEL_GAP_TEXT: Record<KernelGap, string> = {
  endpoint: '缺少 Anthropic 端点（条目与 preset 代码表都没有 base_url_anthropic）',
  credential: '缺少凭据（没有已保存的 key，也没有可解析的 api_key_env）',
  protocol: 'protocol 被钉为 openai（内置内核只讲 Anthropic Messages）',
}

/**
 * （revamp-provider-editor 7.1）内置 `sebas` 内核能否解析一个 provider——镜像
 * `resolve_provider_item` 的准入：Anthropic 端点（条目自己的或 preset 代码表
 * 的）+ 凭据 + `protocol ≠ openai`；进程内 fake 视为可用。**一处纯函数**，表单
 * 顶部与列表每行共用；报告只点名缺失项，不阻塞保存（后端仍是最终裁决）。
 */
export function kernelAvailability(
  input: KernelAvailabilityInput,
  presets: readonly ProviderPreset[],
): KernelAvailability {
  // fake 行没有上游也不需要凭据：内核直接按进程内 fake 解析。
  if (isFakeProtocol(input.protocol)) return { ok: true, gaps: [], text: '' }
  const gaps: KernelGap[] = []
  if ((input.protocol ?? '').trim().toLowerCase() === 'openai') gaps.push('protocol')
  const preset = input.preset ? presets.find((item) => item.name === input.preset) : undefined
  const endpoint =
    (input.baseUrlAnthropic ?? '').trim() !== '' ||
    (preset?.base_url_anthropic ?? '').trim() !== ''
  if (!endpoint) gaps.push('endpoint')
  if (!input.credential) gaps.push('credential')
  return {
    ok: gaps.length === 0,
    gaps,
    text: gaps.length === 0 ? '' : `内置内核无法解析：${gaps.map((gap) => KERNEL_GAP_TEXT[gap]).join('；')}`,
  }
}

/** 草稿的凭据面：填了明文 key / 展开高级区填了 env 名 / 编辑态沿用 store 判定；
 *  新建态的 preset 行还要看代码表 env 是否已在本进程设置（后端 `api_key_env_set`）。 */
function draftCredential(form: ProviderForm, presets: readonly ProviderPreset[]): boolean {
  if (form.apiKey.trim() !== '') return true
  if (form.advancedOpen && form.keyEnv.trim() !== '') return true
  if (form.mode === 'edit' && !form.clearKey) return form.stored?.api_key_configured === true
  // 存量行仍由 `api_key_configured` 裁决；只有未入库的 preset 草稿才查代码表。
  if (form.mode === 'create' && form.preset !== null) {
    return presets.find((item) => item.name === form.preset)?.api_key_env_set === true
  }
  return false
}

/**
 * （revamp-provider-editor 10.1）编辑器的**警告**清单：URL 为空、URL 非
 * http(s)、缺凭据、默认模型不在列表、重复 id——一律只警告，不拦保存（只有
 * 名称缺失/重名才拒绝提交）。
 */
function providerWarnings(form: ProviderForm, presets: readonly ProviderPreset[]): string[] {
  if (form.fake) return []
  const warnings: string[] = []
  if (form.preset === null) {
    const baseUrl = form.baseUrl.trim()
    if (baseUrl === '') warnings.push('未填写 Base URL：保存后内置内核无法解析该 provider')
    else if (!/^https?:\/\//i.test(baseUrl)) warnings.push('Base URL 不是 http(s) 地址')
    const seen = new Set<string>()
    const duplicated = new Set<string>()
    for (const entry of form.models) {
      if (seen.has(entry.id)) duplicated.add(entry.id)
      seen.add(entry.id)
    }
    for (const id of duplicated) warnings.push(`模型 id 重复：${id}`)
  }
  if (!draftCredential(form, presets)) warnings.push('缺少凭据：没有 API Key，也没有可解析的 api_key_env')
  const defaultModel = form.defaultModel.trim()
  if (defaultModel !== '') {
    const ids =
      form.preset !== null
        ? (presets.find((item) => item.name === form.preset)?.models ?? []).map((model) => model.id)
        : form.models.map((model) => model.id)
    if (!ids.includes(defaultModel)) warnings.push(`默认模型 ${defaultModel} 不在模型列表里`)
  }
  return warnings
}

/**
 * （revamp-provider-editor 4.1/4.3/5.1/5.2）保存载荷只带用户实际编辑过的键：
 * 编辑态以 store 行为基线 diff，未渲染/未改动的字段一律缺省，由后端 PUT
 * merge（1.1）保全；显式空串 = 清除该键。preset 行因此永不携带 URL 与模型
 * 目录，`protocol` / `model_map` / 两个 OpenAI 槽永不出现（fake 开关除外）。
 */
function providerPayload(form: ProviderForm): ProviderPayload {
  const payload: ProviderPayload = {}
  const creating = form.mode === 'create'
  const stored = form.stored
  if (creating) {
    payload.name = form.name.trim()
    if (form.preset !== null) payload.preset = form.preset
  }
  if (form.fake) {
    // fake 行只存 `protocol = "fake"`：无 URL、无 key、无模型目录（9.1）。
    payload.protocol = 'fake'
    // 编辑态把编辑器自己的端点与凭据清干净——fake 行不携带它们。PUT 是 merge：
    // 存量键必须逐个显式空串/null 才会被清除，漏一个就留在行上。
    if (!creating && stored !== null) {
      if ((stored.base_url_anthropic ?? '') !== '') payload.base_url_anthropic = ''
      if ((stored.base_url_openai_chat ?? '') !== '') payload.base_url_openai_chat = ''
      if ((stored.base_url_openai_responses ?? '') !== '') payload.base_url_openai_responses = ''
      if (stored.api_key_configured === true) payload.api_key = null
      if ((stored.api_key_env ?? '') !== '') payload.api_key_env = ''
      if ((stored.preset ?? '') !== '') payload.preset = ''
    }
    return payload
  }
  // 编辑态关掉 fake 开关：把存量的 `protocol = "fake"` 清掉（空串 = 清除该键）。
  if (!creating && isFakeProtocol(stored?.protocol)) payload.protocol = ''
  // 凭据：显式清除优先；留空 = 不带 `api_key`（后端保留旧 key）。
  if (form.clearKey) payload.api_key = null
  else if (form.apiKey.trim() !== '') payload.api_key = form.apiKey.trim()

  const defaultModel = form.defaultModel.trim()
  if (creating ? defaultModel !== '' : defaultModel !== (stored?.default_model ?? '')) {
    payload.default_model = defaultModel
  }

  // preset 行的 URL 与模型目录不渲染，也永不进载荷。
  if (form.preset === null) {
    const baseUrl = form.baseUrl.trim()
    if (creating ? baseUrl !== '' : baseUrl !== (stored?.base_url_anthropic ?? '')) {
      payload.base_url_anthropic = baseUrl
    }
    if (creating ? form.models.length > 0 : !sameModels(form.models, stored?.models ?? [])) {
      payload.models = form.models
    }
    // 高级区：折叠 = 不提交；展开后按当前值提交（空串 = 清除）。
    if (form.advancedOpen) {
      const keyEnv = form.keyEnv.trim()
      if (!creating || keyEnv !== '') payload.api_key_env = keyEnv
    }
  }
  return payload
}

/** 模型目录动态表单（6.1）：条目行 + 底部添加输入。顺序即请求顺序。 */
function ModelEntriesField({
  entries,
  onChange,
}: {
  entries: ProviderModelEntry[]
  onChange: (next: ProviderModelEntry[]) => void
}) {
  const [draft, setDraft] = useState('')
  const [error, setError] = useState<string | null>(null)

  function add(): void {
    const tokens = draft
      .split(/[,\n]/)
      .map((token) => token.trim())
      .filter(Boolean)
    if (tokens.length === 0) {
      setError('请输入模型 id')
      return
    }
    const existing = new Set(entries.map((entry) => entry.id))
    const batch = new Set<string>()
    for (const token of tokens) {
      if (existing.has(token) || batch.has(token)) {
        setError(`模型 id 重复：${token}`)
        return
      }
      batch.add(token)
    }
    onChange([...entries, ...tokens.map((id) => ({ id, tags: [] }))])
    setDraft('')
    setError(null)
  }

  function toggle(index: number, tag: ModelCapability, checked: boolean): void {
    onChange(
      entries.map((entry, position) => {
        if (position !== index) return entry
        const tags = checked
          ? [...entry.tags, tag]
          : entry.tags.filter((value) => value !== tag)
        return { ...entry, tags }
      }),
    )
  }

  return (
    <div className={styles.modelField}>
      {entries.map((entry, index) => (
        <div key={`${entry.id}-${index}`} className={styles.modelRow}>
          <span className={styles.mono}>{entry.id}</span>
          {CAPABILITY_TAGS.map((tag) => (
            <span key={tag} className={styles.modelTag}>
              <Switch
                size="small"
                aria-label={`${entry.id} ${tag}`}
                checked={entry.tags.includes(tag)}
                onChange={(checked) => toggle(index, tag, checked)}
              />
              {tag}
            </span>
          ))}
          <Button
            size="small"
            danger
            aria-label={`删除模型 ${entry.id}`}
            onClick={() => onChange(entries.filter((_, position) => position !== index))}
          >
            删除
          </Button>
        </div>
      ))}
      <Input.TextArea
        aria-label="添加模型"
        rows={1}
        value={draft}
        placeholder="模型 id，回车添加；逗号或换行可一次添加多条"
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== 'Enter' || event.shiftKey) return
          event.preventDefault()
          add()
        }}
      />
      {error !== null ? (
        <Typography.Text type="danger" role="alert">
          {error}
        </Typography.Text>
      ) : null}
    </div>
  )
}

/** 内核可用性徽标（7.2）：短标签 + 写明缺失项的整句；报告不阻塞保存。 */
function KernelBadge({ availability }: { availability: KernelAvailability }) {
  return (
    <>
      <Tag color={availability.ok ? 'green' : 'warning'}>
        {availability.ok ? '内核可用' : '内核不可解析'}
      </Tag>
    </>
  )
}

/** Provider list, editor and config-seeded read-only rows (3.6 complete). */
export function ModelsPanel({
  role,
  load = api.providers,
  loadPresets = api.providerPresets,
  loadDefaults = api.providerDefaults,
  create = api.providerCreate,
  update = api.providerUpdate,
  remove = api.providerDelete,
  fetchModels = api.fetchProviderModels,
  probeDraft = api.probeDraft,
}: {
  role: Role | null
  load?: () => Promise<{
    providers: ProviderAdmin[]
    config_providers?: ConfigSeededProvider[]
  }>
  loadPresets?: () => Promise<{ presets: ProviderPreset[]; fake_entry_enabled?: boolean }>
  loadDefaults?: () => Promise<{ default_provider: string | null; default_model: string | null }>
  create?: (payload: ProviderPayload) => Promise<unknown>
  update?: (name: string, payload: ProviderPayload) => Promise<unknown>
  remove?: (name: string) => Promise<unknown>
  /** （revamp-provider-editor 8.1）编辑态抓取：POST /api/providers/{name}/probe。 */
  fetchModels?: (name: string) => Promise<{ models: string[] }>
  /** （revamp-provider-editor 8.1）新建态抓取：POST /api/providers/probe-draft。 */
  probeDraft?: (draft: {
    base_url: string
    api_key?: string
    protocol?: string
  }) => Promise<{ models: string[] }>
}) {
  const [providers, setProviders] = useState<ProviderAdmin[] | null>(null)
  const [configProviders, setConfigProviders] = useState<ConfigSeededProvider[]>([])
  const [presets, setPresets] = useState<ProviderPreset[]>([])
  /** UI fake 入口门（3.1 下发）：缺省 = 未声明，按关闭处理。 */
  const [fakeEntryEnabled, setFakeEntryEnabled] = useState(false)
  const [defaults, setDefaults] = useState<{ provider: string | null; model: string | null }>({
    provider: null,
    model: null,
  })
  const [error, setError] = useState<string | null>(null)
  const [action, setAction] = useState<{ ok: boolean; text: string; warnings?: string[] } | null>(
    null,
  )
  const [form, setForm] = useState<ProviderForm | null>(null)
  const [formError, setFormError] = useState<string | null>(null)
  const [fetchNote, setFetchNote] = useState<string | null>(null)
  const [fetching, setFetching] = useState(false)
  const [busy, setBusy] = useState(false)
  const writable = canManageProviders(role)

  async function reload(): Promise<void> {
    try {
      const response = await load()
      setProviders(response.providers)
      setConfigProviders(response.config_providers ?? [])
      setError(null)
    } catch (failure) {
      setProviders([])
      setError(errorText(failure))
    }
  }

  useEffect(() => {
    void reload()
    void loadPresets()
      .then((response) => {
        setPresets(response.presets)
        setFakeEntryEnabled(response.fake_entry_enabled === true)
      })
      .catch(() => {
        setPresets([])
        setFakeEntryEnabled(false)
      })
    void loadDefaults()
      .then((response) =>
        setDefaults({ provider: response.default_provider, model: response.default_model }),
      )
      .catch(() => setDefaults({ provider: null, model: null }))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load, loadPresets, loadDefaults])

  function openCreate(): void {
    setFormError(null)
    setFetchNote(null)
    setForm(emptyProviderForm())
  }

  function openEdit(provider: ProviderAdmin): void {
    setFormError(null)
    setFetchNote(null)
    setForm({
      mode: 'edit',
      name: provider.name,
      preset: provider.preset ?? null,
      baseUrl: provider.base_url_anthropic ?? '',
      // 密钥永不回显：编辑态密码框恒空，留空提交 = 保留已保存的 key。
      apiKey: '',
      clearKey: false,
      advancedOpen: false,
      keyEnv: provider.api_key_env ?? '',
      defaultModel: provider.default_model ?? '',
      models: provider.models,
      fake: isFakeProtocol(provider.protocol),
      stored: provider,
    })
  }

  function applyPreset(name: string | null): void {
    setForm((current) => {
      if (current === null) return current
      if (name === null) return { ...current, preset: null }
      const preset = presets.find((item) => item.name === name)
      if (preset === undefined) return { ...current, preset: name, fake: false }
      // 名称默认 = preset 名；用户自己填过（且不是上一个 preset 的默认名）就保留。
      const previousDefault =
        current.preset !== null
          ? presets.find((item) => item.name === current.preset)?.name
          : undefined
      const typed = current.name.trim() !== '' && current.name !== previousDefault
      // URL 与模型目录不复制进条目（D1/D2）：preset 行从代码表解析。
      // preset 与 fake 互斥：选了 preset 就关掉 fake 开关。
      return { ...current, preset: name, fake: false, name: typed ? current.name : preset.name }
    })
  }

  /** 编辑器草稿的探测目标（新建态）：自定义行用输入框，preset 行用代码表端点。 */
  function draftBaseUrl(target: ProviderForm): string {
    if (target.preset === null) return target.baseUrl.trim()
    return (presets.find((item) => item.name === target.preset)?.base_url_anthropic ?? '').trim()
  }

  /** 是否有可用 Base URL（无可用端点时不渲染抓取入口）。 */
  function hasUsableBaseUrl(target: ProviderForm): boolean {
    // fake 行没有上游，但探测面直接回场景模型清单——入口照常渲染。
    if (target.fake) return true
    if (target.mode === 'edit' && target.stored !== null) {
      const stored = target.stored
      return [
        stored.base_url_anthropic,
        stored.base_url_openai_chat,
        stored.base_url_openai_responses,
      ].some((url) => (url ?? '').trim() !== '')
    }
    return draftBaseUrl(target) !== ''
  }

  /**
   * （revamp-provider-editor 8.1/8.2）从 URL 抓取模型：编辑态走 store 探测
   * （`POST /api/providers/{name}/probe`，按既有槽位优先级），新建态走草稿探测
   * （`POST /api/providers/probe-draft`，打 `{base_url}/v1/models`）。成功整体
   * 替换草稿（去重、幸存 id 保留标签，保存才落库）；preset 行与 fake 行没有可
   * 编辑的列表——只报数量/场景清单，不改任何列表。失败不动草稿、如实呈现净化
   * 原因（绝不把失败呈现成空列表）。草稿探测只带明文 key：绝不携带
   * `api_key_env`（草稿路由不解析环境变量，按名字读进程环境等于把凭据送到
   * 客户端指定的 URL）。
   */
  async function fetchFromUrl(): Promise<void> {
    if (form === null || fetching) return
    setFetching(true)
    setFormError(null)
    setFetchNote(null)
    try {
      const key = form.apiKey.trim()
      const models =
        form.mode === 'edit'
          ? (await fetchModels(form.name)).models
          : (
              await probeDraft({
                base_url: draftBaseUrl(form),
                ...(key !== '' ? { api_key: key } : {}),
                ...(form.fake ? { protocol: 'fake' } : {}),
              })
            ).models
      if (form.fake) {
        setFetchNote(`场景模型清单（${models.length} 个）：${models.join('、')}`)
      } else if (form.preset !== null) {
        setFetchNote(`上游返回 ${models.length} 个模型（preset 行的模型目录来自代码表，未作改动）`)
      } else {
        setForm({ ...form, models: replaceDraftModels(form.models, models) })
        setFetchNote(`已从 URL 抓取 ${models.length} 个模型（保存后才写入）`)
      }
    } catch (failure) {
      // 草稿原样不动；原因已由后端净化（状态码/类别，绝无 key 材料）。
      setFormError(errorText(failure))
    } finally {
      setFetching(false)
    }
  }

  async function save(): Promise<void> {
    if (form === null || busy) return
    const name = form.name.trim()
    if (name === '') {
      setFormError('provider 名称必填')
      return
    }
    // （10.1）重名是仅有的另一个拒绝条件：只拦「另一个已存在的 provider」。
    if (form.mode === 'create' && (providers ?? []).some((provider) => provider.name === name)) {
      setFormError(`provider 名称已存在：${name}`)
      return
    }
    const payload = providerPayload(form)
    const warnings = providerWarnings(form, presets)
    setBusy(true)
    setFormError(null)
    try {
      if (form.mode === 'create') {
        await create(payload)
        setAction({ ok: true, text: `已创建 ${name}`, warnings })
      } else {
        await update(name, payload)
        setAction({ ok: true, text: `已更新 ${name}`, warnings })
      }
      setForm(null)
      setFetchNote(null)
      await reload()
    } catch (failure) {
      setFormError(errorText(failure))
    } finally {
      setBusy(false)
    }
  }

  async function act(text: string, run: () => Promise<unknown>): Promise<void> {
    setBusy(true)
    setAction(null)
    try {
      await run()
      setAction({ ok: true, text })
      await reload()
    } catch (failure) {
      setAction({ ok: false, text: errorText(failure) })
    } finally {
      setBusy(false)
    }
  }

  // 默认模型的选项：preset 行用代码表条目，自定义行用草稿条目。
  const modelOptions = useMemo(() => {
    if (form === null) return []
    if (form.preset !== null) {
      const preset = presets.find((item) => item.name === form.preset)
      if (preset !== undefined) return preset.models.map((model) => model.id)
    }
    return form.models.map((model) => model.id)
  }, [form, presets])

  // （7.2）草稿的内核可用性：与列表行同一个纯函数；fake 开关开启即视为可用。
  const formKernel = kernelAvailability(
    {
      preset: form?.preset ?? null,
      baseUrlAnthropic: form?.baseUrl ?? '',
      credential: form === null ? false : draftCredential(form, presets),
      protocol:
        form === null
          ? ''
          : form.fake
            ? 'fake'
            : isFakeProtocol(form.stored?.protocol)
              ? ''
              : (form.stored?.protocol ?? ''),
    },
    presets,
  )
  const canFetch = form !== null && hasUsableBaseUrl(form)
  // （10.1）警告只呈现、不拦保存。
  const warnings = form === null ? [] : providerWarnings(form, presets)

  return (
    <>
      <SectionHead title="模型" hint="Provider 目录；凭据只显示是否已配置，config.toml 行为只读。" />
      <Space wrap>
        {writable ? <Button onClick={openCreate}>新建 provider</Button> : null}
        <span className={styles.meta}>
          {defaults.provider
            ? `默认：${defaults.provider}${defaults.model ? ` / ${defaults.model}` : ''}`
            : '未设置默认'}
        </span>
      </Space>
      {error !== null ? <LoadError message={error} /> : null}
      {action !== null ? (
        <Alert
          type={action.ok ? 'success' : 'error'}
          showIcon
          title={action.text}
          description={
            action.warnings !== undefined && action.warnings.length > 0
              ? `警告：${action.warnings.join('；')}`
              : undefined
          }
        />
      ) : null}
      {providers === null && error === null ? <Spin /> : null}
      {providers?.length === 0 && configProviders.length === 0 ? (
        <Empty description="还没有 provider" />
      ) : null}
      {providers?.map((provider) => {
        const url =
          provider.base_url_anthropic ??
          provider.base_url_openai_chat ??
          provider.base_url_openai_responses
        // （7.2）列表每行如实报内核可用性；报告不阻塞任何操作。
        const kernel = kernelAvailability(
          {
            preset: provider.preset ?? null,
            baseUrlAnthropic: provider.base_url_anthropic,
            credential: provider.api_key_configured,
            protocol: provider.protocol ?? null,
          },
          presets,
        )
        return (
          <div key={provider.name} className={styles.row}>
            <div>
              <strong>{provider.name}</strong>{' '}
              <Tag>{provider.preset ? `${provider.preset} · 内置` : '自定义'}</Tag>
              <Tag color={provider.api_key_configured ? 'green' : 'default'}>
                {provider.api_key_configured ? '已配 key' : '未配 key'}
              </Tag>
              <KernelBadge availability={kernel} />
              {defaults.provider === provider.name ? <Tag color="blue">默认</Tag> : null}
              <span className={styles.meta}>
                {url ?? '无 base URL'}
                {provider.default_model ? ` · 默认模型 ${provider.default_model}` : ''}
              </span>
              {kernel.ok ? null : <span className={styles.meta}>{kernel.text}</span>}
              <div className={styles.chips}>
                {provider.models.map((model) => (
                  <Tag key={model.id}>
                    {model.id}
                    {model.tags.length ? ` · ${model.tags.join(' ')}` : ''}
                  </Tag>
                ))}
              </div>
            </div>
            {writable ? (
              <Space size={4}>
                <Button size="small" onClick={() => openEdit(provider)}>
                  编辑
                </Button>
                <Button
                  size="small"
                  danger
                  loading={busy}
                  onClick={() => void act(`已删除 ${provider.name}`, () => remove(provider.name))}
                >
                  删除
                </Button>
              </Space>
            ) : null}
          </div>
        )
      })}
      {configProviders.map((provider) => (
        <div key={`config-${provider.name}`} className={styles.row}>
          <div>
            <strong>{provider.name}</strong> <Tag>config.toml · 只读</Tag>
            {provider.also_in_store ? <Tag color="blue">store 同名行生效中</Tag> : null}
            <span className={styles.meta}>
              {provider.base_url_anthropic ??
                provider.base_url_openai_chat ??
                provider.base_url_openai_responses ??
                '无 base URL'}
            </span>
          </div>
        </div>
      ))}

      <Modal
        open={form !== null}
        title={form?.mode === 'edit' ? `编辑 provider：${form.name}` : '新建 provider'}
        okText={form?.mode === 'edit' ? '保存' : '创建'}
        cancelText="取消"
        confirmLoading={busy}
        onCancel={() => setForm(null)}
        onOk={() => void save()}
      >
        {form !== null ? (
          <Space orientation="vertical" className={styles.form}>
            {/* （7.2）表单顶部如实报内核可用性并写明缺失项；报告不阻塞保存。 */}
            <div>
              <KernelBadge availability={formKernel} />
              {formKernel.ok ? null : (
                <span className={styles.meta}>{formKernel.text}（仍可保存）</span>
              )}
            </div>
            {/* （9.1）UI fake 入口：仅当工作台报告门为真时渲染。 */}
            {fakeEntryEnabled ? (
              <Space size={8}>
                <Switch
                  aria-label="测试用：进程内 fake provider"
                  checked={form.fake}
                  onChange={(checked) =>
                    setForm({ ...form, fake: checked, preset: checked ? null : form.preset })
                  }
                />
                <Typography.Text>测试用：进程内 fake provider</Typography.Text>
              </Space>
            ) : null}
            {form.mode === 'create' && !form.fake ? (
              <Select
                aria-label="内置 preset"
                allowClear
                value={form.preset ?? undefined}
                placeholder="选择内置 preset（可选）"
                options={presets.map((preset) => ({ value: preset.name, label: preset.name }))}
                onChange={(value) => applyPreset(value ?? null)}
              />
            ) : null}
            <Input
              aria-label="provider 名称"
              placeholder="名称"
              disabled={form.mode === 'edit'}
              value={form.name}
              onChange={(event) => setForm({ ...form, name: event.target.value })}
            />
            {form.fake ? null : (
              <>
                <Input.Password
                  aria-label="API Key"
                  placeholder="API Key（明文保存；留空 = 保留已保存的 key）"
                  disabled={form.clearKey}
                  value={form.apiKey}
                  onChange={(event) => setForm({ ...form, apiKey: event.target.value })}
                />
                {form.stored?.api_key_configured === true ? (
                  <Button
                    size="small"
                    danger
                    aria-pressed={form.clearKey}
                    onClick={() => setForm({ ...form, clearKey: !form.clearKey })}
                  >
                    清除已保存的 key
                  </Button>
                ) : null}
                {form.clearKey ? (
                  <Typography.Text type="warning">保存后将清除已保存的 key。</Typography.Text>
                ) : null}
              </>
            )}
            {form.preset === null && !form.fake ? (
              <>
                <Input
                  aria-label="Base URL"
                  placeholder="Anthropic Messages 端点，如 https://api.example.com"
                  value={form.baseUrl}
                  onChange={(event) => setForm({ ...form, baseUrl: event.target.value })}
                />
                <Typography.Text type="secondary">
                  这一个 Base URL 存为 base_url_anthropic：内置内核只讲 Anthropic Messages 协议。
                </Typography.Text>
              </>
            ) : null}
            {/* 模型区：标题旁是唯一的抓取入口（8.1），行内不放按钮。 */}
            <div className={styles.modelsBlock}>
              <div className={styles.modelsHead}>
                <Typography.Text strong>模型</Typography.Text>
                {canFetch ? (
                  <Button size="small" loading={fetching} onClick={() => void fetchFromUrl()}>
                    从 URL 抓取模型
                  </Button>
                ) : null}
              </div>
              {form.preset === null && !form.fake ? (
                <ModelEntriesField
                  entries={form.models}
                  onChange={(models) => setForm({ ...form, models })}
                />
              ) : (
                <Typography.Text type="secondary">
                  {form.fake
                    ? '进程内 fake provider 没有上游模型目录；抓取按钮回场景模型清单。'
                    : 'preset 行的模型目录来自代码表，编辑器不提供编辑。'}
                </Typography.Text>
              )}
              {fetchNote !== null ? (
                <Typography.Text type="secondary">{fetchNote}</Typography.Text>
              ) : null}
            </div>
            {form.fake ? null : (
              <>
                <AutoComplete
                  aria-label="默认模型"
                  value={form.defaultModel}
                  options={modelOptions.map((id) => ({ value: id }))}
                  placeholder="默认模型（可选）"
                  onChange={(value) => setForm({ ...form, defaultModel: value })}
                />
                <Typography.Text type="secondary">留空 = 使用模型列表的第一条。</Typography.Text>
              </>
            )}
            {form.preset === null && !form.fake ? (
              <>
                <Button
                  size="small"
                  aria-expanded={form.advancedOpen}
                  onClick={() => setForm({ ...form, advancedOpen: !form.advancedOpen })}
                >
                  高级
                </Button>
                {form.advancedOpen ? (
                  <>
                    <Input
                      aria-label="密钥环境变量"
                      placeholder="api_key_env（读取工作台进程的环境变量）"
                      value={form.keyEnv}
                      onChange={(event) => setForm({ ...form, keyEnv: event.target.value })}
                    />
                    {/* 草稿探测路由不解析环境变量（按名字读进程环境会把凭据送到客户端指定的 URL）。 */}
                    <Typography.Text type="secondary">
                      新建态的草稿抓取只用上面填的 API Key；api_key_env 在保存后由内核读取。
                    </Typography.Text>
                  </>
                ) : null}
              </>
            ) : null}
            {/* （10.1）警告不拦保存：只呈现，不带 role=alert（错误面唯一）。 */}
            {warnings.length > 0 ? (
              <div className={styles.warnings}>
                {warnings.map((warning) => (
                  <Typography.Text key={warning} type="warning">
                    {warning}
                  </Typography.Text>
                ))}
              </div>
            ) : null}
            {formError !== null ? (
              <Alert className={styles.probeError} type="error" showIcon title={formError} />
            ) : null}
          </Space>
        ) : null}
      </Modal>
    </>
  )
}

// ─── Agents ─────────────────────────────────────────────────────────────────

const INSTALL_RECIPES = [{ name: 'OpenCode', recipe: 'opencode' }] as const

const AGENT_SHAPES = [
  { value: 'opencode', label: 'OpenCode（ACP 预设）' },
  { value: 'custom', label: '自定义 ACP 命令' },
] as const

interface AgentForm {
  mode: 'create' | 'edit'
  id: string
  display: string
  shape: 'keep' | 'opencode' | 'custom'
  command: string
  args: string
  workDir: string
}

function agentPayload(form: AgentForm): Partial<AgentLaunchPayload> {
  const display = form.display.trim() || null
  const args = form.args.trim() ? form.args.trim().split(/\s+/) : null
  const workDir = form.workDir.trim() || null
  if (form.mode === 'edit' && form.shape === 'keep') {
    return { display, args, work_dir: workDir }
  }
  if (form.shape === 'opencode') {
    return {
      driver: 'acp',
      path: 'opencode',
      args: ['acp', ...(args ?? [])],
      display,
      work_dir: workDir,
    }
  }
  const argv = form.command.trim().split(/\s+/).filter(Boolean)
  return {
    driver: 'acp',
    path: argv[0] ?? '',
    args: [...argv.slice(1), ...(args ?? [])],
    display,
    work_dir: workDir,
  }
}

/** Agent directory with create/edit/delete, install recipes and builtin row. */
export function AgentsPanel({
  role,
  load = api.agents,
  install = api.agentInstall,
  remove = api.agentsDelete,
  create = api.agentsCreate,
  update = api.agentsUpdate,
}: {
  role: Role | null
  load?: () => Promise<{ agents: AgentKindInfo[] }>
  install?: (recipe: string) => Promise<unknown>
  remove?: (id: string) => Promise<unknown>
  create?: (id: string, agent: AgentLaunchPayload) => Promise<unknown>
  update?: (id: string, patch: Partial<AgentLaunchPayload>) => Promise<unknown>
}) {
  const [agents, setAgents] = useState<AgentKindInfo[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [action, setAction] = useState<{ ok: boolean; text: string } | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [form, setForm] = useState<AgentForm | null>(null)
  const [formError, setFormError] = useState<string | null>(null)
  const writable = canManageAgents(role)

  async function reload(): Promise<void> {
    try {
      setAgents((await load()).agents)
      setError(null)
    } catch (failure) {
      setAgents([])
      setError(errorText(failure))
    }
  }
  useEffect(() => {
    void reload()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load])

  async function run(key: string, text: string, fn: () => Promise<unknown>): Promise<void> {
    setBusy(key)
    setAction(null)
    try {
      await fn()
      setAction({ ok: true, text })
      await reload()
    } catch (failure) {
      setAction({ ok: false, text: errorText(failure) })
    } finally {
      setBusy(null)
    }
  }

  const builtin = agents?.find((agent) => agent.id === 'sebas') ?? null
  const managed = (agents ?? []).filter((agent) => agent.id !== 'sebas')
  const catalogIds = new Set(managed.map((agent) => agent.id))
  const recipes = INSTALL_RECIPES.filter(
    (recipe) =>
      !catalogIds.has(recipe.recipe) &&
      !(agents ?? []).some(
        (agent) => agent.reachable && (agent.path_raw ?? '').includes(`agent-tools/${recipe.recipe}`),
      ),
  )

  function openCreate(): void {
    setFormError(null)
    setForm({
      mode: 'create',
      id: '',
      display: '',
      shape: 'opencode',
      command: 'opencode acp',
      args: '',
      workDir: '',
    })
  }

  function openEdit(agent: AgentKindInfo): void {
    setFormError(null)
    setForm({
      mode: 'edit',
      id: agent.id,
      display: agent.display_raw ?? (agent.display !== agent.id ? agent.display : ''),
      shape: 'keep',
      command: 'opencode acp',
      args: (agent.args ?? []).join(' '),
      workDir: agent.work_dir ?? '',
    })
  }

  async function save(): Promise<void> {
    if (form === null || busy !== null) return
    const id = form.id.trim()
    if (form.mode === 'create' && id === '') {
      setFormError('agent id 必填')
      return
    }
    if (id === 'sebas') {
      setFormError('"sebas" 是内置 agent 保留 id，不可占用')
      return
    }
    if (form.shape === 'custom' && form.command.trim() === '') {
      setFormError('自定义 ACP 需要至少一个命令（argv[0]）')
      return
    }
    const payload = agentPayload(form)
    setBusy('save')
    setFormError(null)
    try {
      if (form.mode === 'create') {
        await create(id, payload as AgentLaunchPayload)
        setAction({ ok: true, text: `已创建 ${id}（免重启生效）` })
      } else {
        await update(id, payload)
        setAction({ ok: true, text: `已更新 ${id}` })
      }
      setForm(null)
      await reload()
    } catch (failure) {
      setFormError(errorText(failure))
    } finally {
      setBusy(null)
    }
  }

  function confirmDelete(agent: AgentKindInfo): void {
    Modal.confirm({
      title: `删除 agent ${agent.id}？`,
      content: '仅影响新建会话；已创建的会话继续运行到生命周期结束。',
      okText: '删除',
      okButtonProps: { danger: true },
      cancelText: '取消',
      onOk: () => run(agent.id, 'Agent 已删除', () => remove(agent.id)),
    })
  }

  const shapeOptions =
    form?.mode === 'edit'
      ? [{ value: 'keep', label: '保持现有启动定义' }, ...AGENT_SHAPES]
      : [...AGENT_SHAPES]

  return (
    <>
      <SectionHead
        title="Agent"
        hint="目录真源；内置 sebas agent 只读、不可删除，其余条目增删改免重启。"
      />
      {error !== null ? <LoadError message={error} /> : null}
      {action !== null ? (
        <Alert type={action.ok ? 'success' : 'error'} showIcon title={action.text} />
      ) : null}
      <Space wrap>
        <Button loading={busy === 'refresh'} onClick={() => void run('refresh', '已刷新', reload)}>
          刷新
        </Button>
        {writable ? <Button onClick={openCreate}>新建 agent</Button> : null}
        {writable
          ? recipes.map((recipe) => (
              <Button
                key={recipe.recipe}
                loading={busy === recipe.recipe}
                onClick={() =>
                  void run(recipe.recipe, `${recipe.name} 已安装`, () => install(recipe.recipe))
                }
              >
                安装 {recipe.name}
              </Button>
            ))
          : null}
      </Space>
      {agents === null && error === null ? <Spin /> : null}
      {builtin !== null ? (
        <div className={styles.row}>
          <div>
            <strong>{builtin.id}</strong> <Tag color="blue">内置 · sebas</Tag>{' '}
            <Tag color={builtin.reachable ? 'green' : 'default'}>
              {builtin.reachable ? '可达' : (builtin.cause ?? '不可达')}
            </Tag>
            <span className={styles.meta}>内置 agent，只读，不可删除</span>
          </div>
        </div>
      ) : null}
      {agents !== null && managed.length === 0 && recipes.length === 0 ? (
        <Empty description="目录里还没有其它 agent" />
      ) : null}
      {managed.map((agent) => (
        <div key={agent.id} className={styles.row}>
          <div>
            <strong>{agent.id}</strong>
            {agent.display !== agent.id ? <Tag>{agent.display}</Tag> : null}{' '}
            <Tag color={agent.reachable ? 'green' : 'default'}>
              {agent.reachable ? '可达' : '不可达'}
            </Tag>
            <span className={styles.meta}>
              {agent.version ? `${agent.version} · ` : ''}
              {agent.reachable ? 'ACP' : (agent.cause ?? '未知原因')}
              {agent.work_dir ? ` · ${agent.work_dir}` : ''}
            </span>
          </div>
          {writable ? (
            <Space size={4}>
              <Button size="small" onClick={() => openEdit(agent)}>
                编辑
              </Button>
              <Button
                size="small"
                danger
                loading={busy === agent.id}
                onClick={() => confirmDelete(agent)}
              >
                删除
              </Button>
            </Space>
          ) : null}
        </div>
      ))}
      {writable
        ? recipes.map((recipe) => (
            <div key={`recipe-${recipe.recipe}`} className={styles.row}>
              <div>
                <strong>{recipe.recipe}</strong> <Tag>未安装</Tag>
                <span className={styles.meta}>{recipe.name} · 安装到私有前缀</span>
              </div>
              <Button
                size="small"
                loading={busy === recipe.recipe}
                onClick={() =>
                  void run(recipe.recipe, `${recipe.name} 已安装`, () => install(recipe.recipe))
                }
              >
                安装
              </Button>
            </div>
          ))
        : null}

      <Modal
        open={form !== null}
        title={form?.mode === 'edit' ? `编辑 agent：${form.id}` : '新建 agent'}
        okText={form?.mode === 'edit' ? '保存' : '创建'}
        cancelText="取消"
        confirmLoading={busy === 'save'}
        onCancel={() => setForm(null)}
        onOk={() => void save()}
      >
        {form !== null ? (
          <Space orientation="vertical" className={styles.form}>
            <Input
              aria-label="agent id"
              placeholder="id（必填，保留 id sebas 不可用）"
              disabled={form.mode === 'edit'}
              value={form.id}
              onChange={(event) => setForm({ ...form, id: event.target.value })}
            />
            <Input
              aria-label="agent 显示名"
              placeholder="显示名（可选）"
              value={form.display}
              onChange={(event) => setForm({ ...form, display: event.target.value })}
            />
            <Select
              aria-label="启动定义"
              value={form.shape}
              options={shapeOptions.map((option) => ({ ...option }))}
              onChange={(value) => setForm({ ...form, shape: value as AgentForm['shape'] })}
            />
            {form.shape === 'custom' ? (
              <Input
                aria-label="ACP 命令"
                placeholder="ACP 命令（argv[0] + 参数）"
                value={form.command}
                onChange={(event) => setForm({ ...form, command: event.target.value })}
              />
            ) : null}
            <Input
              aria-label="启动参数"
              placeholder="启动参数（空格分隔，可选）"
              value={form.args}
              onChange={(event) => setForm({ ...form, args: event.target.value })}
            />
            <Input
              aria-label="工作目录"
              placeholder="工作目录（可选）"
              value={form.workDir}
              onChange={(event) => setForm({ ...form, workDir: event.target.value })}
            />
            {formError !== null ? <Alert type="error" showIcon title={formError} /> : null}
          </Space>
        ) : null}
      </Modal>
    </>
  )
}

// ─── Skills ─────────────────────────────────────────────────────────────────

export function SkillsPanel({
  role,
  load = api.skillsList,
  detail = api.skillDetail,
  sync = api.skillsSync,
  remove = api.skillsDelete,
}: {
  role: Role | null
  load?: () => Promise<{ skills: SkillEntry[] }>
  detail?: (name: string) => Promise<SkillDetail>
  sync?: () => Promise<SkillsSyncResponse>
  remove?: (name: string) => Promise<unknown>
}) {
  const [skills, setSkills] = useState<SkillEntry[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [action, setAction] = useState<{ ok: boolean; text: string } | null>(null)
  const [report, setReport] = useState<SkillsSyncResponse | null>(null)
  const [preview, setPreview] = useState<{ name: string; detail: SkillDetail | null } | null>(null)
  const [previewError, setPreviewError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const writable = canManageSkills(role)

  async function reload(): Promise<void> {
    try {
      setSkills((await load()).skills)
      setError(null)
    } catch (failure) {
      setError(errorText(failure))
    }
  }
  useEffect(() => {
    void reload()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load])

  function togglePreview(name: string): void {
    if (preview?.name === name) {
      setPreview(null)
      return
    }
    setPreview({ name, detail: null })
    setPreviewError(null)
    detail(name)
      .then((value) => setPreview((current) => (current?.name === name ? { name, detail: value } : current)))
      .catch((failure: unknown) => setPreviewError(errorText(failure)))
  }

  return (
    <>
      <SectionHead title="技能" hint="查看与移除窗口；创建/修改走 CLI 或 git。" />
      <Space>
        <Button loading={busy} onClick={() => void reload()}>
          刷新
        </Button>
        {writable ? (
          <Button
            type="primary"
            loading={busy}
            onClick={() => {
              setBusy(true)
              sync()
                .then((response) => {
                  setReport(response)
                  setAction({ ok: true, text: '同步完成' })
                })
                .catch((failure: unknown) => setAction({ ok: false, text: errorText(failure) }))
                .finally(() => setBusy(false))
            }}
          >
            同步
          </Button>
        ) : null}
      </Space>
      {error !== null ? <LoadError message={error} /> : null}
      {action !== null ? (
        <Alert type={action.ok ? 'success' : 'error'} showIcon title={action.text} />
      ) : null}
      {report !== null ? (
        <Alert
          type="info"
          showIcon
          title={`同步：${report.reports.reduce(
            (sum, entry) => sum + entry.written.length + entry.overwritten.length,
            0,
          )} 写入/覆盖，${report.reports.reduce((sum, entry) => sum + entry.deleted.length, 0)} 删除${
            report.no_placement.length ? `；无落点：${report.no_placement.join(', ')}` : ''
          }`}
        />
      ) : null}
      {skills === null && error === null ? <Spin /> : null}
      {skills?.length === 0 ? (
        <Empty description="技能仓为空。用 sebas skills add、git 或 npx 添加后点刷新。" />
      ) : null}
      {skills?.map((skill) => (
        <div key={skill.name} className={styles.row}>
          <button
            type="button"
            className={styles.skillToggle}
            aria-expanded={preview?.name === skill.name}
            onClick={() => togglePreview(skill.name)}
          >
            <strong>{skill.name}</strong>
          </button>
          <div className={styles.skillBody}>
            <Tag color={skill.valid ? 'green' : 'red'}>{skill.valid ? '有效' : '无效'}</Tag>
            <span className={styles.meta}>
              {skill.description ?? '无描述'}
              {skill.valid ? '' : ` · ${skill.reason ?? '原因未上报'}`}
              {skill.attachments.length ? ` · ${skill.attachments.length} 个附件` : ''}
            </span>
            {preview?.name === skill.name ? (
              <div className={styles.skillPreview}>
                {previewError !== null ? <Alert type="error" showIcon title={previewError} /> : null}
                {previewError === null && preview.detail === null ? <Spin size="small" /> : null}
                {preview.detail !== null && preview.detail.text === null ? (
                  <Typography.Text type="secondary">SKILL.md 缺失</Typography.Text>
                ) : null}
                {preview.detail !== null && preview.detail.text !== null ? (
                  <>
                    <div
                      className={styles.skillMarkdown}
                      dangerouslySetInnerHTML={{
                        __html: renderMarkdown(stripFrontmatter(preview.detail.text)),
                      }}
                    />
                    {preview.detail.attachments.length > 0 ? (
                      <ul className={styles.skillFiles}>
                        {preview.detail.attachments.map((file) => (
                          <li key={file}>{file}</li>
                        ))}
                      </ul>
                    ) : null}
                  </>
                ) : null}
              </div>
            ) : null}
          </div>
          {writable ? (
            <Button
              size="small"
              danger
              loading={busy}
              onClick={() => {
                setBusy(true)
                remove(skill.name)
                  .then(async () => {
                    setAction({ ok: true, text: '技能已删除' })
                    await reload()
                  })
                  .catch((failure: unknown) => setAction({ ok: false, text: errorText(failure) }))
                  .finally(() => setBusy(false))
              }}
            >
              删除
            </Button>
          ) : null}
        </div>
      ))}
    </>
  )
}

// ─── Env ────────────────────────────────────────────────────────────────────

export function EnvPanel({ load = api.env }: { load?: () => Promise<{ items: EnvVarEntry[] }> }) {
  const [items, setItems] = useState<EnvVarEntry[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    let cancelled = false
    load()
      .then((response) => {
        if (!cancelled) setItems(response.items)
      })
      .catch((failure: unknown) => {
        if (!cancelled) setError(errorText(failure))
      })
    return () => {
      cancelled = true
    }
  }, [load])

  const rows = useMemo(() => items ?? [], [items])
  return (
    <>
      <SectionHead title="环境变量" hint="服务端策划清单；敏感项只显示是否已设置。" />
      {error !== null ? <LoadError message={error} /> : null}
      {items === null && error === null ? <Spin /> : null}
      {items !== null && rows.length === 0 ? <Empty description="没有策划的变量" /> : null}
      {rows.length > 0 ? (
        <table className={styles.table}>
          <thead>
            <tr>
              <th>变量</th>
              <th>用途</th>
              <th>值</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((item) => (
              <tr key={item.name}>
                <td className={styles.mono}>{item.name}</td>
                <td>{item.what}</td>
                <td className={styles.mono}>
                  {item.kind === 'set_unset'
                    ? item.set === undefined
                      ? '无法确定'
                      : item.set
                        ? '已设置（已遮蔽）'
                        : '未设置'
                    : item.value === null
                      ? '未设置（用默认）'
                      : item.value}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </>
  )
}
