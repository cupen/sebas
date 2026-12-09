## MODIFIED Requirements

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
