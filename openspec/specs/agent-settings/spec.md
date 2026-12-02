# agent-settings Specification

## Purpose
Settings 里的 agent 目录管理：agent 定义住进 settings.db 并经 UI 全权增删改，config.toml 降级为种子源，agent 增删改免重启即时生效，builtIn（native，即 sebas agent）恒在。

## Requirements

### Requirement: Agent catalog lives in the state store

The settings database SHALL own the agent catalog: each user-manageable agent is a row in the `agents` table (id, driver tag, launch definition, display name, provenance, timestamps), and the built-in `native` kernel SHALL always appear in the catalog without being stored or deletable. Agent definitions SHALL be delivered to consumers as the `agents` snapshot domain over the core channel, and agent mutations SHALL commit through the same single-writer store discipline as the other settings.db tables.

#### Scenario: native kernel is always present

- **WHEN** the agent catalog is listed while the agents table is empty
- **THEN** the catalog contains exactly the `native` entry, marked built-in and non-deletable

#### Scenario: agents survive restart

- **WHEN** an agent is created through the UI and the processes restart
- **THEN** the agent is still listed with the same definition (persisted in the state store, not process memory)

### Requirement: Config agents seed the store

On startup the loader SHALL import `[acp.agents.<id>]` entries from config.toml into the agents store for ids that do not exist there yet (idempotent seeding). An id already present in the store SHALL NOT be overwritten by config — the store wins — and the loader SHALL log a startup notice naming the Settings surface for ignored entries. Config seeding SHALL NOT introduce a config writer: the UI SHALL NOT write back to config.toml.

#### Scenario: first startup imports config agents

- **WHEN** a fresh state directory starts with `[acp.agents.claude]` in config.toml
- **THEN** the agents store contains a `claude` row with the same launch definition, and `GET /api/agents` lists it

#### Scenario: store wins on the same id

- **WHEN** config.toml declares `[acp.agents.claude]` but the agents store already holds an edited `claude` row
- **THEN** startup keeps the store row unchanged and logs a notice that the config entry is ignored in favour of the Settings-managed one

#### Scenario: reseeding is idempotent

- **WHEN** the same config starts against a state directory it already seeded
- **THEN** the second startup creates no duplicate rows and changes nothing

### Requirement: Agents are managed from the Settings modal

The Settings modal SHALL expose an `Agents` section listing the built-in `native` entry (view-only) and every agents-store row with edit and delete actions. The create/edit form SHALL offer driver shapes `claude` (binary path, default `claude`), `pi` (binary path default `pi`，另含 sessions 目录字段，镜像 claude 形态), `opencode` (ACP command prefilled), and custom ACP (arbitrary command argv); stored definitions SHALL use the existing driver tags (`claude` | `acp` | `pi`). Deleting an agent SHALL be a confirmed action and SHALL NOT affect already-created sessions.

#### Scenario: create an opencode agent without restart

- **WHEN** the operator adds an `opencode` agent via the form and saves
- **THEN** the new agent is selectable in the create-session dialog immediately, without restarting any process

#### Scenario: create a pi agent from the form

- **WHEN** the operator adds a `pi` agent via the form（driver 形态选 pi，填二进制路径与 sessions 目录）并保存
- **THEN** the stored row carries driver tag `pi`, and a session created with it spawns via the Pi driver without restart

#### Scenario: edit updates the catalog live

- **WHEN** the operator edits an agent's display name or launch command and saves
- **THEN** the catalog endpoint and the create-session dialog reflect the change without a restart

#### Scenario: delete removes the agent for new sessions only

- **WHEN** the operator deletes an agent that has an active session
- **THEN** the active session keeps working to the end of its lifecycle, and the agent disappears from the catalog and the create-session dialog

### Requirement: Spawn resolves agents dynamically

Session spawn SHALL resolve the requested agent id at spawn time from the union of the config-seeded registry and the agents store — an id absent from the config registry SHALL be resolved from the store and spawned with the stored definition. `sebas agent-kinds list` and the webui catalog SHALL report the union, each with honest reachability probing (command presence, version when available).

#### Scenario: store-only agent spawns

- **WHEN** a session is created with an agent id that exists only in the agents store
- **THEN** the session spawns with the stored definition and completes turns like any config-defined agent

#### Scenario: unknown agent is a typed rejection

- **WHEN** a session is created with an agent id present in neither the registry nor the store
- **THEN** the request is rejected with a typed unknown-agent error naming the id

### Requirement: Deleting an agent clears project defaults

When an agent is deleted and a project's remembered default agent refers to it, that project default SHALL be cleared (creation falls back to the catalog's normal default selection) instead of leaving a dangling reference. The delete confirmation SHALL state the consequences in unambiguous copy: each clause SHALL read as a complete sentence with consistent spacing, so phrases like「在创建会话下拉中立即可见」cannot be misread across a line/word boundary (the confirmation names the agent, states that existing sessions run to natural completion, that referring project defaults are cleared, and that the agent disappears from the creation dropdown immediately).

#### Scenario: project default is cleared on delete

- **WHEN** the operator deletes agent `opencode` which is project P's remembered default agent
- **THEN** project P's default agent is cleared, and the create-session dialog for P preselects by the normal fallback rule

#### Scenario: confirmation copy is unambiguous

- **WHEN** the operator opens the delete confirmation for an agent
- **THEN** the copy reads as complete, unambiguous sentences with consistent spacing, with no clause that can be misparsed (e.g. no「下拉 中立即可见」break)

### Requirement: Agent form covers spawn-critical fields

The agent create/edit form SHALL cover the spawn-critical fields (agent id, display name, driver/形态, binary path, sessions dir, work dir, launch args) and SHALL validate before save: a missing agent id (or a reserved id) SHALL surface a field-level error and block the save.

The form's validation and save SHALL read the values currently present in the fields: after the operator types a valid agent id (by keyboard or any trusted input path), a save attempt SHALL NOT report the field as empty while the rendered field displays a non-empty value. Saving a valid form SHALL create the agent in the store without a restart, and the form SHALL be re-openable afterwards: closing the form (save, cancel, or ✕) SHALL leave the settings modal able to open a fresh, empty create form again. A form that renders while its input fields fail to render, or that cannot be opened on a subsequent attempt after a prior open, is a violation.

#### Scenario: GUI-created agent is spawn-ready

- **WHEN** 操作员经设置表单以完整字段（含 sessions 目录、work 目录、参数）创建 agent 并用其开session
- **THEN** 会话以表单填写的目录与参数 spawn 成功并完成回合

#### Scenario: edit prefills display name

- **WHEN** 操作员打开已存有 display name 的 agent 的编辑表单
- **THEN** display name 字段回填存储值而非留空

#### Scenario: 保存读取表单实况值

- **WHEN** the operator opens the create-agent form, types a valid unique agent id plus a binary path, and clicks save
- **THEN** the agent is created (appears in the directory list, spawnable without restart) and no "agent id 必填" error is shown while the id field displays a value

#### Scenario: 表单可重复打开

- **WHEN** the operator closes the create-agent form (cancel or save) and clicks ＋新建 agent again in the same settings session
- **THEN** a fresh empty form opens with its input fields rendered and writable

### Requirement: Store-row reachability probe honors absolute paths

The agent catalog probe SHALL treat an agent command whose first element is an absolute path (forward- or backslash-separated) as a direct file-existence check, identically for config-seeded rows and Settings-store rows. A store-row agent whose binary exists and is spawnable SHALL be reported reachable, and SHALL be selectable in the new-session dialog without a restart. The probe MUST NOT report `command not found` for a path that exists on disk.

#### Scenario: GUI-created agent with an absolute Windows path is reachable

- **WHEN** an operator creates an agent in Settings → Agents with the binary path `C:/<repo>/target/debug/fake-claude.exe` (or the backslash form), where the file exists
- **THEN** the catalog row shows the reachable badge (no `command not found` cause)
- **AND** the agent appears enabled in the new-session dialog's agent dropdown immediately, without a core restart

#### Scenario: Unreachable guidance names the failing surface

- **WHEN** an agent is reported unreachable because its binary cannot be resolved
- **THEN** the new-session dialog's guidance for that agent directs the operator to Settings → Agents (the binary path surface)
- **AND** only a model/credential-caused unavailability (native kernel without provider credentials) directs to Settings → Models

### Requirement: Duplicate agent id is rejected with one consistent message

The agent creation form SHALL present exactly one outcome for an already-existing agent id: the save is rejected with a single visible error stating the id exists. The form MUST NOT simultaneously promise an overwrite (warning) while rejecting the save (error).

#### Scenario: Creating an agent with an existing id

- **WHEN** the operator submits the new-agent form with an id that already exists in the store
- **THEN** the save is rejected with one visible error naming the duplicate id
- **AND** no warning promising an overwrite is shown alongside the rejection

### Requirement: Known agents are installable from Settings

Settings 的 Agents 分区 SHALL 呈现一个封闭的内置安装配方清单（`claude`、`opencode` 与 `pi`，npm 包分别为 `@anthropic-ai/claude-code`、`opencode-ai` 与 `@earendil-works/pi-coding-agent`），每条配方 SHALL 复用目录的可达性探测口径呈现状态（探测对象含配方 bin 名与 sebas 私有安装前缀），未探测到对应可执行时 SHALL 提供安装动作。安装 SHALL 由 WebUI 后端以操作员环境的 npm 执行并落进 sebas home 下的私有前缀目录（`agent-tools/<recipe>`），SHALL NOT 要求特权、SHALL NOT 改写操作员的全局 npm 环境。npm 不在 PATH 时安装请求 SHALL 以携带最小指引的失败应答如实拒绝；安装进程失败时 SHALL 呈现失败原因摘要且 SHALL NOT 创建目录行。同一配方的重复安装 SHALL 等价于升级到最新版（幂等重装，无独立升级面）。安装请求携带清单之外的 recipe 时 SHALL 以 typed 拒绝应答，且 SHALL NOT 发起任何子进程。配方可声明运行时前置（见「Recipe install prerequisites are declared and enforced」），声明了前置的配方 SHALL 在启动安装进程前先满足该前置。

#### Scenario: 一键安装到私有前缀

- **WHEN** `claude` 的 bin 不可达且操作员的 npm 在 PATH，操作员在 Agents 分区对 claude 配方点「安装」
- **THEN** 包被安装进 sebas home 下的 `agent-tools/claude` 前缀，应答携带最终 bin 的绝对路径与探测到的版本，目录刷新后 claude 行可达

#### Scenario: pi 一键安装到私有前缀

- **WHEN** pi 的 bin 不可达、操作员的 npm 与满足前置的 node 均在 PATH，操作员对 pi 配方点「安装」
- **THEN** `@earendil-works/pi-coding-agent` 被安装进 `agent-tools/pi` 前缀，应答携带最终 `pi` bin 的绝对路径与探测到的版本，目录刷新后 pi 行可达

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

### Requirement: Installing an agent seeds its catalog entry

安装成功后，若按 spawn 解析口径（agents store ∪ config 注册表）该配方 id 尚无定义，系统 SHALL 自动创建一条标准 agents store 行并经 agents 目录的既有单写者提交路径落库：`claude` 配方用 claude 驱动，`opencode` 配方用 acp 驱动且参数首词为 `acp`，`pi` 配方用 pi 驱动（参数为空，`--mode rpc` 由驱动层拼装），path SHALL 指向私有前缀 bin 的绝对路径。该 id 已有定义（store 行或 config 条目）时 SHALL 保持原定义不动，且应答 SHALL 如实区分「已创建」与「已存在未改动」。

#### Scenario: 全新安装后目录行就绪

- **WHEN** opencode 安装成功且 store 与 config 均无 opencode 定义
- **THEN** agents 目录出现新的 opencode 行（acp 驱动、path 指向私有前缀 bin），可达，新建会话对话框无需重启任何进程即可选用

#### Scenario: pi 安装后目录行以 pi 驱动就绪

- **WHEN** pi 安装成功且 store 与 config 均无 pi 定义
- **THEN** agents 目录出现新的 pi 行（driver tag `pi`、参数为空、path 指向私有前缀 bin），新建会话对话框无需重启任何进程即可选用

#### Scenario: 已有定义不被覆盖

- **WHEN** claude 安装成功但操作员已在 store 手工维护 claude 行（自定义 path）
- **THEN** 原 claude 行保持不变，应答标记该定义已存在未改动

#### Scenario: config 种子定义同受尊重

- **WHEN** config.toml 存在 `[acp.agents.opencode]` 条目而 store 无该行时安装成功
- **THEN** 不创建 store 行（该 id 已有定义），应答标记已存在未改动

### Requirement: Recipe install prerequisites are declared and enforced

安装配方 SHALL 能声明一个可选的运行时前置（当前只有 Node 版本下限这一种形态），pi 配方 SHALL 声明 `node >= 22.19.0`，claude 与 opencode 配方 SHALL NOT 声明前置。安装请求到达时，系统 SHALL 在启动 npm 安装进程之前先解析该前置：前置要求 node 时，node 不在 PATH SHALL 以 typed 拒绝应答并给出安装 Node.js 的最小指引；node 版本低于配方声明的下限 SHALL 以 typed 拒绝应答并给出升级到该版本（或更高）的最小指引。任一前置不满足时 SHALL NOT 发起安装子进程、SHALL NOT 创建目录行、SHALL NOT 改动 agents 目录。未声明前置的配方 SHALL 完全跳过前置解析，行为与既有一致。

#### Scenario: node 缺失拒绝并给指引

- **WHEN** node 不在 PATH 时对 pi 配方发起安装请求
- **THEN** 应答为 typed 拒绝，说明需要 Node.js（含版本下限 22.19.0）与最小安装指引，且未发起 npm 安装、agents 目录无任何变化

#### Scenario: node 版本不足拒绝并给升级指引

- **WHEN** PATH 上的 node 版本低于 22.19.0 时对 pi 配方发起安装请求
- **THEN** 应答为 typed 拒绝，点明当前探测到的版本与所需下限 22.19.0，且未发起 npm 安装、agents 目录无任何变化

#### Scenario: 前置满足则正常安装

- **WHEN** PATH 上的 node 版本不低于 22.19.0 时对 pi 配方发起安装请求
- **THEN** 前置检查通过，安装照常进行（与「pi 一键安装到私有前缀」一致）

#### Scenario: 无前置配方不受影响

- **WHEN** 对 claude 或 opencode 配方发起安装请求，而 PATH 上的 node 缺失或版本偏低
- **THEN** 不做任何 Node 前置检查，安装行为与该 change 之前逐字一致
