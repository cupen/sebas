## REMOVED Requirements

### Requirement: Recipe install prerequisites are declared and enforced

**Reason**: 唯一声明运行时前置的配方是 pi（`node >= 22.19.0`）；pi 与 claude 配方随本次 change 退役，留下的 `opencode` 配方不声明任何前置，该机制不再有使用者。

**Migration**: 前置解析随 pi 配方一并移除。日后若有配方需要运行时前置，再把该要求与解析一并恢复。

### Requirement: Agent catalog lives in the state store

**Reason**: 内置条目由 `native` 改名 `sebas`（BREAKING），原要求的 scenario 名 `native kernel is always present` 点名旧名，按工具规则改名必须退役旧标题。

**Migration**: 由新要求「Agent catalog lives in the state store with a built-in sebas entry」整体接替；目录归属与单写者提交纪律不变。

### Requirement: Agents are managed from the Settings modal

**Reason**: 创建/编辑表单的驱动形态收敛为 `opencode` 与自定义 ACP（`claude` / `pi` 形态退役），原要求的 `create a pi agent from the form` scenario 随之删除。

**Migration**: 由新要求「ACP agents are managed from the Settings modal」整体接替；存储 driver tag 收敛为 `acp`，增删改语义不变。

### Requirement: Known agents are installable from Settings

**Reason**: 安装配方清单收敛为 `opencode`（claude / pi 配方退役），`pi 一键安装到私有前缀` scenario 随之删除，运行时前置条款指向的要求也已整体退役。

**Migration**: 由新要求「The opencode agent is installable from Settings」整体接替；私有前缀安装、npm 缺失与未知配方的 typed 拒绝语义不变。

### Requirement: Installing an agent seeds its catalog entry

**Reason**: 只剩 `opencode` 配方会播种目录行（claude / pi 配方退役），`pi 安装后目录行以 pi 驱动就绪` scenario 随之删除。

**Migration**: 由新要求「Installing the opencode agent seeds its catalog entry」整体接替；「已创建 / 已存在未改动」的应答语义不变。

## ADDED Requirements

### Requirement: Agent catalog lives in the state store with a built-in sebas entry

The settings database SHALL own the agent catalog: each user-manageable agent is a row in the `agents` table (id, driver tag, launch definition, display name, provenance, timestamps), and the built-in `sebas` entry SHALL always appear in the catalog without being stored or deletable. Agent definitions SHALL be served to their consumers in-process from that store, and agent mutations SHALL commit through the same single-writer store discipline as the other settings.db tables.

#### Scenario: sebas agent is always present

- **WHEN** the agent catalog is listed while the agents table is empty
- **THEN** the catalog contains exactly the `sebas` entry, marked built-in and non-deletable

#### Scenario: agents survive restart

- **WHEN** an agent is created through the UI and the workbench process restarts
- **THEN** the agent is still listed with the same definition (persisted in the state store, not process memory)

### Requirement: ACP agents are managed from the Settings modal

The Settings modal SHALL expose an `Agents` section listing the built-in `sebas` entry (view-only) and every agents-store row with edit and delete actions. The create/edit form SHALL offer driver shapes `opencode` (ACP command prefilled) and custom ACP (arbitrary command argv); stored definitions SHALL use the driver tag `acp`. Deleting an agent SHALL be a confirmed action and SHALL NOT affect already-created sessions.

#### Scenario: create an opencode agent without restart

- **WHEN** the operator adds an `opencode` agent via the form and saves
- **THEN** the new agent is selectable in the create-session dialog immediately, without restarting any process

#### Scenario: edit updates the catalog live

- **WHEN** the operator edits an agent's display name or launch command and saves
- **THEN** the catalog endpoint and the create-session dialog reflect the change without a restart

#### Scenario: delete removes the agent for new sessions only

- **WHEN** the operator deletes an agent that has an active session
- **THEN** the active session keeps working to the end of its lifecycle, and the agent disappears from the catalog and the create-session dialog

### Requirement: The opencode agent is installable from Settings

Settings 的 Agents 分区 SHALL 呈现一个封闭的内置安装配方清单（`opencode`，npm 包为 `opencode-ai`），每条配方 SHALL 复用目录的可达性探测口径呈现状态（探测对象含配方 bin 名与 sebas 私有安装前缀），未探测到对应可执行时 SHALL 提供安装动作。安装 SHALL 由 WebUI 后端以操作员环境的 npm 执行并落进 sebas home 下的私有前缀目录（`agent-tools/<recipe>`），SHALL NOT 要求特权、SHALL NOT 改写操作员的全局 npm 环境。npm 不在 PATH 时安装请求 SHALL 以携带最小指引的失败应答如实拒绝；安装进程失败时 SHALL 呈现失败原因摘要且 SHALL NOT 创建目录行。同一配方的重复安装 SHALL 等价于升级到最新版（幂等重装，无独立升级面）。安装请求携带清单之外的 recipe 时 SHALL 以 typed 拒绝应答，且 SHALL NOT 发起任何子进程。

#### Scenario: 一键安装到私有前缀

- **WHEN** `opencode` 的 bin 不可达且操作员的 npm 在 PATH，操作员在 Agents 分区对 opencode 配方点「安装」
- **THEN** 包被安装进 sebas home 下的 `agent-tools/opencode` 前缀，应答携带最终 bin 的绝对路径与探测到的版本，目录刷新后 opencode 行可达

#### Scenario: npm 缺失诚实报错

- **WHEN** npm 不在 PATH 时发起安装请求
- **THEN** 请求失败并说明 npm 未安装与最小指引（安装 Node.js/npm 后重试），agents 目录无任何变化

#### Scenario: 安装失败不落半成品

- **WHEN** npm 进程以非零退出（如网络不可达、registry 拒绝）
- **THEN** 应答携带 npm stderr 摘要，不创建 agents store 行、不报告安装成功

#### Scenario: 未知配方是 typed 拒绝

- **WHEN** 安装请求携带清单之外的 recipe 名
- **THEN** 以 typed 拒绝应答，不 spawn 任何子进程

#### Scenario: 重复安装即升级

- **WHEN** 对此前已安装成功的配方再次发起安装
- **THEN** 重装为最新版并成功，无冲突报错，目录刷新后版本为新探测值

### Requirement: Installing the opencode agent seeds its catalog entry

安装成功后，若按 spawn 解析口径（agents store ∪ config 注册表）该配方 id 尚无定义，系统 SHALL 自动创建一条标准 agents store 行并经 agents 目录的既有单写者提交路径落库：`opencode` 配方用 acp 驱动且参数首词为 `acp`，path SHALL 指向私有前缀 bin 的绝对路径。该 id 已有定义（store 行或 config 条目）时 SHALL 保持原定义不动，且应答 SHALL 如实区分「已创建」与「已存在未改动」。

#### Scenario: 全新安装后目录行就绪

- **WHEN** opencode 安装成功且 store 与 config 均无 opencode 定义
- **THEN** agents 目录出现新的 opencode 行（acp 驱动、path 指向私有前缀 bin），可达，新建会话对话框无需重启任何进程即可选用

#### Scenario: 已有定义不被覆盖

- **WHEN** opencode 安装成功但操作员已在 store 手工维护 opencode 行（自定义 path）
- **THEN** 原 opencode 行保持不变，应答标记该定义已存在未改动

#### Scenario: config 种子定义同受尊重

- **WHEN** config.toml 存在 `[acp.agents.opencode]` 条目而 store 无该行时安装成功
- **THEN** 不创建 store 行（该 id 已有定义），应答标记已存在未改动

## MODIFIED Requirements

### Requirement: Store-row reachability probe honors absolute paths

The agent catalog probe SHALL treat an agent command whose first element is an absolute path (forward- or backslash-separated) as a direct file-existence check, identically for config-seeded rows and Settings-store rows. A store-row agent whose binary exists and is spawnable SHALL be reported reachable, and SHALL be selectable in the new-session dialog without a restart. The probe MUST NOT report `command not found` for a path that exists on disk.

#### Scenario: GUI-created agent with an absolute Windows path is reachable

- **WHEN** an operator creates an agent in Settings → Agents with the binary path `C:/<repo>/target/debug/fake-acp-agent.exe` (or the backslash form), where the file exists
- **THEN** the catalog row shows the reachable badge (no `command not found` cause)
- **AND** the agent appears enabled in the new-session dialog's agent dropdown immediately, without a core restart

#### Scenario: Unreachable guidance names the failing surface

- **WHEN** an agent is reported unreachable because its binary cannot be resolved
- **THEN** the new-session dialog's guidance for that agent directs the operator to Settings → Agents (the binary path surface)
- **AND** only a model/credential-caused unavailability (the built-in `sebas` agent without provider credentials) directs to Settings → Models
