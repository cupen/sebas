## Why

webui 已经是默认功能：它恒随进程启动、打开即用。但「允许设置 auth」这条在一期被整体移出产品——`[service.webui] auth` 成了退休键（解析成功、启动告警、忽略不执行），`single-process-workbench` 有「No login in this phase」硬要求，`webui` / `webui-ws-rpc` / `usage-statistics` / `agent-skills` / `react-webui` / `agent-task-center` / `testsuite-webui-browser` 七个主规格都写着「本期无登录、无角色」。同时 `[service.webui] enabled` 是一个不控制生命周期的遗留键，`add-webui-auth-switch` 归档设计里的 `auth` 布尔开关 + `AuthHandle::disabled()` 免登录态就是待移除的「开关设计」。

被删掉的多用户 RBAC 实现完整留在 git 历史里（删除提交 `e819da53`，父提交 `268ec3b8`）：`auth.rs` / `admin_auth.rs` / `rbac.rs` / `user_store.rs` / `admin.rs` / 根 `src/auth_cmd.rs`，前端 `LoginView` / `SetupView` / `auth-store`，31 条单测、15 条 `auth_guard` 测试、`tests/auth_cli_test.rs` 与 7 个 Playwright 鉴权旅程。支撑接缝都还在：`StatePath::AuthDb`（`auth.db` / `SEBAS_WEBUI_AUTH_DB`）、`sebas_db::conn::{open,transaction_immediate,user_version}`、`sebas-schema-derive`，前端门禁骨架（`ws.ts` 的 `setAuthGated`、`Role` 词表、`role-visibility.ts`、401 不进通知层）也仍然活着。所以这是**按历史抬回 + 按新决定改造**，不是重写。

## What Changes

- **BREAKING** 删除 `[service.webui] enabled`（webui 恒开）；旧配置里仍带该键 SHALL 解析即拒绝。
- **BREAKING** `[service.webui] auth` 由退休布尔键改为**模式串**：缺省 / `""` = 不开 auth（行为与今天一致）；`"rbac"` = 多账户多角色 + 密码；`"token"` = 只认一个 token、视为 root。布尔值或未知词 SHALL 解析即拒绝。
- 恢复多用户 + 角色：`auth.db` 用户库（PBKDF2-HMAC-SHA256、四角色 `root/admin/member/viewer`、中央权限表）、`POST /api/auth/login` / `GET /api/auth/me` / `POST /api/auth/logout`、root 专用用户管理面 `/api/users*`、`sebas auth add|passwd|list`。
- 新增 token 模式：token 只从 env `SEBAS_WEBUI_TOKEN` 读；API 认 `Authorization: Bearer`，`/ws` 认 `?token=`，浏览器首次 `/?token=` 换 HttpOnly cookie；通过即视为 root；无用户库、不注册 `/api/users*`；token 缺失即拒绝启动。
- 去掉首启设置页与 `POST /api/auth/setup`；`auth = "rbac"` 且用户库零用户 SHALL 拒绝启动并点名两条引导（`sebas auth add`、env `SEBAS_WEBUI_USER`/`SEBAS_WEBUI_PASSWORD`）。
- 非 loopback 绑定闸由本 change 接管：auth 已配置即放行；否则需显式 opt-in（`[service.webui] allow_non_loopback_bind` / `--allow-non-loopback-bind`）；否则 stderr 一行 + 非零退出。
- 规格：`webui-user-management` 与 `auth-cli` 自 `openspec/drafts/specs/` 移回主规格；七个主规格的「无登录」条款改写为按模式；`provider-management` 把「Provider and alias mutations are role-gated」ADDED 回来。
- `harden-security-posture`（在它自己的分支上）去掉绑定闸，只留读边界 + bash 读集。

## Capabilities

### Modified Capabilities

- `webui-user-management`（自 drafts 移回）：去掉设置页引导、零用户改为拒绝启动、token 模式不触碰用户库、token 请求视为 root。
- `auth-cli`（自 drafts 移回）：模式串措辞；任何模式下 CLI 都可管理用户库。
- `webui`：鉴权模式三态与解析拒绝、token 模式、登录/登出/身份端点、非 loopback 绑定闸、路由面恢复 `/api/auth/*` 与 `/api/users*`、WS / Host 护栏 / 角色可见性条款改写。
- `single-process-workbench`：`auth` 子命令离开拒绝清单、退休键清单去掉登录键并新增「这两个键解析即拒」、删除「No login in this phase」并新增「登录面按 auth 模式可选」、Legacy files 给用户库开口。
- `provider-management`：ADDED 回「Provider and alias mutations are role-gated」，并补一条「未配置 auth 时不按角色拦截」。
- `webui-ws-rpc`、`usage-statistics`、`agent-skills`、`react-webui`、`agent-task-center`、`testsuite-webui-browser`：无登录条款改写为按模式。

## Impact

- 代码：`crates/sebas-webui`（抬回 `auth.rs` / `admin_auth.rs` / `rbac.rs` / `user_store.rs`，新增 `auth_repo.rs` / `token_auth.rs`，`server.rs` / `api.rs` 接线，`Cargo.toml` 依赖补齐）、根 crate（`src/auth_cmd.rs`、`src/cli.rs`、`src/main.rs`、`src/run.rs`、`src/config.rs`）、前端（`LoginView` / `auth-store` / `client.ts` / `App.tsx` / `Shell.tsx` / `SettingsPage.tsx` / `role-visibility.ts`）。
- 依赖：`crates/sebas-webui` 补回 `sebas-db`、`sebas-schema-derive`、`sha2`、`hmac`、`getrandom`、`hex`、`rusqlite`(bundled)，版本按当前 workspace 核对。
- 数据：`~/.sebas/auth.db`（`SEBAS_WEBUI_AUTH_DB` 可覆盖）重新被读写；已存在的库按 `user_version = 1` 直接兼容，不迁移、不删除。
- 测试：`src/config.rs` 单测、`tests/config_env_test.rs`、`tests/config_test.rs`、`tests/cli_refusal_test.rs`、`tests/testsuite_e2e_test.rs`、`tests/persistence_single_writer_contract_test.rs`、`crates/sebas-webui` 单测与集成测试、Playwright 鉴权旅程、harness（`tasks.py`、playwright configs）。
- 文档：AGENTS.md、README、`config/config.toml.example`、`tests/acceptance/COVERAGE.md`、`docs/architecture/process-ipc-subcommands.md`。
- 协调：`own-sebas-agent` 未归档且其 delta 含同名 REMOVED，同步前先归档；`harden-security-posture` 在其分支上去掉绑定闸。

## Non-goals

- 不做 provider 凭据落盘保护（bd `sebas-k44p`）。
- 不恢复首启设置页与 `POST /api/auth/setup`。
- 不恢复 router / watchdog / 远程节点 / 飞书 / 独立 webui 进程；`sebas webui` 仍是隐藏拒绝桩。
- 不改 `write` / `edit` 的路径边界与 bash 读集（`harden-security-posture` 范围）。
- 不做会话持久化：会话仍在内存，进程重启即失效。
