//! 出站分发：把 router 产出的 `Out` 指令落实为飞书/ACP 副作用。
//!
//! 从 `run.rs` 拆出；只被出站泵（`crate::run`）调用。

use crate::config::Config;
use crate::session_boot::{
    acp_resume_and_activate, acp_spawn_and_activate, flush_pending_prompts,
    spawn_acp_pump_with_idle,
};
use sebas_acp::claude::manager::SessionManager;
use sebas_channels::ChannelKey;
use sebas_dispatch::engine::{DispatchHandle, Out};
use sebas_router::config::RouterConfig;
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, info, warn};

// 话题失效提示文案（Q8→F1 熔断）：发一次提示并终止会话，不重试、不重发。
// 群聊/p2p 通用，不提「开新话题」。

// 参数即 outbound 共享上下文（client/http/tokens/cfg/router/mgr/reactions），
// 打包 struct 只会给每个 match arm 增加 `ctx.` 噪音。
// `router_control_request` 在 tests 模块里——它只服务
// `router_actions_normalize_to_control_requests` 这条归一化契约测试。

pub(crate) async fn dispatch_out_without_feishu(
    cfg: &Config,
    router: &DispatchHandle,
    mgr: &Arc<SessionManager>,
    router_cfg: Option<&RouterConfig>,
    out: Out,
) -> anyhow::Result<()> {
    match out {
        // （session-parallel-liveness-and-unread-polish 1.1）spawn/resume 不再
        // 在出站泵任务内同步 await——握手最长 startup_timeout，泵内等待会把
        // 其他会话的 SendAcp/WebSpawn 串行在这一次握手后面（第二个会话的
        // spawn 永远等第一个激活）。投递独立的 per-spawn 任务，泵立即 Ok(())
        // 继续消费队列；任务内保持 spawn → activate/fail 串行（失败经
        // fail_spawn 走既有事件通道）。
        Out::WebSpawn {
            key,
            prompt,
            project_dir,
            kind,
            model,
            mode,
        } => {
            let cfg = cfg.clone();
            let router = router.clone();
            let mgr = mgr.clone();
            let router_cfg = router_cfg.cloned();
            tokio::spawn(async move {
                handle_web_spawn(
                    &cfg,
                    &router,
                    &mgr,
                    router_cfg.as_ref(),
                    key,
                    prompt,
                    project_dir,
                    kind,
                    model,
                    mode,
                )
                .await
            });
            Ok(())
        }
        Out::SpawnResume {
            key,
            session_id: old_sid,
            prompt,
            ..
        } => {
            let cfg = cfg.clone();
            let router = router.clone();
            let mgr = mgr.clone();
            let router_cfg = router_cfg.cloned();
            tokio::spawn(async move {
                handle_spawn_resume_without_feishu(
                    &cfg,
                    &router,
                    &mgr,
                    router_cfg.as_ref(),
                    key,
                    old_sid,
                    prompt,
                )
                .await
            });
            Ok(())
        }
        Out::PlaceholderFirstTurn { key, prompt } => {
            // add-agent-settings-and-session-titles 6.2：占位会话首条消息开
            // 轮——异步自动标题，不阻塞回合（engine 侧已开轮，这里只投递）。
            crate::auto_title::spawn_auto_title(router.clone(), key, prompt);
            Ok(())
        }
        Out::SendAcp { session_id, cmd } => Ok(mgr.send(&session_id, cmd).await?),
        other => {
            debug!(
                ?other,
                "feishu-less outbound pump dropped a chat-facing Out"
            );
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_web_spawn(
    cfg: &Config,
    router: &DispatchHandle,
    mgr: &Arc<SessionManager>,
    router_cfg: Option<&RouterConfig>,
    key: ChannelKey,
    prompt: String,
    project_dir: Option<String>,
    requested_kind: Option<String>,
    model: Option<String>,
    mode: Option<String>,
) -> anyhow::Result<()> {
    let kind = requested_kind.unwrap_or_else(|| cfg.acp.default_kind().to_string());
    // （add-agent-settings-and-session-titles 3.1）spawn 时动态解析 agent
    // id：config 注册表优先，miss 读 agents 表构建等价定义，两处皆无 →
    // typed unknown-agent 拒绝（spawn-failed transcript 点名 id）。store-only
    // agent 据此免重启可 spawn。
    // （make-pi-the-builtin-agent 1.1）`pi` 是内置槽位执行体（native 已改指
    // 它）：恒可解析（缺配置合成缺省），绝不因目录无 pi 行而报 unknown-agent。
    let agent = match crate::agent_store::resolve_spawn_config(cfg, &kind).await {
        Some(a) => a,
        None => {
            let reason = format!("unknown agent '{kind}'：config 注册表与 agents 库均无此 id");
            warn!(%kind, "web_spawn: unknown agent rejected");
            router.fail_spawn(&key, &reason).await;
            return Ok(());
        }
    };
    // store 行（或 re-registration）把驱动实例 upsert 进注册表——claude 驱动
    // 携带各自的模型别名表，acp 走通用驱动，pi 走进程内 embedded（凭据在此
    // 从 provider 注册表重解析）。
    crate::agent_store::ensure_registered(mgr, &kind, &agent, router_cfg).await;
    // （add-agent-mode-selection）控制面 mode → 子进程 argv：只有 claude
    // 驱动认识 `--permission-mode`；其它执行体接受请求但不生效（非致命，
    // 同 model 的既有语义）。argv 是模式的单一出处（driver 解析它初始化
    // 探针模式，fake-claude journal 也由此可断言）。
    let mut command = agent.command();
    if kind == "claude"
        && let Some(flag) = mode.as_deref().and_then(mode_to_permission_flag)
    {
        command.push("--permission-mode".into());
        command.push(flag.into());
    }
    let mapping = crate::session_boot::agent_model_mapping(&agent);
    let (session_id, pending, rx, _model_info) = match acp_spawn_and_activate(
        mgr,
        router,
        &key,
        &prompt,
        &kind,
        // env/argv 分派按 driver tag，不按 agent id（id ≠ "claude" 的
        // claude-driver agent 同样拿到档位映射 env——review 修复）。
        agent.driver_tag(),
        command,
        project_dir.or_else(|| agent.work_dir()),
        router_cfg,
        model,
        mapping.as_ref(),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            // fail-fast-on-startup-errors 3.2：不再只 warn 吞错——失败原因
            // 立即推进 transcript（错误事件 + spawn-failed 状态 + Updated），
            // 触发者（webui 前端）当期可见，不延后到 Removed。
            let reason = format!("{e}");
            warn!(?e, "web_spawn: acp_spawn_and_activate failed");
            router.fail_spawn(&key, &reason).await;
            return Ok(());
        }
    };
    // （add-agent-mode-selection）spawn 成功且模式真的进了 argv → effective
    // = 请求的控制面词汇；其它执行体不声称任何 mode 生效（effective 保持
    // None，与 desired 的差异如实可见）。
    if kind == "claude" && mode.as_deref().and_then(mode_to_permission_flag).is_some() {
        router
            .apply_mode_changed(session_id.as_str(), mode.as_deref())
            .await;
    }
    // Seed card state and wire the pump (no Feishu card operations).
    // 激活路径（空 prompt）不开轮：无 seed（卡片/transcript 的 prompt 条目
    // 只随真实首条消息写入）。
    if !prompt.is_empty() {
        router.seed_card(session_id.clone(), prompt.clone()).await;
        // add-agent-settings-and-session-titles 6.2：首条用户消息异步自动
        // 标题——绝不阻塞回合路径；失败静默（preview 顶上），操作员已改名
        // 则标题在写回点被丢弃。
        crate::auto_title::spawn_auto_title(router.clone(), key.clone(), prompt.clone());
    }
    // sebas-9pz ②: idle_kill_secs 接线(与 Feishu 路径一致)——0 = 不过期。
    let idle_secs = agent.idle_kill_secs();
    let idle_timeout = (idle_secs > 0).then(|| Duration::from_secs(idle_secs));
    spawn_acp_pump_with_idle(
        rx,
        router.clone(),
        session_id.clone(),
        idle_timeout,
        Some(mgr.clone()),
    );
    // Flush prompts queued during spawn.
    if let Err(e) = flush_pending_prompts(mgr, &session_id, pending).await {
        warn!(?e, "web_spawn: flush_pending_prompts failed");
    }
    Ok(())
}

/// （add-agent-mode-selection）控制面 mode 词汇 → CLI `--permission-mode`
/// 参数值的映射转发——单一出处是
/// [`sebas_acp::claude::control_mode_flag`]（driver 解析 argv 与运行时切换
/// 共用同一套约定）。
fn mode_to_permission_flag(mode: &str) -> Option<&'static str> {
    sebas_acp::claude::control_mode_flag(mode)
}

/// （permission-mode-auto-gate 4.1）resume 装配点：把会话映射的
/// `desired_mode` 翻译进 spawn 的 `--permission-mode` argv。resume 的子进程
/// 是新建的，模式必须随 argv 重新下发（spec「resume re-issues the session
/// mode」），否则恢复出来的会话回退 CLI 默认档。只有 claude 驱动认识该
/// flag；`None`（未设 ≈ ask）与 CLI 默认词汇不加 flag，与 fresh spawn 的
/// `handle_web_spawn` 同一套容错。
fn resume_command_with_mode(
    kind: &str,
    command: Vec<String>,
    desired_mode: Option<&str>,
) -> Vec<String> {
    let mut command = command;
    if kind == "claude"
        && let Some(flag) = desired_mode.and_then(mode_to_permission_flag)
    {
        command.push("--permission-mode".into());
        command.push(flag.into());
    }
    command
}

async fn handle_spawn_resume_without_feishu(
    cfg: &Config,
    router: &DispatchHandle,
    mgr: &Arc<SessionManager>,
    router_cfg: Option<&RouterConfig>,
    key: ChannelKey,
    old_sid: String,
    prompt: String,
) -> anyhow::Result<()> {
    let kind = cfg.acp.default_kind().to_string();
    // （add-agent-settings-and-session-titles 3.1）resume 与 fresh spawn 同
    // 一解析链：config 注册表 miss → agents 表（默认 kind 也可能是 store-only
    // 条目）；两处皆无 → typed unknown-agent 拒绝。
    // （1.1）同 web_spawn：`pi` 恒可解析（内置槽位执行体）。
    let agent = match crate::agent_store::resolve_spawn_config(cfg, &kind).await {
        Some(a) => a,
        None => {
            let reason = format!("unknown agent '{kind}'：config 注册表与 agents 库均无此 id");
            warn!(%kind, "resume: unknown agent rejected");
            router.fail_spawn(&key, &reason).await;
            return Ok(());
        }
    };
    crate::agent_store::ensure_registered(mgr, &kind, &agent, router_cfg).await;
    let command = agent.command();
    // （add-agent-mode-selection）resume 读取映射里的 desired mode：子进程
    // 是新建的，`--permission-mode` 必须随 argv 重新下发，否则恢复出来的
    // 会话回退到 CLI 默认（映射字段随 state.json 持久化）。
    let resume_mode = router.map.get(&key).await.map(|m| m.desired_mode);
    let command =
        resume_command_with_mode(&kind, command, resume_mode.as_ref().map(|m| m.as_str()));
    let mapping = crate::session_boot::agent_model_mapping(&agent);
    let (session_id, pending, rx, resumed) = match acp_resume_and_activate(
        mgr,
        router,
        &key,
        &old_sid,
        &prompt,
        &kind,
        // 同 web_spawn：分派按 driver tag（review 修复）。
        agent.driver_tag(),
        command,
        agent.work_dir(),
        router_cfg,
        // webui resume 路径暂无模型参数（创建/中程切换走 POST model）。
        None,
        mapping.as_ref(),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            // 同 web_spawn：resume 失败也即时进 transcript，不再静默拆除。
            let reason = format!("resume failed: {e}");
            warn!(?e, %old_sid, "resume failed (feishu-less run; no card sent)");
            router.fail_spawn(&key, &reason).await;
            return Ok(());
        }
    };
    if !resumed {
        // session-lifecycle spec：rejected resume falls back to fresh AND the
        // user is informed the old conversation is gone。进 transcript（同款
        // fail_spawn/spawn-failed 模式），由 IM/webui 渲染，不只落日志。
        info!(%old_sid, %session_id, "old session could not be loaded; continued as fresh session");
        router.notify_resume_fell_back(&key, &session_id).await;
    }
    // （add-agent-mode-selection）resume 的子进程 argv 带上了 desired mode
    // 映射值 → effective 如实记录（claude 且确有映射时）。
    if kind == "claude"
        && resume_mode
            .as_ref()
            .map(|m| m.as_str())
            .and_then(mode_to_permission_flag)
            .is_some()
    {
        router
            .apply_mode_changed(
                session_id.as_str(),
                resume_mode.as_ref().map(|m| m.as_str()),
            )
            .await;
    }
    router.seed_card(session_id.clone(), prompt.clone()).await;
    // sebas-9pz ②: idle_kill_secs 接线——0 = 不过期。
    let idle_secs = agent.idle_kill_secs();
    let idle_timeout = (idle_secs > 0).then(|| Duration::from_secs(idle_secs));
    spawn_acp_pump_with_idle(
        rx,
        router.clone(),
        session_id.clone(),
        idle_timeout,
        Some(mgr.clone()),
    );
    if let Err(e) = flush_pending_prompts(mgr, &session_id, pending).await {
        warn!(?e, "resume: flush_pending_prompts failed");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use sebas_dispatch::commands::RouterAction;

    // ---- add-agent-settings-and-session-titles 3.1：spawn 动态解析 ----

    /// fake-claude 桩的绝对路径（cargo build 产出；与既有停滞握手测试同源）。
    fn fake_claude_path() -> String {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/debug")
            .join(format!("fake-claude{}", std::env::consts::EXE_SUFFIX))
            .to_string_lossy()
            .to_string()
    }

    /// 未知 agent id 的 typed 拒绝：config 注册表与 agents 库均无此 id →
    /// spawn-failed 相位 + 失败原因点名 id（经 fail_spawn 如实呈现），绝不
    /// spawn 出任何子进程。
    #[tokio::test]
    async fn unknown_agent_id_is_typed_rejected() {
        use sebas_channels::ChannelKey;
        use sebas_dispatch::engine::{DispatchHandle, Out};
        use sebas_dispatch::state::SessionMap;
        use sebas_domain::vocabulary::SessionPhase;
        use std::sync::Arc;

        let _engine = sebas_dispatch::test_engine::install_fresh();
        let cfg: crate::config::Config = toml::from_str(
            r#"[acp.agents.claude]
                driver = "claude"
                path = "claude""#,
        )
            .expect("config parses");
        let map = SessionMap::new();
        let (router, _out_rx) = DispatchHandle::new(map);
        let mgr = Arc::new(sebas_acp::claude::manager::SessionManager::claude_only(
            std::time::Duration::from_secs(5),
        ));

        // 与 web_send_message 的 SpawnNew 路由同款：spawn 指令到达前映射已在
        // Spawning 占位——fail_spawn 只对占位生效。
        let key = ChannelKey::web_new();
        router
            .map
            .insert(
                key.clone(),
                sebas_dispatch::state::Mapping::spawning_with(
                    Some("ghost".into()),
                    None,
                    None,
                    false,
                ),
            )
            .await
            .expect("placeholder insert");

        super::dispatch_out_without_feishu(
            &cfg,
            &router,
            &mgr,
            None,
            Out::WebSpawn {
                key,
                prompt: "hello".into(),
                project_dir: None,
                kind: Some("ghost".into()),
                model: None,
                mode: None,
            },
        )
        .await
        .expect("dispatch itself succeeds; the rejection rides the transcript");

        // spawn-failed 相位 + 原因点名 id（等待 per-spawn 任务落地）。
        let mut reason_seen = false;
        for _ in 0..100 {
            let sessions = router.session_info_snapshot().await;
            if let Some(info) = sessions
                .iter()
                .find(|s| matches!(s.status, SessionPhase::SpawnFailed))
            {
                reason_seen = info
                    .spawn_failure_reason
                    .as_deref()
                    .is_some_and(|r| r.contains("ghost"));
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(
            reason_seen,
            "拒绝原因必须点名 unknown id（spawn-failed 可见）"
        );
    }

    /// store-only agent 可 spawn：agents 库里注册的 claude 驱动条目（fake-claude
    /// 桩）经动态解析 → 注册表登记 → 完整 spawn；config 定义的 kind 在同一
    /// 注册表机制下解析行为不变。
    /// multi_thread flavor：修复 spawn 分派按 driver 后，store-only 的
    /// claude-driver agent 真正走进 claude env 路径——`provider_state::load()`
    /// 的同步桥接 `block_in_place` 只在多线程运行时可用（同
    /// `spawn_env_store_authority_test` 的既有口径）。
    #[tokio::test(flavor = "multi_thread")]
    async fn store_only_agent_spawns_without_config_entry() {
        use sebas_channels::ChannelKey;
        use sebas_dispatch::engine::{DispatchHandle, Out};
        use sebas_dispatch::state::SessionMap;
        use sebas_domain::vocabulary::SessionPhase;
        use std::sync::Arc;

        let _engine = sebas_dispatch::test_engine::install_fresh();
        let fake = fake_claude_path();
        // config 只定义 `claude`；`stub` 只存在于 agents 库。
        let cfg: crate::config::Config = toml::from_str(&format!(
            r#"[acp.agents.claude]
            driver = "claude"
            path = '{fake}'
            sessions_dir = "/tmp/sebas-dispatch-test-sessions""#
        ))
        .expect("config parses");
        sebas_dispatch::state_store::agents_mutation(
            sebas_dispatch::state_store::engine().expect("fixture engine"),
            &serde_json::json!({
                "op": "put",
                "id": "stub",
                "agent": {"driver": "claude", "path": fake},
            }),
        )
        .await
        .expect("store row must accept claude driver");

        let map = SessionMap::new();
        let (router, _out_rx) = DispatchHandle::new(map);
        let mgr = Arc::new(sebas_acp::claude::manager::SessionManager::claude_only(
            std::time::Duration::from_secs(10),
        ));

        super::dispatch_out_without_feishu(
            &cfg,
            &router,
            &mgr,
            None,
            Out::WebSpawn {
                key: ChannelKey::web_new(),
                prompt: "store-only hello".into(),
                project_dir: None,
                kind: Some("stub".into()),
                model: None,
                mode: None,
            },
        )
        .await
        .expect("dispatch succeeds");

        // store-only agent 完成启动：相位推进到 Active（fake-claude 秒级
        // 完成握手）。
        let mut active = false;
        for _ in 0..150 {
            let sessions = router.session_info_snapshot().await;
            if sessions
                .iter()
                .any(|s| matches!(s.status, SessionPhase::Active))
            {
                active = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(active, "store-only agent 必须能完成 spawn（Active 相位）");

        // config 定义的 kind 行为不变：解析仍走 config（同一注册表机制）。
        let resolved = crate::agent_store::resolve_agent_config(&cfg, "claude")
            .await
            .expect("config kind still resolves");
        assert!(matches!(resolved, crate::config::AgentConfig::Claude(_)));
    }

    /// （session-parallel-liveness-and-unread-polish 1.1/1.4）回归：出站泵
    /// （session-parallel-liveness-and-unread-polish 1.1/1.4）回归：出站泵
    /// 不得被一个僵住的握手串行——`WebSpawn`/`SpawnResume` 指令投递独立
    /// 任务后立即返回 Ok(())（fix 前：泵内同步 await，直到 startup_timeout
    /// 才轮到下一条指令）。用 fake-claude `--hang-on-init`（初始化永不回
    /// 答）+ 短 startup_timeout 构造「spawn 会僵住」的执行体，断言派发
    /// 两条 WebSpawn 指令的总耗时远小于一个 timeout。
    #[tokio::test]
    async fn web_spawn_instruction_is_not_blocked_by_a_stalled_handshake() {
        use sebas_acp::claude::manager::SessionManager;
        use sebas_channels::ChannelKey;
        use sebas_dispatch::engine::{DispatchHandle, Out};
        use sebas_dispatch::state::SessionMap;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        const STARTUP_TIMEOUT_SECS: u64 = 5;
        let fake = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/debug")
            .join(format!("fake-claude{}", std::env::consts::EXE_SUFFIX))
            .to_string_lossy()
            .to_string();
        let cfg: crate::config::Config = toml::from_str(&format!(
            // TOML literal string（单引号）：Windows 下 `fake` 含 `\` 反斜杠，
            // basic string 会把它当转义序列在解析期炸掉（环境性失败）。
            r#"
            [acp.agents.claude]
            driver = "claude"
            path = '{fake}'
            args = ["--hang-on-init"]
            startup_timeout_secs = {STARTUP_TIMEOUT_SECS}
            sessions_dir = "/tmp/sebas-dispatch-test-sessions"
            "#
        ))
        .expect("test config must parse");
        let map = SessionMap::new();
        let (router, _out_rx) = DispatchHandle::new(map);
        let mgr = Arc::new(SessionManager::claude_only(Duration::from_secs(
            STARTUP_TIMEOUT_SECS,
        )));

        let begin = Instant::now();
        for _ in 0..2 {
            super::dispatch_out_without_feishu(
                &cfg,
                &router,
                &mgr,
                None,
                Out::WebSpawn {
                    key: ChannelKey::web_new(),
                    prompt: "hello".into(),
                    project_dir: None,
                    kind: Some("claude".into()),
                    model: None,
                    mode: None,
                },
            )
            .await
            .expect("dispatching a WebSpawn must not fail");
        }
        let elapsed = begin.elapsed();
        // fix 前：两条串行 await 握手 → ≥ 2×STARTUP_TIMEOUT_SECS。fix 后：
        // 仅投递任务，亚秒级返回。留足调度裕量仍远小于一个 timeout。
        assert!(
            elapsed < Duration::from_secs(STARTUP_TIMEOUT_SECS),
            "dispatch must not wait for the handshake: took {elapsed:?} \
             (>= {STARTUP_TIMEOUT_SECS}s means the pump is serialised on spawn)"
        );
    }

    /// （permission-mode-auto-gate 4.1）resume 装配点单测：映射的
    /// `desired_mode` 必须翻译成 spawn argv 末尾的 `--permission-mode` 对。
    /// spec 场景「resume re-issues the session mode」的 argv 半边（driver
    /// 把 flag 解析回 mode 共享单元、hook 从首次工具调用起静默，由
    /// sebas-acp 的 resume 集成测试锁定）。
    #[test]
    fn resume_command_carries_desired_mode_as_permission_mode_flag() {
        let base = vec![
            "claude".to_string(),
            "--model".to_string(),
            "sonnet".to_string(),
        ];
        // desired_mode=auto（及 allow，同档）→ bypassPermissions 进 argv。
        for mode in ["auto", "allow"] {
            let argv = super::resume_command_with_mode("claude", base.clone(), Some(mode));
            assert_eq!(
                argv[argv.len() - 2..],
                [
                    "--permission-mode".to_string(),
                    "bypassPermissions".to_string()
                ],
                "desired_mode={mode} must re-issue bypassPermissions on resume argv"
            );
        }
        // edit → acceptEdits。
        let argv = super::resume_command_with_mode("claude", base.clone(), Some("edit"));
        assert_eq!(argv[argv.len() - 1], "acceptEdits");
        // 未设（≈ask）/ ask：CLI 默认档，argv 不带 flag（spec：不默认 auto，
        // 恢复出的会话照常事事询问）。
        for mode in [None, Some("ask")] {
            let argv = super::resume_command_with_mode("claude", base.clone(), mode);
            assert!(
                !argv.iter().any(|a| a == "--permission-mode"),
                "mode {mode:?} must not add a permission-mode flag"
            );
        }
    }

    #[test]
    fn resume_command_leaves_non_claude_kinds_untouched() {
        // 只有 claude 驱动认识 `--permission-mode`；其它执行体如实不带
        // （非致命，与 fresh spawn 同语义）。
        let base = vec!["opencode".to_string()];
        let argv = super::resume_command_with_mode("opencode", base.clone(), Some("auto"));
        assert_eq!(argv, base, "non-claude kind must not get the flag");
    }

    /// `/router on|off` 归一化为 ServiceSet(router, persist=false)；
    /// `/router status` 归一化为 ServiceStatusFor(router)；
    /// `/router restart` 归一化为 ServiceRestart(router)。这是 WebUI/Feishu
    /// 共享的归一化契约（openspec/specs/watchdog/spec.md；跨 adapter 一致性
    /// 背景见 docs/design-history.md ADR-6）。
    fn router_control_request(
        action: RouterAction,
    ) -> crate::watchdog::control_rpc::RpcControlRequest {
        use crate::watchdog::control_rpc::RpcControlRequest;
        match action {
            RouterAction::On => RpcControlRequest::ServiceSet {
                service: "router".into(),
                desired: "on".into(),
                persist: false,
                force: false,
            },
            RouterAction::Off => RpcControlRequest::ServiceSet {
                service: "router".into(),
                desired: "off".into(),
                persist: false,
                force: false,
            },
            RouterAction::Status => RpcControlRequest::ServiceStatusFor {
                service: "router".into(),
            },
            RouterAction::Restart => RpcControlRequest::ServiceRestart {
                service: "router".into(),
            },
        }
    }

    #[test]
    fn router_actions_normalize_to_control_requests() {
        use crate::watchdog::control_rpc::RpcControlRequest;

        assert_eq!(
            router_control_request(RouterAction::On),
            RpcControlRequest::ServiceSet {
                service: "router".into(),
                desired: "on".into(),
                persist: false,
                force: false,
            }
        );
        assert_eq!(
            router_control_request(RouterAction::Off),
            RpcControlRequest::ServiceSet {
                service: "router".into(),
                desired: "off".into(),
                persist: false,
                force: false,
            }
        );
        assert_eq!(
            router_control_request(RouterAction::Status),
            RpcControlRequest::ServiceStatusFor {
                service: "router".into(),
            }
        );
        assert_eq!(
            router_control_request(RouterAction::Restart),
            RpcControlRequest::ServiceRestart {
                service: "router".into(),
            }
        );
    }
}
