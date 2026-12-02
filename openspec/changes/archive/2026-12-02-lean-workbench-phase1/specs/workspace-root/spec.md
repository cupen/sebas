## MODIFIED Requirements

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
