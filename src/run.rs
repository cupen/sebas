//! 单进程工作台装配（lean-workbench-phase1 D1/D8）。
//!
//! 职责拆分：
//! - 出站分发 `Out` → 副作用：[`crate::dispatch`]
//! - ACP 会话生命周期（spawn/resume/pump）：[`crate::session_boot`]
//! - 状态库（settings.db + projects.db）：[`crate::sebas_state`]
//! - web UI：`sebas_webui::run`（进程内 `InProcessBackend` 是唯一后端）
//!
//! 本进程不再有 watchdog / 核心会话通道 / 节点链路 / 任何 IM 适配器：
//! 浏览器是唯一客户端，HTTP + WS 是唯一通信路径。启动失败 = stderr 一行 +
//! 普通非零退出（没有 75、没有闩锁、没有 readiness 管道）。
//!
//! 下面的 re-export 是 facade：integration tests 仍走
//! `sebas::run::{...}` 路径。

pub use crate::session_boot::{
    acp_resume_and_activate, acp_spawn_and_activate, flush_pending_prompts, spawn_acp_pump,
};

use crate::config::Config;
use crate::dispatch::dispatch_out_without_feishu;
use crate::error::Result;
use sebas_acp::AgentDriver;
use sebas_acp::manager::{AgentEntry, SessionManager};
use sebas_dispatch::engine::DispatchHandle;
use sebas_webui::server::WebUiAuth;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info, warn};

/// env 引导的用户名 / 密码（restore-webui-auth D5）：零用户库下启动时建 root；
/// 库非零时让位（幂等）。短密码只告警。
const ENV_BOOTSTRAP_USER: &str = "SEBAS_WEBUI_USER";
const ENV_BOOTSTRAP_PASSWORD: &str = "SEBAS_WEBUI_PASSWORD";

/// `[service.webui] auth` 的三态（restore-webui-auth D2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    /// 缺省 / `""`：不开鉴权。
    Off,
    /// `"rbac"`：多账户多角色 + 密码。
    Rbac,
    /// `"token"`：单 token（env-only），视为 root。
    Token,
}

impl AuthMode {
    /// 模式串 → 三态。合法词表由 `Config::parse` 的 `rejected_config_keys`
    /// 在解析期执法；这里的 `None` 分支是「绕过解析直接构造配置」的诚实兜底
    /// （未知词一律拒绝启动，不静默降级为 off）。
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        match raw.map(str::trim) {
            None | Some("") => Ok(AuthMode::Off),
            Some("rbac") => Ok(AuthMode::Rbac),
            Some("token") => Ok(AuthMode::Token),
            Some(other) => Err(crate::error::SebasError::Config(format!(
                "[service.webui] auth = \"{other}\" 不是合法模式：合法取值是 \"\" / \"rbac\" / \"token\""
            ))),
        }
    }

    /// 是否配置了鉴权（绑定闸的「auth 已配置」判定用）。
    pub fn is_configured(self) -> bool {
        !matches!(self, AuthMode::Off)
    }
}

/// 主机串是否 loopback（restore-webui-auth D6）：IP 字面量且 loopback
/// （`127.0.0.0/8`、`::1`），或 `localhost`（大小写不敏感）→ 放行；其余
/// （含 `0.0.0.0` / `::` / 域名）按非 loopback 走绑定闸。
pub fn host_is_loopback(host: &str) -> bool {
    let host = host.trim();
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    // `[::1]` 形态（方括号）也认。
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// 模式标签（启动日志 / RouterInfo 共用）。
fn auth_mode_label(mode: AuthMode) -> &'static str {
    match mode {
        AuthMode::Off => "off",
        AuthMode::Rbac => "rbac",
        AuthMode::Token => "token",
    }
}

/// 非 loopback 绑定是否放行（D6）：loopback 主机恒放行；否则需要鉴权已配置
/// 或显式 opt-in（`[service.webui] allow_non_loopback_bind` /
/// `--allow-non-loopback-bind`）。`listener` 复核用同一个判定。
pub fn bind_allowed(
    host_is_loopback: bool,
    auth_configured: bool,
    allow_non_loopback_bind: bool,
) -> bool {
    host_is_loopback || auth_configured || allow_non_loopback_bind
}

/// 拒绝启动的统一出口：返回 `SebasError::Config`，由入口（`src/main.rs` 的
/// `run_workbench`）打印**唯一一行** stderr 原因并以普通非零退出结束——这里
/// 不再自行 `eprintln!`，否则会与入口的打印叠成两行（规格要求 stderr 只有
/// 一行）。不绑定监听、不打印就绪信息、不写闩锁文件、没有专用退出码。
fn refuse_startup(reason: &str) -> crate::error::SebasError {
    crate::error::SebasError::Config(reason.to_string())
}

/// rbac 装配（restore-webui-auth D5）：打开用户库 → env 引导（零用户时建
/// root，库非零时让位）→ 零启用用户即拒绝启动（点名两条引导路径）。
fn assemble_rbac_auth() -> Result<Arc<sebas_webui::auth::AuthHandle>> {
    use sebas_webui::auth::{AuthHandle, MIN_PASSWORD_LEN};
    use sebas_webui::user_store::StoreError;

    let path = sebas_webui::user_store::default_auth_db();
    let handle = AuthHandle::open(path.clone());
    let Some(store) = handle.user_store() else {
        // auth.db 打不开：不静默降级为免鉴权——直接拒绝启动。
        return Err(refuse_startup(&format!(
            "auth = \"rbac\" 需要可用的用户库，但 auth.db 打不开（{}）；修好该文件或改用 auth = \"token\"",
            path.display()
        )));
    };

    // env 引导：零用户时建 root；库已非零时让位（不覆盖、不报错）。
    let env_user = std::env::var(ENV_BOOTSTRAP_USER)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let env_password = std::env::var(ENV_BOOTSTRAP_PASSWORD).ok();
    match (env_user, env_password) {
        (Some(user), Some(password)) => {
            let zero_users = store.count().unwrap_or(0) == 0;
            if zero_users && password.chars().count() < MIN_PASSWORD_LEN {
                warn!(
                    "{ENV_BOOTSTRAP_PASSWORD} 短于 {MIN_PASSWORD_LEN} 位：仅告警，不拒绝启动（与 `sebas auth add` 一致）"
                );
            }
            match store.setup_root(&user, &password) {
                Ok(_) => info!(username = %user, "env 引导：已在零用户库中建立 root"),
                // 库已非零（或并发引导撞车）：让位，不报错。
                Err(StoreError::AlreadyInitialized) => {}
                Err(e) => {
                    return Err(refuse_startup(&format!(
                        "auth = \"rbac\" 的 env 引导失败（{ENV_BOOTSTRAP_USER}）：{e}"
                    )));
                }
            }
        }
        (None, Some(_)) | (Some(_), None) => warn!(
            "env 引导需要 {ENV_BOOTSTRAP_USER} 与 {ENV_BOOTSTRAP_PASSWORD} 同时设置；只给了一个，本次不引导"
        ),
        (None, None) => {}
    }

    // 启动闸：零**启用**用户 = 开放面，不给「先到先得 root」的窗口。
    let enabled_users = match store.list() {
        Ok(users) => users.iter().filter(|u| u.enabled).count(),
        Err(e) => {
            return Err(refuse_startup(&format!(
                "auth = \"rbac\" 的用户库读取失败（{}）：{e}",
                path.display()
            )));
        }
    };
    if enabled_users == 0 {
        return Err(refuse_startup(&format!(
            "auth = \"rbac\" 但用户库没有任何启用的用户——先建账户：`sebas auth add <name>`，或设置环境变量 {ENV_BOOTSTRAP_USER} 与 {ENV_BOOTSTRAP_PASSWORD} 后重启（零用户库不会自动生成默认凭据）"
        )));
    }
    Ok(Arc::new(handle))
}

/// token 装配（D4）：只从 env `SEBAS_WEBUI_TOKEN` 取；缺失/为空即拒绝启动。
fn assemble_token_auth() -> Result<Arc<sebas_webui::token_auth::TokenAuth>> {
    use sebas_webui::token_auth::TokenAuth;
    match TokenAuth::from_env() {
        Ok(token) => Ok(Arc::new(token)),
        Err(e) => Err(refuse_startup(&format!(
            "auth = \"token\" 无法启动：{e}（token 只从环境变量读取，不进配置文件、不进 argv）"
        ))),
    }
}

/// Assemble the kind → driver registry the `SessionManager` routes sessions
/// through. Driver selection is closed (Claude → dedicated, Acp → generic,
/// Pi → in-process embedded); adding a new native-ACP agent only changes
/// config, not this function.
async fn build_agent_registry(cfg: &Config) -> HashMap<String, AgentEntry> {
    let mut registry = HashMap::new();
    for (slug, agent_cfg) in &cfg.acp.agents {
        // pi 的进程内驱动在构造时解析 provider 凭据（内存注入）。
        let driver: Arc<dyn AgentDriver> =
            crate::agent_store::build_driver(agent_cfg).await;
        let entry = AgentEntry {
                driver,
                startup_timeout: cfg.acp.startup_timeout_for(slug),
            };
        registry.insert(slug.clone(), entry);
    }
    registry
}

/// 启动时 env posture 告警（unify-sebas-home 1.2 / close-acceptance-blind-spots）：
/// 退休变量残留、`SEBAS_STATE_DIR` 别名/冲突提示。只报告、不改变任何行为。
pub(crate) fn log_env_posture_warnings() {
    // 退休变量提示（single-state-dir 6.1）：SEBAS_STATE_DB 随单库退休，
    // 不再被读取；残留值只提示，不改变任何行为。
    let retired = sebas_domain::state_paths::retired_env_vars_present();
    for var in retired {
        tracing::warn!(
            "{var} 已退休：sebas.db 不复存在，该变量不会被读取。\
             落点改由 SEBAS_HOME（sebas home 正名）派生，逐库覆盖变量 \
             （SEBAS_SETTINGS_DB / SEBAS_PROJECTS_DB / SEBAS_WEBUI_AUTH_DB / \
             SEBAS_ROUTER_USAGE_DB）按需显式设置。"
        );
    }
    // 别名提示（unify-sebas-home 1.2）：SEBAS_STATE_DIR 降为 SEBAS_HOME
    // 的兼容别名——单独设置仍完整生效（行为等价），但启动点名正名；
    // 二者同设是冲突态：正名赢，别名被忽略（优先级反转，BREAKING）。
    if sebas_domain::state_paths::alias_conflict_set() {
        tracing::warn!(
            "SEBAS_STATE_DIR 与 SEBAS_HOME 同时设置：SEBAS_HOME 是正名、\
             优先生效，SEBAS_STATE_DIR 被忽略。请只设置 SEBAS_HOME。"
        );
    } else if sebas_domain::state_paths::legacy_alias_set() {
        tracing::warn!(
            "SEBAS_STATE_DIR 是旧名：SEBAS_HOME 是正名，两者语义相同\
             （本次落点按 SEBAS_STATE_DIR 解析）。建议改用 SEBAS_HOME。"
        );
    }
    // 退休变量提示（retire-legacy-state-json 3.3）：遗留状态文件与它们的
    // 路径变量都已退休——文件不再被写、不再被读、也不再被导入，变量导出
    // 不改变任何行为。只报告，不读取其值。
    if !sebas_dispatch::state_store::retired_file_env_vars_present().is_empty() {
        tracing::warn!(
            "{} / {} 已退休：state.json 与 providers.json 不再被读写、也不\
             会被导入，导出这两个变量不改变任何行为。provider 与运行态状态\
             的唯一权威是状态库。",
            sebas_dispatch::state_store::RETIRED_STATE_FILE_VAR,
            sebas_dispatch::state_store::RETIRED_PROVIDER_OVERLAY_VAR,
        );
    }
}

pub async fn run(
    cfg: Config,
    raw_config: String,
    webui_port: u16,
    webui_host: String,
) -> Result<()> {
    // reqwest 0.13 链路启用 rustls/aws-lc-rs；进程内所有客户端共用同一
    // provider，启动时显式选定，避免 feature 混布时自动选择 panic。
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    init_tracing(&cfg);

    // openspec/specs/cli-service/spec.md startup checks: directories writable + ACP binary reachable.
    // Friendly Config error, no panic; runs before any network/spawn work.
    cfg.validate_runtime()?;

    // ── 鉴权装配与启动闸（restore-webui-auth 3.4/3.5/3.6）──
    // 三个闸都在**绑定任何端口之前**裁决：rbac 零用户、token 缺 env、非
    // loopback 且无鉴权无显式放行——拒绝时 stderr 一行 + 非零退出，不打印
    // 就绪信息。绑定之后再按 `listener.local_addr()` 复核一次，防主机串
    // 解析漂移。
    let auth_mode = AuthMode::parse(cfg.service.webui.auth.as_deref())?;
    let webui_auth = match auth_mode {
        AuthMode::Off => WebUiAuth::Off,
        AuthMode::Rbac => WebUiAuth::Rbac(assemble_rbac_auth()?),
        AuthMode::Token => WebUiAuth::Token(assemble_token_auth()?),
    };
    let host_loopback = host_is_loopback(&webui_host);
    let allow_non_loopback = cfg.service.webui.allow_non_loopback_bind;
    if !bind_allowed(host_loopback, auth_mode.is_configured(), allow_non_loopback) {
        return Err(refuse_startup(&format!(
            "webui 绑定地址 {webui_host} 不是 loopback，且未配置鉴权也未显式放行——\
             请配置 [service.webui] auth（\"rbac\" 或 \"token\"），或给出显式放行：\
             [service.webui] allow_non_loopback_bind = true / --allow-non-loopback-bind"
        )));
    }
    info!(
        auth = %auth_mode_label(auth_mode),
        host = %webui_host,
        "webui auth mode resolved"
    );

    // 5.5: 初始化状态库 (add-state-store)；single-state-dir D2/D5：core 的
    // 库按增长特征拆成 settings.db（providers/model_aliases/settings，有界）
    // 与 projects.db（projects/session_map，增长），两库各开一次、路径由
    // 落点映射表派生（SEBAS_HOME > 兼容别名 SEBAS_STATE_DIR > ~/.sebas，
    // 逐库变量可显式覆盖；unify-sebas-home 正名反转）。
    // fail-fast-on-startup-errors 任务 1.3：settings 库不可写是启动失败
    // （它是配置主干，没有它 provider/settings 域无从谈起）；projects 库
    // 不可用则**该域降级并如实报告**（state-store spec「unavailability is
    // reported, not hidden」）——项目面每个操作返回点名原因的 typed
    // rejection，设置面照常工作，不拿空表冒充现状。
    // persist-session-map：会话映射的恢复源从 `[dispatch] state_file` 改为
    // 状态库——放在 init_engine 之后（恢复读的就是 projects.db），映射空表
    // /条目不可读绝不阻塞启动（session-lifecycle「Restart recovery with
    // corruption tolerance」；库本身打不开归状态库的损坏规则管辖）。
    {
        log_env_posture_warnings();

        let settings_path = sebas_domain::state_paths::Database::Settings.resolve();
        let projects_path = sebas_domain::state_paths::Database::Projects.resolve();

        // 状态目录收紧为 owner-only（retire-legacy-state-json 1.1）：库文件本身
        // 在 `sebas_db::conn::open` 里收紧，目录没有单一 opener（archive.json /
        // services.json / nodes.json 各有其写入者），所以在状态目录的归属处显式
        // 收紧一次。失败只 warn，绝不阻断启动。
        if let Some(dir) = settings_path.parent() {
            sebas_db::conn::secure_directory(dir);
        }

        let settings_writer =
            match crate::sebas_state::writer::StateWriter::start_settings(settings_path.clone()) {
                Ok(writer) => writer,
                Err(e) => {
                    return Err(crate::error::SebasError::Config(format!(
                        "settings.db 不可写 ({}): {e}",
                        settings_path.display()
                    )));
                }
            };
        // legacy defaults.json 一次性导入 settings 域（make-core-own-provider-data
        // 1.4：标记在场即永不读该文件）。放在 init_engine 之前——经同一 writer
        // 句柄串行提交，不与后续引擎写并发。
        if let Err(e) = crate::sebas_state::defaults_import::import_legacy_defaults_once(
            settings_writer.handle(),
        )
        .await
        {
            tracing::warn!(error = %e, "legacy defaults 导入阶段失败（不阻断启动）");
        }

        // add-agent-settings-and-session-titles 2.1：config `[acp.agents.*]`
        // 是**种子源**——db 缺失的 id 幂等建行（source=seed），同 id 已存在
        // 则 store 赢（+ notice 指向 Settings）。与 defaults 导入同一时机、
        // 同一 writer 句柄；失败不阻断启动。
        crate::agent_store::seed_agents_from_config(settings_writer.handle(), &cfg).await;

        let engine =
            match crate::sebas_state::writer::StateWriter::start_projects(projects_path.clone()) {
            Ok(projects_writer) => {
                Box::new(crate::sebas_state::engine::DbStateEngine::with_projects(
                    settings_writer.handle().clone(),
                    projects_writer.handle().clone(),
                    ))
                        as Box<dyn sebas_dispatch::state_store::StateStoreEngine + Send + Sync>
            }
            Err(e) => {
                tracing::error!(
                    path = %projects_path.display(),
                    error = %e,
                    "projects.db 打不开：项目域降级（操作将如实拒绝），设置域照常"
                );
                    Box::new(
                        crate::sebas_state::engine::DbStateEngine::with_unavailable_projects(
                    settings_writer.handle().clone(),
                    format!("{} ({})", projects_path.display(), e),
                        ),
                    )
                        as Box<dyn sebas_dispatch::state_store::StateStoreEngine + Send + Sync>
            }
        };
        sebas_dispatch::state_store::init_engine(engine);
        tracing::info!(
            settings = %settings_path.display(),
            projects = %projects_path.display(),
            "state store DBs initialized (settings.db + projects.db)"
        );
        // settings_writer 在此 drop：写者线程由引擎持有的 handle 克隆续命
        // （全部 sender 关闭才退出），与既有形态一致。
    }

    // 会话映射从状态库恢复（persist-session-map 2.1）：空表 → 空表启动；
    // 条目不可读（不可寻址行）→ 告警 + 跳过，恢复的条目一律 Dormant/占位，
    // 供惰性 respawn（openspec/specs/session-lifecycle/spec.md）。`capacity`
    // 接线 `[dispatch] max_concurrent_sessions`。
    let persisted_map_rows = match sebas_dispatch::state_store::engine() {
        Some(engine) => match engine.load_session_map().await {
            Ok(rows) => rows,
            Err(e) => {
                warn!(error = %e, "session map 读取失败：以空表启动（不阻塞启动）");
                Vec::new()
            }
        },
        None => {
            warn!("state store 未初始化：会话映射以空表启动");
            Vec::new()
        }
    };
    let map = sebas_dispatch::state::SessionMap::restore_rows(
        persisted_map_rows.clone(),
        cfg.dispatch.max_concurrent_sessions,
    );

    // （own-sebas-agent 5e）持久 checkpoint 行按 owner 分区：内置 `sebas`
    // 会话的转录由 native 后端自己回放；引擎侧只回放其余会话。两侧都回放
    // 会让引擎 turn_log 持有一份 native 转录的旧副本，周期兜底随后会用旧
    // 副本覆盖 native 刚写的快照。
    let assigned_native_sessions: std::collections::HashSet<String> = persisted_map_rows
        .iter()
        .filter(|row| {
            crate::agent_backend::is_native_reference(
                &row.chat_id,
                row.thread_id.as_deref().unwrap_or(""),
            )
        })
        .map(|row| row.session_id.clone())
        .filter(|sid| !sid.is_empty())
        .collect();
    let (native_checkpoints, router_checkpoints) = match sebas_dispatch::state_store::engine() {
        Some(engine) => match engine.load_session_checkpoints().await {
            Ok(rows) => rows
                .into_iter()
                .partition(|row| assigned_native_sessions.contains(&row.session_id)),
            Err(e) => {
                warn!(error = %e, "session checkpoint 读取失败：会话面按空转录启动");
                (Vec::new(), Vec::new())
            }
        },
        None => (Vec::new(), Vec::new()),
    };

    // TOML `[card]` 是唯一引导值。
    //
    // retire-legacy-state-json 4.1：`settings.json` 已退休——card 配置的唯一
    // 持久权威是状态库 `settings` 表的 `card_config` 键；库不可用/无值时按
    // TOML `[card]` 呈现（绝不落到 serde 默认值）。
    let merged_card_cfg = if let Some(engine) = sebas_dispatch::state_store::engine() {
        match engine.load_settings().await {
            Ok(Some(value)) => match serde_json::from_value::<sebas_dispatch::CardConfig>(value) {
                Ok(cfg) => cfg,
                Err(e) => {
                    tracing::warn!(error = %e, "state store card_config 解析失败，回退 TOML [card]");
                    fallback_settings(&cfg)
                }
            },
            Ok(None) => fallback_settings(&cfg),
            Err(e) => {
                tracing::warn!(error = %e, "state store card_config 读取失败，回退 TOML [card]");
                fallback_settings(&cfg)
            }
        }
    } else {
        tracing::warn!(
            "{}；card 配置按 TOML [card] 引导值呈现",
            sebas_dispatch::state_store::unavailable_cause().unwrap_or("状态库不可用")
        );
        fallback_settings(&cfg)
    };

    let mgr = Arc::new(SessionManager::new(
        cfg.acp.default_kind().to_string(),
        build_agent_registry(&cfg).await,
    ));
    let provider_forms = crate::provider::build_form(&raw_config);
    // 内置 `sebas` 内核装配面（own-sebas-agent 5.4）：webui 与直连桥共享
    // 同一个执行面（LLM 通道 / 工具面 / 审批 hub / 策略配置）。端点、凭据与
    // 模型面一律来自 provider 注册表——与 `/api/summary` 的可用性判定同源。
    // 空注册表时装配仍可建，spawn 时按操作者语言 cause 拒绝并诚实降级。
    let native_assembly = crate::agent_backend::KernelAssembly::from_env(
        cfg.acp.startup_timeout_for(cfg.acp.default_kind()),
    )
    .await;
    // （own-sebas-agent 5e）native 会话后端提前构造（启动恢复 + webui 共用
    // 同一个实例）：恢复出来的休眠会话必须在服务开始前已可读。
    let native_backend =
        crate::agent_backend::NativeAgentBackend::with_assembly(native_assembly.clone());
    // 先建 router（native = None），再构造桥（桥需要 router 句柄），最后注入——
    // 解决桥↔router 循环依赖。
    let (router, mut out_rx) = DispatchHandle::new_with_provider_form(
        map,
        merged_card_cfg.clone(),
        cfg.dispatch.channel_buffer,
        provider_forms,
        Some(mgr.clone()),
    );
    let native_bridge = crate::native_dispatch_bridge::DispatchNativeBridge::new(
        native_assembly.clone(),
        router.clone(),
    );
    router.set_native_bridge(Some(native_bridge.clone())).await;

    // ── 本地回合用量账本（add-local-usage-statistics 2.1/2.2）──
    // `usage_local.db`（sebas home 映射表派生，`SEBAS_USAGE_LOCAL_DB` 可覆盖）
    // 由本进程独占写入：单写 actor + 有界通道 + 保留期双闸（`[usage_local]`
    // 键族）。打不开 = 启动失败拒绝。
    let local_usage_sink = crate::usage_local::LocalUsageSink::spawn(
        crate::usage_local::default_db_path(),
        cfg.usage_local.policy(),
    )
    .map_err(|e| crate::error::SebasError::Config(format!("本地用量库初始化失败: {e}")))?;
    // ACP 回合结算的本地落账钩子（design D5）：逐回合一行交 sink（sink 侧
    // 满载丢弃 + warn，绝不阻塞事件流）。
    router.set_usage_recorder({
        let sink = local_usage_sink.clone();
        std::sync::Arc::new(move |rec| sink.record(rec))
    });
    // （agent-task-center 5.1~5.3）会话终态 → 任务 `in-review` 联动：引擎裁决
    // 通过后才调用；钩子内部异步 spawn `bd`，绝不阻塞会话生命周期主循环。
    router.set_session_terminal_hook(sebas_webui::task_hook::make_hook(
        sebas_webui::beads_client::BeadsClient::new(),
    ));
    // native 直连回合的本地落账（design D1 双算规避）：native 回合恒直连
    // 上游，恒由本地记。
    let native_local_sink = Some(local_usage_sink.clone());
    native_bridge.set_local_usage(native_local_sink.clone());
    native_backend.set_local_usage(native_local_sink.clone());
    info!(
        path = %crate::usage_local::default_db_path().display(),
        native_local = native_local_sink.is_some(),
        "local usage ledger ready"
    );

    // （own-sebas-agent 5e）内置会话启动恢复：native 映射 + 转录回放成
    // **休眠**会话（agent = None）。provider 注册表空/不可用时不建内核、不
    // 伪造可达——首条消息再懒建。native 事务先于 webui 装配，快照从第一帧
    // 起就可读。
    let restored_native = native_backend
        .restore_persisted(persisted_map_rows.clone(), native_checkpoints)
        .await;
    if restored_native > 0 {
        info!(
            restored_native,
            "restore: 内置 sebas 会话已恢复为休眠（首条消息懒建内核）"
        );
    }

    // ── 出站泵（无 IM 呈现）──
    // 出站只驱动会话执行（WebSpawn / SendAcp / SpawnResume）；卡片/reaction
    // 等聊天向 Out 在单进程工作台无目的地、静默丢弃（D7：事件模型不重构）。
    let cfg_for_outbound = cfg.clone();
    let router_for_outbound = router.clone();
    let mgr_for_outbound = mgr.clone();
    tokio::spawn(async move {
        while let Some(out) = out_rx.recv().await {
            if let Err(e) = dispatch_out_without_feishu(
                &cfg_for_outbound,
                &router_for_outbound,
                &mgr_for_outbound,
                out,
            )
            .await
            {
                error!(?e, "outbound dispatch failed");
            }
        }
    });

    // ── 重启 spawning 收敛（close-acceptance-blind-spots 盲区 4，design D2
    // 重投优先）──恢复载入的 spawning 相位会话（0-turn 占位）在启动期落定：
    // 重投 spawn 指令，重投失败经既有 fail_spawn 落合成错误条目 + spawn-failed
    // 终态——恢复完成后不再有无人收敛的 spawning 僵尸。
    {
        let router_for_settle = router.clone();
        tokio::spawn(async move {
            let settled = router_for_settle.settle_restored_spawning().await;
            if settled > 0 {
                info!("restore: 已重投 {settled} 个 spawning 相位会话的 spawn 指令");
            }
        });
    }

    // ── 会话面 checkpoint 启动回放（fix-webui-qa-round9 1.3，
    // session-transcript-durability）──session_map 载入、引擎句柄就绪后把
    // checkpoint 行回填进引擎三面状态（转录/泊车审批/会话级 usage）。
    // （own-sebas-agent 5e）只回放非 native 行：内置会话的转录由 native 后端
    // 持有（`persisted_map_rows` 里的 native 映射仍在引擎 map 中，供其自身
    // 校验；引擎 turn_log 不复制）。
    if !router_checkpoints.is_empty() {
        let router_for_ckpt = router.clone();
        tokio::spawn(async move {
            let (restored, pruned) = router_for_ckpt
                .restore_session_checkpoints(router_checkpoints)
                .await;
            info!(
                restored,
                pruned,
                "session checkpoint 回放完成（转录/泊车审批/usage 已恢复至最近快照）"
            );
        });
    }

    // ── 会话面 checkpoint 周期兜底（fix-webui-qa-round9 1.2）──
    // `[dispatch] checkpoint_interval_secs`（默认 30，0 = 关）。审批泊车进入/
    // 解除另有事件驱动即时 checkpoint，不受本值影响；周期任务只兜「无事件也
    // 在变脏」的普通转录增长。内容未变的会话在引擎内跳过（不重写）。
    if cfg.dispatch.checkpoint_interval_secs > 0 {
        let ckpt_router = router.clone();
        let interval = cfg.dispatch.checkpoint_interval_secs.max(1);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(interval));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await; // interval 首拍即发：跳过，等一个完整周期。
            loop {
                ticker.tick().await;
                let written = ckpt_router.checkpoint_dirty_sessions().await;
                if written > 0 {
                    tracing::debug!(written, "session checkpoint 周期兜底完成");
                }
            }
        });
    }

    // ── 回合停滞看门狗（fix-pending-queue-liveness 2.2，design D1/D6）──
    // `[dispatch] turn_stall_timeout`（默认 600s，0 = 关闭）配置进引擎；
    // 周期扫描复用出站泵的装配点。扫描间隔钳在 1–15s（≈阈值）。
    let stall_timeout = cfg.dispatch.turn_stall_timeout;
    router.set_turn_stall_timeout(stall_timeout);
    if stall_timeout > 0 {
        let stall_router = router.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(stall_timeout.clamp(1, 15)));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                stall_router.force_settle_stalled_turns().await;
            }
        });
    }

    // ── web UI 后端（进程内唯一后端）──
    // 双执行后端（Claude Code 桥 + 原生内核；own-sebas-agent 5.1/5.2）。
    // 复用上方为 native 桥构建的同一个内核装配面，webui 与 native 直连看到
    // 的是同一个执行面。
    let webui_backend: std::sync::Arc<dyn sebas_webui::SessionBackend> = {
        // （own-sebas-agent 5e）复用启动期已恢复的 native 后端实例——恢复出来
        // 的休眠会话必须出现在 webui 的第一个快照里（sink 已在恢复前注入）。
        crate::agent_backend::DualSessionBackend::with_usage_sources(
            std::sync::Arc::new(sebas_webui::session_backend::InProcessBackend::new(
                router.clone(),
            )),
            native_backend,
            // （add-local-usage-statistics 4.1）内嵌 webui 的 usage 聚合直接
            // 在本进程取数（core = 本进程），与通道服务端同一编排单点。
            Some(local_usage_sink.query_handle().clone()),
            // （lean-workbench-phase1 D5）没有独立 router 进程可拨。
            None,
        )
    };

    // The core IS this process: serve the dashboard over the in-process
    // session backend (no SessionManager — spawn/close dispatch through
    // the router's outbound pump).
    let backend = webui_backend.clone();
    let provider_seeds = match sebas_provider::config::parse_provider_seeds(&raw_config) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "provider 种子解析失败；webui 静态信息按空目录呈现");
            std::collections::HashMap::new()
        }
    };
    let router_info = build_router_info(&provider_seeds, auth_mode.is_configured());
    // 创建会话下拉的可达 agent 列表：从 `cfg.acp.agents` 提取 (slug, argv)。
    // 排序确定性（workbench-agent-wire-fix）：HashMap 迭代序随机，「首个
    // 可达 agent」预选不能在进程间漂移——default kind 最先，其余字典序。
    let mut agent_slugs: Vec<&String> = cfg.acp.agents.keys().collect();
    agent_slugs.sort();
    let default_kind = cfg.acp.default_kind().to_string();
    agent_slugs.sort_by_key(|s| s.as_str() != default_kind.as_str());
    let agent_kinds: Vec<sebas_webui::agent_kinds::AgentKindSource> = agent_slugs
        .into_iter()
        .map(|slug| sebas_webui::agent_kinds::AgentKindSource {
            slug: slug.clone(),
            command: cfg.acp.command_for(slug).unwrap_or_default(),
            display: cfg.acp.display_for(slug),
        })
        .collect();
    // add-workspace-root：恒有值的单一机器级边界，env（SEBAS_WORKSPACE_ROOT）
    // > config（[workspace] root）> cwd 回退；回退生效时打一条启动告警
    // （D5：告警在装配处打——判定函数被高频调用，回退是启动期事实）。
    let (webui_workspace_root, workspace_root_fell_back) = crate::config::resolve_workspace_root(
        std::env::var("SEBAS_WORKSPACE_ROOT").ok().as_deref(),
        cfg.workspace.root.as_deref(),
        &std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    );
    if workspace_root_fell_back {
        warn!(
            "workspace root 未显式配置，回退进程当前工作目录 {}；建议显式配置 workspace root（[workspace] root 或 SEBAS_WORKSPACE_ROOT）",
            webui_workspace_root.display()
        );
    }
    // add-system-dir-denylist 3.1：root 落在系统目录上只警示不阻断。
    crate::config::warn_if_workspace_root_is_system_dir(&webui_workspace_root);
    // 本阶段无登录（lean-workbench-phase1 D3）：非 loopback 绑定由
    // `sebas_webui::server::run` 在就绪日志处打一条「无访问控制」警告。
    let listener = tokio::net::TcpListener::bind(format!("{webui_host}:{webui_port}"))
        .await
        .map_err(|e| crate::error::SebasError::Router(format!("绑定 webui 端口失败: {e}")))?;
    // 绑定后复核实际监听地址（D6）：配置声明 loopback 但实际落在非 loopback
    // 上时同样拒绝启动，不开始服务。
    let bound = listener
        .local_addr()
        .map_err(|e| crate::error::SebasError::Router(format!("读取监听地址失败: {e}")))?;
    if !bind_allowed(
        bound.ip().is_loopback(),
        auth_mode.is_configured(),
        allow_non_loopback,
    ) {
        return Err(refuse_startup(&format!(
            "webui 实际监听地址 {bound} 不是 loopback，且未配置鉴权也未显式放行——拒绝开始服务"
        )));
    }
    // add-agent-skills 5.1：skills 管理面的仓操作接缝——仓目录与
    // placement/no_placement 表从 config 装配（core 逻辑在 sebas::skills，
    // CLI 与 webui 同源）。在 spawn **之前**装配：async move 块里借用整个
    // cfg 会把它整个移进 future。
    let skills: std::sync::Arc<dyn sebas_webui::skills::SkillsService> =
        std::sync::Arc::new(crate::skills::FsSkillsService::from_config(&cfg));
    // preselect-last-used-model 3.2：default agent kind 与 agent 目录同一装配点
    // 注入（About INSTANCE 段经 /api/about 下发运行时真值）。
    let agent_kinds_provider: std::sync::Arc<dyn sebas_webui::agent_kinds::AgentKindProvider> =
        std::sync::Arc::new(
            sebas_webui::agent_kinds::ConfigAgentKindProvider::with_default_kind(
                agent_kinds,
                default_kind,
            ),
        );
    // add-about-build-info 3.1：构建信息只在根 crate 编译期可见（build.rs
    // 注入 + build_info.rs 助手），由本装配点构造传入——About 的 version
    // 从此与 `sebas --version` 同源。
    let build_info = sebas_webui::BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        build_time: crate::build_info::build_time().to_string(),
        git_branch: crate::build_info::git_branch().to_string(),
        git_hash: crate::build_info::git_hash().to_string(),
    };
    let options = sebas_webui::WebUiOptions {
        agent_kinds: agent_kinds_provider,
        archive_retention_days: cfg.service.webui.archive_retention_days,
        workspace_root: webui_workspace_root,
        skills,
        build: build_info,
        task_center_enabled: cfg.service.webui.task_center_enabled,
    };
    tokio::spawn(async move {
        sebas_webui::server::run_with_auth(
            backend,
            router_info,
            merged_card_cfg,
            options,
            webui_auth,
            listener,
        )
        .await;
    });
    info!("webui dashboard starting on http://{webui_host}:{webui_port}");

    info!("sebas started; waiting for SIGINT/SIGTERM");
    let sigint = async {
        tokio::signal::ctrl_c().await.ok();
    };
    let sigterm = async {
        #[cfg(unix)]
        {
            let mut sig = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("install SIGTERM handler");
            sig.recv().await;
        }
        #[cfg(not(unix))]
        {
            // Non-unix platforms only have ctrl_c equivalent; never fires
            // separately here. Block forever so the select arm stays inert.
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        _ = sigint => {
            info!("shutting down (SIGINT)");
        }
        _ = sigterm => {
            info!("shutting down (SIGTERM)");
        }
    }

    // Signal all live sessions to cancel and reap their child processes.
    mgr.kill_all().await;
    Ok(())
}

fn init_tracing(cfg: &Config) {
    use tracing_subscriber::{EnvFilter, fmt};
    let filter = EnvFilter::try_new(format!(
        "{}{}",
        cfg.log.level,
        crate::config::LOG_FILTER_QUIET
    ))
    .unwrap_or_else(|_| EnvFilter::new(crate::config::DEFAULT_LOG_FILTER));
    let subscriber = fmt().with_env_filter(filter);
    if let Some(ref path) = cfg.log.file
        && let Ok(file) = std::fs::File::create(path)
    {
        subscriber.with_writer(file).init();
        return;
    }
    subscriber.init();
}

/// Build a RouterInfo from the config-declared provider seeds for the WebUI.
///
/// lean-workbench-phase1 D5：root 不再持有 router 运行配置（`listen` /
/// `auth_token` / `debug` 随 `router` 模式退役），这里只投影 TOML 声明的
/// provider 目录；webui 的静态事实不再声称一个可拨的 router 地址。
pub(crate) fn build_router_info(
    seeds: &std::collections::HashMap<String, sebas_provider::config::ProviderConfig>,
    has_auth: bool,
) -> sebas_webui::models::RouterInfo {
    let providers: Vec<_> = seeds
        .iter()
        .map(|(name, p)| sebas_webui::models::ProviderInfo {
            name: name.clone(),
            preset: p.preset.clone(),
            base_url_anthropic: p.base_url_anthropic.clone(),
            base_url_openai_chat: p.base_url_openai_chat.clone(),
            base_url_openai_responses: p.base_url_openai_responses.clone(),
        })
        .collect();
    sebas_webui::models::RouterInfo {
        listen: None,
        provider_count: providers.len(),
        debug: false,
        has_auth,
        providers,
    }
}

/// card 配置的**引导回退**：TOML `[card]`。
///
/// retire-legacy-state-json 4.1：`settings.json` 已退休，这里不再有第二层文件
/// 读取——库里的 `card_config` 由调用点先读，只有「库里没有 / 库不可用」才
/// 落到这里。回退目标是 TOML `[card]` 而**不是** `CardConfig::default()`：
/// 后者会静默丢掉操作员写进配置文件的卡片偏好。
fn fallback_settings(cfg: &Config) -> sebas_dispatch::CardConfig {
    cfg.card.clone()
}

#[cfg(test)]
mod router_info_tests {
    use super::build_router_info;
    use sebas_provider::config::ProviderConfig;
    use std::collections::HashMap;

    fn provider_seeds() -> HashMap<String, ProviderConfig> {
        HashMap::from([(
            "anthropic".into(),
            ProviderConfig {
                preset: Some("anthropic".into()),
                base_url_anthropic: Some("https://api.anthropic.com".into()),
                base_url_openai_chat: None,
                base_url_openai_responses: None,
                api_key_env: None,
                api_key: Some("sk-x".into()),
                model_map: HashMap::new(),
                models: vec![],
            },
        )])
    }

    #[test]
    fn provider_seeds_populate_info_without_a_router_endpoint() {
        let info = build_router_info(&provider_seeds(), false);
        assert_eq!(info.listen, None, "本阶段没有可拨的 router 地址");
        assert_eq!(info.provider_count, 1);
        assert_eq!(info.providers[0].name, "anthropic");
        assert!(!info.has_auth);
        assert!(!info.debug);
    }

    // has_auth 如实反映 `[service.webui] auth` 的模式（restore-webui-auth 3.4）：
    // 前端的三态以 `GET /api/auth/me` 为准，这里只报告「是否配了鉴权」。
    #[test]
    fn has_auth_reports_the_resolved_auth_mode() {
        let off = build_router_info(&provider_seeds(), false);
        assert!(!off.has_auth);
        let configured = build_router_info(&provider_seeds(), true);
        assert!(configured.has_auth);
    }

    // 无 provider 种子（纯会话核心）→ 空目录：这是"真的没配 provider"。
    #[test]
    fn empty_seeds_fall_back_to_empty_catalog() {
        let info = build_router_info(&HashMap::new(), false);
        assert_eq!(info.listen, None);
        assert_eq!(info.provider_count, 0);
        assert!(info.providers.is_empty());
    }
}
