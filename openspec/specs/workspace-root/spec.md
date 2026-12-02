# workspace-root Specification

## Purpose
定义工作区根目录（workspace root）：工作台所在机器的项目目录 containment 边界，约定其取值解析顺序与路径范围判定语义，供 WebUI 项目面引用。

## Requirements

### Requirement: Workspace root 的解析顺序

每台机器 SHALL 恰有一个生效的 workspace root，按以下顺序解析：`SEBAS_WORKSPACE_ROOT` 环境变量 > 本机配置项 > 回退进程当前工作目录。当回退到进程当前工作目录时，进程 SHALL 在启动时输出一条告警日志，提示显式配置 workspace root。workspace root SHALL 始终存在（不存在「未启用约束」的运行形态）。

#### Scenario: 环境变量优先

- **WHEN** 进程环境设置了 `SEBAS_WORKSPACE_ROOT` 且配置文件也配置了 workspace root
- **THEN** 生效的是环境变量指向的目录，且不输出回退告警

#### Scenario: 配置项次之

- **WHEN** 环境变量未设置且配置文件配置了 workspace root
- **THEN** 生效的是配置项指向的目录，且不输出回退告警

#### Scenario: 回退当前目录并告警

- **WHEN** 环境变量与配置项均未提供 workspace root
- **THEN** 生效的是进程当前工作目录，且启动日志包含一条要求显式配置的告警

### Requirement: 范围判定是规范化且 fail-closed 的

范围判定 SHALL 把候选路径与 workspace root 都解析到真实路径（canonicalize）后做逐分量前缀比较。候选路径无法解析时 SHALL 判为越界；workspace root 自身无法解析时 SHALL 判定一切候选路径越界（fail-closed）。符号链接逃逸（根内路径经链接指向根外）SHALL 判为越界。判定拒绝 SHALL 面向操作者呈现具体的拒绝原因（如「路径在 workspace root 之外」「路径不存在」），注册界面 SHALL 在给出原因的同时保持提交控件禁用，不允许只禁用不解释。

#### Scenario: 符号链接逃逸被拒绝

- **WHEN** workspace root 内的某个目录是指向根外目标的符号链接
- **AND** 以该目录作为项目路径发起注册或打开
- **THEN** 判定为越界并被拒绝

#### Scenario: 相对路径穿越被拒绝

- **WHEN** 候选路径携带 `..` 分量且解析后落在 workspace root 之外
- **THEN** 判定为越界

#### Scenario: 无法解析即越界

- **WHEN** 候选路径不存在或无法 canonicalize
- **THEN** 判定为越界（与确定的越界同罪，不区分文案）

#### Scenario: 手填越界路径给出禁用原因

- **WHEN** 操作者在注册界面手填一个 workspace root 之外（或不存在）的路径
- **THEN** 界面在路径输入下方显示具体禁用原因，且提交控件保持禁用

### Requirement: 每台机器各自生效、互不影响

workspace root SHALL 是每台机器独立的；本期只有工作台所在的一台机器：工作台以自己的 root 约束本机项目面。任何其他机器上的同名配置 SHALL NOT 影响本机判定。

#### Scenario: 节点根与主控根不同

- **WHEN** 操作员为工作台配置 workspace root `/home/op/work`
- **THEN** 判定仅以 `/home/op/work` 为界；本期不存在执行节点，其他机器上可能存在的 root 取值不参与判定

#### Scenario: 节点未配置不影响主控

- **WHEN** 工作台未显式配置 workspace root
- **THEN** 工作台回退到其自身当前工作目录并在启动时告警，判定不依赖任何其他机器的取值

### Requirement: Project registry is persisted in the core state store

The project registry SHALL be persisted in the workbench's state store, which SHALL be its only authority. Only the workbench process SHALL write the registry; every other surface SHALL read and mutate it through the state methods. No separate project-registry file SHALL be written or read.

#### Scenario: a remote project survives a restart

- **WHEN** a project is added and the workbench process restarts
- **THEN** the project is present in the registry
- **AND** it was read from the state store, not from a file

#### Scenario: local and remote projects share one store

- **WHEN** several projects are registered
- **THEN** all of them are read from the state store in one listing
- **AND** no project entry is read from a separate file

#### Scenario: no project-registry file is written

- **WHEN** projects are added, renamed, reordered, or removed
- **THEN** no project-registry file is created or modified on disk

#### Scenario: placement is honoured from the persisted registry

- **WHEN** the registry is read after a restart
- **THEN** each entry's persisted placement is taken from the store
- **AND** every entry in this phase is placed on the workbench host itself

#### Scenario: a local project keeps its existing serialized spelling

- **WHEN** a project is listed through any surface
- **THEN** its persisted placement serializes exactly as it did before this change
- **AND** a client that does not care about placement sees an unchanged shape

### Requirement: Project surfaces degrade honestly when the store is unreachable

A surface that renders projects SHALL present an explicit unavailable state naming the cause when the state store cannot be read. It SHALL NOT fall back to a file-derived project list, and SHALL NOT present a file-derived or previously cached list as the current registry. Mutating entries SHALL be disabled while the store is unavailable.

#### Scenario: unreachable store shows unavailable, not a file

- **WHEN** the state store cannot be opened or read and a project surface is opened
- **THEN** it presents an explicit unavailable state with the cause
- **AND** it does not show a project list read from a file

#### Scenario: mutations are disabled while unavailable

- **WHEN** the store is unavailable
- **THEN** project add, rename, reorder, and remove entry points are disabled
- **AND** no local file is written as a substitute

#### Scenario: recovery restores the registry

- **WHEN** the store becomes readable again
- **THEN** the surface shows the registry read from the store
- **AND** the unavailable state is cleared

### Requirement: A project record has one canonical shape

A project record SHALL have exactly one canonical definition, used for both its persisted form and its wire form. A consumer SHALL NOT re-list the record's fields in a parallel declaration, and the two forms SHALL NOT diverge: the set of fields and their serialized names SHALL be stated in one place and pinned by a test, so that adding a field cannot update only one side.

#### Scenario: storage and wire shapes cannot drift

- **WHEN** a field is added to, removed from, or renamed in the project record
- **THEN** the change is made in the single definition
- **AND** the pinning test reflects both the persisted and the wire form, so a one-sided change fails

#### Scenario: no parallel field listing remains

- **WHEN** the workspace is searched for declarations of a project record
- **THEN** exactly one definition exists for the shared fields
- **AND** no consumer carries a hand-written field-by-field copy of it

#### Scenario: presentation-only fields stay out of the record

- **WHEN** a surface needs a display-only field (such as a computed label)
- **THEN** that field is produced by a conversion from the canonical record rather than added to it
- **AND** the record does not grow to carry presentation concerns
