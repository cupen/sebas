## Context

webui 是默认功能（恒随进程启动、打开即用），但 auth 面在一期被整体移出产品。当前状态：

- `[service.webui] enabled` 字段仍在 `ServiceWebUiConfig` 里，**没有任何生命周期效果**；`[service.webui] auth` 在 `retired_config_keys` 里（解析成功、启动告警、忽略）。
- `add-webui-auth-switch`（已归档）的 D1–D3/D5 定义了待移除的「开关设计」：`auth` 布尔键 + `AuthHandle::disabled()` 免登录态 + 与非 loopback 绑定闸联动。
- 主规格里 9 个能力写死「本期无登录 / 无角色」；`provider-management` 的角色门禁要求被 `own-sebas-agent` 移入 drafts。
- 被删实现完整保留在 git 历史（删除 `e819da53`，基线 `268ec3b8`），支撑接缝（`StatePath::AuthDb`、`sebas_db::conn::{open,transaction_immediate,user_version}`、`sebas-schema-derive`、前端 `setAuthGated` / `Role` / `role-visibility` / 401 静默）仍在。

历史实现落在 `sebas-webui/src/**` 与根 `src/auth_cmd.rs`；crate 迁移（`6199537f`）后现行路径是 `crates/sebas-webui/src/**`，抬回时需逐处对齐而非整文件覆盖。

## Goals / Non-Goals

**Goals**：webui 恒开且 `enabled` 键消失；`auth` 成为模式串（关 / rbac / token）并对旧键解析即拒；按历史抬回多用户 + 四角色 + 登录面 + `sebas auth` CLI；补 token 模式；首启引导改为 CLI + env（无设置页）；非 loopback 绑定闸由本 change 接管；规格与实现一致。

**Non-Goals**：provider 凭据落盘保护（bd `sebas-k44p`）；首启设置页与 `/api/auth/setup`；router / watchdog / nodes / 飞书 / 独立 webui 进程；`write`/`edit` 路径边界与 bash 读集（`harden-security-posture`）；会话持久化。

## Decisions

### D1 恢复基线 = 历史实现 `268ec3b8`，不是重写

`auth.rs`(513) / `admin_auth.rs`(288) / `rbac.rs`(195) / `user_store.rs`(1052) / 根 `src/auth_cmd.rs`(518) 加上 31 条单测、15 条 `auth_guard` 测试与 `tests/auth_cli_test.rs` 一起抬回，路径翻译 `sebas-webui/**` → `crates/sebas-webui/**`。

理由：这批代码已跑过完整回归（含 7 个 Playwright 鉴权旅程），逐处对齐漂移的成本远低于重写并重造回归。

备选：按 drafts 规格重写——否决（4.5k 行已验证实现会丢，规格里还有未记录的细节，如 cookie 名 `sebas_webui_session`）。

### D2 `auth` 是模式串，三态

`ServiceWebUiConfig.auth: Option<String>`：`None` / `""` = 不开 auth（行为与今天完全一致）；`"rbac"` = 多账户多角色 + 密码；`"token"` = 单 token、视为 root。布尔值与未知词解析即拒。

理由：把「是否开 auth」与「怎么认人」压成一个键，配置面最小；`""` 与缺省同义，避免「写了空串反而算错」的陷阱。

备选：布尔 `auth` + 另一个 `auth_mode` 键——否决（这正是用户要求移除的开关设计）；`auth = "off"` 也作为合法词——否决（与缺省/`""` 语义重复，增加解析面）。

### D3 `enabled` 删除 + 两键解析即拒

删除 `ServiceWebUiConfig.enabled` 及其默认值函数与 4 条断言它的单测；`retired_config_keys` 不再收 `service.webui.auth`。

拒绝落点：新增 `rejected_config_keys(raw: &str) -> Vec<String>`（与 `retired_config_keys` 同源扫描），命中即 `SebasError::Config`，在 `Config::parse` 里 `warn_retired_config_keys` 之后判定；错误文案点名键与合法取值。

理由：不能用 `deny_unknown_fields`——`[service.webui] allowed_roots` 等历史键的容忍必须保留，只能按名字定点拒绝。

备选：把两键做成「告警忽略」——否决（用户明确要解析即拒绝，沉默忽略正是今天 auth 配不上的根因）。

### D4 token 模式：env-only + Bearer + `?token=` + 换 cookie

token 只从 env `SEBAS_WEBUI_TOKEN` 读，不进配置文件、不落盘、不进 argv。API 认 `Authorization: Bearer <token>`；`/ws` 认 `?token=<token>`（浏览器 WS 不能设头）；浏览器首次以 `/?token=<token>` 打开时换一张 HttpOnly cookie（同 `sebas_webui_session` 名，值是内存会话 id，不回写 token 本身）。换得 cookie 之后 API 与 `/ws` 升级一律认该 cookie；`?token=` 只是无法带 cookie 的客户端（非浏览器 WS / curl）的等价呈递。比较用常量时间。身份恒为 root（`Identity { user_id: 0, username: None, role: Root }`）；无用户库、不注册 `/api/users*`；`/api/auth/me` 报告 `mode: "token"`。

token 缺失或为空 → 启动即拒绝（stderr 点名 env 名）。

风险与缓解：token 会进浏览器历史、访问日志与 referrer → 换 cookie 后立即 `history.replaceState` 清掉 query、响应带 `Referrer-Policy: no-referrer`、服务端日志不记 query。

备选：只认 Bearer（浏览器不可用）——否决（用户选了浏览器换 cookie）；token 写进配置——否决（明文落盘）。

### D5 首启引导 = CLI + env，不要设置页

`auth = "rbac"` 且用户库零用户 → 启动即拒绝，stderr 点名两条引导 + 非零退出；不自动生成默认凭据，不提供设置页，不实现 `POST /api/auth/setup`，`needs_setup` 字段不恢复。两条引导：

1. `sebas auth add <name>`（零用户缺省 root）；
2. env `SEBAS_WEBUI_USER` + `SEBAS_WEBUI_PASSWORD`（启动时建 root；库非零时让位，幂等）。

env 引导的短密码（<8）仅告警，与 CLI 一致。

理由：零用户 = 开放时，「先到先得 root」的设置页是攻击面；拒绝启动把引导推给能读 stderr 的操作者。

备选：恢复设置页（历史行为）——否决（用户决定）；零用户时放行并只告警——否决（等于 auth 没开）。

### D6 非 loopback 绑定闸由本 change 接管

判定（绑定前）：主机串是 IP 字面量且 loopback，或 `localhost`（大小写不敏感）→ 放行；否则需要 `auth` 已配置（rbac 且至少一个启用用户 / token 且 token 非空），或显式 opt-in（`[service.webui] allow_non_loopback_bind = true` / `--allow-non-loopback-bind`）；都不满足 → stderr 一行 + `exit(1)`，不预留专用退出码。绑定后再断言 `listener.local_addr().ip().is_loopback()` 或放行条件成立，防主机串解析漂移。

理由：闸门的目的就是「别把无鉴权的工作台暴露到网络上」，auth 配好之后暴露是操作者的明确选择。

与 `harden-security-posture` 的关系：harden 在它自己的分支上删掉绑定闸（D1–D3、`specs/webui`、`specs/single-process-workbench` delta、对应 tasks），design 指向本 change。

### D7 角色与权限沿用历史矩阵，`agents.manage` 折叠进 `settings.manage`

四角色（`root/admin/member/viewer`）× 四权限（`users.manage` / `settings.manage` / `services.control` / `sessions.write`）；`required_permission(path, method)` 中央表：GET 一律不挂权限词（只过登录门），写面按前缀挂词；`/api/users*` 全方法挂 `users.manage`；provider / skills / agents 的写面挂 `settings.manage`（`/api/model-aliases*` 已退休，不恢复）；`POST /api/providers/{name}/probe` 例外不挂（只读拨测）；`/api/sessions*`、`/api/projects*`、`/api/permissions/*`、`/api/fs/mkdir` 的非安全方法挂 `sessions.write`；`/api/admin/*` 不注册（该面已退休）。token 模式身份是 root，全通过。

理由：历史矩阵已按真实面验证过；折叠 `agents.manage` 是当前规格的现状（agents 写面与 settings 同档），避免引入第二个几乎等价的权限词。

### D8 会话沿用历史：内存 SessionStore

24h 不活动过期、按 IP 5 次/30s 登录限速、未知用户名跑 dummy PBKDF2、角色每请求实时解析（不快照进会话）、`remove_all_for_user` 供改密/禁用/删除踢会话。

理由：历史行为已验证；会话持久化不在本次范围。代价是进程重启即掉线——写进 Non-goals 与文档。

### D9 用户库归属与 DDL 位置

`auth.db` 路径沿用 `StatePath::AuthDb`（`SEBAS_WEBUI_AUTH_DB` / `~/.sebas/auth.db`）。行 struct `UserRow`（`SchemaColumns` + `ActiveRecord`）与 `AUTH_TABLES` 注册表放 `crates/sebas-webui/src/auth_repo.rs`（写入者 crate 归属，对齐 `src/usage_local.rs` 模板）；连接配方一律 `sebas_db::conn::open`，写事务 `transaction_immediate`，`user_version = 1`，版本不符即拒绝启动（不迁移、不删库）；单 `Connection` + `Mutex`（历史形态）。

AGENTS.md 那句「`CREATE TABLE` 只允许在根 crate」在本棒修订为：core 五表的手写 DDL 只在根 crate `src/sebas_state`；webui 自有库（`auth.db`）的 DDL 在其写入者 crate。

备选：并进 `settings.db`——否决（webui 不再是写入者，且用户数据与 core 状态混库，破坏单写库归属）。

### D10 前端沿用现存门禁骨架

复用 `ws.ts` 的 `setAuthGated` / `Role` 词表 / `role-visibility.ts` / 401 不进通知层；补 `LoginView`、`auth-store`、`client.ts` 的 auth + users 函数与 `setUnauthorizedHandler`、`App.tsx` 状态门（**不**要 `SetupView`）、`Shell` 身份与登出、`SettingsPage` 的 Users 段。`role-visibility.ts` 的 `role: null` 保持「无角色门（auth 未配置）」语义并在注释里写清——未认证状态永远不渲染 Shell（rbac 走登录页、token 走令牌提示页），因此 `null` 不会在 rbac/token 模式下到达可见性谓词，也就不需要把谓词改成对 `null` 拒绝。前端启动时探测一次 `GET /api/auth/me`（恒 200、免会话）以确定模式——不依赖 `/api/summary` 的 `has_auth`（它在 auth 开启时本身受门禁，且布尔区分不了 rbac / token）。token 模式未认证时只提示用 `/?token=<token>`，不提供粘贴框。

### D11 规格恢复路径与 `own-sebas-agent` 协调

按 `openspec/drafts/README.md`：两能力 `git mv` 回 `openspec/specs/`，去掉草稿横幅、更新 drafts README 索引，本 change 的 delta 在其上 MODIFIED/ADDED。`provider-management` 的角色门禁要求按 `2026-12-02-fix-webui-qa-round10` 的原文 ADDED 回。

`own-sebas-agent` 任务已全 `[x]` 但未归档，其 delta 含同名 REMOVED → **同步前先归档它**，否则两条 change 在同一能力上相反。

### D12 解析即拒的连带面

任何写 `enabled` 或布尔 `auth` 的配置都会起不来：`tasks.py`、AGENTS.md 沙箱配方、playwright configs、验收文档——同棒更新。操作员本地 `config/config.toml` 今天已因 `driver = "claude"` 无法解析，不受本次额外影响。

### D13 历史漂移与取舍清单

- cookie 名 `sebas_webui_session`（规格未写，从历史捞）。
- `agents.manage` 折叠进 `settings.manage`（当前规格现状）。
- 不恢复 `SetupView` / `/api/auth/setup` / `needs_setup`。
- 不恢复 `/api/admin/*`、`/api/model-aliases*`、`GET /api/settings`、`/api/nodes`、`/router/api/*`——本次只恢复 auth + users。`provider-management` 的角色门禁要求因此按**现存写面**收窄（create / edit / delete provider + 拨测豁免），不引用已退休的别名与默认选择写面。

### D14 `--strict` 下的 >500 字符告警按现状保留

`openspec validate restore-webui-auth --strict` 会对 17 条 MODIFIED 要求报「正文超过 500 字符」。这些要求的现行正文在主规格里就已超限（如 `HTTP route surface and agent catalog` 5548 字符、`分级通知层` 942 字符），MODIFIED 必须整块携带新正文，既不修剪既有文字也不拆分（拆分会改变要求的粒度与验收锚点）；仓库范围内 `--specs --strict` 本就存在同类告警。本 change 新写的 ADDED 要求全部 ≤500 字符。

备选：为过 strict 而删减既有正文——否决（与 `harden-security-posture` D11 同一判断，删减会让 delta 与主规格语义漂移）。

## Risks / Trade-offs

- **规模与漂移**：约 4.5k 行抬回，`server.rs` 自基线以来改动很大 → 逐处对齐，每棒单独跑门禁，不整文件覆盖。
- **依赖版本**：`sha2`/`hmac`/`getrandom`/`hex`/`rusqlite` 按当前 workspace 版本核对，不照抄历史 `Cargo.toml`。
- **token 泄漏面**：`?token=` 进历史/日志/referrer → D4 的三条缓解。
- **内存会话**：重启即掉线（沿用历史）。
- **解析即拒**打断现网配置 → D12 同棒更新配方，错误文案点名合法取值。
- **旧 `auth.db`**：只读兼容 `user_version = 1`，不迁移不删；last-root 在存储层，自我保护在 handler 层（历史形态：handler 用请求 extensions 里的 `Identity` 拒绝 root 对自己降权 / 禁用 / 删除）。
- **规格协调**：`own-sebas-agent` 归档顺序、`harden-security-posture` 去闸，漏一步就会两条 change 打架。
