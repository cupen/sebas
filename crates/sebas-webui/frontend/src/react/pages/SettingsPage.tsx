import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
  type KeyboardEvent,
  type ReactNode,
} from 'react'
import {
  Alert,
  Button,
  Card,
  Dropdown,
  Empty,
  Input,
  Modal,
  Popconfirm,
  Select,
  Space,
  Spin,
  Tag,
  Typography,
  type InputRef,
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
  type ProviderAdmin,
  type ProviderPayload,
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

interface ProviderForm {
  mode: 'create' | 'edit'
  name: string
  baseUrl: string
  apiKey: string
  /** 一行一个模型 id（允许暂时空行，保存前归一）。 */
  models: string[]
  /** 编辑态：显式清空已存密钥（提交 `api_key: null`）。 */
  clearKey: boolean
  /** 编辑态：库内行的端点与密钥状态（抓取路由与换主机护栏用）。 */
  storedBaseUrl: string
  storedKeyConfigured: boolean
}

function emptyProviderForm(): ProviderForm {
  return {
    mode: 'create',
    name: '',
    baseUrl: '',
    apiKey: '',
    models: [''],
    clearKey: false,
    storedBaseUrl: '',
    storedKeyConfigured: false,
  }
}

const MODEL_SEPARATOR = /[\n,，]/

function splitModelIds(text: string): string[] {
  return text
    .split(MODEL_SEPARATOR)
    .map((id) => id.trim())
    .filter(Boolean)
}

/** 行列表 → 提交用的有序 id 数组：拆行、去空、去重（保持顺序，首条即默认）。 */
function normalizeModelRows(rows: readonly string[]): string[] {
  const ids: string[] = []
  for (const row of rows) {
    for (const id of splitModelIds(row)) {
      if (!ids.includes(id)) ids.push(id)
    }
  }
  return ids
}

/** 重复 id 所在的行号：保存只保留一条，行内先标出来。 */
function duplicateRowIndexes(rows: readonly string[]): Set<number> {
  const counts = new Map<string, number>()
  for (const row of rows) {
    for (const id of splitModelIds(row)) counts.set(id, (counts.get(id) ?? 0) + 1)
  }
  const duplicates = new Set<number>()
  rows.forEach((row, index) => {
    if (splitModelIds(row).some((id) => (counts.get(id) ?? 0) > 1)) duplicates.add(index)
  })
  return duplicates
}

function isFakeBaseUrl(url: string): boolean {
  return /^fake:\/\//i.test(url.trim())
}

function isEndpointUrl(url: string): boolean {
  return /^(https?|fake):\/\//i.test(url.trim())
}

function endpointHost(url: string): string {
  const trimmed = url.trim()
  try {
    return new URL(trimmed).host.toLowerCase()
  } catch {
    return trimmed.toLowerCase()
  }
}

/** 新建态名称建议：端点主机的主标签（去掉 `api.` 前缀；IP 端点不给建议）。 */
function suggestProviderName(url: string): string {
  const trimmed = url.trim()
  if (isFakeBaseUrl(trimmed)) return 'fake'
  if (!isEndpointUrl(trimmed)) return ''
  let host: string
  try {
    host = new URL(trimmed).host
  } catch {
    return ''
  }
  const label = host
    .replace(/:\d+$/, '')
    .replace(/^api\./i, '')
    .split('.')[0]
  if (label === undefined || label === '' || /^\d+$/.test(label)) return ''
  return label.replace(/[^a-zA-Z0-9._-]/g, '')
}

interface FormErrors {
  name?: string
  baseUrl?: string
  apiKey?: string
  models?: string
}

const NO_ERRORS: FormErrors = {}

/** 字段级校验：名称、端点形态、真实端点至少一个模型、换主机不得静默带走旧密钥。 */
function validateProviderForm(
  form: ProviderForm,
  existing: readonly ProviderAdmin[],
): FormErrors {
  const errors: FormErrors = {}
  const name = form.name.trim()
  const baseUrl = form.baseUrl.trim()
  const fake = isFakeBaseUrl(baseUrl)
  if (form.mode === 'create') {
    if (name === '') errors.name = '名称必填'
    else if (existing.some((provider) => provider.name === name)) {
      errors.name = '已有同名 provider，请改用编辑'
    }
  }
  if (baseUrl === '') errors.baseUrl = 'Base URL 必填（Anthropic Messages 端点根，或 fake://）'
  else if (!isEndpointUrl(baseUrl)) errors.baseUrl = 'Base URL 需以 http(s):// 或 fake:// 开头'
  if (!fake && normalizeModelRows(form.models).length === 0) {
    errors.models = '真实端点至少需要一个模型 id（可点「从 URL 抓取模型」）'
  }
  if (
    form.mode === 'edit' &&
    form.storedKeyConfigured &&
    !form.clearKey &&
    form.apiKey.trim() === '' &&
    !fake &&
    endpointHost(baseUrl) !== endpointHost(form.storedBaseUrl)
  ) {
    errors.apiKey = '已存密钥不会带到新端点：填写新 Key，或点「清空密钥」'
  }
  return errors
}

/** Provider list, editor and config-seeded read-only rows. */
export function ModelsPanel({
  role,
  load = api.providers,
  loadDefaults = api.providerDefaults,
  create = api.providerCreate,
  update = api.providerUpdate,
  remove = api.providerDelete,
  fetchModels = api.fetchProviderModels,
  probeDraft = api.probeDraft,
  setDefault = api.providerDefaultsSet,
  clearDefault = api.providerDefaultsClear,
}: {
  role: Role | null
  load?: () => Promise<{
    providers: ProviderAdmin[]
    config_providers?: ConfigSeededProvider[]
  }>
  loadDefaults?: () => Promise<{ default_provider: string | null; default_model: string | null }>
  create?: (payload: ProviderPayload) => Promise<unknown>
  update?: (name: string, payload: ProviderPayload) => Promise<unknown>
  remove?: (name: string) => Promise<unknown>
  fetchModels?: (name: string) => Promise<{ models: string[] }>
  probeDraft?: (draft: { base_url: string; api_key?: string }) => Promise<{ models: string[] }>
  setDefault?: (payload: { provider: string; model?: string }) => Promise<unknown>
  clearDefault?: () => Promise<unknown>
}) {
  const [providers, setProviders] = useState<ProviderAdmin[] | null>(null)
  const [configProviders, setConfigProviders] = useState<ConfigSeededProvider[]>([])
  const [defaults, setDefaults] = useState<{ provider: string | null; model: string | null }>({
    provider: null,
    model: null,
  })
  const [error, setError] = useState<string | null>(null)
  const [action, setAction] = useState<{ ok: boolean; text: string } | null>(null)
  const [form, setForm] = useState<ProviderForm | null>(null)
  const [touched, setTouched] = useState<Record<string, boolean>>({})
  const [formError, setFormError] = useState<string | null>(null)
  const [fetchNote, setFetchNote] = useState<string | null>(null)
  const [fetchHint, setFetchHint] = useState<string | null>(null)
  const [fetching, setFetching] = useState(false)
  const [saving, setSaving] = useState(false)
  const [rowBusy, setRowBusy] = useState<string | null>(null)
  const [defaultBusy, setDefaultBusy] = useState(false)
  const writable = canManageProviders(role)
  const rowRefs = useRef<Array<InputRef | null>>([])
  const autoProbed = useRef<string | null>(null)
  const formRef = useRef<ProviderForm | null>(null)
  const errors = useMemo(
    () => (form === null ? NO_ERRORS : validateProviderForm(form, providers ?? [])),
    [form, providers],
  )
  const duplicateRows = useMemo(() => duplicateRowIndexes(form?.models ?? []), [form])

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

  async function reloadDefaults(): Promise<void> {
    try {
      const response = await loadDefaults()
      setDefaults({ provider: response.default_provider, model: response.default_model })
    } catch {
      setDefaults({ provider: null, model: null })
    }
  }

  useEffect(() => {
    void reload()
    void reloadDefaults()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load, loadDefaults])

  useEffect(() => {
    formRef.current = form
  }, [form])

  function touch(field: keyof FormErrors): void {
    setTouched((current) => (current[field] ? current : { ...current, [field]: true }))
  }

  function shownError(field: keyof FormErrors): string | undefined {
    return touched[field] ? errors[field] : undefined
  }

  /** 改任一字段即清掉服务端错误（错误留在底部 Alert，输入时消失）。 */
  function patch(changes: Partial<ProviderForm>): void {
    setFormError(null)
    setForm((current) => (current === null ? current : { ...current, ...changes }))
  }

  function resetEditor(): void {
    setFormError(null)
    setFetchNote(null)
    setFetchHint(null)
    setTouched({})
    autoProbed.current = null
  }

  function openCreate(): void {
    resetEditor()
    setForm(emptyProviderForm())
  }

  function openEdit(provider: ProviderAdmin): void {
    resetEditor()
    setForm({
      mode: 'edit',
      name: provider.name,
      baseUrl: provider.base_url,
      apiKey: '',
      models: provider.models.length > 0 ? [...provider.models] : [''],
      clearKey: false,
      storedBaseUrl: provider.base_url,
      storedKeyConfigured: provider.api_key_configured,
    })
  }

  function setRow(index: number, value: string): void {
    setFormError(null)
    setForm((current) => {
      if (current === null) return current
      const rows = [...current.models]
      rows[index] = value
      return { ...current, models: rows }
    })
  }

  function focusRow(index: number): void {
    requestAnimationFrame(() => rowRefs.current[index]?.focus())
  }

  function addRow(after?: number): void {
    const at = after === undefined ? (form?.models.length ?? 0) : after + 1
    setFormError(null)
    setForm((current) => {
      if (current === null) return current
      const rows = [...current.models]
      rows.splice(after === undefined ? rows.length : after + 1, 0, '')
      return { ...current, models: rows }
    })
    focusRow(at)
  }

  function removeRow(index: number): void {
    setFormError(null)
    setForm((current) => {
      if (current === null) return current
      const rows = [...current.models]
      rows.splice(index, 1)
      return { ...current, models: rows.length > 0 ? rows : [''] }
    })
  }

  function makeDefault(index: number): void {
    setForm((current) => {
      if (current === null || index === 0) return current
      const rows = [...current.models]
      const [row] = rows.splice(index, 1)
      rows.unshift(row ?? '')
      return { ...current, models: rows }
    })
  }

  /** 失焦归一：含分隔符的行拆成多行（粘贴多行/逗号列表），空行丢弃。 */
  function splitRow(index: number): void {
    setForm((current) => {
      if (current === null) return current
      const raw = current.models[index] ?? ''
      const ids = splitModelIds(raw)
      if (ids.length === 1 && ids[0] === raw) return current
      const rows = [...current.models]
      if (ids.length === 0) rows.splice(index, 1)
      else rows.splice(index, 1, ...ids)
      return { ...current, models: rows.length > 0 ? rows : [''] }
    })
  }

  function pasteRow(index: number, event: ClipboardEvent<HTMLInputElement>): void {
    const text = event.clipboardData?.getData('text') ?? ''
    if (!MODEL_SEPARATOR.test(text)) return
    event.preventDefault()
    const ids = splitModelIds(text)
    setForm((current) => {
      if (current === null) return current
      const rows = [...current.models]
      const known = new Set(normalizeModelRows(rows))
      const fresh = ids.filter((id) => {
        if (known.has(id)) return false
        known.add(id)
        return true
      })
      if (fresh.length === 0) return current
      if ((rows[index] ?? '').trim() === '') rows.splice(index, 1, ...fresh)
      else rows.splice(index + 1, 0, ...fresh)
      return { ...current, models: rows }
    })
  }

  function rowKeyDown(index: number, event: KeyboardEvent<HTMLInputElement>): void {
    if (event.key === 'Enter' && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
      event.preventDefault()
      addRow(index)
      return
    }
    if (
      event.key === 'Backspace' &&
      (form?.models[index] ?? '') === '' &&
      (form?.models.length ?? 0) > 1
    ) {
      event.preventDefault()
      removeRow(index)
      focusRow(Math.max(0, index - 1))
    }
  }

  /** 端点失焦：补名称建议；模型列表仍为空时自动抓一次（失败只给提示）。 */
  function baseUrlBlur(): void {
    touch('baseUrl')
    if (form === null) return
    const baseUrl = form.baseUrl.trim()
    if (form.mode === 'create' && form.name.trim() === '') {
      const suggestion = suggestProviderName(baseUrl)
      const taken = (providers ?? []).some((provider) => provider.name === suggestion)
      if (suggestion !== '' && !taken) patch({ name: suggestion })
    }
    if (!isEndpointUrl(baseUrl)) return
    if (normalizeModelRows(form.models).length > 0) return
    if (autoProbed.current === baseUrl) return
    autoProbed.current = baseUrl
    void fetchFromUrl(true)
  }

  async function save(): Promise<void> {
    if (form === null || saving) return
    setTouched({ name: true, baseUrl: true, apiKey: true, models: true })
    if (Object.keys(validateProviderForm(form, providers ?? [])).length > 0) return
    const name = form.name.trim()
    const baseUrl = form.baseUrl.trim()
    const payload: ProviderPayload = {
      name,
      base_url: baseUrl,
      models: normalizeModelRows(form.models),
      // 编辑时留空 = 保留库里的旧 key（服务端合并）；显式清空发 null；fake 行不带 key。
      ...(isFakeBaseUrl(baseUrl)
        ? {}
        : form.clearKey
          ? { api_key: null }
          : { api_key: form.apiKey }),
    }
    setSaving(true)
    setFormError(null)
    try {
      if (form.mode === 'create') {
        await create(payload)
        setAction({ ok: true, text: `已创建 ${name}` })
      } else {
        await update(name, payload)
        setAction({ ok: true, text: `已更新 ${name}` })
      }
      setForm(null)
      await reload()
    } catch (failure) {
      setFormError(errorText(failure))
    } finally {
      setSaving(false)
    }
  }

  async function act(text: string, run: () => Promise<unknown>, row?: string): Promise<void> {
    if (row === undefined) setDefaultBusy(true)
    else setRowBusy(row)
    setAction(null)
    try {
      await run()
      setAction({ ok: true, text })
      await reload()
      await reloadDefaults()
    } catch (failure) {
      setAction({ ok: false, text: errorText(failure) })
    } finally {
      setDefaultBusy(false)
      setRowBusy(null)
    }
  }

  /**
   * 从 URL 抓取模型：打表单里当前的端点——编辑态若端点或密钥与库内不同（新建态
   * 恒同）走草稿探测（只带明文 key，草稿路由不解析环境变量），否则走库内行探测
   * （带已存 key）。显式抓取整单替换草稿（去重、保持抓取顺序，保存才落库）；自动
   * 抓取只在列表仍为空时落地，失败只给提示。失败绝不动草稿（绝不把失败呈现成空
   * 列表）。
   */
  async function fetchFromUrl(auto: boolean): Promise<void> {
    if (form === null || fetching) return
    const baseUrl = form.baseUrl.trim()
    if (!isEndpointUrl(baseUrl)) return
    const key = form.apiKey.trim()
    const stored =
      form.mode === 'edit' &&
      baseUrl === form.storedBaseUrl.trim() &&
      key === '' &&
      !form.clearKey
    setFetching(true)
    if (!auto) {
      setFormError(null)
      setFetchNote(null)
    }
    setFetchHint(null)
    try {
      const models = stored
        ? (await fetchModels(form.name)).models
        : (
            await probeDraft({
              base_url: baseUrl,
              ...(key !== '' ? { api_key: key } : {}),
            })
          ).models
      const ids = normalizeModelRows(models)
      const latest = formRef.current
      if (latest === null || latest.baseUrl.trim() !== baseUrl) {
        setFetchHint('端点已变更，已丢弃抓取结果')
        return
      }
      if (auto && normalizeModelRows(latest.models).length > 0) return
      setForm((current) => {
        if (current === null || current.baseUrl.trim() !== baseUrl) return current
        if (auto && normalizeModelRows(current.models).length > 0) return current
        return { ...current, models: ids.length > 0 ? ids : auto ? current.models : [''] }
      })
      setFetchNote(`已从 URL 抓取 ${ids.length} 个模型（保存后才写入）`)
    } catch (failure) {
      // 草稿原样不动；原因已由后端净化（状态码/类别，绝无 key 材料）。
      if (auto) setFetchHint(`自动抓取失败：${errorText(failure)}`)
      else setFormError(errorText(failure))
    } finally {
      setFetching(false)
    }
  }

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
        {writable && defaults.provider ? (
          <Button
            size="small"
            loading={defaultBusy}
            onClick={() => void act('已清除默认', () => clearDefault())}
          >
            清除默认
          </Button>
        ) : null}
      </Space>
      {error !== null ? <LoadError message={error} /> : null}
      {action !== null ? (
        <Alert type={action.ok ? 'success' : 'error'} showIcon title={action.text} />
      ) : null}
      {providers === null && error === null ? <Spin /> : null}
      {providers?.length === 0 && configProviders.length === 0 ? (
        <Empty description="还没有 provider" />
      ) : null}
      {providers?.map((provider) => {
        const isDefault = defaults.provider === provider.name
        const busyRow = rowBusy === provider.name
        const shownModels = provider.models.slice(0, 5)
        const hiddenModels = provider.models.length - shownModels.length
        const pinDefault = (model?: string): void => {
          void act(
            `已设为默认 ${provider.name}`,
            () =>
              setDefault({
                provider: provider.name,
                // 模型显式随行下发：服务端在 model 缺省时存 null，读面就看不到具体模型。
                ...(model === undefined || model === '' ? {} : { model }),
              }),
            provider.name,
          )
        }
        return (
          <div key={provider.name} className={styles.row}>
            <div>
              <strong
                className={writable ? styles.rowName : undefined}
                role={writable ? 'button' : undefined}
                tabIndex={writable ? 0 : undefined}
                onClick={writable ? () => openEdit(provider) : undefined}
                onKeyDown={
                  writable
                    ? (event) => {
                        if (event.key === 'Enter' || event.key === ' ') {
                          event.preventDefault()
                          openEdit(provider)
                        }
                      }
                    : undefined
                }
              >
                {provider.name}
              </strong>{' '}
              <Tag color={provider.api_key_configured ? 'green' : 'default'}>
                {provider.api_key_configured ? '已配 key' : '未配 key'}
              </Tag>
              {provider.usable ? null : <Tag color="red">不可用</Tag>}
              {isDefault ? <Tag color="blue">默认</Tag> : null}
              <span className={styles.meta}>{provider.base_url || '无 base URL'}</span>
              {provider.reason ? <div className={styles.meta}>{provider.reason}</div> : null}
              <div className={styles.chips}>
                {shownModels.map((model) => (
                  <Tag key={model}>{model}</Tag>
                ))}
                {hiddenModels > 0 ? <Tag>+{hiddenModels}</Tag> : null}
              </div>
            </div>
            {writable ? (
              <Space size={4}>
                <Button size="small" loading={busyRow} onClick={() => openEdit(provider)}>
                  编辑
                </Button>
                {provider.models.length > 1 ? (
                  <Dropdown
                    trigger={['click']}
                    menu={{
                      items: provider.models.map((model) => ({ key: model, label: model })),
                      onClick: ({ key }) => pinDefault(key),
                    }}
                  >
                    <Button
                      size="small"
                      disabled={!provider.usable || isDefault}
                      loading={busyRow}
                    >
                      设为默认
                    </Button>
                  </Dropdown>
                ) : (
                  <Button
                    size="small"
                    disabled={!provider.usable || isDefault}
                    loading={busyRow}
                    onClick={() => pinDefault(provider.models[0])}
                  >
                    设为默认
                  </Button>
                )}
                <Popconfirm
                  title={`删除 provider ${provider.name}？`}
                  okText="确认删除"
                  cancelText="取消"
                  onConfirm={() =>
                    void act(`已删除 ${provider.name}`, () => remove(provider.name), provider.name)
                  }
                >
                  <Button size="small" danger loading={busyRow}>
                    删除
                  </Button>
                </Popconfirm>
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
            <span className={styles.meta}>{provider.base_url ?? '无 base URL'}</span>
          </div>
        </div>
      ))}

      <Modal
        open={form !== null}
        title={form?.mode === 'edit' ? `编辑 provider：${form.name}` : '新建 provider'}
        okText={form?.mode === 'edit' ? '保存' : '创建'}
        cancelText="取消"
        mask={{ closable: false }}
        confirmLoading={saving}
        onCancel={() => setForm(null)}
        onOk={() => void save()}
      >
        {form !== null ? (
          <div
            className={styles.form}
            onKeyDown={(event) => {
              if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
                event.preventDefault()
                void save()
              }
            }}
          >
            <div className={styles.field}>
              <label className={styles.fieldHead} htmlFor="provider-name">
                <Typography.Text strong>名称</Typography.Text>
                {form.mode === 'create' ? (
                  <Typography.Text type="danger">*</Typography.Text>
                ) : (
                  <Typography.Text type="secondary">不可改名</Typography.Text>
                )}
              </label>
              <Input
                id="provider-name"
                aria-label="provider 名称"
                placeholder="名称"
                disabled={form.mode === 'edit'}
                status={shownError('name') === undefined ? undefined : 'error'}
                value={form.name}
                onChange={(event) => patch({ name: event.target.value })}
                onBlur={() => touch('name')}
              />
              {shownError('name') === undefined ? null : (
                <Typography.Text type="danger">{shownError('name')}</Typography.Text>
              )}
            </div>
            <div className={styles.field}>
              <label className={styles.fieldHead} htmlFor="provider-base-url">
                <Typography.Text strong>Base URL</Typography.Text>
                <Typography.Text type="danger">*</Typography.Text>
              </label>
              <Input
                id="provider-base-url"
                aria-label="Base URL"
                placeholder="https://api.anthropic.com 或 fake://"
                status={shownError('baseUrl') === undefined ? undefined : 'error'}
                value={form.baseUrl}
                onChange={(event) => patch({ baseUrl: event.target.value })}
                onBlur={baseUrlBlur}
              />
              {shownError('baseUrl') === undefined ? null : (
                <Typography.Text type="danger">{shownError('baseUrl')}</Typography.Text>
              )}
            </div>
            {isFakeBaseUrl(form.baseUrl) ? null : (
              <div className={styles.field}>
                <div className={styles.fieldHead}>
                  <label htmlFor="provider-api-key">
                    <Typography.Text strong>API Key</Typography.Text>
                  </label>
                  {form.mode === 'edit' ? (
                    <Tag
                      color={!form.clearKey && form.storedKeyConfigured ? 'green' : 'default'}
                    >
                      {form.clearKey
                        ? '保存后清空'
                        : form.storedKeyConfigured
                          ? '已配置'
                          : '未配置'}
                    </Tag>
                  ) : null}
                  {form.mode === 'edit' && form.storedKeyConfigured && !form.clearKey ? (
                    <Button
                      size="small"
                      type="text"
                      danger
                      onClick={() => patch({ clearKey: true, apiKey: '' })}
                    >
                      清空密钥
                    </Button>
                  ) : null}
                  {form.clearKey ? (
                    <Button size="small" type="text" onClick={() => patch({ clearKey: false })}>
                      撤销
                    </Button>
                  ) : null}
                </div>
                <Input.Password
                  id="provider-api-key"
                  aria-label="API Key"
                  placeholder={
                    form.clearKey
                      ? '保存后清空已存密钥'
                      : form.mode === 'edit'
                        ? '留空 = 保留已存密钥'
                        : '可留空 = 匿名'
                  }
                  status={shownError('apiKey') === undefined ? undefined : 'error'}
                  value={form.apiKey}
                  onChange={(event) => patch({ apiKey: event.target.value, clearKey: false })}
                />
                {shownError('apiKey') === undefined ? null : (
                  <Typography.Text type="danger">{shownError('apiKey')}</Typography.Text>
                )}
              </div>
            )}
            <div className={styles.modelsBlock}>
              <div className={styles.modelsHead}>
                <Typography.Text strong>模型</Typography.Text>
                <Typography.Text type="secondary">首条即默认</Typography.Text>
                {form.baseUrl.trim() !== '' ? (
                  <Button size="small" loading={fetching} onClick={() => void fetchFromUrl(false)}>
                    从 URL 抓取模型
                  </Button>
                ) : null}
                {form.baseUrl.trim() !== '' && normalizeModelRows(form.models).length > 0 ? (
                  <Typography.Text type="secondary">抓取会覆盖当前列表</Typography.Text>
                ) : null}
                <Button size="small" onClick={() => addRow()}>
                  添加模型
                </Button>
              </div>
              <div className={styles.modelRows} role="group" aria-label="模型列表">
                {form.models.map((row, index) => (
                  <div className={styles.modelRow} key={index}>
                    {index === 0 ? (
                      <Tag color="blue" className={styles.modelMark}>
                        默认
                      </Tag>
                    ) : (
                      <Button
                        size="small"
                        type="text"
                        className={styles.modelMark}
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => makeDefault(index)}
                      >
                        设为默认
                      </Button>
                    )}
                    <Input
                      ref={(node) => {
                        rowRefs.current[index] = node
                      }}
                      aria-label="模型 id"
                      placeholder="模型 id"
                      status={
                        shownError('models') === undefined && !duplicateRows.has(index)
                          ? undefined
                          : 'error'
                      }
                      value={row}
                      onChange={(event) => setRow(index, event.target.value)}
                      onPaste={(event) => pasteRow(index, event)}
                      onBlur={() => {
                        touch('models')
                        splitRow(index)
                      }}
                      onKeyDown={(event) => rowKeyDown(index, event)}
                    />
                    <Button
                      size="small"
                      type="text"
                      danger
                      aria-label="删除模型"
                      onMouseDown={(event) => event.preventDefault()}
                      onClick={() => removeRow(index)}
                    >
                      删除
                    </Button>
                  </div>
                ))}
              </div>
              {shownError('models') === undefined ? null : (
                <Typography.Text type="danger">{shownError('models')}</Typography.Text>
              )}
              {duplicateRows.size > 0 ? (
                <Typography.Text type="warning">
                  有重复的模型 id，保存时只保留一条
                </Typography.Text>
              ) : null}
              {isFakeBaseUrl(form.baseUrl) ? (
                <Typography.Text type="secondary">
                  可留空 = 使用内置 fake-provider；抓取回场景模型
                </Typography.Text>
              ) : null}
              {fetchNote === null ? null : (
                <Typography.Text type="secondary">{fetchNote}</Typography.Text>
              )}
              {fetchHint === null ? null : (
                <Typography.Text type="secondary">{fetchHint}</Typography.Text>
              )}
            </div>
            {formError !== null ? (
              <Alert className={styles.probeError} type="error" showIcon title={formError} />
            ) : null}
          </div>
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
  /** 编辑态的存量参数（形态切回「保持现有启动定义」时原样回填）。 */
  storedArgs: string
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
      storedArgs: '',
      workDir: '',
    })
  }

  function openEdit(agent: AgentKindInfo): void {
    setFormError(null)
    const storedArgs = (agent.args ?? []).join(' ')
    // 存量启动定义如实预填：非 opencode 预设的 agent 落在「自定义 ACP 命令」
    // （命令框 = path + 全部参数），否则切到该形态保存会把库里的 argv[0]
    // 覆盖成 opencode。
    const custom = Boolean(agent.path_raw) && agent.path_raw !== 'opencode'
    setForm({
      mode: 'edit',
      id: agent.id,
      display: agent.display_raw ?? (agent.display !== agent.id ? agent.display : ''),
      shape: custom ? 'custom' : 'keep',
      command: [agent.path_raw ?? '', ...(agent.args ?? [])].filter(Boolean).join(' '),
      args: custom ? '' : storedArgs,
      storedArgs,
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
              onChange={(value) => {
                const shape = value as AgentForm['shape']
                // 编辑态切形态时参数只留一份：keep 回填存量参数；custom 的参数
                // 在命令框里、opencode 预设自带 `acp` 基线——否则同一份参数会
                // 被写两遍。
                setForm(
                  form.mode === 'edit'
                    ? { ...form, shape, args: shape === 'keep' ? form.storedArgs : '' }
                    : { ...form, shape },
                )
              }}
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
