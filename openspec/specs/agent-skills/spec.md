# agent-skills Specification

## Purpose

Covers the operator-level agent-skill store that sebas owns on the local
machine: a single on-disk repository in agentskills format, the surfaces
used to manage it (CLI + webui), and the manual projection that mirrors
the store into each agent backend's consumption directory under explicit
ownership semantics.

## Requirements

### Requirement: On-disk skill store in agentskills format

The system SHALL treat one directory (default `~/.agents/skills/`, overridable via config) as the operator-level skill store, where each entry is a skill in the universal agentskills format: a directory named by the skill slug, containing a `SKILL.md` with required frontmatter fields (`name`, `description`) and optionally any number of sibling attachment files.

#### Scenario: List view reads the store directory

- **WHEN** the store directory contains `beads/SKILL.md` and `my-deploy/SKILL.md` (plus attachment files under `my-deploy/`)
- **THEN** the CLI `sebas skills list` and the webui Skills page both report exactly two skills named `beads` and `my-deploy`, with the attachment count visible

#### Scenario: Malformed skill entry surfaces honestly

- **WHEN** the store contains a directory `broken/` whose `SKILL.md` is missing or whose frontmatter lacks `name`/`description`
- **THEN** the listing marks that entry as invalid (with the reason) rather than silently dropping it or aborting the whole list

### Requirement: Add via CLI as a thin wrapper over community flows

`sebas skills add <source>` SHALL place a skill into the store without inventing a private format, where `<source>` is one of: a local directory in agentskills format (validated then copied), a git URL (cloned), or a package spec handed to `npx skills add`. The CLI SHALL NOT fetch over the network on any other command; and after any `add`, the store on disk is the only record (no sebas-maintained index file).

#### Scenario: Add from a local directory

- **WHEN** the user runs `sebas skills add ./my-skill` where `./my-skill` contains a valid `SKILL.md`
- **THEN** the store gains `<store>/my-skill/` with identical contents and `sebas skills list` reports it

#### Scenario: Add rejects a directory that is not a valid skill

- **WHEN** the user runs `sebas skills add ./not-a-skill` where `./not-a-skill` has no `SKILL.md`
- **THEN** the command fails with an error naming the missing `SKILL.md` and the store is unchanged

### Requirement: Webui is a viewing and removal window, not an editor

The webui Settings/Skills page SHALL list the store's skills, render each skill's `SKILL.md` (with attachment file browsing), delete an entry, refresh the listing from disk, and trigger projection. The page SHALL NOT offer create or edit affordances: creation and modification flow through the CLI or community tools (`git`, `npx skills add`), after which the operator clicks refresh. Deletion and projection (sync) are store- and backend-mutating actions — sync re-projects the store into the backend placements and removes entries it previously projected that are gone from the store.

Listing, `SKILL.md` preview and attachment browsing SHALL be available to every authenticated role. `DELETE /api/skills/{name}` and `POST /api/skills/sync` SHALL require the `settings.manage` permission (root and admin): a member or viewer attempt SHALL be refused with 403 and an explicit role-limit message, the store directory and the backend placements SHALL stay unchanged, and the page SHALL NOT render the delete or sync affordance for roles without that permission. When auth is not configured (key absent or `""`) no role is consulted, no 403 exists, and both actions are served exactly as today.

#### Scenario: Refresh reflects on-disk community changes

- **WHEN** a skill has been added to `~/.agents/skills/` by `git clone` outside sebas
- **AND** the operator clicks refresh on the Skills page
- **THEN** the newly added skill appears in the listing

#### Scenario: Webui delete removes from the store

- **WHEN** the operator deletes skill `beads` on the Skills page
- **THEN** `<store>/beads/` is removed from disk and subsequent listings (webui and CLI) no longer show it

#### Scenario: viewer cannot delete a skill

- **WHEN** auth is configured and a viewer-role user opens the Skills page
- **THEN** no delete affordance is rendered for any skill entry
- **AND** a direct `DELETE /api/skills/{name}` from that session is refused with 403 and an explicit role-limit message
- **AND** the store directory on disk is unchanged

#### Scenario: member cannot delete a skill

- **WHEN** auth is configured and a member-role user issues `DELETE /api/skills/{name}`
- **THEN** the server refuses it with 403 and the same explicit role-limit message, and the store is unchanged

#### Scenario: viewer sees no sync affordance

- **WHEN** auth is configured and a viewer-role user opens the Skills page
- **THEN** the sync control is not rendered alongside the refresh control
- **AND** the refresh (read-only re-listing) control remains available

#### Scenario: viewer cannot trigger projection

- **WHEN** auth is configured and a viewer-role session issues `POST /api/skills/sync` directly
- **THEN** the server refuses it with 403 and the same typed role-limit error
- **AND** no backend placement directory is written or cleaned

#### Scenario: 任何已认证角色可读技能列表与预览

- **WHEN** auth 已配置且 member 或 viewer 角色打开 Skills 页
- **THEN** 技能列表、`SKILL.md` 正文预览与附件浏览照常呈现，不因角色被隐藏或被拒

#### Scenario: auth 未配置时页面不设角色门

- **WHEN** auth 未配置（键缺省或空串），操作者打开 Skills 页并直接发起删除或 sync 请求
- **THEN** 删除与 sync 控件照常渲染，两个请求均被服务——不查角色、不产生 403，与今天一致

### Requirement: Manual projection with mirror semantics

A sync action (CLI `sebas skills sync` or the webui sync button) SHALL project the store into each configured backend's skill directory. Projection follows mirror-by-name semantics relative to the store: for every skill present in the store, the backend directory receives an identical copy (overwriting any same-named entry that already exists there); for every skill that was previously projected and is now absent from the store, the backend copy is deleted; backend entries whose names do not appear in the store are private and MUST NOT be read, imported, listed, touched, or deleted. Projection never happens automatically — not at session spawn, not on a file watch, not on a timer.

#### Scenario: Sync overwrites a same-named user-modified copy

- **WHEN** the backend directory holds `grill-me/` that the user hand-edited after a previous sync
- **AND** the store's `grill-me/` differs from it
- **THEN** running sync replaces the backend's `grill-me/` with the store's version and reports that one entry was overwritten

#### Scenario: Sync leaves private backend entries untouched

- **WHEN** the backend directory holds `user-byhand/` and the store does not contain `user-byhand`
- **THEN** running sync leaves `user-byhand/` byte-identical and does not list it in the report

#### Scenario: Sync deletes a previously projected entry removed from the store

- **WHEN** the store no longer contains `old-skill` but the backend directory holds a copy whose name matches a skill that was in the store at the last sync
- **THEN** running sync deletes the backend's `old-skill/` and reports the deletion

### Requirement: No projection without a backend placement convention

Each backend kind SHALL either declare a skill-directory convention (where its consumers read skills) or openly refuse projection. A backend with no declared convention is not silently skipped: the sync report MUST show it as having no placement, so the operator does not mistake silence for success. Claude Code's placement SHALL be `~/.claude/skills/`, byte-identical to the store entry (no format conversion).

#### Scenario: Backend without a convention is reported, not skipped

- **WHEN** an agent `gemini` is configured but has no skill-directory convention declared
- **THEN** the sync report contains an entry for `gemini` stating that no placement exists, and no files are written anywhere on its behalf

### Requirement: Local-machine scope only

Projection SHALL target only backend directories on the machine the workbench runs on. Skills SHALL NOT be delivered to any other machine: there are no remote execution surfaces in this phase, and neither the store nor its projection SHALL reach beyond the local machine.

#### Scenario: Sync with a remote node configured writes nothing remotely

- **WHEN** the operator runs `sebas skills sync`
- **THEN** only the local backend directories of the configured dialects are written — remote nodes no longer exist in this phase, so nothing is written or sent to any other machine

### Requirement: 技能预览只渲染正文

技能详情预览 SHALL 只渲染 SKILL.md frontmatter 之后的正文内容，SHALL NOT 把 frontmatter 块当作正文渲染。

#### Scenario: 打开带 frontmatter 的技能预览
- **WHEN** 操作者点击技能名展开 SKILL.md 预览
- **THEN** 预览内容自正文开始，不含 `---` 包裹的元数据头块
