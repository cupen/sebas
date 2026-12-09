## 0. 执行顺序（接力划分）

本 change 的任务**不按文件顺序执行**，按下表接力：

| 棒 | 任务 | 收口标志 |
|---|---|---|
| 0 | 1.1–1.6 | 工件齐 + `openspec validate restore-webui-auth` 有效 + drafts 两规格已移回主规格 |
| 1 | 2.1–2.6 | `cargo test -p sebas-webui` 的 auth 核心单测绿 + `src/config.rs` 单测绿 |
| 2 | 3.1–3.6 | `auth_guard` 测试绿 + 三个启动闸（零用户 / 缺 token / 非 loopback）进程级用例绿 |
| 3 | 4.1–4.3 | `tests/auth_cli_test.rs` 绿 + 拒绝桩清单更新后 `tests/cli_refusal_test.rs` 绿 |
| 4 | 5.1–5.5 | 前端 `pnpm test` 绿 |
| 5 | 6.1–6.6 | 集成测试 + e2e / 验收 / Playwright 鉴权旅程绿 |
| 6 | 7.1–7.7 | 文档同步 + delta 同步进主规格 + 全量门禁绿 + 沙箱五场景联调通过 |

理由：auth 核心（棒 1）不依赖接线，先让单测把历史行为钉住；HTTP 接线（棒 2）要等 `WebUiState` 形状与 `config` 模式串都落好；CLI（棒 3）只碰根 crate，可与棒 2 并行但要等 `auth_repo` 归属定案；前端（棒 4）按规格钉死的 `/api/auth/me` 契约实现，文件面与棒 2 不相交，可并行；套件（棒 5）依赖前四棒全部落地；文档与 delta 同步放最后，避免中途反复改主规格。

## 1. 棒 0：规格与协调

- [x] 1.1 把 `openspec/drafts/specs/webui-user-management/` 与 `auth-cli/` `git mv` 回 `openspec/specs/`，去掉草稿横幅行，更新 `openspec/drafts/README.md` 的导语与索引；验证 `openspec validate --specs` 全绿（42 passed / 0 failed）
- [x] 1.2 写本 change 工件：`proposal.md`、`design.md`（D1–D14）、`tasks.md`、`.openspec.yaml`；验证 `openspec validate restore-webui-auth` 有效
- [x] 1.3 写核心 delta：`specs/webui-user-management`（4 条 MODIFIED + 1 条 REMOVED + 1 条 ADDED）、`specs/auth-cli`（2 条 MODIFIED）、`specs/single-process-workbench`（3 条 MODIFIED + 1 条 REMOVED + 2 条 ADDED）、`specs/provider-management`（2 条 ADDED）；MODIFIED 内既有 scenario 名逐字保留（`首启 root 引导` 因设置页取消改为 REMOVED + ADDED）；`provider-management` 的门禁按现存写面收窄（别名与默认选择写面已退休）
- [x] 1.4 写外围 delta：`specs/webui`（8 条 MODIFIED + 5 条 ADDED + 1 条 REMOVED）、`specs/webui-ws-rpc`、`specs/usage-statistics`、`specs/agent-skills`、`specs/react-webui`、`specs/agent-task-center`（含补上的看板要求 MODIFIED）、`specs/testsuite-webui-browser`；`--strict` 剩 17 条 >500 字符告警，按 D14 保留不修剪
- [x] 1.5 归档 `own-sebas-agent`（任务已全 `[x]`、其 delta 含同名 REMOVED）；已核实其 ADDED / REMOVED 与 Purpose 双向同步进主规格，故用 `--skip-specs` 归档为 `2026-12-08-own-sebas-agent`；验证 `openspec validate --specs` 仍 42 passed / 0 failed
- [x] 1.6 在 `feat/harden-security-posture` 分支上删掉绑定闸：design 的 D1–D3、`specs/webui` 与 `specs/single-process-workbench` delta、tasks 原棒 1，design 指向本 change 的 D6；已在该分支提交 `9bc8ca1`，`openspec validate harden-security-posture` 有效（`--strict` 保留 D11 的两条告警）

## 2. 棒 1：后端 auth 核心

- [x] 2.1 抬回 `rbac.rs` / `user_store.rs` / `auth.rs` / `admin_auth.rs` 到 `crates/sebas-webui/src/`（路径翻译 `sebas-webui/**` → `crates/sebas-webui/**`，逐处对齐而非整文件覆盖）；验证 `cargo check -p sebas-webui` 通过；`rbac.rs` / `admin_auth.rs` 与参考逐字节一致，`user_store.rs` / `auth.rs` 逐处对齐（`Identity.username` 改 `Option<String>`、删 `setup_root` / `needs_setup`、新增 `mode()` / `identity_from_parts()` / `user_count()` / `extract_webui_session_cookie()`）
- [x] 2.2 `crates/sebas-webui/Cargo.toml` 补回 `sebas-db`、`sebas-schema-derive`、`sha2`、`hmac`、`getrandom`、`hex`、`rusqlite`(bundled)，版本按当前 workspace 核对；验证 `cargo tree -p sebas-webui` 无重复版本、`cargo check -p sebas-webui` 通过；无新增重复版本，`cargo clippy -p sebas-webui --all-targets -- -D warnings` 干净
- [x] 2.3 新增 `crates/sebas-webui/src/auth_repo.rs`：`UserRow`（`SchemaColumns` + `ActiveRecord`）与 `AUTH_TABLES` 注册表、`user_version = 1` 兼容性判定（不符即拒绝，不迁移不删）；连接一律 `sebas_db::conn::open`、写事务 `transaction_immediate`；验证 `tests/persistence_single_writer_contract_test.rs` 与 `tests/persistence_runtime_test.rs` 绿；DDL 文本与历史逐字一致，`AUTH_TABLES` 不喂 `schema::open_and_sync`（不迁移不删库），`user_version = 1`、高版本拒绝
- [x] 2.4 新增 `crates/sebas-webui/src/token_auth.rs`：env-only token、常量时间比较、Bearer / `?token=` / 换 HttpOnly cookie、身份恒为 root、无用户库；验证新增单测覆盖错 token、空 token、缺头、`?token=` 换 cookie、WS query；7 条单测覆盖错 token / 空 token / 缺头 / `?token=` 换 cookie / WS 顺序；Bearer 权威（错 Bearer 不回退 cookie）
- [x] 2.5 `src/config.rs`：删 `ServiceWebUiConfig.enabled` 及其默认值函数；`auth` 改为 `Option<String>` 模式串；新增 `rejected_config_keys(raw)` 定点拒绝 `service.webui.enabled` 与非模式串 `auth`（**不得**用 `deny_unknown_fields`，`allowed_roots` 容忍保留）；`retired_config_keys` 去掉 `service.webui.auth` 分支；验证 `webui_retained_keys_parse_with_defaults` / `retired_config_keys_are_named_and_parse_succeeds` / `clean_config_has_no_retired_keys` / `unknown_key_in_retained_section_still_fails` 改写后绿，且新用例覆盖「`enabled` 拒绝」「`auth = false` 拒绝」「`auth = "rbac"` / `"token"` / `""` / 未知词」；已验证 `cargo test --lib config` 26 绿、`config_test` 12 + `config_env_test` 4 绿（含示例配置仍可解析），连带清掉 `tests/support/mod.rs` 与 `tests/real_agent_e2e_test.rs` 里的 `enabled`；另补 `allow_non_loopback_bind`（默认 false，供 3.6 的闸与 CLI 旗标复用）
- [x] 2.6 历史单测回归：`user_store` 13 / `auth` 7 / `admin_auth` 7 / `rbac` 4 条按当前 API 形状对齐后全绿；验证 `cargo test -p sebas-webui` 绿；实测 `cargo test -p sebas-webui --lib` 262 绿（user_store 13 / auth 7 / admin_auth 7 / rbac 4 / token_auth 7 / auth_repo 2），`cargo test -p sebas-webui` 全绿，persistence 两份 5 + 3 绿

## 3. 棒 2：HTTP 接线与启动闸

- [x] 3.1 `crates/sebas-webui/src/server.rs`：`WebUiState.auth`、`build_router_with_auth`、`auth_guard`、`required_permission(path, method)` 中央表、`is_auth_exempt_path` / `is_protected_path`；路由注册 `/api/auth/{me,login,logout}` 与 `/api/users*`；验证历史 15 条 `auth_guard_tests` 抬回后绿；`WebUiAuth` 三态 + `build_router_with_auth` + `auth_guard` + `required_permission` 中央表；`auth_guard_tests` 抬回并扩到 20 条；off/token 下 rbac-only 路径直接 404（不被登录门拦成 401）
- [x] 3.2 `crates/sebas-webui/src/api.rs`：login / logout / me 与 users 面 handler（last-root 与自我保护在存储层；401 与 403 语义分离；未知用户名跑 dummy PBKDF2）；验证 webui crate 集成测试绿；自我保护在 handler 层（用 extensions 里的 `Identity`），last-root 在存储层；改密 / 禁用 / 删除都调 `remove_all_for_user`
- [x] 3.3 token 呈递：API 认 `Authorization: Bearer`，`/ws` 认 `?token=`，`/?token=` 换 cookie 后 `history.replaceState` 清 query + `Referrer-Policy: no-referrer`，服务端日志不记 query；验证 token 模式集成用例（Bearer 200 / 错 token 401 / cookie 往返 / WS query）；API 只认 Bearer 与换得的 cookie，`?token=` 只在 `/ws` 与 `GET /` 上认（避免 token 进访问日志）；`GET /?token=` 带 `Referrer-Policy: no-referrer`，服务端不记 query
- [x] 3.4 `src/run.rs` 装配：按模式建 auth（rbac 建库 + env 引导；token 读 env）、`RouterInfo.has_auth` 反映真实模式；验证 `/api/summary` 在三态下如实报告；`has_auth` 为 bool（mode != off），三态以 `/api/auth/me` 为准；`build_router_info` 多一个 `has_auth` 参数
- [x] 3.5 启动闸：`auth = "rbac"` 零用户 → stderr 点名两条引导 + 非零退出；`auth = "token"` 缺 token → stderr 点名 env + 非零退出；验证进程级用例（非零退出、不绑端口）；stderr 只留一行（`refuse_startup` 返回 Err，由 `main.rs` 打印），零用户文案点名 `sebas auth add <name>` 与 `SEBAS_WEBUI_USER` / `SEBAS_WEBUI_PASSWORD`
- [x] 3.6 非 loopback 绑定闸（接管 harden）：绑定前按主机串判定 + bind 后 `listener.local_addr()` 二次断言；auth 已配置即放行，否则需 `[service.webui] allow_non_loopback_bind` / `--allow-non-loopback-bind`；拒绝时 `eprintln!` 一行 + `exit(1)`；验证 `tests/cli_refusal_test.rs` 七档地址判定 + 两条 opt-in 路径 + auth 已配置放行；闸门用例落在新文件 `tests/auth_startup_gates_test.rs`（8 条：三个闸 + 配置键 / CLI 旗标 / auth 已配置三条放行）与 `tests/bind_gate_test.rs`（4 条：七档地址分类 + `bind_allowed` 真值表 + `AuthMode::parse`），`cli_refusal_test.rs` 归 4.2；实测 8 + 4 绿（exit 0）

## 4. 棒 3：CLI

- [x] 4.1 抬回 `src/auth_cmd.rs`（`add` / `passwd` / `list`），接线 `src/cli.rs` 与 `src/main.rs`；不读 `config.toml`、不依赖运行中实例；验证 `tests/auth_cli_test.rs` 抬回后绿；`src/auth_cmd.rs` 抬回（12 条 `*_at` 路径注入单测），不读 `config.toml`、不依赖运行中实例；`tests/auth_cli_test.rs` 14 条进程级用例逐子进程钉 `SEBAS_WEBUI_AUTH_DB` + `SEBAS_HOME`/`HOME`
- [x] 4.2 从隐藏拒绝桩移除 `auth`（`sebas webui` 桩保留），更新 `tests/cli_refusal_test.rs` 的 REMOVED 列表；验证 `sebas auth list` 可用、`sebas webui` 仍被拒；`cli_refusal_test.rs` REMOVED 16→15，新增 `webui_stays_a_refused_stub` / `auth_is_a_real_subcommand_not_a_refused_stub` / `allow_non_loopback_bind_flag_parses`
- [x] 4.3 零用户缺省 root / 非零缺省 member / `--role` 覆盖 / `passwd` 拒 `--role` / `--password-stdin` XOR `--password` / 短密码仅告警 / `SEBAS_WEBUI_AUTH_DB` 覆盖；验证 CLI 单测与集成测试绿；实测 `cargo test --test auth_cli_test --test cli_refusal_test` 14 + 6 绿（exit 0）、`cargo test --lib -- auth_cmd` 12 绿；短密码阈值取 `sebas_webui::auth::MIN_PASSWORD_LEN`；`add` 的确认文案已按模式串语义改写（不再声称「全部 API 都要登录」）

## 5. 棒 4：前端

- [x] 5.1 抬回 `react/app/LoginView.tsx`、`react/state/auth-store.ts`、`react/app/auth.module.css`（**不要** `SetupView`）；验证 `pnpm test` 绿；实测 `pnpm test` 52 文件 / 463 用例全绿（exit 0）；新增 `TokenHintView.tsx`，无 `SetupView`
- [x] 5.2 `client.ts`：auth + users 函数、`setUnauthorizedHandler`、`isAuthExempt`；`App.tsx` 状态门按启动时一次 `GET /api/auth/me` 的 `mode` 分支（off 直达、rbac 走登录页、token 提示 `/?token=`）；验证前端单测覆盖三态；`isAuthExempt` 只豁免三个 `/api/auth/*`（users 面 401 仍触发重新登录）；`App.test.tsx` 覆盖五态 + token query 剥离 + 未认证零受保护请求
- [x] 5.3 `Shell.tsx`：身份与角色展示位、登出；`SettingsPage.tsx`：Users 段（root 专用，自我行的危险控件禁用）；验证前端单测绿；登出控件只在 rbac 模式出现（token/off 无登出端点）；用户段自我行的危险控件禁用并有单测
- [x] 5.4 `views/role-visibility.ts`：`role: null` 保持「无角色门（auth 未配置）」语义并把注释改准（未认证状态不渲染 Shell，`null` 不会在 rbac/token 模式下到达谓词）；验证既有可见性单测仍绿；另加 `canManageUsers`（纯新增，既有谓词未改）；`role-visibility.test.ts` 仍绿
- [x] 5.5 `ws.ts`：未认证时 `setAuthGated(true)` 且 401 断开不亮断连横幅；token 模式凭换得的 cookie 连接（前端不把 token 拼进 WS URL）；验证 WS 单测绿；`onclose` 只在「socket 曾打开且闸门关闭」时上报断连（未认证 401 关闭不亮横幅，真实掉线仍上报，有单测）；前端不把 token 拼进 WS URL

## 6. 棒 5：测试与套件

- [x] 6.1 `crates/sebas-webui/tests/api_endpoints_test.rs`：抬回 `multiuser_rbac` 与 `provider_role_gate`；验证 `cargo test -p sebas-webui` 绿；实测 `cargo test -p sebas-webui` exit 0（api_endpoints 36 绿 = `multiuser_rbac` 9 + `provider_role_gate` 7 + 既有 20）；历史两条 setup 用例按 D5 改写为「三态 `POST|GET /api/auth/setup` 都 404」，`member_cannot_mutate_model_aliases` 按 D13 改写为「别名面已退休（已认证 404 / 匿名 401）」
- [x] 6.2 task center：actor 与评审闸断言按角色恢复；验证 `invoke testsuite-e2e --case task_center` 绿；生产侧按基线 `268ec3b8` 抬回 `Caller` / 评审闸 / 用户名词表（`task_routes.rs`），6 条 rbac 契约解除 `#[ignore]` 进默认门禁（`task_center_api_test` 27 passed / 0 ignored）；`invoke testsuite-e2e --case task_center` 2 passed（exit 0）；进程级 rbac 旅程仍缺（需沙箱写 `auth = "rbac"` + `sebas auth add` 引导 + 登录 helper），已记进 `COVERAGE.md` 与 e2e 模块头
- [x] 6.3 `tests/testsuite_e2e_test.rs` 去掉「auth.db 绝不被创建」断言（改为「未配 auth 时不创建」）；`tests/persistence_single_writer_contract_test.rs` 注释与断言按 D9 更新；验证 e2e 绿；断言已改为 `auth.db must not be created while no auth mode is configured`（`tests/testsuite_e2e_test.rs:3898`），契约测试的模块注释按 D9 改写（`auth.db` 归 webui crate）；实测 `invoke testsuite-e2e` 74 passed（exit 0）、`cargo test --workspace` 1640 passed / 0 failed
- [x] 6.4 Playwright：恢复 `auth.spec.ts` / `react-auth.spec.ts` / `users-admin.spec.ts` / `qa-round14-rbac.spec.ts` / `qa-round7-ws-auth.spec.ts` 与 `helpers/pages/login.ts`（**不恢复** setup 旅程）；`auth-off.spec.ts` 已是「auth 未配 = 直达」形态（`a7c2b504` 起不再探测任何鉴权 API，本棒只核实它留在默认链且断言与三态一致）；新增 token 模式旅程；验证鉴权套件绿；实测 `invoke testsuite-webui --case auth` 25 passed、`--case token` 7 passed、`--case react-auth` 6 passed（三套沙箱均自清理、真实退出码 0）；默认 main（170 tests / 58 files）与 react（26 / 3）配置不收这六个 spec，`auth-off.spec.ts` 留在默认链
- [x] 6.5 harness：`tasks.py` 与 playwright configs 支持配 auth（不再写 `enabled` / `auth = false`）；验证 `invoke testsuite-e2e` 与 `invoke testsuite-acceptance` 绿；`tasks.py` 新增 auth / react-auth / token 三套装配分支与沙箱内 `sebas auth add` 预置，三个 config 各钉自己的端口与 Vite；实测 `invoke testsuite-e2e` 74 passed、`invoke testsuite-acceptance` 8 passed（均 exit 0）
- [x] 6.6 进程级用例覆盖三个启动闸与两态放行；验证 `cargo test --test testsuite_e2e_test -- --ignored` 绿；用例落在 `tests/auth_startup_gates_test.rs`（8 条：零用户 / 缺 token / 空 token / 非 loopback 无 opt-in 四条拒绝，配置键 / CLI 旗标 / 已配 token 三条放行，env 引导建 root）与 `tests/bind_gate_test.rs`（4 条），**不在** `testsuite_e2e_test` 里——它们是普通 `#[test]`，随 `cargo test --workspace` 跑；实测 `cargo test --workspace` 1640 passed / 0 failed（含这 12 条）、`invoke testsuite-e2e` 74 passed

## 7. 棒 6：文档、同步与验收

- [x] 7.1 AGENTS.md：crate 表补 auth 相关模块、沙箱菜谱去掉 `enabled` / `auth = false`、退休键清单更新、auth 三态说明、`CREATE TABLE` 归属那句按 D9 修订；已随 95948c3 同步（crate 表 `sebas-webui` 行、core 五表 DDL 归属、准入规则 4、退休键与两个解析即拒键、沙箱 shortcut、QA 层、手动冒烟）
- [x] 7.2 `config/config.toml.example`：删 `enabled` 与「phase 1 has no login」注释，补 `[service.webui] auth` 模式串与 `allow_non_loopback_bind`；验证示例配置能解析；`config_env_test` 4 绿（含示例配置解析）
- [x] 7.3 README、`tests/acceptance/COVERAGE.md`、`docs/architecture/process-ipc-subcommands.md` 同步（`auth` 子命令回到可用清单）；README 与 `process-ipc-subcommands.md` 随 95948c3 同步；`COVERAGE.md` 本棒更新：核心计分 158 → 160（② 11 → 13，豁免 0）、新增 `auth-cli` / `webui-user-management` 两行、浏览器「鉴权装配」小节（auth 25 / token 7 / react-auth 6）、agent-task-center 行改记评审闸已接线并登记进程级 rbac 缺口、实施期发现 9（users-admin 超时）收口、变更账本补一行
- [x] 7.4 直接改主规格 Purpose（`webui`、`single-process-workbench`）中「无登录 / 取代登录」措辞；验证 `openspec validate --specs` 全绿；已改 `webui` 与 `single-process-workbench` 的 Purpose，`openspec validate --specs` 42 passed / 0 failed；另逐条核对主规格里所有「无登录 / 本阶段无鉴权」措辞均已被本 change 的 delta 覆盖（`agent-task-center` 的 hook 要求与 `webui` 的目录列举要求无需 delta）
- [x] 7.5 delta 同步进主规格（`webui-user-management`、`auth-cli`、`webui`、`single-process-workbench`、`provider-management`、`webui-ws-rpc`、`usage-statistics`、`agent-skills`、`react-webui`、`agent-task-center`、`testsuite-webui-browser`）；验证 `openspec validate --specs` 全绿；实测 11 个能力全部合并（31 条 MODIFIED 整块替换、8 条 ADDED 追加、3 条 REMOVED 删除；主规格无 `<!-- -->` 注释、无 `**Reason**`/`**Migration**`、无 delta 头），`openspec validate --specs` 42 passed / 0 failed；**归档时须用 `--skip-specs`**（ADDED 已在主规格里，archive 的 re-apply 会以「already exists」拒绝）
- [x] 7.6 全量门禁：`cargo test --workspace`、`invoke testsuite-e2e`、`invoke testsuite-acceptance`、前端 `pnpm test`、Playwright（main / native / react / dead-core + 鉴权套件）；实测（逐套读原始日志）：`cargo test --workspace` 1640 passed / 0 failed / 87 ignored、`invoke testsuite-e2e` 74 passed、`invoke testsuite-acceptance` 8 passed、前端 52 文件 / 463 用例、Playwright native 8 / react 26 / dead-core 1 / auth 25 / token 7 / react-auth 6 全绿；**默认链 main → dead-core → native → react 有 1 条失败**（react 段 `closing settings returns focus to the settings trigger`，两次全链都命中、单跑 react 装配 26/26 绿）——已定位为**既有产品缺陷、与本 change 无关**：探针证实 Escape 正常送达对话框内的按钮（未 prevent、未 stopPropagation），失败时 Modal 卡在 `sebas-settings-fade-leave-active`（`@rc-component/motion` 无 `motionDeadline` + CSS `transition` 起止值在同一次重算里折叠 → 没有 `transitionend`）；`main` 基线 `8f4a6974` 独立 worktree 复现 11/50、本分支 3/25，已记 bd `sebas-oqxp`（P2），本 change 不顺手改产品动效
- [x] 7.7 沙箱联调（端口 9877，`SEBAS_HOME` / `HOME` 钉进一次性目录，跑完删）：① 不配 auth → 直达；② `auth = "rbac"` + `sebas auth add` → 登录、viewer 写 403、last-root 保护；③ `auth = "rbac"` 零用户 → 拒绝启动；④ `auth = "token"` + env token → Bearer 200 / 错 token 401 / `?token=` 换 cookie / WS `?token=`；⑤ 非 loopback 无 auth 无 opt-in → 拒绝启动，加 opt-in 后放行；红线：不触碰 9797 与真实 `~/.sebas`；沙箱（9877，SEBAS_HOME/HOME 钉进一次性目录，跑完删、端口确认释放）实测：① off → `/api/auth/me` 报 mode=off、匿名 `/api/summary` 200、`/api/users` 与 login 均 404；② rbac → 建 root、登录 200、viewer 读 200 写 403、列用户 403、短密码 400、重名 409、自我降权/禁用/删除均 400、删 viewer 后其会话 401、登出后 401；③ rbac 零用户 → 退出码 1、stderr 一行点名两条引导、端口未绑；④ token → 匿名 401、Bearer 200、错 Bearer 401、`/?token=` 换得 HttpOnly cookie + `Referrer-Policy: no-referrer`、错 token 401、`/api/users` 与 login 404、`/ws` 匿名 401 / `?token=` 101 / cookie 101；⑤ 非 loopback 无 auth 无 opt-in → 退出码 1、stderr 一行点名两种放行、端口未绑（放行路径由 `tests/auth_startup_gates_test.rs` 的三条用例覆盖，我本人没有绑公网地址）
