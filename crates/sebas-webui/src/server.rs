//! axum server setup for the WebUI: JSON API + WebSocket + embedded SPA.

use crate::agent_kinds::{AgentKindProvider, ConfigAgentKindProvider};
use crate::api;
use crate::assets;
use crate::auth::{AuthHandle, Identity};
use crate::models::RouterInfo;
use crate::rbac::Permission;
use crate::routes;
use crate::session_backend::SessionBackend;
use crate::skills::{SkillsService, UnwiredSkills};
use crate::token_auth::TokenAuth;
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::serve;
use sebas_dispatch::CardConfig;
use std::sync::Arc;
use std::time::Instant;

/// 构建信息（add-about-build-info D1）：`/api/about` BUILD 段的数据源。
///
/// 根 `build.rs` 注入的 `GIT_BRANCH` / `GIT_HASH` / `BUILD_TIME` 只对根
/// crate 可见（`option_env!` 按编译 crate 求值），sebas-webui 读不到真值
/// ——由装配方（root 的 webui_cmd / run 两处装配点）在启动时构造传入；
/// 测试与最小装配用 [`BuildInfo::unknown`] 诚实退化。
#[derive(Clone, Debug)]
pub struct BuildInfo {
    /// 版本号：与 `sebas --version` 同源（根 `CARGO_PKG_VERSION`）。
    pub version: String,
    /// UTC 构建时刻，`YYYY-MM-DD HH:mm` 分钟精度。
    pub build_time: String,
    /// Git 分支名（`--abbrev-ref`）。
    pub git_branch: String,
    /// Git 短 hash（`--short`）。
    pub git_hash: String,
}

impl BuildInfo {
    /// 拿不到根注入值时的兜底（design D3）：全部字段如实 `"unknown"`，
    /// About 不隐藏对应行。
    pub fn unknown() -> Self {
        Self {
            version: "unknown".to_string(),
            build_time: "unknown".to_string(),
            git_branch: "unknown".to_string(),
            git_hash: "unknown".to_string(),
        }
    }
}

/// WebUI 鉴权态（restore-webui-auth D2/D4）：`[service.webui] auth` 的三态
/// 在进程内的表示。装配方（根 crate `run`）按配置串选一态注入；未注入的
/// 便捷入口（[`build_router`] / [`build_router_with`]）恒为 [`Self::Off`]，
/// 行为与「auth 未配置」完全一致。
#[derive(Clone, Default)]
pub enum WebUiAuth {
    /// `auth` 缺省 / `""`：全路由免登录，无 cookie、无角色。
    #[default]
    Off,
    /// `auth = "rbac"`：多账户多角色 + 密码（用户库 + 会话表）。
    Rbac(Arc<AuthHandle>),
    /// `auth = "token"`：单 token（env-only），认出的身份恒为 root。
    Token(Arc<TokenAuth>),
}

impl WebUiAuth {
    /// 模式名（`/api/auth/me` 的 `mode` 词表：`off` / `rbac` / `token`）。
    pub fn mode(&self) -> &'static str {
        match self {
            WebUiAuth::Off => crate::auth::MODE_OFF,
            WebUiAuth::Rbac(_) => crate::auth::MODE_RBAC,
            WebUiAuth::Token(_) => crate::token_auth::MODE_TOKEN,
        }
    }

    /// 是否配置了鉴权（`off` 之外的两态）。
    pub fn is_enabled(&self) -> bool {
        !matches!(self, WebUiAuth::Off)
    }

    /// rbac 句柄（用户管理端点与零用户启动闸用）；其余两态为 `None`。
    pub fn rbac(&self) -> Option<&AuthHandle> {
        match self {
            WebUiAuth::Rbac(handle) => Some(handle),
            _ => None,
        }
    }

    /// 从请求部件解析身份（rbac：会话 cookie；token：Bearer → 换发的 cookie）。
    /// `off` 恒 `None`。token 的 `?token=` 只在 `/ws` 升级上认（见
    /// [`Self::identity_for_request`]）——API 面不认 query token，避免 token
    /// 进访问日志。
    pub async fn identity_from_parts(&self, parts: &Parts) -> Option<Identity> {
        match self {
            WebUiAuth::Off => None,
            WebUiAuth::Rbac(handle) => handle.identity_from_parts(parts).await,
            WebUiAuth::Token(token) => token.identity_from_parts(parts).await,
        }
    }

    /// 路由层的统一入口：`/ws` 升级额外认 token 模式的 `?token=<token>`
    /// （浏览器 WS 不能设头），其余路径只认请求部件。
    pub async fn identity_for_request(&self, parts: &Parts) -> Option<Identity> {
        match self {
            WebUiAuth::Token(token) if parts.uri.path() == "/ws" => {
                token.identity_for_ws(parts).await
            }
            _ => self.identity_from_parts(parts).await,
        }
    }
}

/// Shared state for the WebUI server. All session data flows through the
/// backend seam — the webui crate never touches `DispatchHandle` (the
/// in-process case wraps it inside `InProcessBackend`; the standalone case
/// speaks the core session channel over a Unix socket).
#[derive(Clone)]
pub struct WebUiState {
    pub backend: Arc<dyn SessionBackend>,
    pub router: RouterInfo,
    pub started_at: Instant,
    /// Static snapshot of the card config for the settings page. The session
    /// channel does not transport settings; the caller reads it from the core
    /// state store (`settings` table `card_config`) at startup
    /// (retire-legacy-state-json 4.2: the legacy `settings.json` is retired).
    pub card_config: CardConfig,
    /// Supplies the reachable agent kinds for the create-session dropdown.
    /// Empty for deployments that never pass a config-driven provider.
    pub agent_kinds: Arc<dyn AgentKindProvider>,
    /// Archive retention period in days. Defaults to 30. Archived sessions
    /// older than this are automatically removed on startup and on list
    /// requests.
    pub archive_retention_days: u64,
    /// 鉴权态（restore-webui-auth D2）：`off` / `rbac` / `token` 三态之一。
    /// 路由注册面（登录/登出/用户管理）与 `auth_guard` 的执法都按它分支。
    pub auth: WebUiAuth,
    /// 工作区根目录（add-workspace-root）：恒有值的单一机器级边界。项目
    /// 注册、项目列表、browse-dirs 的起点与显式 root 都收敛到它之内；由
    /// 装配方经 `resolve_workspace_root`（env > config > cwd 回退 + 告警）
    /// 计算后注入。
    pub workspace_root: std::path::PathBuf,
    /// skills 管理面（add-agent-skills 5.1）：仓操作接缝，实现在主 crate
    /// （复用 core 的扫仓/删除/投影），未接线的最小装配按空仓诚实退化。
    pub skills: Arc<dyn SkillsService>,
    /// 构建信息（add-about-build-info D1）：装配点传入，`/api/about` 只读
    /// 透出；最小装配按 [`BuildInfo::unknown`] 退化。
    pub build: BuildInfo,
    /// 任务中心（agent-task-center）：每项目 beads 事件泵 + `bd` 客户端。
    /// 进程级共享——同一项目多个 WS 订阅者复用一条泵（fan-out）。
    pub tasks: Arc<crate::task_events::TaskEventHub>,
    /// 任务中心开关（agent-task-center 11.1）：`[service.webui]
    /// task_center_enabled`，默认 true。关闭时任务面（HTTP + WS 订阅）
    /// 503 并点名配置键，其余 WebUI 面不受影响。
    pub task_center_enabled: bool,
}

/// 便捷装配形态（测试 / 最小入口）的 workspace root 缺省：进程 cwd 回退、
/// 不告警——正式装配点（webui_cmd / run）经 `resolve_workspace_root` 负责
/// env > config 解析与回退告警（add-workspace-root D5）。
fn fallback_workspace_root() -> std::path::PathBuf {
    std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
}

/// Options for the full router/server assembly. The defaults describe the
/// minimal deployment: no config-driven agents, workspace root at the process
/// cwd, no skills wiring, unknown build info and the task center enabled.
pub struct WebUiOptions {
    /// Supplies the reachable agent kinds for the create-session dropdown.
    pub agent_kinds: Arc<dyn AgentKindProvider>,
    /// Archive retention period in days (default 30).
    pub archive_retention_days: u64,
    /// 恒有值的单一机器级边界（add-workspace-root）：项目注册、项目列表、
    /// browse-dirs 的起点与显式 root 都收敛到它之内。
    pub workspace_root: std::path::PathBuf,
    /// skills 管理面的仓操作接缝；未接线的最小装配按空仓诚实退化。
    pub skills: Arc<dyn SkillsService>,
    /// 构建信息：装配点传入，`/api/about` 只读透出。
    pub build: BuildInfo,
    /// 任务中心开关（`[service.webui] task_center_enabled`，默认 true）。
    pub task_center_enabled: bool,
}

impl Default for WebUiOptions {
    fn default() -> Self {
        Self {
            agent_kinds: Arc::new(ConfigAgentKindProvider::new(Vec::new())),
            archive_retention_days: 30,
            workspace_root: fallback_workspace_root(),
            skills: Arc::new(UnwiredSkills),
            build: BuildInfo::unknown(),
            task_center_enabled: true,
        }
    }
}

/// Build the axum Router with all WebUI routes and the default options.
pub fn build_router(
    backend: Arc<dyn SessionBackend>,
    router: RouterInfo,
    card_config: CardConfig,
) -> Router {
    build_router_with(backend, router, card_config, WebUiOptions::default())
}

/// Build the axum Router with an explicit options set (agent kinds, workspace
/// root, skills service, build info, retention and task-center switch).
/// 鉴权按 `off` 装配（auth 未配置的行为）。
pub fn build_router_with(
    backend: Arc<dyn SessionBackend>,
    router: RouterInfo,
    card_config: CardConfig,
    options: WebUiOptions,
) -> Router {
    build_router_with_auth(backend, router, card_config, options, WebUiAuth::Off)
}

/// Build the axum Router with an explicit auth state（restore-webui-auth 3.1
/// 的接线入口）：路由注册面与 `auth_guard` 的执法都按 `auth` 的模式分支。
pub fn build_router_with_auth(
    backend: Arc<dyn SessionBackend>,
    router: RouterInfo,
    card_config: CardConfig,
    options: WebUiOptions,
    auth: WebUiAuth,
) -> Router {
    let WebUiOptions {
        agent_kinds,
        archive_retention_days,
        workspace_root,
        skills,
        build,
        task_center_enabled,
    } = options;
    let state = WebUiState {
        backend,
        router,
        started_at: Instant::now(),
        card_config,
        agent_kinds,
        archive_retention_days,
        auth: auth.clone(),
        workspace_root,
        skills,
        build,
        tasks: Arc::new(crate::task_events::TaskEventHub::new()),
        task_center_enabled,
    };

    // Core SPA + API + WS routes, bound to WebUiState.
    let core = Router::new()
        .route("/", get(assets::index))
        .route("/assets/{*path}", get(assets::asset))
        .route("/health", get(routes::health))
        // 鉴权状态探针：每种模式都注册且恒 200（前端启动时探一次定模式）。
        .route("/api/auth/me", get(api::auth_me))
        .route(
            "/api/sessions",
            get(api::sessions_list).post(api::create_session),
        )
        .route("/api/sessions/{key}", get(api::session_detail))
        .route("/api/sessions/{key}/message", post(api::send_message))
        // workbench-interaction-polish 1.2：中断在飞 turn（cancel 链路 BFF 面）。
        .route("/api/sessions/{key}/cancel", post(api::cancel_session))
        // 聚焦即拉起（workbench-live-conversation-flow 3.1）。
        .route("/api/sessions/{key}/activate", post(api::activate_session))
        .route("/api/sessions/{key}/model", post(api::set_session_model))
        // （add-agent-mode-selection）中程切换会话权限模式。
        .route("/api/sessions/{key}/mode", post(api::set_session_mode))
        .route("/api/sessions/{key}/close", post(api::close_session))
        .route("/api/sessions/{key}/switch", post(api::switch_session))
        // fix-webui-approval-restore-and-session-identity 1.2：待批审批读模型
        // （刷新/重连后审批面重建的数据源）。
        .route("/api/sessions/{key}/approvals", get(api::session_approvals))
        // fix-webui-approval-restore-and-session-identity 5.1：会话命名。
        .route("/api/sessions/{key}/label", post(api::set_session_label))
        // workbench-turn-queue 6.2：待生效提交的管理面（remove / move）。
        .route(
            "/api/sessions/{key}/pending/{pending_id}/remove",
            post(api::pending_remove),
        )
        .route(
            "/api/sessions/{key}/pending/{pending_id}/move",
            post(api::pending_move),
        )
        .route("/api/summary", get(api::summary))
        .route(
            "/api/permissions/{request_id}/answer",
            post(api::answer_permission),
        )
        .route("/api/provider-presets", get(routes::provider_presets))
        .route("/api/provider-defaults", get(routes::provider_defaults))
        .route("/api/providers", get(routes::providers_list))
        .route("/api/about", get(api::about))
        // add-usage-statistics 3.1：usage 时序聚合反代。
        .route("/api/usage/timeseries", get(api::usage_timeseries))
        // split-env-vars-settings-section 1.1：环境变量只读清单。
        .route("/api/env", get(api::env_vars))
        .route("/api/agents", get(api::agent_kinds))
        .route(
            "/api/projects",
            get(api::projects_list).post(api::projects_add),
        )
        .route("/api/fs/browse-dirs", get(api::browse_dirs))
        // add-webui-round7-gaps 3.1：目录选择器新建子目录（写面）。
        .route("/api/fs/mkdir", post(api::mkdir))
        .route("/api/archive", get(api::archive_list))
        .route("/api/archive/{key}", get(api::archive_detail))
        .route("/api/sessions/{key}/archive", post(api::archive_session))
        .route("/api/sessions/{key}/restore", post(api::restore_session))
        .route("/api/projects/reorder", post(api::projects_reorder))
        .route("/api/projects/{id}/remove", post(api::projects_remove))
        // fix-webui-qa-round9 3.1：项目重命名（rail 行菜单入口）。
        .route("/api/projects/{id}/rename", post(api::projects_rename))
        .route("/api/projects/{id}/branch", get(api::projects_branch))
        // agent-task-center 3.1~3.10：项目任务中心（beads 薄封装）。
        // 静态段 `refresh` 与 `{task_id}` 并存——axum 0.8 静态段优先。
        .route(
            "/api/projects/{id}/tasks",
            get(crate::task_routes::tasks_list).post(crate::task_routes::tasks_create),
        )
        .route(
            "/api/projects/{id}/tasks/refresh",
            post(crate::task_routes::tasks_refresh),
        )
        .route(
            "/api/projects/{id}/tasks/{task_id}",
            get(crate::task_routes::tasks_show),
        )
        .route(
            "/api/projects/{id}/tasks/{task_id}/claim",
            post(crate::task_routes::tasks_claim),
        )
        .route(
            "/api/projects/{id}/tasks/{task_id}/release",
            post(crate::task_routes::tasks_release),
        )
        .route(
            "/api/projects/{id}/tasks/{task_id}/assign",
            post(crate::task_routes::tasks_assign),
        )
        .route(
            "/api/projects/{id}/tasks/{task_id}/review",
            post(crate::task_routes::tasks_review),
        )
        .route(
            "/api/projects/{id}/tasks/{task_id}/close",
            post(crate::task_routes::tasks_close),
        )
        .route(
            "/api/projects/{id}/tasks/{task_id}/comment",
            post(crate::task_routes::tasks_comment),
        )
        // add-agent-skills 5.1：skills 管理面（列表 / 详情 / 只删仓 / 投影）。
        // static `sync` 与 `{name}` 不同方法不冲突，静态段优先匹配。
        .route("/api/skills", get(crate::skills::skills_list))
        .route("/api/skills/sync", post(crate::skills::skills_sync))
        .route(
            "/api/skills/{name}",
            get(crate::skills::skills_detail).delete(crate::skills::skills_delete),
        )
        .route("/ws", get(api::ws_handler))
        .with_state(state.clone());

    // 登录/登出与用户管理面：**只在 rbac 模式注册**（restore-webui-auth
    // D4/D13：`off` 与 `token` 没有用户库，这几个路径必须是 404）。
    // `GET /api/auth/me` 例外——它在上面的 core 路由里，三态都有。
    let auth_routes: Router = if matches!(auth, WebUiAuth::Rbac(_)) {
        Router::new()
            .route("/api/auth/login", post(api::auth_login))
            .route("/api/auth/logout", post(api::auth_logout))
            .route("/api/users", get(api::users_list).post(api::users_create))
            .route(
                "/api/users/{id}/password",
                post(api::users_set_password),
            )
            .route("/api/users/{id}/role", post(api::users_set_role))
            .route("/api/users/{id}/enabled", post(api::users_set_enabled))
            .route("/api/users/{id}", delete(api::users_delete))
            .with_state(state.clone())
    } else {
        Router::new().with_state(state.clone())
    };

    // provider 管理面 mutation 子 router：独立子 router，守卫只套这一组
    // （POST-only + loopback origin check）。
    let router_mutations = Router::new()
        .route("/api/providers", post(routes::provider_create))
        .route(
            "/api/providers/{name}",
            axum::routing::put(routes::provider_update).delete(routes::provider_delete),
        )
        .route("/api/providers/{name}/probe", post(routes::provider_probe))
        // revamp-provider-editor 2.1：草稿探测（POST-only + loopback origin，
        // 与其余 provider 写面同守卫；权限表按只读 probe 豁免）。
        .route(
            "/api/providers/probe-draft",
            post(routes::provider_probe_draft),
        )
        // add-agent-settings-and-session-titles 4.1：agent 管理面（增删改）；
        // 读面 GET /api/agents 在 core 路由里（driver-free catalog）。
        .route("/api/agents", post(routes::agent_create))
        // add-agent-auto-install 2.1：一键安装已知配方。静态段
        // `/api/agents/install` 注册在 `/api/agents/{id}` 之前（axum 0.8 静态段
        // 优先，双保险）。
        .route("/api/agents/install", post(routes::agent_install))
        .route(
            "/api/agents/{id}",
            axum::routing::put(routes::agent_update).delete(routes::agent_delete),
        )
        .layer(axum::middleware::from_fn(routes::provider_mutation_guard))
        .with_state(state.clone());

    core.merge(router_mutations)
        .merge(auth_routes)
        .fallback(assets::spa_fallback)
        // 鉴权门（restore-webui-auth 3.1）：套在 merge 之后的全量路由上，
        // 按路径选择——`/api/*` 与 `/ws` 要会话并按中央权限表执法；静态
        // 资源、SPA fallback 与 `/health` 恒放行；`off` 模式整体直通。
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_guard,
        ))
        // 请求来源护栏套在鉴权门之外（Host 护栏先于鉴权裁决）：Host 必须是
        // IP 字面量或 localhost，/ws 另加同源规则，变更方法保留既有同源校验。
        .layer(axum::middleware::from_fn(request_source_guard))
}

// ─── 鉴权门（restore-webui-auth 3.1）────────────────────────────────────────

/// 鉴权豁免路径：`GET /api/auth/me`（恒 200，报告模式与身份）与 rbac 的
/// 登录/登出端点（登录本身不能要求会话）。
fn is_auth_exempt_path(path: &str) -> bool {
    path == "/api/auth/me" || path == "/api/auth/login" || path == "/api/auth/logout"
}

/// 只在 rbac 模式注册的路径面（登录/登出/用户管理）。`off` 与 `token` 模式
/// 下它们**未注册**，鉴权门也不执法——请求落到 404（spec「token 模式无用户
/// 库与用户管理面」/「无用户库的模式不提供密码登录」/「非 rbac 模式无用户
/// 管理面」），而不是被登录门拦成 401。
fn is_rbac_only_path(path: &str) -> bool {
    path == "/api/auth/login"
        || path == "/api/auth/logout"
        || path == "/api/users"
        || path.starts_with("/api/users/")
}

/// 需要会话的路径面：JSON API 与 WebSocket。静态 SPA 资源与 `/health`
/// 保持公开（登录页因此能在未认证时加载）。
fn is_protected_path(path: &str) -> bool {
    path == "/ws" || path.starts_with("/api/")
}

/// RBAC 中央权限表（restore-webui-auth D7）：`路径 + 方法 → 所需权限`；
/// `None` = 认证即可、不按角色执法（spec 权限表最后一行「只读」不设词，
/// 故 GET 一律不挂词——只有 `/api/users*` 例外：用户管理面**全部**方法
/// 仅限 root）。
///
/// | 路由面 | 方法 | 权限 |
/// |---|---|---|
/// | `/api/users*`（列表/创建/改密/改角色/启停/删除） | 全部 | `users.manage`（仅 root） |
/// | `/api/providers*` 写（增/改/删，含 key 材料） | 非安全方法 | `settings.manage`（root/admin）；`POST /api/providers/{name}/probe` 与 `POST /api/providers/probe-draft` 是只读拨测，豁免 |
/// | `/api/provider-presets`、`/api/provider-defaults` | 全部 | 无（认证即可读） |
/// | `/api/skills*` 写（sync 投影 / 删除改仓） | 非安全方法 | `settings.manage` |
/// | `/api/agents*` 写（增/改/删；`agents.manage` 折叠进 settings 档） | 非安全方法 | `settings.manage` |
/// | `/api/settings` 写（卡片/显示偏好） | 非安全方法 | `settings.manage` |
/// | `/api/sessions*`、`/api/projects*`、`/api/permissions/*` 写 | 非安全方法 | `sessions.write`（root/admin/member） |
/// | `/api/fs/mkdir` | 非安全方法 | `sessions.write` |
/// | 其余 `/api/*`（summary / 读面 / env / about / archive / browse-dirs）与 `/ws` | 全部 | 无（认证即可，viewer 可读） |
/// | `/api/auth/{me,login,logout}` | — | 豁免路径（[`is_auth_exempt_path`]），不进本表 |
///
/// 已退休的 `/api/model-aliases*` 与 `/api/admin/*` **不注册路由**，本表也
/// 不收它们——任何角色请求它们都落到 404（spec「retired router surface is
/// gone」/「admin cluster requires adapter」）。
pub fn required_permission(path: &str, method: &str) -> Option<Permission> {
    let mutating = !is_safe_method(method);
    // 用户管理面：列表也在内——非 root 一律 403，即使已认证。
    if path == "/api/users" || path.starts_with("/api/users/") {
        return Some(Permission::UsersManage);
    }
    // provider 管理面：变更面挂 settings.manage；读面保持登录门；
    // `POST /api/providers/{name}/probe` 与 `POST /api/providers/probe-draft`
    // 都是只读拨测，不执法。
    if path == "/api/providers" || path.starts_with("/api/providers/") {
        if method == "POST" && (path.ends_with("/probe") || path == "/api/providers/probe-draft") {
            return None;
        }
        return mutating.then_some(Permission::SettingsManage);
    }
    if path == "/api/provider-presets" || path == "/api/provider-defaults" {
        return None;
    }
    // skills 管理面：读维持登录门；删除与 sync（投影 + 清理落点）都是可触发
    // 删除效果的写动作，与 provider 变更面同键。
    if path == "/api/skills" || path == "/api/skills/sync" || path.starts_with("/api/skills/") {
        return mutating.then_some(Permission::SettingsManage);
    }
    if path == "/api/settings" {
        return mutating.then_some(Permission::SettingsManage);
    }
    // 会话与项目写（创建/发消息/取消/模型/mode/关闭/切换/pending 管理/归档/
    // 恢复/项目增删排序/审批应答/任务面写）。
    if path == "/api/sessions"
        || path.starts_with("/api/sessions/")
        || path == "/api/projects"
        || path.starts_with("/api/projects/")
        || path.starts_with("/api/permissions/")
    {
        return mutating.then_some(Permission::SessionsWrite);
    }
    // agent 目录写：agents.manage 折叠进 settings.manage 同档（root/admin）；
    // GET 保持登录门（agent 列表是选 agent 建会话的前置数据）。
    if path == "/api/agents" || path.starts_with("/api/agents/") {
        return mutating.then_some(Permission::SettingsManage);
    }
    // 目录选择器新建子目录：为注册项目服务的 fs 写面，挂 sessions.write。
    if path == "/api/fs/mkdir" {
        return mutating.then_some(Permission::SessionsWrite);
    }
    None
}

/// `?token=` 参数是否在场（只看名字，不解码值）。token 模式下 `GET /` 用它
/// 区分「普通访问」与「带 token 换 cookie」（后者在错 token 时必须 401）。
fn query_has_token_param(uri: &Uri) -> bool {
    uri.query().is_some_and(|query| {
        query
            .split('&')
            .any(|pair| pair.split_once('=').is_some_and(|(name, _)| name == "token"))
    })
}

/// 未认证响应（401 + `WWW-Authenticate: sebas-session`）。
fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "sebas-session")],
        axum::Json(serde_json::json!({ "error": "authentication required" })),
    )
        .into_response()
}

/// 鉴权门（restore-webui-auth 3.1）：按 `state.auth` 的模式分支执法。
///
/// 执行顺序：
/// 1. token 模式的 `GET /?token=<token>` 一次性换 cookie（唯一在豁免面上做
///    认证的入口）：token 正确 → 下发 HttpOnly cookie + `Referrer-Policy:
///    no-referrer`；错 token → 401（常量时间比较在 `TokenAuth::verify`）；
/// 2. 非受保护路径（静态资源 / SPA fallback / `/health`）与豁免路径放行；
/// 3. `off` 模式整体直通（行为与今天完全一致）；
/// 4. 身份解析：rbac 认会话 cookie（角色每请求实时解析，绝不快照），
///    token 认 Bearer / 换发的 cookie（`/ws` 另认 `?token=`）；解析不出
///    一律 401，fail-closed；
/// 5. [`required_permission`] 中央表执法：角色不足 403；
/// 6. 非安全方法同源校验（CSRF 防线，与 request-source 护栏同姿态）；
/// 7. 把 [`Identity`] 塞进 request extensions 供 handler 读取（用户管理面
///    的自指保护）。
async fn auth_guard(State(state): State<WebUiState>, req: Request<Body>, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let method = req.method().as_str().to_owned();

    // token 模式：浏览器首次以 `/?token=<token>` 打开时换一张 HttpOnly cookie
    // （值是内存会话 id，不回写 token 本身），此后凭 cookie 通行。
    if let WebUiAuth::Token(token) = &state.auth
        && path == "/"
        && method == "GET"
        && query_has_token_param(req.uri())
    {
        return match token.exchange_query_token_for_cookie(req.uri()).await {
            Some(exchange) => {
                let mut resp = next.run(req).await;
                let headers = resp.headers_mut();
                if let Ok(value) = exchange.set_cookie.parse() {
                    headers.insert(header::SET_COOKIE, value);
                }
                headers.insert(
                    header::REFERRER_POLICY,
                    header::HeaderValue::from_static("no-referrer"),
                );
                resp
            }
            None => unauthorized(),
        };
    }

    // 首启设置页与 `POST /api/auth/setup` 不恢复：任何模式、任何来源都不
    // 受理（404，spec「无设置页与 setup 端点」）——鉴权门不拦它。
    if path == "/api/auth/setup" {
        return next.run(req).await;
    }

    // 非 rbac 模式：登录/登出与用户管理面未注册，鉴权门不执法（落到 404）。
    if !matches!(state.auth, WebUiAuth::Rbac(_)) && is_rbac_only_path(&path) {
        return next.run(req).await;
    }

    if !is_protected_path(&path) || is_auth_exempt_path(&path) {
        return next.run(req).await;
    }
    if !state.auth.is_enabled() {
        return next.run(req).await;
    }

    let (parts, body) = req.into_parts();
    let Some(identity) = state.auth.identity_for_request(&parts).await else {
        // `/ws` 在升级前拒绝（不建立 socket）；API 一律 JSON 401。
        return unauthorized();
    };

    if let Some(required) = required_permission(&path, &method)
        && !identity.role.has(required)
    {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({
                "error": format!("权限不足：{} 角色无权执行该操作", identity.role),
            })),
        )
            .into_response();
    }

    // CSRF：浏览器发起的跨站写请求会带 Origin 头——与 Host 不一致即拒绝。
    // SameSite=Lax cookie 已挡掉绝大多数跨站携带，这里兜底非浏览器场景。
    let mut req = Request::from_parts(parts, body);
    if !is_safe_method(&method)
        && let Some(resp) = cross_origin_rejection(&req)
    {
        return resp;
    }

    req.extensions_mut().insert(identity);
    next.run(req).await
}

// ─── 请求来源护栏 ────────────────────────────────────────────────────────────

/// 请求来源护栏（lean-workbench-phase1 D3）：本阶段无登录，这是唯一的前置
/// 访问控制。
///
/// 1. 所有请求（含 WebSocket 升级）的 `Host` 头 host 必须是 IP 字面量
///    （v4/v6，允许任意端口）或 `localhost`，否则 403——挡住 DNS rebinding；
/// 2. `/ws` 升级额外要求 `Origin` 的 authority 等于 `Host` 的 authority，
///    或 `Origin` 的 host 是 loopback（浏览器与 Vite 代理的正常形态）；
///    无 `Origin` 的非浏览器客户端放行；
/// 3. 其余非安全方法保留既有同源校验（`cross_origin_rejection`），跨站
///    变更 POST 仍 403。
async fn request_source_guard(req: Request<Body>, next: Next) -> Response {
    if !host_allowed(&req) {
        return forbidden("request host is not an IP literal or localhost");
    }
    if req.uri().path() == "/ws" {
        if !ws_origin_allowed(&req) {
            return forbidden("cross-origin websocket upgrade rejected");
        }
    } else if !is_safe_method(req.method().as_str())
        && let Some(resp) = cross_origin_rejection(&req)
    {
        return resp;
    }
    next.run(req).await
}

/// `Host` 头（HTTP/1.1）或 URI authority（HTTP/2 `:authority`）的 host 部分
/// 必须是 IP 字面量或 `localhost`。缺头按拒绝处理（fail-closed）。
fn host_allowed(req: &Request<Body>) -> bool {
    let authority = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| req.uri().authority().map(|a| a.as_str()));
    authority.and_then(authority_host).is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok()
    })
}

/// 从 authority（`host[:port]`，IPv6 为 `[addr][:port]`）取 host 部分。
/// 未加方括号的多冒号形态不是合法 HTTP authority，按无法解析处理。
fn authority_host(authority: &str) -> Option<&str> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, _) = rest.split_once(']')?;
        return (!host.is_empty()).then_some(host);
    }
    let mut parts = authority.rsplitn(2, ':');
    let last = parts.next()?;
    let host = parts.next().unwrap_or(last);
    if host.is_empty() || host.contains(':') {
        None
    } else {
        Some(host)
    }
}

/// `/ws` 的同源规则：`Origin` 存在时必须与 `Host` 同 authority，或其 host
/// 是 loopback 地址；无 `Origin`（CLI / tokio-tungstenite 等非浏览器客户端）
/// 放行——与变更请求的同源姿态一致（[`cross_origin_rejection`]）。浏览器
/// 发起的 WS 握手总会带 `Origin`，放宽的只是非浏览器客户端。
fn ws_origin_allowed(req: &Request<Body>) -> bool {
    let Some(origin) = origin_header(req) else {
        return true;
    };
    same_origin_or_loopback(req, origin)
}

/// 从 Origin 头取 authority（host[:port]）。仅用于同源比对。
fn origin_authority(origin: &str) -> Option<&str> {
    let rest = origin.split_once("://")?.1;
    let authority = rest.split('/').next()?;
    if authority.is_empty() {
        None
    } else {
        Some(authority)
    }
}

/// 非 safe 方法的同源校验：`Origin` 头存在且既非同源、host 也非 loopback
/// → 403 响应；无 Origin（CLI/curl）放行。loopback Origin 放行与既有
/// `routes::provider_mutation_guard` 的姿态一致（spec「empty origin or
/// loopback origin passes」）：脚本/本机页面即使端口不同也不吃 403。
fn cross_origin_rejection(req: &Request<Body>) -> Option<Response> {
    let origin = origin_header(req)?;
    if same_origin_or_loopback(req, origin) {
        return None;
    }
    Some(forbidden("cross-origin request rejected"))
}

fn origin_header(req: &Request<Body>) -> Option<&str> {
    req.headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
}

/// `Origin` 的 authority 与 `Host` 逐字相同（大小写不敏感），或其 host 是
/// loopback 地址（`127.0.0.0/8`、`::1`、`localhost`）。
fn same_origin_or_loopback(req: &Request<Body>, origin: &str) -> bool {
    let same_origin = origin_authority(origin)
        .zip(
            req.headers()
                .get(header::HOST)
                .and_then(|h| h.to_str().ok()),
        )
        .is_some_and(|(origin_authority, host)| origin_authority.eq_ignore_ascii_case(host));
    same_origin || origin_is_loopback(origin)
}

fn origin_is_loopback(origin: &str) -> bool {
    let Some(host) = origin_authority(origin).and_then(authority_host) else {
        return false;
    };
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host.eq_ignore_ascii_case("localhost"),
    }
}

fn forbidden(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        axum::Json(serde_json::json!({ "error": message })),
    )
        .into_response()
}

/// GET/HEAD/OPTIONS 不改状态，不参与同源校验。
fn is_safe_method(method: &str) -> bool {
    method == "GET" || method == "HEAD" || method == "OPTIONS"
}

/// bind 地址 → 用户可点开的访问 URL：`0.0.0.0` / `::` 等通配地址在浏览器
/// 里不可点，呈现为 `127.0.0.1`；其余（loopback 或具体网卡地址）原样。
fn access_url(addr: std::net::SocketAddr) -> String {
    if addr.ip().is_unspecified() {
        format!("http://127.0.0.1:{}", addr.port())
    } else {
        format!("http://{addr}")
    }
}

/// Run the WebUI server on the given listener（auth 未配置形态）。
pub async fn run(
    backend: Arc<dyn SessionBackend>,
    router: RouterInfo,
    card_config: CardConfig,
    options: WebUiOptions,
    listener: tokio::net::TcpListener,
) {
    run_with_auth(
        backend,
        router,
        card_config,
        options,
        WebUiAuth::Off,
        listener,
    )
    .await
}

/// Run the WebUI server on the given listener with an explicit auth state
/// （restore-webui-auth 3.1/3.4 的装配入口）。
pub async fn run_with_auth(
    backend: Arc<dyn SessionBackend>,
    router: RouterInfo,
    card_config: CardConfig,
    options: WebUiOptions,
    auth: WebUiAuth,
    listener: tokio::net::TcpListener,
) {
    let addr = listener.local_addr().expect("bound listener");
    // 引导用户：就绪日志直接给出可点开的访问地址。「该地址无访问控制」警告
    // 只在**无鉴权的显式放行**绑定下出现（restore-webui-auth D6：鉴权已配置
    // 时暴露是操作者的明确选择，不告警）。
    let url = access_url(addr);
    if !addr.ip().is_loopback() && !auth.is_enabled() {
        tracing::warn!(
            %addr,
            "webui binds a non-loopback address without auth: no access control (no login, no roles)"
        );
    }
    let app = build_router_with_auth(backend, router, card_config, options, auth);
    tracing::info!(%url, "webui dashboard started");
    if let Err(e) = serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await
    {
        tracing::error!(error = %e, "webui server error");
    }
}

#[cfg(test)]
mod health_dup_tests {
    // 回归测试（sebas-hsb）：admin router 曾与 core router 重复注册
    // GET /health，merge 时 axum panic「Overlapping method route」。
    // build_router_full 无论是否有 admin adapter 都会 merge admin router，
    // 故此处构建完整 router 即可覆盖该冲突。
    use super::*;
    use crate::models::RouterInfo;
    use crate::session_backend::FakeBackend;
    use sebas_dispatch::CardConfig;

    #[test]
    fn full_router_builds_without_route_conflict() {
        let _app = build_router(
            std::sync::Arc::new(FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
        );
    }
}

#[cfg(test)]
mod agent_defaults_removed_tests {
    //! workbench-agent-wire-fix 3.3：/api/agent-defaults 端点退役——
    //! GET/PUT 一律 404（默认 provider/model 走 router admin providers 面，
    //! 默认 agent 按项目记忆）。用 404 路由层断言钉住退役。
    use super::*;
    use crate::models::RouterInfo;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use sebas_dispatch::CardConfig;
    use std::net::{IpAddr, SocketAddr};
    use tower::ServiceExt;

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    fn app() -> Router {
        build_router(
            Arc::new(FakeBackend::new()),
            RouterInfo {
                listen: None,
                ..RouterInfo::default()
            },
            CardConfig::default(),
        )
    }

    async fn req(app: Router, method: &str, uri: &str, body: Option<String>) -> StatusCode {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()));
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let req = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        resp_status(app.oneshot(req).await.unwrap()).await
    }

    async fn resp_status(resp: axum::response::Response) -> StatusCode {
        resp.status()
    }

    #[tokio::test]
    async fn agent_defaults_endpoint_is_gone() {
        let app = app();
        assert_eq!(
            req(app.clone(), "GET", "/api/agent-defaults", None).await,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            req(
                app,
                "PUT",
                "/api/agent-defaults",
                Some(r#"{"provider":"glm"}"#.into())
            )
            .await,
            StatusCode::NOT_FOUND
        );
    }
}

#[cfg(test)]
mod summary_bodies_tests {
    //! wire-webui-sebas-agent-e2e 3.1 路由层验收：`/api/summary` 把后端的
    //! 逐执行体可用性（execution_bodies）原样透传给 composer；后端不区分
    //! 执行体时该段为 null（前端降级为只看整体 reachability）。
    use super::*;
    use crate::session_backend::{ExecutionBodyStatus, FakeBackend};
    use axum::extract::ConnectInfo;
    use http_body_util::BodyExt;
    use sebas_dispatch::CardConfig;
    use tower::ServiceExt;

    fn test_addr() -> std::net::SocketAddr {
        std::net::SocketAddr::new(std::net::IpAddr::from([127, 0, 0, 1]), 12345)
    }

    async fn get_summary(app: Router) -> (StatusCode, serde_json::Value) {
        let req = Request::builder()
            .method("GET")
            .uri("/api/summary")
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()))
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, body)
    }

    #[tokio::test]
    async fn summary_passes_through_per_body_availability() {
        let backend = FakeBackend::new();
        backend.set_execution_bodies(Some(vec![
            ExecutionBodyStatus {
                name: "acp".into(),
                ok: true,
                cause: None,
            },
            ExecutionBodyStatus {
                name: "sebas".into(),
                ok: false,
                cause: Some("未配置模型 provider".into()),
            },
        ]));
        let app = build_router(
            Arc::new(backend),
            RouterInfo::default(),
            CardConfig::default(),
        );

        let (status, body) = get_summary(app).await;
        assert_eq!(status, StatusCode::OK);
        let bodies = body["execution_bodies"]
            .as_array()
            .expect("execution_bodies must be an array");
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["name"], "acp");
        assert_eq!(bodies[0]["ok"], true);
        assert!(bodies[0]["cause"].is_null());
        assert_eq!(bodies[1]["name"], "sebas");
        assert_eq!(bodies[1]["ok"], false);
        assert_eq!(bodies[1]["cause"], "未配置模型 provider");
    }

    #[tokio::test]
    async fn summary_reports_null_bodies_when_backend_does_not_distinguish() {
        let app = build_router(
            Arc::new(FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
        );

        let (status, body) = get_summary(app).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            body["execution_bodies"].is_null(),
            "no per-body report must degrade to null: {}",
            body["execution_bodies"]
        );
    }
}

#[cfg(test)]
mod request_source_guard_tests {
    //! lean-workbench-phase1 3.1/3.2 路由级验收：退役路由一律 404（不是被
    //! 守卫拒绝），以及 Host 头 / WebSocket 同源护栏的五条场景。

    use super::*;
    use crate::models::RouterInfo;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use sebas_dispatch::CardConfig;
    use tower::ServiceExt;

    fn app() -> Router {
        build_router(
            Arc::new(FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
        )
    }

    async fn request(
        app: Router,
        method: &str,
        uri: &str,
        host: Option<&str>,
        origin: Option<&str>,
        extra_upgrade_headers: bool,
    ) -> StatusCode {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(host) = host {
            builder = builder.header("host", host);
        }
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        if extra_upgrade_headers {
            builder = builder
                .header("connection", "upgrade")
                .header("upgrade", "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
        }
        let resp = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        resp.status()
    }

    /// 每个退役家族至少一条路径：没有注册路由，落到 API 兜底 404。
    /// （restore-webui-auth 3.1：`/api/auth/me` 现在每种模式都注册且恒 200，
    /// 登录/登出与用户管理面只在 rbac 注册——默认 `off` 装配下仍是 404。）
    #[tokio::test]
    async fn retired_routes_are_not_found() {
        for (method, uri) in [
            ("POST", "/api/auth/login"),
            ("POST", "/api/auth/logout"),
            ("GET", "/api/users"),
            ("GET", "/api/admin/status"),
            ("GET", "/api/settings"),
            ("GET", "/api/model-aliases"),
            ("POST", "/api/model-aliases"),
            ("GET", "/api/nodes"),
            ("GET", "/router/api/stats"),
            ("POST", "/router/api/reload"),
        ] {
            let status = request(app(), method, uri, Some("127.0.0.1:9797"), None, false).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
        }
    }

    /// 鉴权状态探针在**每种模式**下都注册且恒 200（未认证也不 401）。
    #[tokio::test]
    async fn auth_me_is_served_in_every_mode() {
        for auth in [
            WebUiAuth::Off,
            WebUiAuth::Token(Arc::new(TokenAuth::new("t").unwrap())),
        ] {
            let app = build_router_with_auth(
                Arc::new(FakeBackend::new()),
                RouterInfo::default(),
                CardConfig::default(),
                WebUiOptions::default(),
                auth,
            );
            let status = request(app, "GET", "/api/auth/me", Some("127.0.0.1:9797"), None, false)
                .await;
            assert_eq!(status, StatusCode::OK, "auth/me must be reachable");
        }
    }

    /// 场景「rebound host name is rejected」：非 IP 字面量 / localhost 的 Host
    /// 在进入路由前 403（页面与 API 一致）。
    #[tokio::test]
    async fn foreign_host_is_rejected_before_routing() {
        for uri in ["/", "/api/summary", "/health"] {
            let status = request(app(), "GET", uri, Some("attacker.example"), None, false).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "GET {uri}");
        }
    }

    /// 缺 Host 头也按拒绝处理（fail-closed；真实 HTTP/1.1 不会出现）。
    #[tokio::test]
    async fn missing_host_is_rejected() {
        let status = request(app(), "GET", "/api/summary", None, None, false).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    /// 场景「loopback browser session is served」与「Vite dev proxy origin is
    /// served」：IP 字面量 / localhost 的 Host 放行，代理形态的同源 Origin
    /// 也放行。
    #[tokio::test]
    async fn loopback_and_vite_proxy_hosts_are_served() {
        for host in ["127.0.0.1:9797", "localhost:9797", "[::1]:9797"] {
            let status = request(app(), "GET", "/api/summary", Some(host), None, false).await;
            assert_eq!(status, StatusCode::OK, "Host {host}");
        }

        // Vite 代理：Host 与 Origin 同为 127.0.0.1:5273（changeOrigin=false）。
        let status = request(
            app(),
            "GET",
            "/api/summary",
            Some("127.0.0.1:5273"),
            Some("http://127.0.0.1:5273"),
            false,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // 代理形态的变更 POST 也不被同源检查拦下（到达 handler 后是业务错误）。
        let status = request(
            app(),
            "POST",
            "/api/projects",
            Some("127.0.0.1:5273"),
            Some("http://127.0.0.1:5273"),
            false,
        )
        .await;
        assert_ne!(status, StatusCode::FORBIDDEN);
    }

    /// 场景「LAN address is served」：任何 IP 字面量都放行（非 loopback 绑定
    /// 的启动警告是另一层，不影响请求裁决）。
    #[tokio::test]
    async fn lan_ip_literal_is_served() {
        let status = request(
            app(),
            "GET",
            "/api/summary",
            Some("192.168.1.5:9797"),
            None,
            false,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    /// 场景「foreign-origin WebSocket upgrade is rejected」。
    #[tokio::test]
    async fn foreign_origin_websocket_upgrade_is_rejected() {
        let status = request(
            app(),
            "GET",
            "/ws",
            Some("127.0.0.1:9797"),
            Some("http://evil.example"),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    /// 现有变更姿态保留：跨站 Origin 的 POST 仍然 403。
    #[tokio::test]
    async fn foreign_origin_mutation_is_rejected() {
        let status = request(
            app(),
            "POST",
            "/api/sessions",
            Some("127.0.0.1:9797"),
            Some("https://evil.example"),
            false,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    /// 无 Origin（CLI/curl、非浏览器 WS 客户端）不受同源检查影响；Host 护栏
    /// 仍是唯一前置。
    #[tokio::test]
    async fn absent_origin_is_allowed() {
        let status = request(
            app(),
            "POST",
            "/api/projects",
            Some("127.0.0.1:9797"),
            None,
            false,
        )
        .await;
        assert_ne!(status, StatusCode::FORBIDDEN);
    }
}

#[cfg(test)]
mod auth_guard_tests {
    //! 鉴权门的路由级测试（restore-webui-auth 3.1/3.3）：三态分支——
    //! `off` 零影响；`rbac` 下 `/api`、`/ws` 要会话且按中央权限表执法，静态
    //! 资源 / `/health` 放行；`token` 认 Bearer / 换发的 cookie / `/ws` 的
    //! `?token=`，`GET /?token=` 一次性换 cookie。登录-使用-注销闭环、同源
    //! 校验、限速与角色实时解析一并钉住。

    use super::*;
    use crate::models::RouterInfo;
    use crate::rbac::Role;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use http_body_util::BodyExt;
    use sebas_dispatch::CardConfig;
    use std::net::{IpAddr, SocketAddr};
    use tower::ServiceExt;

    const TOKEN: &str = "s3cret-token-value";

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    fn app_with(auth: WebUiAuth) -> Router {
        build_router_with_auth(
            Arc::new(FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
            WebUiOptions::default(),
            auth,
        )
    }

    /// rbac 夹具：root alice + admin ada + member bob + viewer vic（小迭代数
    /// 提速；tempdir 由调用方持有存活——AuthHandle 持有该库的连接）。
    fn rbac_app() -> (Router, tempfile::TempDir, Arc<AuthHandle>) {
        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(AuthHandle::open_with_iterations(
            dir.path().join("auth.db"),
            1000,
        ));
        let store = auth.user_store().expect("用户库在场");
        store.setup_root("alice", "password8").unwrap();
        store.create("ada", "password8", Role::Admin).unwrap();
        store.create("bob", "password8", Role::Member).unwrap();
        store.create("vic", "password8", Role::Viewer).unwrap();
        (app_with(WebUiAuth::Rbac(auth.clone())), dir, auth)
    }

    /// 只有一个 root 的 rbac 夹具（零用户以外的最小形态）。
    fn auth_on_app() -> (Router, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(AuthHandle::open_with_iterations(
            dir.path().join("auth.db"),
            1000,
        ));
        auth.user_store()
            .expect("用户库在场")
            .setup_root("alice", "password8")
            .unwrap();
        (app_with(WebUiAuth::Rbac(auth)), dir)
    }

    fn token_app() -> (Router, Arc<TokenAuth>) {
        let token = Arc::new(TokenAuth::new(TOKEN).expect("非空 token"));
        (app_with(WebUiAuth::Token(token.clone())), token)
    }

    #[allow(clippy::too_many_arguments)]
    async fn req(
        app: Router,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        origin: Option<&str>,
        authorization: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, String, axum::http::HeaderMap) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()));
        if let Some(c) = cookie {
            builder = builder.header("cookie", c);
        }
        if let Some(o) = origin {
            builder = builder.header("origin", o);
        }
        if let Some(a) = authorization {
            builder = builder.header("authorization", a);
        }
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let req = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).to_string(), headers)
    }

    /// 简化版：只关心状态码与响应体。
    async fn req_simple(
        app: Router,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, String) {
        let (status, body, _) = req(app, method, uri, cookie, None, None, body).await;
        (status, body)
    }

    /// 走登录端点换会话 cookie（形如 `sebas_webui_session=…`）。
    async fn login_cookie(app: &Router, username: &str, password: &str) -> String {
        let login_req = Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header("content-type", "application/json")
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()))
            .body(Body::from(format!(
                r#"{{"username":"{username}","password":"{password}"}}"#
            )))
            .unwrap();
        let resp = app.clone().oneshot(login_req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "login as {username}");
        resp.headers()
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string()
    }

    // ── off 模式 ──────────────────────────────────────────────────────────

    /// `off`：全路由免登录（行为与今天完全一致），`me` 报 mode=off。
    #[tokio::test]
    async fn auth_off_keeps_routes_open() {
        let app = app_with(WebUiAuth::Off);
        let (status, _) = req_simple(app.clone(), "GET", "/api/summary", None, None).await;
        assert_eq!(status, StatusCode::OK);

        // `/ws` 不做鉴权拦截（升级本身因缺握手头失败，但不是 401）。
        let (status, _, _) = req(app.clone(), "GET", "/ws", None, None, None, None).await;
        assert_ne!(status, StatusCode::UNAUTHORIZED);

        let (status, body, _) = req(app, "GET", "/api/auth/me", None, None, None, None).await;
        assert_eq!(status, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["mode"], "off");
        assert_eq!(v["authenticated"], false);
        assert!(v["username"].is_null());
        assert!(v["role"].is_null());
    }

    // ── rbac：登录门与豁免面 ──────────────────────────────────────────────

    /// rbac：API 与 `/ws` 要会话（401），静态资源 / `/health` 放行。
    #[tokio::test]
    async fn auth_on_blocks_api_and_ws_but_not_static_or_health() {
        let (app, _dir) = auth_on_app();

        let (status, body, headers) =
            req(app.clone(), "GET", "/api/summary", None, None, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(body.contains("authentication required"), "{body}");
        assert_eq!(
            headers
                .get(axum::http::header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok()),
            Some("sebas-session")
        );

        // WS 升级前拒绝（不建立 socket）。
        let (status, _, _) = req(app.clone(), "GET", "/ws", None, None, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // 静态资源与 /health 放行。
        let (status, _) = req_simple(app.clone(), "GET", "/health", None, None).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = req_simple(app.clone(), "GET", "/", None, None).await;
        assert_eq!(status, StatusCode::OK, "SPA 入口必须公开可取");
        let (status, _) = req_simple(app, "GET", "/sessions/deep-link", None, None).await;
        assert_eq!(status, StatusCode::OK, "SPA fallback 必须公开可取");
    }

    /// 登录-使用-注销闭环 + `me` 恒 200 报告身份。
    #[tokio::test]
    async fn login_use_logout_round_trip() {
        let (app, _dir) = auth_on_app();

        // 错误密码 → 401。
        let (status, _) = req_simple(
            app.clone(),
            "POST",
            "/api/auth/login",
            None,
            Some(r#"{"username":"alice","password":"wrong"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // 缺字段 → 400。
        let (status, _) = req_simple(
            app.clone(),
            "POST",
            "/api/auth/login",
            None,
            Some(r#"{"username":"alice"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // 正确密码 → 200 + cookie。
        let login_req = Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header("content-type", "application/json")
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()))
            .body(Body::from(r#"{"username":"alice","password":"password8"}"#))
            .unwrap();
        let resp = app.clone().oneshot(login_req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = resp
            .headers()
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap()
            .to_string();
        assert!(cookie.starts_with("sebas_webui_session="), "{cookie}");
        assert!(
            cookie.contains("HttpOnly")
                && cookie.contains("SameSite=Lax")
                && cookie.contains("Path=/")
                && cookie.contains("Max-Age=86400"),
            "{cookie}"
        );
        let session = cookie.split(';').next().unwrap().trim().to_string();

        // 带 cookie 的 API 请求放行。
        let (status, _) = req_simple(app.clone(), "GET", "/api/summary", Some(&session), None).await;
        assert_eq!(status, StatusCode::OK);

        // me 报告已认证 + 用户名 + 角色（恒 200）。
        let (status, body, _) = req(
            app.clone(),
            "GET",
            "/api/auth/me",
            Some(&session),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["mode"], "rbac");
        assert_eq!(v["authenticated"], true);
        assert_eq!(v["username"], "alice");
        assert_eq!(v["role"], "root");
        assert!(v.get("needs_setup").is_none(), "不恢复 needs_setup: {body}");
        assert!(v.get("enabled").is_none(), "不恢复 enabled: {body}");

        // 未认证的 me 也恒 200。
        let (status, body, _) = req(app.clone(), "GET", "/api/auth/me", None, None, None, None).await;
        assert_eq!(status, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["mode"], "rbac");
        assert_eq!(v["authenticated"], false);

        // 注销 → 同 cookie 失效 + 清 cookie。
        let (status, _, headers) = req(
            app.clone(),
            "POST",
            "/api/auth/logout",
            Some(&session),
            None,
            None,
            Some("{}".into()),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let cleared = headers
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(cleared.contains("Max-Age=0"), "{cleared}");

        let (status, _) = req_simple(app, "GET", "/api/summary", Some(&session), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// 三种失败情形同一条 401 文案（未知用户 / 密码错 / 被禁用）。
    #[tokio::test]
    async fn credential_failures_share_one_401_body() {
        let (app, _dir, auth) = rbac_app();
        let uid = auth
            .user_store()
            .unwrap()
            .get_by_username("bob")
            .unwrap()
            .unwrap()
            .id;
        auth.user_store().unwrap().set_enabled(uid, false).unwrap();

        let mut bodies = Vec::new();
        for body in [
            r#"{"username":"nobody","password":"password8"}"#,
            r#"{"username":"alice","password":"wrong-pass"}"#,
            r#"{"username":"bob","password":"password8"}"#,
        ] {
            let (status, resp) = req_simple(
                app.clone(),
                "POST",
                "/api/auth/login",
                None,
                Some(body.into()),
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
            bodies.push(resp);
        }
        assert_eq!(bodies[0], bodies[1], "未知用户与密码错必须同文案");
        assert_eq!(bodies[1], bodies[2], "密码错与禁用账户必须同文案");
    }

    /// 有效会话但 Origin 与 Host 不同源 → 403（CSRF 兜底）。
    #[tokio::test]
    async fn cross_origin_mutation_rejected() {
        let (app, _dir) = auth_on_app();
        let cookie = login_cookie(&app, "alice", "password8").await;

        let (status, _, _) = req(
            app.clone(),
            "POST",
            "/api/sessions",
            Some(&cookie),
            Some("http://evil.example"),
            None,
            Some("{}".into()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, _) = req(
            app,
            "GET",
            "/api/summary",
            Some(&cookie),
            Some("http://127.0.0.1:12345"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    /// 同一 IP 30 秒内第 6 次尝试 → 429（不校验凭据、不建会话）。
    #[tokio::test]
    async fn login_rate_limited_per_ip() {
        let (app, _dir) = auth_on_app();
        for _ in 0..5 {
            let (status, _) = req_simple(
                app.clone(),
                "POST",
                "/api/auth/login",
                None,
                Some(r#"{"username":"alice","password":"wrong"}"#.into()),
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, _) = req_simple(
            app,
            "POST",
            "/api/auth/login",
            None,
            Some(r#"{"username":"alice","password":"password8"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    }

    // ── rbac：中央权限表执法 ──────────────────────────────────────────────

    /// spec「viewer 只读」：viewer 的会话/项目/设置写 403，读面放行；
    /// 用户管理面 viewer 也 403。
    #[tokio::test]
    async fn viewer_writes_are_403_but_reads_pass() {
        let (app, _dir, _auth) = rbac_app();
        let vic = login_cookie(&app, "vic", "password8").await;

        for (method, uri, body) in [
            ("POST", "/api/sessions", Some(r#"{"agent":"native"}"#.to_string())),
            ("POST", "/api/projects", Some(r#"{"path":"/tmp/x"}"#.to_string())),
            ("POST", "/api/settings", Some("{}".to_string())),
        ] {
            let (status, resp) =
                req_simple(app.clone(), method, uri, Some(&vic), body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {resp}");
        }

        // 读面：认证即可（viewer 可读）。
        let (status, _) = req_simple(app.clone(), "GET", "/api/summary", Some(&vic), None).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = req_simple(app, "GET", "/api/users", Some(&vic), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "用户管理面 viewer 也 403");
    }

    /// spec「admin 不能管用户」：用户管理仅 root（列表也在内）；root 通过且
    /// 列表无哈希；匿名仍是 401（登录门先于角色执法）。
    #[tokio::test]
    async fn member_and_admin_cannot_manage_users_root_can() {
        let (app, _dir, _auth) = rbac_app();
        let bob = login_cookie(&app, "bob", "password8").await;
        let ada = login_cookie(&app, "ada", "password8").await;
        let alice = login_cookie(&app, "alice", "password8").await;

        for (who, cookie) in [("member", &bob), ("admin", &ada)] {
            let (status, body) =
                req_simple(app.clone(), "GET", "/api/users", Some(cookie), None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{who} 列表必须 403: {body}");
            let (status, body) = req_simple(
                app.clone(),
                "POST",
                "/api/users",
                Some(cookie),
                Some(r#"{"username":"x","password":"password8","role":"member"}"#.into()),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{who} 建户必须 403: {body}");
        }

        // root 通过：列表 200、四个用户、无哈希字段。
        let (status, body) = req_simple(app.clone(), "GET", "/api/users", Some(&alice), None).await;
        assert_eq!(status, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["users"].as_array().expect("users array").len(), 4);
        for leak in ["salt", "hash", "iterations"] {
            assert!(!body.contains(leak), "列表泄漏 {leak}: {body}");
        }

        // 匿名仍是 401。
        let (status, _) = req_simple(app, "GET", "/api/users", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// member 持有 sessions.write：会话写到达 handler（绝不 401/403）。
    #[tokio::test]
    async fn member_session_writes_pass_the_role_gate() {
        let (app, _dir, _auth) = rbac_app();
        let bob = login_cookie(&app, "bob", "password8").await;

        let (status, body) = req_simple(
            app.clone(),
            "POST",
            "/api/sessions",
            Some(&bob),
            Some(r#"{"agent":"native"}"#.into()),
        )
        .await;
        assert_ne!(status, StatusCode::FORBIDDEN, "member 会话写不得被角色拦: {body}");
        assert_ne!(status, StatusCode::UNAUTHORIZED, "{body}");

        // 已退休的 admin 控制面：任何角色都 404（不注册路由，中央表也不收）。
        let (status, _) = req_simple(app, "GET", "/api/admin/status", Some(&bob), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// provider 变更面挂 settings.manage：member 写在 RBAC 层 403；未登录
    /// 仍被登录门拦 401（认证门先于角色执法）；probe 只读拨测不执法。
    #[tokio::test]
    async fn member_provider_write_is_role_blocked_at_the_rbac_layer() {
        let (app, _dir, _auth) = rbac_app();
        let bob = login_cookie(&app, "bob", "password8").await;
        let (status, body) = req_simple(
            app.clone(),
            "POST",
            "/api/providers",
            Some(&bob),
            Some("{}".to_string()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "member 的 provider 写必须被 RBAC 层拦截（settings.manage）: {status} {body}"
        );

        // probe 是只读拨测：member 不得被角色拦。
        let (status, body) = req_simple(
            app.clone(),
            "POST",
            "/api/providers/anthropic/probe",
            Some(&bob),
            Some("{}".to_string()),
        )
        .await;
        assert_ne!(status, StatusCode::FORBIDDEN, "probe 不按角色执法: {body}");

        // revamp-provider-editor：草稿探测同样是只读豁免（缺 base_url → 400，
        // 不是 403——角色门没有拦它）。
        let (status, body) = req_simple(
            app.clone(),
            "POST",
            "/api/providers/probe-draft",
            Some(&bob),
            Some("{}".to_string()),
        )
        .await;
        assert_ne!(
            status,
            StatusCode::FORBIDDEN,
            "草稿探测不按角色执法: {status} {body}"
        );
        assert_eq!(status, StatusCode::BAD_REQUEST, "缺 base_url → 400: {body}");

        // 一个合法草稿（协议 fake、零网络）被真正服务——只读豁免不只是「没被
        // 403」，而是 member 能拿到结果（provider-management「Draft probe
        // stays ungated」：the probe is served）。
        let (status, body) = req_simple(
            app.clone(),
            "POST",
            "/api/providers/probe-draft",
            Some(&bob),
            Some(r#"{"protocol":"fake"}"#.to_string()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "member 的合法草稿探测必须被服务: {status} {body}"
        );
        assert!(
            body.contains("test/full"),
            "草稿探测回场景模型清单: {body}"
        );

        // 未登录仍被登录门拦。
        let (status, _) = req_simple(app, "POST", "/api/providers", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// skills 面：读维持登录门；删除与 sync 都挂 settings.manage（root/admin）。
    #[tokio::test]
    async fn skills_endpoints_follow_provider_plane_permission_tier() {
        let (app, _dir, _auth) = rbac_app();
        let vic = login_cookie(&app, "vic", "password8").await;
        let bob = login_cookie(&app, "bob", "password8").await;

        let (status, body) = req_simple(app.clone(), "GET", "/api/skills", Some(&vic), None).await;
        assert_eq!(status, StatusCode::OK, "viewer 读 skills 不得被角色拦: {body}");

        for (method, uri, body) in [
            ("DELETE", "/api/skills/definitely-absent", None),
            ("POST", "/api/skills/sync", Some("{}".to_string())),
        ] {
            let (status, resp) =
                req_simple(app.clone(), method, uri, Some(&bob), body).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "member 的 skills {method} {uri} 必须 403: {resp}"
            );
            assert!(resp.contains("权限不足"), "类型化权限错误: {resp}");
        }

        let (status, _) = req_simple(app, "GET", "/api/skills", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// agents 写执法矩阵：member/viewer 对任一写 403；root/admin 穿过角色
    /// 执法到达 handler（绝不 401/403）；GET 全角色认证即可；匿名 401。
    #[tokio::test]
    async fn agents_write_matrix_follows_settings_manage_tier() {
        let (app, _dir, _auth) = rbac_app();
        let alice = login_cookie(&app, "alice", "password8").await;
        let ada = login_cookie(&app, "ada", "password8").await;
        let bob = login_cookie(&app, "bob", "password8").await;
        let vic = login_cookie(&app, "vic", "password8").await;

        for (method, uri, body) in [
            ("POST", "/api/agents", Some(r#"{"id":"probe"}"#.to_string())),
            ("PUT", "/api/agents/probe", Some("{}".to_string())),
            ("DELETE", "/api/agents/probe", None),
            ("POST", "/api/agents/install", Some(r#"{"recipe":"x"}"#.to_string())),
        ] {
            for (who, cookie) in [("member", &bob), ("viewer", &vic)] {
                let (status, resp) =
                    req_simple(app.clone(), method, uri, Some(cookie), body.clone()).await;
                assert_eq!(
                    status,
                    StatusCode::FORBIDDEN,
                    "{who} 的 agents {method} {uri} 必须 403: {resp}"
                );
            }
            for (who, cookie) in [("root", &alice), ("admin", &ada)] {
                let (status, resp) =
                    req_simple(app.clone(), method, uri, Some(cookie), body.clone()).await;
                assert_ne!(
                    status,
                    StatusCode::FORBIDDEN,
                    "{who} 的 agents {method} {uri} 必须穿过角色执法: {resp}"
                );
                assert_ne!(status, StatusCode::UNAUTHORIZED, "{resp}");
            }
        }

        for (who, cookie) in [
            ("root", &alice),
            ("admin", &ada),
            ("member", &bob),
            ("viewer", &vic),
        ] {
            let (status, body) =
                req_simple(app.clone(), "GET", "/api/agents", Some(cookie), None).await;
            assert_eq!(status, StatusCode::OK, "{who} 读 agent 目录必须放行: {body}");
        }

        let (status, _) =
            req_simple(app, "POST", "/api/agents", None, Some("{}".into())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// 角色与启用状态每请求实时解析（无快照）：admin 降级 member 后同一
    /// 会话的下一个写 403；禁用后同一会话 401。
    #[tokio::test]
    async fn role_and_enabled_resolve_live_per_request() {
        let (app, _dir, auth) = rbac_app();
        let ada = login_cookie(&app, "ada", "password8").await;

        let (status, body) = req_simple(
            app.clone(),
            "POST",
            "/api/agents",
            Some(&ada),
            Some(r#"{"id":"probe"}"#.into()),
        )
        .await;
        assert_ne!(status, StatusCode::FORBIDDEN, "降级前必须穿过角色执法: {body}");

        let uid = auth
            .user_store()
            .unwrap()
            .get_by_username("ada")
            .unwrap()
            .unwrap()
            .id;
        auth.user_store().unwrap().set_role(uid, Role::Member).unwrap();

        let (status, body) = req_simple(
            app.clone(),
            "POST",
            "/api/agents",
            Some(&ada),
            Some(r#"{"id":"probe"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "降级后必须即时 403: {body}");

        auth.user_store().unwrap().set_enabled(uid, false).unwrap();
        let (status, _) = req_simple(
            app,
            "POST",
            "/api/agents",
            Some(&ada),
            Some(r#"{"id":"probe"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "禁用后必须即时 401");
    }

    /// spec「禁用用户即刻失效」：禁用后既有会话的下一个请求 401。
    #[tokio::test]
    async fn disabled_users_existing_session_is_unauthorized() {
        let (app, _dir, auth) = rbac_app();
        let bob = login_cookie(&app, "bob", "password8").await;
        let uid = auth
            .user_store()
            .unwrap()
            .get_by_username("bob")
            .unwrap()
            .unwrap()
            .id;
        auth.user_store().unwrap().set_enabled(uid, false).unwrap();

        let (status, _) = req_simple(app, "GET", "/api/summary", Some(&bob), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "禁用用户的既有会话必须 401");
    }

    /// 用户管理面 handler：自指操作 40x；改密 / 禁用 / 删除踢会话；短密码
    /// 400；用户名撞车 409。
    #[tokio::test]
    async fn users_surface_enforces_self_protection_and_session_kicks() {
        let (app, _dir, auth) = rbac_app();
        let alice = login_cookie(&app, "alice", "password8").await;
        let alice_id = auth
            .user_store()
            .unwrap()
            .get_by_username("alice")
            .unwrap()
            .unwrap()
            .id;
        let bob_id = auth
            .user_store()
            .unwrap()
            .get_by_username("bob")
            .unwrap()
            .unwrap()
            .id;

        // root 对自己：降权 / 禁用 / 删除一律 400（自锁防护）。
        for (uri, body) in [
            (
                format!("/api/users/{alice_id}/role"),
                r#"{"role":"member"}"#.to_string(),
            ),
            (
                format!("/api/users/{alice_id}/enabled"),
                r#"{"enabled":false}"#.to_string(),
            ),
        ] {
            let (status, resp) = req_simple(app.clone(), "POST", &uri, Some(&alice), Some(body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {resp}");
        }
        let (status, resp) = req_simple(
            app.clone(),
            "DELETE",
            &format!("/api/users/{alice_id}"),
            Some(&alice),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "删自己必须 400: {resp}");

        // root 仍可改自己密码（改密踢掉该用户全部会话——含自己这条）。
        let (status, resp) = req_simple(
            app.clone(),
            "POST",
            &format!("/api/users/{alice_id}/password"),
            Some(&alice),
            Some(r#"{"password":"newpassword8"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "自助改密必须可用: {resp}");
        let (status, _) = req_simple(app.clone(), "GET", "/api/summary", Some(&alice), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "改密后自己的旧会话也失效");
        // 新密码可登录。
        let alice = login_cookie(&app, "alice", "newpassword8").await;

        // 短密码 400。
        let (status, resp) = req_simple(
            app.clone(),
            "POST",
            "/api/users",
            Some(&alice),
            Some(r#"{"username":"shorty","password":"short","role":"member"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "短密码必须 400: {resp}");

        // 用户名撞车 409（大小写不敏感）。
        let (status, resp) = req_simple(
            app.clone(),
            "POST",
            "/api/users",
            Some(&alice),
            Some(r#"{"username":"BOB","password":"password8","role":"member"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "撞车必须 409: {resp}");

        // 未知 id 404。
        let (status, _) = req_simple(
            app.clone(),
            "DELETE",
            "/api/users/99999",
            Some(&alice),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // 重置密码踢会话：bob 的旧 cookie 立即 401。
        let bob = login_cookie(&app, "bob", "password8").await;
        let (status, _) = req_simple(app.clone(), "GET", "/api/summary", Some(&bob), None).await;
        assert_eq!(status, StatusCode::OK);
        let (status, resp) = req_simple(
            app.clone(),
            "POST",
            &format!("/api/users/{bob_id}/password"),
            Some(&alice),
            Some(r#"{"password":"brandnew8"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{resp}");
        let (status, _) = req_simple(app, "GET", "/api/summary", Some(&bob), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "改密后旧会话必须 401");
    }

    /// rbac 模式下 `/api/users*` 与登录/登出注册；token 与 off 模式 404。
    #[tokio::test]
    async fn login_logout_and_users_routes_are_rbac_only() {
        let (rbac, _dir, _auth) = rbac_app();
        // rbac：路由在场（未认证 401，不是 404）。
        for (method, uri) in [
            ("POST", "/api/auth/login"),
            ("POST", "/api/auth/logout"),
            ("GET", "/api/users"),
            ("POST", "/api/users"),
            ("DELETE", "/api/users/1"),
        ] {
            let (status, _) = req_simple(rbac.clone(), method, uri, None, None).await;
            assert_ne!(status, StatusCode::NOT_FOUND, "rbac {method} {uri} 必须注册");
        }

        for auth in [
            WebUiAuth::Off,
            WebUiAuth::Token(Arc::new(TokenAuth::new(TOKEN).unwrap())),
        ] {
            let app = app_with(auth.clone());
            for (method, uri) in [
                ("POST", "/api/auth/login"),
                ("POST", "/api/auth/logout"),
                ("GET", "/api/users"),
                ("POST", "/api/users"),
                ("DELETE", "/api/users/1"),
            ] {
                let (status, _) = req_simple(app.clone(), method, uri, None, None).await;
                assert_eq!(
                    status,
                    StatusCode::NOT_FOUND,
                    "{:?} {method} {uri} 必须 404",
                    auth.mode()
                );
            }
        }
    }

    // ── token 模式 ────────────────────────────────────────────────────────

    /// token：Bearer 按 root 身份服务（全部权限）；错 token 401；未带凭据
    /// 401；`me` 报 mode=token、role=root、username=null。
    #[tokio::test]
    async fn token_bearer_is_root_and_wrong_token_is_401() {
        let (app, _token) = token_app();

        let (status, body, _) = req(
            app.clone(),
            "GET",
            "/api/summary",
            None,
            None,
            Some(&format!("Bearer {TOKEN}")),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");

        // root 权限：用户管理面未注册（404），但 agents 写面穿过角色执法。
        let (status, body) = req_simple(
            app.clone(),
            "POST",
            "/api/agents",
            None,
            Some(r#"{"id":"probe"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "无凭据必须 401: {body}");

        // 错 token（含共享前缀）一律 401。
        for wrong in ["wrong-token", &TOKEN[..TOKEN.len() - 1]] {
            let (status, _, _) = req(
                app.clone(),
                "GET",
                "/api/summary",
                None,
                None,
                Some(&format!("Bearer {wrong}")),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "错 token {wrong:?} 必须 401");
        }

        // me：未认证恒 200 报 token 模式；带 Bearer 报 root 身份。
        let (status, body, _) = req(app.clone(), "GET", "/api/auth/me", None, None, None, None).await;
        assert_eq!(status, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["mode"], "token");
        assert_eq!(v["authenticated"], false);

        let (status, body, _) = req(
            app,
            "GET",
            "/api/auth/me",
            None,
            None,
            Some(&format!("Bearer {TOKEN}")),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["authenticated"], true);
        assert_eq!(v["role"], "root");
        assert!(v["username"].is_null(), "token 模式没有用户名: {body}");
    }

    /// `GET /?token=<token>` 一次性换 cookie：此后凭 cookie 通行，不再需要
    /// `?token=`；响应带 `Referrer-Policy: no-referrer`；错 token 401。
    #[tokio::test]
    async fn token_query_exchange_mints_a_cookie_that_then_authorizes() {
        let (app, _token) = token_app();

        let (status, _, headers) = req(
            app.clone(),
            "GET",
            &format!("/?token={TOKEN}"),
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "SPA 入口照常服务");
        let set_cookie = headers
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(set_cookie.starts_with("sebas_webui_session="), "{set_cookie}");
        assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
        assert!(!set_cookie.contains(TOKEN), "cookie 不得回写 token: {set_cookie}");
        assert_eq!(
            headers
                .get(axum::http::header::REFERRER_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some("no-referrer")
        );
        let cookie = set_cookie.split(';').next().unwrap().trim().to_string();

        // 换得 cookie 后：API 与 /ws 都凭 cookie 通行（不带 ?token=）。
        let (status, body) = req_simple(app.clone(), "GET", "/api/summary", Some(&cookie), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, _, _) = req(app.clone(), "GET", "/ws", Some(&cookie), None, None, None).await;
        assert_ne!(status, StatusCode::UNAUTHORIZED, "带 cookie 的 /ws 不得被鉴权拒");

        // 错 token 的 `/?token=` → 401（常量时间比较在 TokenAuth::verify）。
        let (status, _, _) = req(
            app.clone(),
            "GET",
            "/?token=nope",
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // 不带 token 的普通 SPA 访问照常 200（豁免面不受鉴权门约束）。
        let (status, _) = req_simple(app, "GET", "/", None, None).await;
        assert_eq!(status, StatusCode::OK);
    }

    /// `/ws` 升级：token 模式认 `?token=`；未认证的升级在 socket 建立前被拒
    /// （401 形状）；rbac 模式只认 cookie。
    #[tokio::test]
    async fn ws_upgrade_refused_before_socket_and_accepts_query_token() {
        // token：?token= 放行，无凭据 401，错 token 401。
        let (app, _token) = token_app();
        let (status, _, _) = req(
            app.clone(),
            "GET",
            &format!("/ws?token={TOKEN}"),
            None,
            None,
            None,
            None,
        )
        .await;
        assert_ne!(status, StatusCode::UNAUTHORIZED, "正确 ?token= 不得被鉴权拒");
        assert_ne!(status, StatusCode::FORBIDDEN, "同源护栏之外不得拦");

        let (status, _, _) = req(app.clone(), "GET", "/ws", None, None, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "未认证升级必须 401");
        let (status, _, _) = req(app, "GET", "/ws?token=nope", None, None, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "错 ?token= 必须 401");

        // rbac：?token= 不是合法呈递，只认 cookie。
        let (rbac, _dir) = auth_on_app();
        let (status, _, _) = req(
            rbac.clone(),
            "GET",
            &format!("/ws?token={TOKEN}"),
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let cookie = login_cookie(&rbac, "alice", "password8").await;
        let (status, _, _) = req(rbac, "GET", "/ws", Some(&cookie), None, None, None).await;
        assert_ne!(status, StatusCode::UNAUTHORIZED, "带会话的 /ws 不得被鉴权拒");
    }

    // ── 中央表（纯函数）──────────────────────────────────────────────────

    /// RBAC 中央表逐行钉死（restore-webui-auth D7）。
    #[test]
    fn required_permission_table_matches_design() {
        use crate::rbac::Permission;
        // 用户管理面：全部方法 users.manage（含列表）。
        for method in ["GET", "POST", "DELETE"] {
            assert_eq!(
                required_permission("/api/users", method),
                Some(Permission::UsersManage)
            );
            assert_eq!(
                required_permission("/api/users/7/role", method),
                Some(Permission::UsersManage)
            );
        }
        // provider 写面 settings.manage；probe 豁免；读面无词。
        for method in ["POST", "PUT", "DELETE"] {
            assert_eq!(
                required_permission("/api/providers", method),
                Some(Permission::SettingsManage)
            );
        }
        assert_eq!(required_permission("/api/providers/anthropic/probe", "POST"), None);
        // revamp-provider-editor 2.1：草稿探测与编辑态 probe 同为只读豁免。
        assert_eq!(
            required_permission("/api/providers/probe-draft", "POST"),
            None
        );
        assert_eq!(required_permission("/api/providers", "GET"), None);
        assert_eq!(required_permission("/api/provider-presets", "GET"), None);
        assert_eq!(required_permission("/api/provider-defaults", "GET"), None);
        // skills / agents 写面 settings.manage，读面无词。
        assert_eq!(
            required_permission("/api/skills/sync", "POST"),
            Some(Permission::SettingsManage)
        );
        assert_eq!(
            required_permission("/api/skills/foo", "DELETE"),
            Some(Permission::SettingsManage)
        );
        assert_eq!(required_permission("/api/skills", "GET"), None);
        assert_eq!(
            required_permission("/api/agents/install", "POST"),
            Some(Permission::SettingsManage)
        );
        assert_eq!(required_permission("/api/agents/install", "GET"), None);
        assert_eq!(required_permission("/api/agents", "GET"), None);
        // 会话 / 项目 / 审批 / mkdir 写面 sessions.write，读面无词。
        for uri in [
            "/api/sessions",
            "/api/sessions/web%00x/message",
            "/api/projects",
            "/api/projects/proj-1/tasks",
            "/api/permissions/req-1/answer",
            "/api/fs/mkdir",
        ] {
            assert_eq!(
                required_permission(uri, "POST"),
                Some(Permission::SessionsWrite),
                "{uri}"
            );
            assert_eq!(required_permission(uri, "GET"), None, "{uri}");
        }
        assert_eq!(required_permission("/api/fs/browse-dirs", "GET"), None);
        // 读面与 /ws：无权限词。
        assert_eq!(required_permission("/api/summary", "GET"), None);
        assert_eq!(required_permission("/ws", "GET"), None);
        // 已退休面不收：任何方法都不挂词（落到 404）。
        for uri in ["/api/admin/status", "/api/model-aliases"] {
            assert_eq!(required_permission(uri, "GET"), None, "{uri}");
            assert_eq!(required_permission(uri, "POST"), None, "{uri}");
        }
    }
}

#[cfg(test)]
mod provider_editor_route_tests {
    //! （revamp-provider-editor 1.1/2.1/2.2/3.1）provider 编辑器后端的路由级
    //! 单测：create 只写提交字段、PUT 经真实 store 的保全 merge、草稿探测的
    //! 405/403/不落库/无 Authorization 头/失败净化/fake 场景清单，以及
    //! `/api/provider-presets` 的 fake 入口门标志。

    use super::*;
    use crate::session_backend::{FakeBackend, InProcessBackend};
    use axum::extract::ConnectInfo;
    use http_body_util::BodyExt;
    use sebas_dispatch::test_engine::{EngineGuard, install_fresh};
    use sebas_dispatch::{DispatchHandle, SessionMap};
    use std::net::{IpAddr, SocketAddr};
    use tower::ServiceExt;

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    /// 发一个请求（可选 origin / body），返回 `(status, body)`。
    async fn request(
        app: Router,
        method: &str,
        uri: &str,
        origin: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, String) {
        let mut builder = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()));
        if let Some(o) = origin {
            builder = builder.header("origin", o);
        }
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let req = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    /// 无 store 依赖的面（草稿探测、presets 500 以外的路由姿态）。
    fn fake_app() -> Router {
        build_router_with(
            Arc::new(FakeBackend::new()),
            RouterInfo::default(),
            CardConfig::default(),
            WebUiOptions::default(),
        )
    }

    /// 真 store 的 app：InProcessBackend + 全新内存引擎（guard 必须活到测试结束，
    /// 全局引擎是进程级槽）。
    fn engine_app() -> (Router, Arc<InProcessBackend>, EngineGuard) {
        let guard = install_fresh();
        let (dispatch, _out_rx) = DispatchHandle::new(SessionMap::new());
        let backend = Arc::new(InProcessBackend::new(dispatch));
        let app = build_router_with(
            backend.clone(),
            RouterInfo::default(),
            CardConfig::default(),
            WebUiOptions::default(),
        );
        (app, backend, guard)
    }

    /// store 里 provider 条目的当前落盘形状（不经 admin 行投影）。
    async fn stored_item(backend: &Arc<InProcessBackend>, name: &str) -> serde_json::Value {
        let snapshot = backend
            .state_snapshot("providers")
            .await
            .expect("providers snapshot");
        snapshot
            .get("providers")
            .and_then(|p| p.get(name))
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    }

    const FULL_SEED: &str = r#"{
        "name": "p1",
        "protocol": "openai",
        "base_url_anthropic": "https://anth.example",
        "base_url_openai_chat": "https://chat.example/v1",
        "api_key": "sk-stored",
        "default_model": "m1",
        "models": [{"id": "m1", "tags": ["vision"]}],
        "model_map": {"a": "b"}
    }"#;

    /// create 只写提交字段（不做 merge、不补默认值）。
    #[tokio::test]
    async fn provider_create_writes_exactly_the_submitted_fields() {
        let (app, backend, _engine) = engine_app();
        let (status, body) = request(
            app,
            "POST",
            "/api/providers",
            None,
            Some(r#"{"name":"p1","api_key":"sk-1"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let item = stored_item(&backend, "p1").await;
        let obj = item.as_object().expect("stored item is an object");
        assert_eq!(obj.len(), 2, "create 只写提交字段: {item}");
        assert_eq!(obj["name"], "p1");
        assert_eq!(obj["api_key"], "sk-1");
    }

    /// PUT 经真实 store 的部分更新：省略的字段保留（编辑器不暴露的
    /// protocol / model_map / 模型目录 / OpenAI 槽位一次保存不被抹掉）。
    #[tokio::test]
    async fn provider_update_preserves_omitted_fields_in_the_store() {
        let (app, backend, _engine) = engine_app();
        let (status, body) = request(
            app.clone(),
            "POST",
            "/api/providers",
            None,
            Some(FULL_SEED.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, body) = request(
            app,
            "PUT",
            "/api/providers/p1",
            None,
            Some(r#"{"default_model":"m2","api_key":""}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let item = stored_item(&backend, "p1").await;
        assert_eq!(item["default_model"], "m2");
        assert_eq!(item["api_key"], "sk-stored", "空 key 保留存量: {item}");
        assert_eq!(item["protocol"], "openai", "{item}");
        assert_eq!(item["model_map"], serde_json::json!({"a": "b"}), "{item}");
        assert_eq!(
            item["models"],
            serde_json::json!([{"id": "m1", "tags": ["vision"]}]),
            "{item}"
        );
        assert_eq!(item["base_url_openai_chat"], "https://chat.example/v1");
        assert_eq!(item["base_url_anthropic"], "https://anth.example");
    }

    /// PUT 的清除语义经真实 store：空串清槽位、null 清 key、`models: []` 留空目录。
    #[tokio::test]
    async fn provider_update_clears_explicit_empty_and_null_fields() {
        let (app, backend, _engine) = engine_app();
        let (status, body) = request(
            app.clone(),
            "POST",
            "/api/providers",
            None,
            Some(FULL_SEED.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, body) = request(
            app,
            "PUT",
            "/api/providers/p1",
            None,
            Some(r#"{"base_url_openai_chat":"","api_key":null,"models":[]}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let item = stored_item(&backend, "p1").await;
        assert!(
            item.get("base_url_openai_chat").is_none(),
            "空串必须清该槽位: {item}"
        );
        assert!(item.get("api_key").is_none(), "null 必须清 key: {item}");
        assert_eq!(
            item["models"],
            serde_json::json!([]),
            "空目录原样保留: {item}"
        );
        assert_eq!(item["base_url_anthropic"], "https://anth.example");
    }

    /// 未知字段仍交给域层拒绝（400；不被 merge 静默吞掉）。
    #[tokio::test]
    async fn provider_update_rejects_unknown_fields_through_the_domain_layer() {
        let (app, backend, _engine) = engine_app();
        let (status, _body) = request(
            app.clone(),
            "POST",
            "/api/providers",
            None,
            Some(FULL_SEED.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, body) = request(
            app,
            "PUT",
            "/api/providers/p1",
            None,
            Some(r#"{"surprise_field":1}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("surprise_field"), "{body}");
        let item = stored_item(&backend, "p1").await;
        assert_eq!(item["protocol"], "openai", "拒绝的写入不落任何字段: {item}");
    }

    /// 草稿探测：POST-only（GET → 405）+ 非 loopback origin（403）。
    #[tokio::test]
    async fn draft_probe_is_post_only_and_origin_checked() {
        let app = fake_app();
        let (status, _) =
            request(app.clone(), "GET", "/api/providers/probe-draft", None, None).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        let (status, _) = request(
            app,
            "POST",
            "/api/providers/probe-draft",
            Some("https://evil.example"),
            Some(r#"{"base_url":"https://x"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    /// 无 key 的草稿探测：上游请求不带 Authorization 头；返回 `{models}`。
    #[tokio::test]
    async fn draft_probe_without_key_sends_no_authorization_header() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
        let addr = listener.local_addr().expect("mock addr");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
                let body = r#"{"object":"list","data":[{"id":"m1"},{"id":"m2"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let app = fake_app();
        let (status, body) = request(
            app,
            "POST",
            "/api/providers/probe-draft",
            None,
            Some(serde_json::json!({"base_url": format!("http://{addr}")}).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json body");
        assert_eq!(v["models"], serde_json::json!(["m1", "m2"]), "{v}");
        assert!(v.get("provider").is_none(), "草稿探测响应只含 models: {v}");

        let head = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("mock upstream saw the request");
        assert!(head.starts_with("GET /v1/models"), "{head}");
        assert!(
            !head.to_ascii_lowercase().contains("authorization:"),
            "无 key 不得带 Authorization 头: {head}"
        );
    }

    /// `protocol = "fake"`：回场景清单、零网络（base_url 指向关闭端口也不拨）。
    #[tokio::test]
    async fn draft_probe_fake_protocol_answers_the_scenario_catalogue() {
        let app = fake_app();
        let (status, body) = request(
            app,
            "POST",
            "/api/providers/probe-draft",
            None,
            Some(
                serde_json::json!({
                    "protocol": "fake",
                    "base_url": "http://127.0.0.1:1",
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json body");
        assert_eq!(
            v["models"],
            serde_json::json!(sebas_provider::inprocess::scenario_model_ids())
        );
    }

    /// 草稿探测不落库：store 里没有任何 provider 条目。
    #[tokio::test]
    async fn draft_probe_persists_nothing() {
        let (app, backend, _engine) = engine_app();
        let (status, body) = request(
            app,
            "POST",
            "/api/providers/probe-draft",
            None,
            Some(r#"{"protocol":"fake"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let snapshot = backend
            .state_snapshot("providers")
            .await
            .expect("providers snapshot");
        let providers = snapshot
            .get("providers")
            .and_then(serde_json::Value::as_object)
            .expect("providers object");
        assert!(providers.is_empty(), "草稿探测不落库: {snapshot}");
    }

    /// 上游失败：502 + 净化原因（不含 key 材料）。
    #[tokio::test]
    async fn draft_probe_failure_is_sanitized() {
        // 拿一个确定关闭的端口（绑定后立即释放）。
        let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("bind closed port");
        let addr = closed.local_addr().expect("closed addr");
        drop(closed);

        let app = fake_app();
        let (status, body) = request(
            app,
            "POST",
            "/api/providers/probe-draft",
            None,
            Some(
                serde_json::json!({
                    "base_url": format!("http://{addr}"),
                    "api_key": "sk-leaky-draft",
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
        assert!(!body.contains("sk-leaky-draft"), "错误串不得含 key: {body}");
        assert!(body.contains("草稿探测失败"), "{body}");
    }

    /// `/api/provider-presets` 追加 `fake_entry_enabled`（debug 构建为真）与
    /// 每个 preset 条目的 `api_key_env_set`（布尔，env 就绪提示）。
    #[tokio::test]
    async fn provider_presets_carries_the_fake_entry_flag_and_env_status() {
        let (app, _backend, _engine) = engine_app();
        let (status, body) = request(app, "GET", "/api/provider-presets", None, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json body");
        assert_eq!(
            v["fake_entry_enabled"],
            serde_json::Value::Bool(true),
            "debug 构建必须报 fake 入口开启: {v}"
        );
        let presets = v["presets"]
            .as_array()
            .filter(|p| !p.is_empty())
            .expect("preset 表仍随响应下发");
        for entry in presets {
            assert!(
                entry["api_key_env_set"].is_boolean(),
                "每个 preset 条目必须带布尔 api_key_env_set: {entry}"
            );
            assert!(entry["name"].is_string(), "{entry}");
        }
    }

    /// 草稿探测带明文 key：上游请求带 `Authorization: Bearer <key>`，响应只含
    /// `{models}` 且不回显 key（provider-management「key material never reaches
    /// the result」/ webui「draft probe answers without storing」）。
    #[tokio::test]
    async fn draft_probe_with_key_sends_bearer_and_echoes_no_key() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
        let addr = listener.local_addr().expect("mock addr");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
                let body = r#"{"object":"list","data":[{"id":"m1"},{"id":"m2"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let app = fake_app();
        let (status, body) = request(
            app,
            "POST",
            "/api/providers/probe-draft",
            None,
            Some(
                serde_json::json!({
                    "base_url": format!("http://{addr}"),
                    "api_key": "sk-draft-live",
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json body");
        assert_eq!(v["models"], serde_json::json!(["m1", "m2"]), "{v}");
        assert!(
            !body.contains("sk-draft-live"),
            "响应不得回显 key 材料: {body}"
        );

        let head = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("mock upstream saw the request");
        assert!(head.starts_with("GET /v1/models"), "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains("authorization: bearer sk-draft-live"),
            "带 key 时必须作为 Bearer 凭据发出: {head}"
        );
    }

    /// `api_key_env` 不得触发任何进程环境读取：提交 `PATH`（恒在进程中）时，
    /// 上游请求不带 Authorization，响应也不回显该环境值——凭据外泄路径的
    /// 回归守卫（安全修复）。
    #[tokio::test]
    async fn draft_probe_ignores_api_key_env_names() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
        let addr = listener.local_addr().expect("mock addr");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
                let body = r#"{"object":"list","data":[{"id":"m1"},{"id":"m2"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let leaked = std::env::var("PATH").expect("PATH is always set in the test process");
        let app = fake_app();
        let (status, body) = request(
            app,
            "POST",
            "/api/providers/probe-draft",
            None,
            Some(
                serde_json::json!({
                    "base_url": format!("http://{addr}"),
                    "api_key_env": "PATH",
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json body");
        assert_eq!(v["models"], serde_json::json!(["m1", "m2"]), "{v}");
        assert!(!body.contains(&leaked), "响应不得回显环境变量值: {body}");

        let head = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("mock upstream saw the request");
        assert!(head.starts_with("GET /v1/models"), "{head}");
        assert!(
            !head.to_ascii_lowercase().contains("authorization:"),
            "api_key_env 绝不得解析为上游凭据: {head}"
        );
    }

    /// 门的覆盖面只在 UI 渲染：store 照常接受 `protocol = "fake"` 行，且该行
    /// 不携带任何端点或凭据（fake-provider-upstream「the gate does not restrict
    /// the store」/「fake control stores no endpoint or credential」）。
    #[tokio::test]
    async fn provider_create_accepts_fake_rows_with_no_endpoint_or_key() {
        let (app, backend, _engine) = engine_app();
        let (status, body) = request(
            app,
            "POST",
            "/api/providers",
            None,
            Some(r#"{"name":"fakey","protocol":"fake"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let item = stored_item(&backend, "fakey").await;
        let obj = item.as_object().expect("stored item is an object");
        assert_eq!(obj.len(), 2, "fake 行只写 name + protocol: {item}");
        assert_eq!(obj["protocol"], "fake", "{item}");
        for absent in [
            "base_url_anthropic",
            "base_url_openai_chat",
            "api_key",
            "api_key_env",
        ] {
            assert!(
                obj.get(absent).is_none(),
                "fake 行不得携带端点/凭据 '{absent}': {item}"
            );
        }
    }

    /// 编辑态抓取的 store 探测对 fake 行回场景清单（provider-management
    /// 「fake provider probe answers from the scenario catalogue」）：无 URL 的
    /// fake 行若走 HTTP 路径会因「未配置任何 base URL」被 400 拒绝，200 + 场景
    /// 清单即证明零外呼的短路生效。
    #[tokio::test]
    async fn store_probe_of_a_fake_row_answers_the_scenario_catalogue() {
        let (app, _backend, _engine) = engine_app();
        let (status, body) = request(
            app.clone(),
            "POST",
            "/api/providers",
            None,
            Some(r#"{"name":"fakey","protocol":"fake"}"#.to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, body) = request(app, "POST", "/api/providers/fakey/probe", None, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).expect("json body");
        assert_eq!(
            v["models"],
            serde_json::json!(sebas_provider::inprocess::scenario_model_ids()),
            "{v}"
        );
    }
}

#[cfg(test)]
mod workspace_root_tests {
    //! add-workspace-root 路由级验收：workspace root 恒存在——browse-dirs 的
    //! 显式 root 与项目注册路径都必须落在它之内，无参浏览起点即根本身。
    use super::*;
    use crate::models::RouterInfo;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use http_body_util::BodyExt;
    use sebas_dispatch::CardConfig;
    use serde_json::Value;
    use std::net::{IpAddr, SocketAddr};
    use tower::ServiceExt;
    // 项目 id 的 URL 段转义（非会话键编解码）：urlencoding 原样可用。
    use urlencoding::encode;

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    fn app_with_workspace_root(root: std::path::PathBuf) -> Router {
        app_on_backend(Arc::new(FakeBackend::new()), root)
    }

    async fn req(
        app: Router,
        method: &str,
        uri: &str,
        body: Option<String>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()));
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let req = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, v)
    }

    /// 在给定后端上装配 app（migrate-project-registry 6.2）：注册表已无文件
    /// 后端，测试要能自己持住 `FakeBackend` 来播种 projects 域。
    fn app_on_backend(backend: Arc<FakeBackend>, root: std::path::PathBuf) -> Router {
        build_router_with(
            backend,
            RouterInfo::default(),
            CardConfig::default(),
            WebUiOptions {
                workspace_root: root,
                ..WebUiOptions::default()
            },
        )
    }

    #[tokio::test]
    async fn project_add_rejects_path_outside_workspace_root() {
        let t = two_trees();
        let app = app_with_workspace_root(t.allowed.path().to_path_buf());
        // fail-closed：即使路径真实存在，越界也 400（先范围后存在性）。
        let body = serde_json::json!({ "path": t.outside.path().to_str().unwrap() });
        let (status, resp) = req(app, "POST", "/api/projects", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let msg = resp["error"].as_str().unwrap_or_default();
        assert!(msg.contains("超出允许范围"), "got: {msg}");
    }

    #[tokio::test]
    async fn project_add_accepts_path_inside_workspace_root() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend.enable_projects_store();
        let dir = t.allowed.path().join("proj");
        std::fs::create_dir_all(&dir).unwrap();
        // 回显的是 canonicalize_plain 的普通形（Windows 无 \\?\ 前缀）。
        let canonical = crate::fs::canonicalize_plain(&dir).expect("canonicalize proj dir");
        let body = serde_json::json!({ "path": dir.to_str().unwrap() });
        let (status, resp) = req(app, "POST", "/api/projects", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::CREATED, "resp: {resp}");
        assert_eq!(resp["path"].as_str(), Some(canonical.as_str()));
    }

    // ── 3.1 项目重命名（fix-webui-qa-round9，project-session-actions）──

    /// 成功路径：改名落注册表（列表读回新名），路径/排序等其余字段不动。
    #[tokio::test]
    async fn project_rename_updates_registry_name_in_place() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend.enable_projects_store();
        let id = backend.seed_project(
            crate::projects::LOCAL_NODE_ID,
            t.allowed.path().to_str().unwrap(),
        );

        let (status, resp) = req(
            app.clone(),
            "POST",
            &format!("/api/projects/{id}/rename"),
            Some(serde_json::json!({ "name": "  新名字  " }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{resp}");
        assert_eq!(resp["name"], "新名字", "服务端 trim 后落库");

        // 列表读回：新名在场，path 原样（spec「rename 只碰 name」）。
        let (_, list) = req(app, "GET", "/api/projects", None).await;
        let entry = list["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id.as_str())
            .expect("renamed project still listed");
        assert_eq!(entry["name"], "新名字");
        assert_eq!(
            entry["path"],
            t.allowed.path().to_str().unwrap(),
            "path must not move"
        );
    }

    /// 空名 / 纯空白 → 400（弹窗内联报错的契约面），注册表不受影响。
    #[tokio::test]
    async fn project_rename_rejects_empty_and_whitespace_names() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend.enable_projects_store();
        let id = backend.seed_project(
            crate::projects::LOCAL_NODE_ID,
            t.allowed.path().to_str().unwrap(),
        );

        for name in ["", "   "] {
            let (status, resp) = req(
                app.clone(),
                "POST",
                &format!("/api/projects/{id}/rename"),
                Some(serde_json::json!({ "name": name }).to_string()),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "name={name:?}: {resp}");
            assert_eq!(resp["code"], "empty_name", "{resp}");
        }

        // 反例守门：两次 400 没有碰注册表（名字仍是注册时的 basename）。
        let (_, list) = req(app, "GET", "/api/projects", None).await;
        let entry = list["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id.as_str())
            .expect("project still listed");
        assert_eq!(
            entry["name"],
            serde_json::json!(t.allowed.path().file_name().unwrap().to_string_lossy())
        );
    }

    /// 未知 id → 404（typed rejection；不假装成功）。
    #[tokio::test]
    async fn project_rename_unknown_id_is_not_found() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend.enable_projects_store();
        let (status, resp) = req(
            app,
            "POST",
            "/api/projects/proj-doesnotexist/rename",
            Some(serde_json::json!({ "name": "x" }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{resp}");
    }

    // ── 2.1 注册执法：越界与「不存在且越界」同文案（不借 400 探测存在性）──

    #[tokio::test]
    async fn project_add_out_of_scope_error_is_identical_for_existing_and_missing_dirs() {
        let t = two_trees();
        let app = app_with_workspace_root(t.allowed.path().to_path_buf());
        let existing = t.outside.path().join("exists-dir");
        std::fs::create_dir_all(&existing).unwrap();
        let missing = t.outside.path().join("missing-dir");

        let mut msgs = Vec::new();
        for path in [existing, missing] {
            let body = serde_json::json!({ "path": path.to_str().unwrap() });
            let (status, resp) =
                req(app.clone(), "POST", "/api/projects", Some(body.to_string())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");
            msgs.push(resp["error"].as_str().expect("error body").to_string());
        }
        assert_eq!(
            msgs[0], msgs[1],
            "越界与「不存在且越界」必须同文案，否则可探测目录存在性"
        );
        assert!(msgs[0].contains("超出允许范围"), "got: {}", msgs[0]);
    }

    // ── 2.2 列表执法 ──────────────────────────────────────────────────────

    #[tokio::test]
    async fn projects_list_hides_out_of_scope_local_project_keeps_in_scope_and_remote() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend.enable_projects_store();
        // 界内项目经 API 注册（注册走状态库，不再有文件注册表降级路径）。
        let dir = t.allowed.path().join("in-scope");
        std::fs::create_dir_all(&dir).unwrap();
        let body = serde_json::json!({ "path": dir.to_str().unwrap() });
        let (status, _) = req(app.clone(), "POST", "/api/projects", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::CREATED);
        // 越界历史项目（升级前遗留、新二进制注册不进来的形态）直接落注册表；
        // 远端项目同入注册表（不受主控 root 辖区约束）。
        let legacy = backend.seed_project(
            crate::projects::LOCAL_NODE_ID,
            t.outside.path().to_str().unwrap(),
        );
        let remote = backend.seed_project("dev-box", "/srv/repo");

        let (_, list) = req(app, "GET", "/api/projects", None).await;
        let ids: Vec<&str> = list["projects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["id"].as_str())
            .collect();
        assert!(
            !ids.contains(&legacy.as_str()),
            "越界本机项目必须隐藏: {ids:?}"
        );
        assert!(
            ids.contains(&remote.as_str()),
            "远端项目不受主控 root 影响: {ids:?}"
        );
        assert_eq!(ids.len(), 2, "界内本机项目 + 远端项目在列: {ids:?}");
    }

    #[tokio::test]
    async fn projects_list_hides_all_local_projects_when_root_unresolvable() {
        let t = two_trees();
        // 先用可解析的根注册一个界内项目。
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend.enable_projects_store();
        let dir = t.allowed.path().join("in-scope");
        std::fs::create_dir_all(&dir).unwrap();
        let body = serde_json::json!({ "path": dir.to_str().unwrap() });
        let (status, _) = req(app, "POST", "/api/projects", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::CREATED);
        let remote = backend.seed_project("dev-box", "/srv/repo");

        // root 被删/移走（不可解析）→ 本机项目全部隐藏（fail-closed），
        // 远端项目仍在列。同一个后端、只换 root：注册表是后端状态，不是文件。
        let ghost = t.allowed.path().join("__ghost_root__");
        let app = app_on_backend(backend, ghost);
        let (_, list) = req(app, "GET", "/api/projects", None).await;
        let projects = list["projects"].as_array().unwrap();
        assert!(
            projects.iter().all(|p| {
                p["node_id"]
                    .as_str()
                    .unwrap_or(crate::projects::LOCAL_NODE_ID)
                    != crate::projects::LOCAL_NODE_ID
            }),
            "root 不可解析时本机项目必须全部隐藏: {list}"
        );
        let ids: Vec<&str> = projects.iter().filter_map(|p| p["id"].as_str()).collect();
        assert_eq!(ids, [remote.as_str()], "只剩远端项目: {ids:?}");
    }

    // ── 2.3 会话面执法 ────────────────────────────────────────────────────

    fn app_and_backend_with_workspace_root(root: std::path::PathBuf) -> (Router, Arc<FakeBackend>) {
        let backend = Arc::new(FakeBackend::new());
        (app_on_backend(backend.clone(), root), backend)
    }

    /// 本机会话行（`remote: None`）：`project_dir` 即会话绑定的项目目录。
    fn local_session(reference: &str, project_dir: Option<String>) -> sebas_dispatch::SessionInfo {
        sebas_dispatch::SessionInfo {
            channel: "web".into(),
            key: reference.into(),
            session_id: None,
            status: "active".into(),
            phase: None,
            user_prompt: None,
            last_active_unix: 0,
            project_dir,
            current_model: None,
            available_models: None,
            agent_kind: None,
            usage: None,
            backend: None,
            pending: Vec::new(),
            remote: None,
            desired_mode: sebas_dispatch::engine::ask_mode(),
            effective_mode: None,
            msg_count: 0,
            available_commands: Vec::new(),
            turn_engaged: false,
            spawn_failure_reason: None,
            parked_approvals: 0,
            label: None,
            first_prompt_preview: None,
            task_id: None,
        }
    }

    fn enc_key(reference: &str) -> String {
        // 会话键编码走唯一实现（add-domain-layer 2.3）。
        sebas_channels::key::encode_channel_key("web", reference)
    }

    /// （session-parallel-liveness-and-unread-polish 1.3）spawn 失败 wire 透传：
    /// 失败会话行（/api/sessions）与详情（/api/sessions/{key}）都携带失败态
    /// （status_slug = failed）与原因原文（spawn_failure_reason）——操作者在
    /// 列表/详情就地看到「为什么失败」，不再滞留成永远排队的幽灵（
    /// session-lifecycle delta「failed spawn names the cause」的投影半边）。
    #[tokio::test]
    async fn spawn_failed_session_row_and_detail_carry_the_reason() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        let mut failed = local_session("web-failed-1", None);
        failed.status = "spawn-failed".into();
        failed.spawn_failure_reason = Some("agent binary not found: claude-fake".into());
        backend.set_sessions(vec![failed]).await;
        let key = enc_key("web-failed-1");

        // 列表行：slug 投影为 failed，原因随行可见。
        let (_, list) = req(app.clone(), "GET", "/api/sessions", None).await;
        let row = &list["recent_sessions"][0];
        assert_eq!(row["status_slug"], "failed", "row: {row}");
        assert_eq!(
            row["spawn_failure_reason"], "agent binary not found: claude-fake",
            "row must name the cause: {row}"
        );

        // 详情：同一份原因原文透传（composer 就地呈现的数据源）。
        let (_, detail) = req(app, "GET", &format!("/api/sessions/{key}"), None).await;
        assert_eq!(detail["status_slug"], "failed", "detail: {detail}");
        assert_eq!(
            detail["spawn_failure_reason"], "agent binary not found: claude-fake",
            "detail must name the cause: {detail}"
        );

        // 非失败会话不得携带该键（skip_serializing_if：wire 干净）。
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend
            .set_sessions(vec![local_session("web-ok", None)])
            .await;
        let (_, list) = req(app, "GET", "/api/sessions", None).await;
        let row = &list["recent_sessions"][0];
        assert!(
            row.get("spawn_failure_reason").is_none(),
            "healthy row must not carry the key: {row}"
        );
    }

    #[tokio::test]
    async fn detail_message_and_switch_reject_out_of_scope_local_project() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        let outside = crate::fs::canonicalize_plain(t.outside.path()).expect("canonicalize");
        backend
            .set_sessions(vec![local_session("oos", Some(outside))])
            .await;
        let key = enc_key("oos");

        // detail / message / switch 一律 400 typed 拒绝，文案点名越界。
        let cases = [
            (
                axum::http::Method::GET,
                format!("/api/sessions/{key}"),
                None,
            ),
            (
                axum::http::Method::POST,
                format!("/api/sessions/{key}/message"),
                Some(r#"{"message":"hi"}"#.to_string()),
            ),
            (
                axum::http::Method::POST,
                format!("/api/sessions/{key}/switch"),
                None,
            ),
        ];
        for (method, uri, body) in cases {
            let (status, resp) = req(app.clone(), method.as_str(), &uri, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {resp}");
            let msg = resp["error"].as_str().unwrap_or_default();
            assert!(msg.contains("超出允许范围"), "{uri}: {msg}");
        }

        // switch 被拒后 focus 指针不动（拒绝不留痕迹）。
        assert!(
            backend.focused().await.is_none(),
            "拒绝的 switch 不得改 focus"
        );
    }

    #[tokio::test]
    async fn inbox_and_remote_sessions_stay_outside_the_fence() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        // inbox 会话不绑目录；远端会话的 project_dir 在那台机器上，主控 root
        // 无从裁决（即使路径形似越界）。
        let mut remote = local_session("rem", Some("/srv/definitely/elsewhere".into()));
        remote.remote = Some(sebas_dispatch::RemoteSessionView {
            node_id: "dev-box".into(),
            node_status: "online".into(),
            node_cause: None,
            desired_mode: Some(sebas_dispatch::engine::ask_mode()),
            effective_mode: None,
            parked_approvals: 0,
            desired_provider: None,
            provider: None,
            provider_cause: None,
        });
        backend
            .set_sessions(vec![local_session("inbox", None), remote])
            .await;

        for reference in ["inbox", "rem"] {
            let key = enc_key(reference);
            let (status, resp) = req(
                app.clone(),
                axum::http::Method::GET.as_str(),
                &format!("/api/sessions/{key}"),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{reference}: {resp}");
            let (status, _) = req(
                app.clone(),
                axum::http::Method::POST.as_str(),
                &format!("/api/sessions/{key}/message"),
                Some(r#"{"message":"hi"}"#.to_string()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{reference} 的 message 必须放行");
        }
    }

    #[allow(clippy::await_holding_lock)] // 串行锁有意横跨整个测试调用
    #[tokio::test]
    async fn close_and_archive_stay_available_for_out_of_scope_session() {
        // archive 写的是 SEBAS_ARCHIVE_PATH（进程全局）：与 archive.rs 测试共用
        // 其串行锁并重定向到一次性文件，绝不落真实 ~/.sebas。锁跨 await 是刻意
        // 的——整个异步测试体都要串行。
        let _archive_guard = crate::archive::test_env_lock();
        let archive_dir = tempfile::tempdir().unwrap();
        let prev_archive = std::env::var("SEBAS_ARCHIVE_PATH").ok();
        // SAFETY: archive::test_env_lock 保证进程内 archive 测试串行。
        unsafe {
            std::env::set_var(
                "SEBAS_ARCHIVE_PATH",
                archive_dir.path().join("archive.json"),
            );
        }

        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        let outside = crate::fs::canonicalize_plain(t.outside.path()).expect("canonicalize");

        // close 放行（围栏不锁垃圾）。
        backend
            .set_sessions(vec![local_session("oos", Some(outside.clone()))])
            .await;
        let key = enc_key("oos");
        let (status, resp) = req(
            app.clone(),
            axum::http::Method::POST.as_str(),
            &format!("/api/sessions/{key}/close"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{resp}");

        // archive 放行（close 已移除会话，重新种子）。
        backend
            .set_sessions(vec![local_session("oos2", Some(outside))])
            .await;
        let key2 = enc_key("oos2");
        let (status, resp) = req(
            app,
            axum::http::Method::POST.as_str(),
            &format!("/api/sessions/{key2}/archive"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{resp}");

        // SAFETY: 同上（锁仍持有）。
        unsafe {
            match prev_archive {
                Some(p) => std::env::set_var("SEBAS_ARCHIVE_PATH", p),
                None => std::env::remove_var("SEBAS_ARCHIVE_PATH"),
            }
        }
    }

    #[tokio::test]
    async fn create_with_out_of_scope_project_id_is_rejected_without_spawning() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend.enable_projects_store();
        // 越界历史项目（升级前遗留）直接落注册表。
        let legacy = backend.seed_project(
            crate::projects::LOCAL_NODE_ID,
            t.outside.path().to_str().unwrap(),
        );
        let body = serde_json::json!({ "project_id": legacy, "agent": "claude" });
        let (status, resp) =
            req(app.clone(), "POST", "/api/sessions", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{resp}");
        assert!(
            resp["error"]
                .as_str()
                .unwrap_or_default()
                .contains("超出允许范围"),
            "{resp}"
        );
        assert!(
            backend.snapshot().await.is_empty(),
            "携越界项目的 create 不得产生任何会话"
        );

        // 反例：界内项目照常创建 0-turn 占位。
        let dir = t.allowed.path().join("in-scope");
        std::fs::create_dir_all(&dir).unwrap();
        let inside = backend.seed_project(crate::projects::LOCAL_NODE_ID, dir.to_str().unwrap());
        let body = serde_json::json!({ "project_id": inside, "agent": "claude" });
        let (status, resp) = req(app, "POST", "/api/sessions", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::CREATED, "{resp}");
    }

    #[tokio::test]
    async fn branch_probe_reports_out_of_scope_project_as_inaccessible() {
        let t = two_trees();
        let (app, backend) = app_and_backend_with_workspace_root(t.allowed.path().to_path_buf());
        backend.enable_projects_store();
        // 界内 git 项目（对照：可达 + 分支可读）。
        let inside = t.allowed.path().join("repo");
        std::fs::create_dir_all(inside.join(".git")).unwrap();
        std::fs::write(inside.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let in_scope =
            backend.seed_project(crate::projects::LOCAL_NODE_ID, inside.to_str().unwrap());
        // 越界遗留项目：目录真实存在，但探测必须按不可达处理（不暴露存在性）。
        let out_scope = backend.seed_project(
            crate::projects::LOCAL_NODE_ID,
            t.outside.path().to_str().unwrap(),
        );

        let uri = format!("/api/projects/{}/branch", encode(&out_scope));
        let (status, body) = req(app.clone(), "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["accessible"], false, "越界项目按不可达处理: {body}");
        assert_eq!(body["branch"], serde_json::Value::Null, "{body}");

        let uri = format!("/api/projects/{}/branch", encode(&in_scope));
        let (status, body) = req(app, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["accessible"], true, "{body}");
        assert_eq!(body["branch"], "main", "{body}");
    }

    /// 两个互不为邻的 tempdir 树：`allowed/`（有子目录）与 `outside/`。
    struct Trees {
        allowed: tempfile::TempDir,
        outside: tempfile::TempDir,
    }

    fn two_trees() -> Trees {
        let allowed = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(allowed.path().join("sub")).unwrap();
        Trees { allowed, outside }
    }

    #[tokio::test]
    async fn browse_dirs_rejects_root_outside_workspace_root() {
        let t = two_trees();
        let app = app_with_workspace_root(t.allowed.path().to_path_buf());
        let uri = format!(
            "/api/fs/browse-dirs?root={}",
            urlencoding_encode(t.outside.path().to_str().unwrap())
        );
        let (status, body) = req(app, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let msg = body["error"].as_str().unwrap_or_default();
        assert!(msg.contains("超出允许范围"), "got: {msg}");
        assert!(
            !msg.contains(t.outside.path().to_str().unwrap()),
            "resolved path must not leak: {msg}"
        );
    }

    #[tokio::test]
    async fn browse_dirs_accepts_root_inside_workspace_root() {
        let t = two_trees();
        let app = app_with_workspace_root(t.allowed.path().to_path_buf());
        let uri = format!(
            "/api/fs/browse-dirs?root={}",
            urlencoding_encode(t.allowed.path().to_str().unwrap())
        );
        let (status, body) = req(app, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK);
        let names: Vec<&str> = body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["name"].as_str())
            .collect();
        assert!(names.contains(&"sub"), "entries: {body}");
    }

    /// spec「browse-dirs defaults to the workspace root」：无 root 参数的
    /// 浏览起点就是 workspace root，回显其 canonical 形。
    #[tokio::test]
    async fn browse_dirs_without_root_starts_at_workspace_root() {
        let t = two_trees();
        let app = app_with_workspace_root(t.allowed.path().to_path_buf());
        let (status, body) = req(app, "GET", "/api/fs/browse-dirs", None).await;
        assert_eq!(status, StatusCode::OK, "body: {body}");
        assert_eq!(
            body["path"].as_str(),
            Some(
                dunce::simplified(t.allowed.path())
                    .to_string_lossy()
                    .as_ref()
            )
        );
    }

    fn urlencoding_encode(s: &str) -> String {
        // 最小 percent-encode：只编码查询串里非法的字符（测试路径均为
        // tempdir 生成的安全 ASCII）。
        s.replace(' ', "%20")
    }

    // ── add-webui-round7-gaps 3.1：POST /api/fs/mkdir（webui/projects spec）──

    /// 边界内建目录成功：201 + 回显（browse-dirs 同形），树中立即可见。
    #[tokio::test]
    async fn mkdir_creates_inside_workspace_root_and_browse_sees_it() {
        let t = two_trees();
        let app = app_with_workspace_root(t.allowed.path().to_path_buf());
        let body = serde_json::json!({ "path": "", "name": "新项目" });
        let (status, resp) = req(app, "POST", "/api/fs/mkdir", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::CREATED, "resp: {resp}");
        assert_eq!(resp["name"].as_str(), Some("新项目"));
        assert_eq!(
            resp["path"].as_str(),
            Some(
                dunce::simplified(t.allowed.path())
                    .to_string_lossy()
                    .as_ref()
            )
        );
        assert!(t.allowed.path().join("新项目").is_dir());

        // 创建后的目录立即经 browse-dirs 可见（「无需手工刷新」的服务端半边）。
        let app = app_with_workspace_root(t.allowed.path().to_path_buf());
        let (status, body) = req(app, "GET", "/api/fs/browse-dirs", None).await;
        assert_eq!(status, StatusCode::OK);
        let names: Vec<&str> = body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["name"].as_str())
            .collect();
        assert!(names.contains(&"新项目"), "entries: {body}");
    }

    /// 负路径（路由面）：越界父 / 父缺失 / 非法名 / 同名 → 类型化 400 +
    /// 中文原因，文件系统零副作用。
    #[tokio::test]
    async fn mkdir_route_rejections_are_typed_and_side_effect_free() {
        let t = two_trees();
        let outside_dir = t.outside.path().join("evil-target");

        let cases: Vec<(serde_json::Value, String)> = vec![
            (
                serde_json::json!({ "path": t.outside.path().to_str().unwrap(), "name": "x" }),
                "路径超出根目录范围".into(),
            ),
            (
                serde_json::json!({ "path": "no_such_parent", "name": "x" }),
                "路径不存在或无法访问".into(),
            ),
            (
                serde_json::json!({ "path": "", "name": "../escape" }),
                "路径分隔符".into(),
            ),
            (
                serde_json::json!({ "path": "", "name": ".." }),
                "目录名".into(),
            ),
            (
                serde_json::json!({ "path": "", "name": "" }),
                "目录名不能为空".into(),
            ),
        ];
        for (body, expected) in cases {
            let app = app_with_workspace_root(t.allowed.path().to_path_buf());
            let (status, resp) = req(app, "POST", "/api/fs/mkdir", Some(body.to_string())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "resp: {resp}");
            let msg = resp["error"]
                .as_str()
                .expect("typed error body")
                .to_string();
            assert!(msg.contains(&expected), "got: {msg}");
        }
        assert!(!outside_dir.exists(), "越界请求不得在树外产生任何副作用");
        // 根下除既有 sub 外无新增条目。
        assert_eq!(std::fs::read_dir(t.allowed.path()).unwrap().count(), 1);
    }

    /// 就绪日志的引导 URL：通配 bind 呈现为 127.0.0.1（浏览器不可点
    /// 0.0.0.0），loopback / 具体网卡地址原样。
    #[test]
    fn access_url_maps_unspecified_bind_to_loopback() {
        use std::net::{Ipv4Addr, SocketAddr, SocketAddrV6};
        assert_eq!(
            access_url(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 9877))),
            "http://127.0.0.1:9877"
        );
        assert_eq!(
            access_url(SocketAddr::from((Ipv4Addr::LOCALHOST, 9877))),
            "http://127.0.0.1:9877"
        );
        assert_eq!(
            access_url(SocketAddr::from((Ipv4Addr::new(192, 168, 1, 10), 9877))),
            "http://192.168.1.10:9877"
        );
        assert_eq!(
            access_url(SocketAddr::V6(SocketAddrV6::new(
                std::net::Ipv6Addr::UNSPECIFIED,
                9877,
                0,
                0
            ))),
            "http://127.0.0.1:9877"
        );
    }
}

#[cfg(all(test, unix))]
mod system_dir_denylist_tests {
    //! add-system-dir-denylist 2.1/2.3 路由级验收：注册执法在 containment
    //! 之后追加名单判定；browse-dirs 树内隐藏名单子目录。unix 门控——名单
    //! 命中分支依赖真实系统目录（`/` 与其子目录），Windows 侧的名单语义由
    //! fs.rs 的 #[cfg(windows)] 单测覆盖。
    use super::*;
    use crate::models::RouterInfo;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use http_body_util::BodyExt;
    use sebas_dispatch::CardConfig;
    use serde_json::Value;
    use std::net::{IpAddr, SocketAddr};
    use tower::ServiceExt;

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    fn app_with_workspace_root(root: std::path::PathBuf) -> Router {
        app_on_backend(Arc::new(FakeBackend::new()), root)
    }

    /// 在给定后端上装配 app（migrate-project-registry 6.2）：注册表已无文件
    /// 后端，测试要能自己持住 `FakeBackend` 来播种 projects 域。
    fn app_on_backend(backend: Arc<FakeBackend>, root: std::path::PathBuf) -> Router {
        build_router_with(
            backend,
            RouterInfo::default(),
            CardConfig::default(),
            WebUiOptions {
                workspace_root: root,
                ..WebUiOptions::default()
            },
        )
    }

    fn app_and_backend_with_workspace_root(root: std::path::PathBuf) -> (Router, Arc<FakeBackend>) {
        let backend = Arc::new(FakeBackend::new());
        (app_on_backend(backend.clone(), root), backend)
    }

    async fn req(
        app: Router,
        method: &str,
        uri: &str,
        body: Option<String>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()));
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let req = builder.body(Body::from(body.unwrap_or_default())).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, v)
    }

    /// 2.3 主场景：workspace root=`/` 时——名单目录精确命中 400 点名入参
    /// （不含服务端解析形），根内普通目录照常 201。tempdir 都在 /tmp 之下，
    /// 按「子树放行」语义天然是合法注册位。
    #[tokio::test]
    async fn project_add_rejects_denylisted_dir_but_accepts_subtree() {
        let (app, backend) = app_and_backend_with_workspace_root(std::path::PathBuf::from("/"));
        backend.enable_projects_store();
        let body = serde_json::json!({ "path": "/usr" });
        let (status, resp) =
            req(app.clone(), "POST", "/api/projects", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "resp: {resp}");
        let msg = resp["error"].as_str().unwrap_or_default();
        assert!(msg.contains("系统目录不可注册"), "got: {msg}");
        assert!(msg.contains("/usr"), "must name the caller input: {msg}");

        let legit = tempfile::tempdir().unwrap();
        let body = serde_json::json!({ "path": legit.path().to_str().unwrap() });
        let (status, _) = req(app, "POST", "/api/projects", Some(body.to_string())).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "subtree of /tmp registers fine"
        );
    }

    /// 2.3 判定先行次序：root 收窄到普通 tempdir 后，root 外的系统目录
    /// （/usr）先撞 containment——返回越界文案而非名单文案。
    #[tokio::test]
    async fn project_add_containment_precedes_denylist() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("proj")).unwrap();
        let app = app_with_workspace_root(t.path().to_path_buf());
        let body = serde_json::json!({ "path": "/usr" });
        let (status, resp) = req(app, "POST", "/api/projects", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let msg = resp["error"].as_str().unwrap_or_default();
        assert!(
            msg.contains("超出允许范围"),
            "containment first, got: {msg}"
        );
    }

    /// 2.1/1.3 联动：browse-dirs 树内隐藏——root=`/` 时顶层条目不含名单
    /// 目录（usr、etc、bin…），普通目录照旧；不误伤 /tmp 之下的 tempdir。
    #[tokio::test]
    async fn browse_dirs_hides_denylisted_top_level_entries() {
        let app = app_with_workspace_root(std::path::PathBuf::from("/"));
        let (status, body) = req(app, "GET", "/api/fs/browse-dirs", None).await;
        assert_eq!(status, StatusCode::OK);
        let names: Vec<&str> = body["entries"]
            .as_array()
            .map(|a| a.iter().filter_map(|e| e["name"].as_str()).collect())
            .unwrap_or_default();
        for deny in ["usr", "etc", "bin", "var", "proc", "tmp"] {
            assert!(
                !names.contains(&deny),
                "denylisted top-level dir must be hidden: {names:?}"
            );
        }
    }

    /// 2.1 遍历/别名形（spec「alias and traversal resolve before the
    /// comparison」API 级）：`..` 段、双斜杠别名与 workspace root 自身都要被
    /// 名单拦下，且文案点名**原始入参**——`/tmp/../etc` 原样出现，而非服务端
    /// 解析形替换后的文案。
    #[tokio::test]
    async fn project_add_traversal_and_root_forms_rejected_naming_raw_input() {
        let app = app_with_workspace_root(std::path::PathBuf::from("/"));
        for raw in ["/tmp/../etc", "/tmp/..", "//usr", "/"] {
            let body = serde_json::json!({ "path": raw });
            let (status, resp) =
                req(app.clone(), "POST", "/api/projects", Some(body.to_string())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "raw={raw} resp: {resp}");
            let msg = resp["error"].as_str().unwrap_or_default();
            assert!(msg.contains("系统目录不可注册"), "raw={raw} got: {msg}");
            assert!(msg.contains(raw), "must name the raw input {raw}: {msg}");
        }
    }

    /// 2.1 副作用（spec「no project SHALL be registered」）：名单 400 之外
    /// 列表必须保持空——拒绝路径不得在任何降级分支落注册记录。
    #[tokio::test]
    async fn project_add_denylist_rejection_creates_no_project() {
        let (app, backend) = app_and_backend_with_workspace_root(std::path::PathBuf::from("/"));
        backend.enable_projects_store();
        let body = serde_json::json!({ "path": "/usr" });
        let (status, _) = req(app.clone(), "POST", "/api/projects", Some(body.to_string())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (_, list) = req(app, "GET", "/api/projects", None).await;
        let projects = list["projects"].as_array().expect("projects array");
        assert!(
            projects.is_empty(),
            "rejected registration must leave no project: {list}"
        );
    }

    /// 1.x round-trip 契约在「起点自身在名单上」的退化形态（root=`/`）下仍
    /// 成立：回显的 `/` 原样回传必须 200——过滤只作用于子目录条目，不改写
    /// 回显语义。
    #[tokio::test]
    async fn browse_dirs_round_trip_at_denylisted_root_still_works() {
        let app = app_with_workspace_root(std::path::PathBuf::from("/"));
        let (status, first) = req(app.clone(), "GET", "/api/fs/browse-dirs", None).await;
        assert_eq!(status, StatusCode::OK);
        let echo = first["path"].as_str().expect("echo path must be present");
        assert_eq!(echo, "/");
        let (status2, _) = req(app, "GET", "/api/fs/browse-dirs?path=/", None).await;
        assert_eq!(status2, StatusCode::OK, "echoed root must round-trip");
    }
}

#[cfg(test)]
mod restore_route_tests {
    //! 归档恢复的路由级验收（fix-webui-qa-defects 2.2，design D1）：
    //! 重建成功后才消费归档条目；重建失败（core 不可达）时 archive.json
    //! 原样保留——「消费归档 ⇄ 重建会话」同事务语义。
    use super::*;
    use crate::archive::test_env_lock;
    use crate::models::RouterInfo;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use http_body_util::BodyExt;
    use sebas_dispatch::TurnEntry;
    use sebas_dispatch::CardConfig;
    use serde_json::Value;
    use std::net::{IpAddr, SocketAddr};
    use tower::ServiceExt;

    fn test_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 12345)
    }

    fn app(backend: Arc<FakeBackend>) -> Router {
        build_router(backend, RouterInfo::default(), CardConfig::default())
    }

    async fn req(app: Router, method: &str, uri: &str) -> (StatusCode, Value) {
        let builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(test_addr()));
        let req = builder.body(Body::empty()).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, v)
    }

    /// archive env 的进程级串行临界区（与 archive.rs 测试共用一把锁）。
    /// 返回 (归档文件路径, 归档条目 key, URL 段)。条目 key 是 axum Path
    /// 解码后的原形（含 NUL）——与生产 archive handler 的存储形一致；URL
    /// 段是它的百分位编码。持锁跨 await 是刻意的——整个异步测试体都要串行。
    #[allow(clippy::await_holding_lock)]
    fn seed_archive(
        dir: &std::path::Path,
        session_id: Option<String>,
    ) -> (std::path::PathBuf, String, String) {
        // SAFETY: test_env_lock 保证进程内归档相关测试串行。
        unsafe {
            std::env::set_var("SEBAS_ARCHIVE_PATH", dir.join("archive.json"));
        }
        let raw = "web\0web-restore-1";
        // 会话键编码走唯一实现（add-domain-layer 2.3）。
        let url_segment = sebas_channels::key::encode_channel_key("web", "web-restore-1");
        crate::archive::archive_session(
            raw,
            "/proj",
            "archived label",
            session_id,
            sebas_dispatch::SessionIdentity::default(),
            30,
            vec![
                TurnEntry::prompt(0, "hello"),
                TurnEntry::markdown(1, "world"),
            ],
            None,
            None,
        )
        .expect("seed archive entry");
        (dir.join("archive.json"), raw.to_string(), url_segment)
    }

    #[allow(clippy::await_holding_lock)]
    fn clear_archive_env() {
        // SAFETY: test_env_lock 保证进程内归档相关测试串行。
        unsafe {
            std::env::remove_var("SEBAS_ARCHIVE_PATH");
        }
    }

    fn archive_snapshot(path: &std::path::Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    /// 主契约：重建成功（fake 可达）→ 200、归档条目被消费、重建请求确实
    /// 带着原 session_id 与完整转写到达了 backend 缝。
    #[allow(clippy::await_holding_lock)] // 串行锁有意横跨整个测试调用
    #[tokio::test]
    async fn restore_rebuilds_first_and_only_then_consumes_the_archive() {
        let _lock = test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let (_path, _raw_key, url) = seed_archive(dir.path(), Some("old-sid".into()));

        let backend = Arc::new(FakeBackend::new());
        let (status, resp) = req(
            app(backend.clone()),
            "POST",
            &format!("/api/sessions/{url}/restore"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "resp: {resp}");
        assert_eq!(resp["status"], "restored");

        // 归档条目已被消费（History 清空）。
        assert!(
            crate::archive::list().is_empty(),
            "the archive entry must be consumed after a successful rebuild"
        );

        // 重建请求到达缝上：原 key、原 session_id、项目、完整转写。
        let restores = backend.restores().await;
        assert_eq!(restores.len(), 1, "exactly one rebuild call: {restores:?}");
        let (key, session_id, project_dir, entries, _identity, _label, _preview) = &restores[0];
        assert_eq!(key.reference, "web-restore-1");
        assert_eq!(session_id.as_deref(), Some("old-sid"));
        assert_eq!(project_dir.as_deref(), Some("/proj"));
        assert_eq!(*entries, 2, "the full transcript rides the rebuild");
        clear_archive_env();
    }

    /// 失败路径：core 不可达 → 503，且 archive.json 一个字节都没动。
    #[allow(clippy::await_holding_lock)] // 串行锁有意横跨整个测试调用
    #[tokio::test]
    async fn failed_rebuild_leaves_the_archive_untouched() {
        let _lock = test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let (path, raw_key, url) = seed_archive(dir.path(), None);
        let before = archive_snapshot(&path);

        let backend = Arc::new(FakeBackend::new());
        backend.set_reachable(false, "core down");
        let (status, resp) = req(
            app(backend.clone()),
            "POST",
            &format!("/api/sessions/{url}/restore"),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "resp: {resp}");

        // 归档原样保留：文件未动、条目仍在（数据没有可逆丢失）。
        assert_eq!(
            archive_snapshot(&path),
            before,
            "archive.json must be byte-identical"
        );
        assert!(
            crate::archive::entry(raw_key.as_str()).is_some(),
            "the archive entry must survive a failed rebuild"
        );
        assert!(backend.restores().await.is_empty());
        clear_archive_env();
    }

    /// 未知 key 照旧 404（无条目可恢复，不触碰任何状态）。
    #[allow(clippy::await_holding_lock)] // 串行锁有意横跨整个测试调用
    #[tokio::test]
    async fn restore_unknown_key_is_a_not_found() {
        let _lock = test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: test_env_lock。
        unsafe {
            std::env::set_var("SEBAS_ARCHIVE_PATH", dir.path().join("archive.json"));
        }
        // 会话键编码走唯一实现（add-domain-layer 2.3）。
        let encoded = sebas_channels::key::encode_channel_key("web", "web-ghost");
        let backend = Arc::new(FakeBackend::new());
        let (status, _) = req(
            app(backend),
            "POST",
            &format!("/api/sessions/{encoded}/restore"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // SAFETY: test_env_lock。
        unsafe {
            std::env::remove_var("SEBAS_ARCHIVE_PATH");
        }
    }
}
#[cfg(test)]
mod session_detail_focus_tests {
    //! add-shell-cli 1.1/1.2（webui delta「Session detail can be read without
    //! focusing」）：`GET /api/sessions/{key}` 的 `focus` 三态 + `entries_after`
    //! 增量回归。读写都走真 router（middleware/JSON 投影同生产形态）。

    use super::*;
    use crate::models::RouterInfo;
    use crate::session_backend::FakeBackend;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use http_body_util::BodyExt;
    use serde_json::Value;
    use std::net::{IpAddr, SocketAddr};
    use tower::ServiceExt;

    fn app(backend: Arc<FakeBackend>) -> Router {
        build_router_with(
            backend,
            RouterInfo::default(),
            CardConfig::default(),
            WebUiOptions::default(),
        )
    }

    fn info(reference: &str) -> sebas_dispatch::SessionInfo {
        sebas_dispatch::SessionInfo {
            channel: "web".into(),
            key: reference.into(),
            session_id: None,
            status: sebas_domain::session::SessionPhase::Active,
            phase: None,
            user_prompt: None,
            last_active_unix: 0,
            project_dir: None,
            current_model: None,
            available_models: None,
            agent_kind: None,
            usage: None,
            backend: None,
            pending: Vec::new(),
            remote: None,
            desired_mode: sebas_dispatch::engine::ask_mode(),
            effective_mode: None,
            msg_count: 0,
            available_commands: Vec::new(),
            turn_engaged: false,
            spawn_failure_reason: None,
            parked_approvals: 0,
            label: None,
            first_prompt_preview: None,
            task_id: None,
        }
    }

    fn enc(reference: &str) -> String {
        sebas_channels::key::encode_channel_key("web", reference)
    }

    async fn get(app: Router, uri: &str) -> (StatusCode, Value) {
        let req = Request::builder()
            .method("GET")
            .uri(uri)
            .header("host", "127.0.0.1:12345")
            .extension(ConnectInfo(SocketAddr::new(
                IpAddr::from([127, 0, 0, 1]),
                12345,
            )))
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, v)
    }

    async fn seeded() -> (Router, Arc<FakeBackend>) {
        let backend = Arc::new(FakeBackend::new());
        backend
            .set_sessions(vec![info("web-a"), info("web-b")])
            .await;
        // a 是原聚焦会话；读 b 的详情不得搬动指针。
        backend
            .set_focus(Some(sebas_channels::key::ChannelKey::new("web", "web-a")))
            .await;
        (app(backend.clone()), backend)
    }

    #[tokio::test]
    async fn focus_zero_leaves_the_pointer_alone() {
        let (app, backend) = seeded().await;
        let (status, _) = get(app, &format!("/api/sessions/{}?focus=0", enc("web-b"))).await;
        assert_eq!(status, StatusCode::OK);
        let focused = backend.focused().await.expect("a 仍聚焦");
        assert_eq!(focused.reference, "web-a", "focus=0 不得搬动显示指针");
    }

    #[tokio::test]
    async fn absent_focus_keeps_the_old_focusing_behavior() {
        let (app, backend) = seeded().await;
        let (status, _) = get(app, &format!("/api/sessions/{}", enc("web-b"))).await;
        assert_eq!(status, StatusCode::OK);
        let focused = backend.focused().await.expect("读详情照旧聚焦");
        assert_eq!(focused.reference, "web-b");
    }

    #[tokio::test]
    async fn invalid_focus_is_a_typed_rejection_and_moves_nothing() {
        let (app, backend) = seeded().await;
        let (status, resp) = get(app, &format!("/api/sessions/{}?focus=maybe", enc("web-b"))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "resp: {resp}");
        assert!(
            resp["error"].as_str().unwrap_or_default().contains("focus"),
            "400 文案点名 focus: {resp}"
        );
        let focused = backend.focused().await.expect("a 仍聚焦");
        assert_eq!(focused.reference, "web-a", "拒绝不得搬动显示指针");
    }

    /// 1.2 回归：`entries_after` 仍是开区间增量读取，缺省聚焦行为不变。
    #[tokio::test]
    async fn entries_after_incremental_read_still_works() {
        let backend = Arc::new(FakeBackend::new());
        let mut a = info("web-a");
        let mut b = info("web-b");
        b.session_id = Some("s-b".into());
        a.session_id = Some("s-a".into());
        backend.set_sessions(vec![a, b]).await;
        backend
            .set_focus(Some(sebas_channels::key::ChannelKey::new("web", "web-a")))
            .await;
        let app = app(backend.clone());
        backend.push_turn("s-b", "prompt", "first").await;
        backend.push_turn("s-b", "content", "second").await;

        // 全量（缺省）：两条都在，且照旧聚焦。
        let (status, full) = get(app.clone(), &format!("/api/sessions/{}", enc("web-b"))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(full["entries"].as_array().unwrap().len(), 2);

        // 增量：entries_after=0 → 只回 position > 0 的条目。
        let (status, inc) = get(
            app,
            &format!("/api/sessions/{}?entries_after=0&focus=0", enc("web-b")),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let entries = inc["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "incremental payload: {inc}");
        assert_eq!(entries[0]["content"], "second");
    }
}
