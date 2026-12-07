//! Agent 目录的 store 侧 glue（add-agent-settings-and-session-titles）。
//!
//! config.toml 的 `[acp.agents.*]` **BREAKING** 降级为种子源（design 决策
//! 2）：settings.db 的 `agents` 表是 agent 目录唯一运行时权威，本模块负责
//! 三件事——
//!
//! 1. **种子导入**（[`seed_agents_from_config`]）：core 启动时把 config 里
//!    db 缺失的 id 幂等建成行（`source=seed`）；同 id 已存在 → store 赢 +
//!    启动 notice 指向 Settings。放在状态库 init 之前（与 legacy defaults
//!    导入同一时机，经同一 writer 句柄串行提交）。独立 webui 进程不开库
//!    （决策 3「webui 不开库」），种子导入只发生在 core 进程。
//! 2. **spawn 动态解析**（[`resolve_agent_config`]）：config 注册表 miss →
//!    读 agents 表构建等价 `AgentConfig`，两处皆无 → `None`（调用方给
//!    typed unknown-agent 拒绝）。每次 spawn 直读，无缓存失效协议。
//! 3. **注册表登记**（[`ensure_registered`]）：store 行解析出的定义 upsert
//!    进 `SessionManager` 的 kind → driver 注册表（claude → 专属驱动 +
//!    模型别名表，acp → 通用 ACP 驱动），spawn 路径据此拿驱动实例。

use crate::config::{AcpClaudeConfig, AgentConfig, Config};
use sebas_acp::claude::manager::{AgentEntry, SessionManager};
use sebas_models::agent::AgentDefinition;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// `AgentConfig` → 等价 `AgentDefinition`（种子导入的载荷半边）。
pub fn definition_of(agent: &AgentConfig) -> AgentDefinition {
    match agent {
        AgentConfig::Claude(c) => AgentDefinition {
            driver: "claude".to_string(),
            path: Some(c.path.clone()),
            args: c.args.clone(),
            display: c.display.clone(),
            models: c.models.clone(),
            startup_timeout_secs: c.startup_timeout_secs,
            idle_kill_secs: c.idle_kill_secs,
            work_dir: c.work_dir.clone(),
            sessions_dir: Some(c.sessions_dir.clone()),
        },
        AgentConfig::Acp {
            command,
            startup_timeout_secs,
            idle_kill_secs,
            display,
        } => {
            let (path, args) = match command.split_first() {
                Some((head, rest)) => (Some(head.clone()), rest.to_vec()),
                None => (None, Vec::new()),
            };
            AgentDefinition {
                driver: "acp".to_string(),
                path,
                args,
                display: display.clone(),
                models: None,
                startup_timeout_secs: *startup_timeout_secs,
                idle_kill_secs: *idle_kill_secs,
                work_dir: None,
                sessions_dir: None,
            }
        }
    }
}

/// store 行 → 等价 `AgentConfig`（spawn 动态解析的载荷半边）。
pub fn config_of_definition(def: &AgentDefinition) -> AgentConfig {
    match def.driver.as_str() {
        "claude" => AgentConfig::Claude(AcpClaudeConfig {
            path: def
                .path
                .clone()
                .unwrap_or_else(|| sebas_models::agent::DEFAULT_CLAUDE_PATH.to_string()),
            args: def.args.clone(),
            display: def.display.clone(),
            // （fix-webui-qa-round2 2.4）sessions_dir 随定义入表/回填：
            // store 行带操作员显式值，缺省（None）走 config 同款默认。
            sessions_dir: def
                .sessions_dir
                .clone()
                .unwrap_or_else(|| "~/.claude/sessions".to_string()),
            work_dir: def.work_dir.clone(),
            startup_timeout_secs: def.startup_timeout_secs,
            idle_kill_secs: def.idle_kill_secs,
            models: def.models.clone(),
        }),
        "pi" => AgentConfig::Acp {
            command: def.command(),
            startup_timeout_secs: def.startup_timeout_secs.max(1),
            idle_kill_secs: def.idle_kill_secs,
            display: def.display.clone(),
        },
        _ => AgentConfig::Acp {
            command: def.command(),
            startup_timeout_secs: def.startup_timeout_secs.max(1),
            idle_kill_secs: def.idle_kill_secs,
            display: def.display.clone(),
        },
    }
}

/// 种子导入（design 决策 2）：config `[acp.agents.*]` 中 db 缺失的 id 建
/// `AgentRow`（source=seed），同 id 已存在跳过 + notice。幂等——二次启动
/// 零变更。失败不阻断启动（种子只是目录的补全，warn 点名即可）。
pub async fn seed_agents_from_config(
    handle: &crate::sebas_state::writer::StateHandle,
    cfg: &Config,
) {
    let Ok(existing) = handle.exec(crate::sebas_state::repo::load_agents).await else {
        tracing::warn!("agents 种子导入读取 agents 表失败（不阻断启动）");
        return;
    };
    for (slug, agent_cfg) in cfg.acp.agents.iter() {
        if slug == sebas_models::agent::RESERVED_NATIVE_ID {
            continue;
        }
        if existing.iter().any(|r| r.id == *slug && r.is_deleted()) {
            tracing::info!(
                agent = %slug,
                "config [acp.agents.{slug}] 对应 id 已被操作员删除（墓碑留存）：跳过回填"
            );
            continue;
        }
        if existing.iter().any(|r| r.id == *slug) {
            // store 赢：Settings 里管理过的同名条目优先，config 段被忽略。
            tracing::info!(
                agent = %slug,
                "config [acp.agents.{slug}] 与 agents 库现有条目同 id：以 Settings 管理的 store 行为准，config 条目忽略（可在 Settings 查看/编辑）"
            );
            continue;
        }
        let def = definition_of(agent_cfg);
        // （add-claude-model-slots 1.3/D6）config 种子导入与 mutation 面共享
        // 同一 models 校验口径——非法组合（如非 claude 携带映射）在此拒绝，
        // 与 store 写入面一致，绝不两套口径。
        if let Err(e) = sebas_models::agent::validate_models_for_driver(&def.driver, &def.models) {
            tracing::warn!(agent = %slug, error = %e, "config agent 模型档位映射非法，跳过种子导入");
            continue;
        }
        let row = sebas_models::agent::AgentRow::from_definition(slug, &def, "seed");
        if let Err(e) = handle
            .exec(move |conn| crate::sebas_state::repo::save_agent(conn, row))
            .await
        {
            tracing::warn!(agent = %slug, error = %e, "agents 种子导入写行失败（不阻断启动）");
        } else {
            tracing::info!(agent = %slug, "config agent 已种子导入 agents 库（source=seed）");
        }
    }
}

/// spawn 动态解析（add-claude-model-slots review 修正的三级优先级）：
/// 1. store 行 `source == "ui"`（Settings 管理行）——UI 增改免重启生效，
///    config 同 id 条目被遮蔽（spec「mapping saved via the form is live for
///    the next spawn」；AGENTS.md「store 行赢」）；
/// 2. config 注册表条目——operator 改 config 重启后对新 spawn 生效；
/// 3. store 行 `source == "seed"`（启动种子的等价副本，config 未声明时兜底）。
///
/// 三处皆无 → `None`（调用方给 typed unknown-agent 拒绝）。每次 spawn 直读
/// （本地 SQLite 单行查，微秒级）。墓碑守卫：id 在 store 留有删除墓碑时
/// config 与 seed 两臂都视为缺席——UI 删除的种子 agent 不经 config 复活
/// （spec「delete removes the agent for new sessions」）。
pub async fn resolve_agent_config(cfg: &Config, kind: &str) -> Option<AgentConfig> {
    if kind.is_empty() {
        let fallback = cfg.acp.default_kind().to_string();
        return Box::pin(resolve_agent_config(cfg, &fallback)).await;
    }
    let engine = sebas_dispatch::state_store::engine();
    let store_rows = match &engine {
        Some(engine) => engine.load_agents().await.ok(),
        None => None,
    };
    let live_row = |want_ui: bool| {
        store_rows.as_ref().and_then(|rows| {
            rows.iter().find(|r| {
                r.id == kind && !r.is_deleted() && r.source == if want_ui { "ui" } else { "seed" }
            })
        })
    };
    if let Some(row) = live_row(true) {
        return Some(config_of_definition(&row.to_definition()));
    }
    if let Some(configured) = cfg.acp.agents.get(kind) {
        if store_rows
            .as_ref()
            .is_some_and(|rows| rows.iter().any(|r| r.id == kind && r.is_deleted()))
        {
            return None;
        }
        return Some(configured.clone());
    }
    live_row(false).map(|r| config_of_definition(&r.to_definition()))
}

/// （embed-pi-agent-runtime 4.1）按 driver 标签构造执行体实例。
///
/// - `claude`：专用驱动，携带该 agent 的模型别名表；
/// - 其余（`acp` 及未知标签）：通用 ACP 驱动。
pub(crate) async fn build_driver(agent: &AgentConfig) -> Arc<dyn sebas_acp::AgentDriver> {
    match agent {
        AgentConfig::Claude(c) => {
            Arc::new(sebas_acp::ClaudeDriver::with_models(c.resolved_models()))
        }
        AgentConfig::Acp { .. } => Arc::new(sebas_acp::AcpDriver),
    }
}

/// 把解析出的 agent 定义 upsert 进 `SessionManager` 的注册表（store-only
/// agent 的驱动实例在此就位；config agent 启动时已在注册表里，重登记是无
/// 害覆盖）。返回该 kind 的 startup timeout。
pub async fn ensure_registered(
    mgr: &Arc<SessionManager>,
    kind: &str,
    agent: &AgentConfig,
) -> Duration {
    let driver = build_driver(agent).await;
    let startup_timeout = agent.startup_timeout();
    mgr.upsert_agent(
        kind,
        AgentEntry {
            driver,
            startup_timeout,
        },
    );
    startup_timeout
}

/// config `[acp.agents.*]` 全量的 launch 定义视图（agent-kinds CLI 同源
/// union 的 store 侧补充用）。
pub fn config_agent_map(cfg: &Config) -> BTreeMap<String, AgentDefinition> {
    cfg.acp
        .agents
        .iter()
        .map(|(slug, a)| (slug.clone(), definition_of(a)))
        .collect()
}

/// 只读读出状态库 agents 表（`sebas agent-kinds list` 等 CLI 面的 union
/// 数据源；core 进程之外没有 state store 引擎，也不允许对权威库做任何写）。
/// 库打不开 / 表未建（旧状态目录）→ 空表（调用方如实退化为 config-only
/// 目录）。
pub fn load_store_rows_readonly() -> Vec<sebas_models::agent::AgentRow> {
    let path = sebas_domain::state_paths::Database::Settings.resolve();
    let Ok(mut conn) = sebas_db::conn::open_readonly(&path) else {
        return Vec::new();
    };
    crate::sebas_state::repo::load_agents(&mut conn).unwrap_or_default()
}

/// 只读读出 settings.db 的 provider 注册表快照（`sebas agent-kinds list` 判定
/// 内置 `native` 槽位可用性的数据源）。CLI 进程没有 state engine，也不许对
/// 权威库做任何写。
///
/// 库打不开 / 表未建（旧状态目录）→ `None`（调用方按空注册表如实报不可达）。
pub fn load_persisted_state_readonly() -> Option<sebas_dispatch::state_store::PersistedState> {
    let path = sebas_domain::state_paths::Database::Settings.resolve();
    let mut conn = sebas_db::conn::open_readonly(&path).ok()?;
    crate::sebas_state::repo::load_persisted_state(&mut conn).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude_config(path: &str) -> AgentConfig {
        AgentConfig::Claude(AcpClaudeConfig {
            path: path.to_string(),
            ..AcpClaudeConfig::default()
        })
    }

    /// `AgentConfig` ↔ `AgentDefinition` 双向转换：claude 与 acp 两个变体
    /// 的 launch 定义逐字段保真。
    #[test]
    fn definition_conversion_preserves_launch_fields() {
        let claude = claude_config("/opt/claude");
        let def = definition_of(&claude);
        assert_eq!(def.driver, "claude");
        assert_eq!(def.path.as_deref(), Some("/opt/claude"));
        match config_of_definition(&def) {
            AgentConfig::Claude(c) => assert_eq!(c.path, "/opt/claude"),
            other => panic!("round trip must stay claude: {other:?}"),
        }

        let acp = AgentConfig::Acp {
            command: vec!["cursor-agent".into(), "acp".into()],
            startup_timeout_secs: 45,
            idle_kill_secs: 0,
            display: Some("Cursor".into()),
        };
        let def = definition_of(&acp);
        assert_eq!(def.driver, "acp");
        assert_eq!(def.path.as_deref(), Some("cursor-agent"));
        assert_eq!(def.args, vec!["acp".to_string()]);
        assert_eq!(def.display.as_deref(), Some("Cursor"));
        match config_of_definition(&def) {
            AgentConfig::Acp {
                command,
                startup_timeout_secs,
                idle_kill_secs,
                display,
            } => {
                assert_eq!(command, vec!["cursor-agent".to_string(), "acp".into()]);
                assert_eq!(startup_timeout_secs, 45);
                assert_eq!(idle_kill_secs, 0);
                assert_eq!(display.as_deref(), Some("Cursor"));
            }
            other => panic!("round trip must stay acp: {other:?}"),
        }
    }

    /// 种子导入三场景（spec「Config agents seed the store」）：fresh 目录
    /// 导入全量；二次启动幂等零变更；同 id 冲突 store 赢 + 打 notice。
    #[tokio::test]
    async fn seeding_is_idempotent_and_store_wins() {
        use crate::sebas_state::writer::StateWriter;
        let dir = tempfile::tempdir().unwrap();
        let writer = StateWriter::start_settings(dir.path().join("settings.db")).unwrap();
        let cfg: Config = toml::from_str(
            r#"
            [acp]
            default = "claude"

            [acp.agents.claude]
            driver = "claude"
            path = "claude"

            [acp.agents.cursor]
            driver = "acp"
            command = ["cursor-agent", "acp"]
            "#,
        )
        .unwrap();

        // 第一次：fresh 目录全量导入。
        seed_agents_from_config(writer.handle(), &cfg).await;
        let rows = writer
            .handle()
            .exec(crate::sebas_state::repo::load_agents)
            .await
            .unwrap();
        assert_eq!(rows.len(), 2, "fresh 导入全量");
        assert!(rows.iter().all(|r| r.source == "seed"));

        // 操作员经 Settings 改了 claude 行（store 赢的前提）。
        let edited = {
            let mut r = rows.iter().find(|r| r.id == "claude").unwrap().clone();
            r.display = Some("Operator Edited".into());
            r
        };
        writer
            .handle()
            .exec(move |conn| crate::sebas_state::repo::save_agent(conn, edited))
            .await
            .unwrap();

        // 第二次启动：幂等——零新行、store 行不动。
        seed_agents_from_config(writer.handle(), &cfg).await;
        let rows = writer
            .handle()
            .exec(crate::sebas_state::repo::load_agents)
            .await
            .unwrap();
        assert_eq!(rows.len(), 2, "幂等：不产生重复行");
        let claude = rows.iter().find(|r| r.id == "claude").unwrap();
        assert_eq!(
            claude.display.as_deref(),
            Some("Operator Edited"),
            "同 id 冲突 store 赢"
        );
    }

    /// （add-claude-model-slots 1.3/D6）config 种子导入走与 mutation 面同一
    /// 校验口径：合法的 claude 档位映射随种子行落库；非 claude 携带映射的
    /// 条目被拒（跳过导入，不阻断其余条目）。
    #[tokio::test]
    async fn seeding_shares_the_model_mapping_validator() {
        use crate::sebas_state::writer::StateWriter;
        let dir = tempfile::tempdir().unwrap();
        let writer = StateWriter::start_settings(dir.path().join("settings.db")).unwrap();
        let cfg: Config = toml::from_str(
            r#"
            [acp]
            default = "claude"

            [acp.agents.claude]
            driver = "claude"
            path = "claude"

            [acp.agents.claude.models]
            opus = "opus-x"
            sonnet = "sonnet-y"
            default = "sonnet"
            "#,
        )
        .unwrap();
        seed_agents_from_config(writer.handle(), &cfg).await;
        let rows = writer
            .handle()
            .exec(crate::sebas_state::repo::load_agents)
            .await
            .unwrap();
        let claude = rows.iter().find(|r| r.id == "claude").unwrap();
        let def = claude.to_definition();
        let m = def.models.expect("mapping seeded");
        assert_eq!(m.default_slot, sebas_models::agent::ModelSlot::Sonnet);
        assert_eq!(m.default_model(), Some("sonnet-y"));
    }

    /// spawn 动态解析：config 命中返回 config 形态；miss 读 store；
    /// 两处皆无返回 None（typed unknown-agent 拒绝的调用方前提）。
    /// 三级优先级（ui 行 > config > seed 行）由
    /// `resolve_prefers_ui_row_over_config_over_seed_row` 单独钉。
    #[tokio::test]
    async fn resolve_prefers_config_then_store() {
        let _engine_guard = sebas_dispatch::test_engine::install_fresh();
        let cfg: Config = toml::from_str(
            r#"
            [acp.agents.claude]
            driver = "claude"
            path = "claude"
            "#,
        )
        .unwrap();

        // config 命中。
        let hit = resolve_agent_config(&cfg, "claude").await.unwrap();
        assert!(matches!(hit, AgentConfig::Claude(_)));
        // store miss + config miss。
        assert!(resolve_agent_config(&cfg, "ghost").await.is_none());

        // store 行就位后 miss 变 hit（经全局引擎的 agents 域 mutation 写入）。
        let engine = sebas_dispatch::state_store::engine().unwrap();
        sebas_dispatch::state_store::agents_mutation(
            engine,
            &serde_json::json!({
                "op": "put",
                "id": "opencode",
                "agent": {"driver": "acp", "path": "opencode", "args": ["acp"]},
            }),
        )
        .await
        .unwrap();
        let store_hit = resolve_agent_config(&cfg, "opencode").await.unwrap();
        match store_hit {
            AgentConfig::Acp { command, .. } => {
                assert_eq!(command, vec!["opencode".to_string(), "acp".into()])
            }
            other => panic!("store row resolves to acp config: {other:?}"),
        }
    }

    /// （add-claude-model-slots review 修复）spawn 解析三级优先级：
    /// **ui 行 > config 条目 > seed 行**。UI 行赢 config——Settings 增改免重启
    /// 生效（spec「mapping saved via the form is live for the next spawn」，
    /// 此前 config 臂无条件优先会把 UI 编辑整个遮蔽）；config 赢 seed 副本
    /// ——operator 改 config 重启后对新 spawn 生效，两编辑面互不遮蔽。
    #[tokio::test]
    async fn resolve_prefers_ui_row_over_config_over_seed_row() {
        use sebas_models::agent::{AgentDefinition, AgentRow};
        let _engine_guard = sebas_dispatch::test_engine::install_fresh();
        let engine = sebas_dispatch::state_store::engine().unwrap();
        let cfg: Config = toml::from_str(
            r#"
            [acp.agents.claude]
            driver = "claude"
            path = "claude"
            "#,
        )
        .unwrap();

        // 基线：无 store 行 → config 条目。
        match resolve_agent_config(&cfg, "claude").await.unwrap() {
            AgentConfig::Claude(c) => assert_eq!(c.path, "claude"),
            other => panic!("baseline resolves config entry: {other:?}"),
        }

        // seed 副本（启动种子的等价物）：config 臂赢它——config 编辑仍生效。
        engine
            .put_agent(AgentRow::from_definition(
                "claude",
                &AgentDefinition {
                    driver: "claude".into(),
                    path: Some("claude-stale".into()),
                    ..Default::default()
                },
                "seed",
            ))
            .await
            .unwrap();
        match resolve_agent_config(&cfg, "claude").await.unwrap() {
            AgentConfig::Claude(c) => assert_eq!(
                c.path, "claude",
                "config 条目赢 seed 副本（operator 改 config 生效）"
            ),
            other => panic!("{other:?}"),
        }

        // UI 行（Settings 管理行）：赢过 config 条目——UI 编辑免重启生效，
        // 映射也随之落到 spawn 用的定义上。
        sebas_dispatch::state_store::agents_mutation(
            engine,
            &serde_json::json!({
                "op": "put",
                "id": "claude",
                "agent": {
                    "driver": "claude",
                    "path": "claude-ui",
                    "models": {"opus": "opus-ui", "default": "opus"},
                },
            }),
        )
        .await
        .unwrap();
        match resolve_agent_config(&cfg, "claude").await.unwrap() {
            AgentConfig::Claude(c) => {
                assert_eq!(c.path, "claude-ui", "ui 行赢 config 条目");
                assert_eq!(
                    c.models.as_ref().and_then(|m| m.default_model()),
                    Some("opus-ui"),
                    "UI 保存的映射就是 spawn 用的映射"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    /// `ensure_registered` 把 store-only kind 登记进 SessionManager：登记后
    /// `create_session` 不再报 unknown agent kind（驱动选择可用的前提）。
    #[tokio::test]
    async fn ensure_registered_makes_store_kind_known_to_the_manager() {
        let mgr = Arc::new(SessionManager::new("claude".into(), Default::default()));
        let agent = config_of_definition(&AgentDefinition {
            driver: "acp".into(),
            path: Some("opencode".into()),
            args: vec!["acp".into()],
            ..Default::default()
        });
        assert!(!mgr.has_agent("opencode"), "登记前 unknown");
        ensure_registered(&mgr, "opencode", &agent).await;
        assert!(mgr.has_agent("opencode"), "登记后 registry 命中");
    }

    /// 删除墓碑闭环（内存引擎侧）：config 种子 agent 被 UI 删除后——
    /// ① spawn 解析不再经 config 臂复活（None）；② 同 id 重新 put = 复活
    /// （解析恢复）。种子导入侧的墓碑跳过由
    /// `reseed_skips_tombstoned_rows` 单独钉。
    #[tokio::test]
    async fn deleted_config_agent_stays_deleted_until_recreated() {
        let _engine_guard = sebas_dispatch::test_engine::install_fresh();
        let engine = sebas_dispatch::state_store::engine().unwrap();
        let cfg: Config = toml::from_str(
            r#"
            [acp.agents.claude]
            driver = "claude"
            path = "claude"
            "#,
        )
        .unwrap();

        // 删除种子 agent（软删：行留墓碑）。
        sebas_dispatch::state_store::agents_mutation(
            engine,
            &serde_json::json!({
                "op": "put",
                "id": "claude",
                "agent": {"driver": "claude", "path": "claude"},
            }),
        )
        .await
        .unwrap();
        assert!(
            resolve_agent_config(&cfg, "claude").await.is_some(),
            "活跃 store 行 + config 命中 → 正常解析"
        );

        sebas_dispatch::state_store::agents_mutation(
            engine,
            &serde_json::json!({"op": "delete", "id": "claude"}),
        )
        .await
        .unwrap();
        assert!(
            resolve_agent_config(&cfg, "claude").await.is_none(),
            "墓碑 id 的 spawn 解析 = None（config 臂也被守卫拦下）"
        );

        // 同 id 重新创建（put）= 复活。
        sebas_dispatch::state_store::agents_mutation(
            engine,
            &serde_json::json!({
                "op": "put",
                "id": "claude",
                "agent": {"driver": "claude", "path": "claude"},
            }),
        )
        .await
        .unwrap();
        assert!(
            resolve_agent_config(&cfg, "claude").await.is_some(),
            "复活后解析恢复"
        );
    }

    /// 删除墓碑（SQLite 侧）：repo 软删留行；重启种子导入对墓碑行跳过
    /// 回填——config 段里仍声明的 agent 不会在重启后复活。
    #[tokio::test]
    async fn reseed_skips_tombstoned_rows() {
        use crate::sebas_state::writer::StateWriter;
        let dir = tempfile::tempdir().unwrap();
        let writer = StateWriter::start_settings(dir.path().join("settings.db")).unwrap();
        let cfg: Config = toml::from_str(
            r#"
            [acp.agents.claude]
            driver = "claude"
            path = "claude"
            "#,
        )
        .unwrap();

        seed_agents_from_config(writer.handle(), &cfg).await;
        let deleted = writer
            .handle()
            .exec(|conn| crate::sebas_state::repo::delete_agent(conn, "claude"))
            .await
            .unwrap();
        assert!(deleted, "首次删除成功");

        // 重启种子导入：墓碑行在，跳过回填。
        seed_agents_from_config(writer.handle(), &cfg).await;
        let rows = writer
            .handle()
            .exec(crate::sebas_state::repo::load_agents)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1, "不产生第二行");
        assert!(rows[0].is_deleted(), "墓碑行原样保留");
        assert_eq!(rows[0].source, "seed");
    }
}
