//! 出站分发：把 router 产出的 `Out` 指令落实为飞书/ACP 副作用。
//!
//! 从 `run.rs` 拆出；只被出站泵（`crate::run`）调用。

use crate::config::Config;
use crate::session_boot::{
    acp_resume_and_activate, acp_spawn_and_activate, flush_pending_prompts,
    spawn_acp_pump_with_idle,
};
use sebas_acp::manager::SessionManager;
use sebas_channels::ChannelKey;
use sebas_dispatch::engine::{DispatchHandle, Out};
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
            tokio::spawn(async move {
                handle_web_spawn(
                    &cfg,
                    &router,
                    &mgr,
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
            tokio::spawn(async move {
                handle_spawn_resume_without_feishu(
                    &cfg,
                    &router,
                    &mgr,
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
        Out::SendAcp { session_id, cmd } => {
            if let Err(e) = mgr.send(&session_id, cmd.clone()).await {
                // SetMode 投递失败不会有 driver 事件回执：按失败回执处理
                // （sebas-da14），否则操作者意图与执行体事实静默分叉。
                if let sebas_acp::session::DriverCommand::SetMode { mode, .. } = &cmd {
                    router
                        .report_mode_switch_delivery_failed(&session_id, mode, &format!("{e}"))
                        .await;
                }
                return Err(e);
            }
            Ok(())
        }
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
    let agent = match crate::agent_store::resolve_agent_config(cfg, &kind).await {
        Some(a) => a,
        None => {
            let reason = format!("unknown agent '{kind}'：config 注册表与 agents 库均无此 id");
            warn!(%kind, "web_spawn: unknown agent rejected");
            router.fail_spawn(&key, &reason).await;
            return Ok(());
        }
    };
    // store 行（或 re-registration）把驱动实例 upsert 进注册表——所有 ACP
    // 执行体统一走通用 ACP 驱动。
    crate::agent_store::ensure_registered(mgr, &kind, &agent).await;
    // 控制面 mode 不进入 argv（`--permission-mode` 只有已停放的 claude CLI
    // 认识）；改为会话建立后经 ACP `session/set_mode` 应用——agent 未广告该
    // mode 时如实拒绝并写失败回执（sebas-san / sebas-da14）。
    let command = agent.command();
    let (session_id, pending, rx, _model_info) = match acp_spawn_and_activate(
        mgr,
        router,
        &key,
        &prompt,
        &kind,
        command,
        project_dir.or_else(|| agent.work_dir()),
        model,
        mode,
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
    // 激活（空 prompt）期间暂存的提交：走引擎的正常首条消息路径（种子化
    // 卡片 / 写 transcript prompt / 状态推进 / 标题触发），而不是把文本直接
    // 灌给 ACP——否则界面看不到提交条目、会话也可能停在半开轮状态。
    // 带 prompt 的 spawn 仍沿用既有 flush 语义（暂存文本已由出站路径接管）。
    if prompt.is_empty() && !pending.is_empty() {
        let combined = pending.join("\n");
        if let Err(e) = router.web_send_message(key.clone(), combined).await {
            warn!(?e, "web_spawn: delivering staged submissions failed");
        }
    } else if let Err(e) = flush_pending_prompts(mgr, &session_id, pending).await {
        warn!(?e, "web_spawn: flush_pending_prompts failed");
    }
    Ok(())
}

async fn handle_spawn_resume_without_feishu(
    cfg: &Config,
    router: &DispatchHandle,
    mgr: &Arc<SessionManager>,
    key: ChannelKey,
    old_sid: String,
    prompt: String,
) -> anyhow::Result<()> {
    // （fix: resume kind loss）恢复/重启后的惰性 respawn **必须沿用会话创建
    // 时记录的 agent kind**（映射行 `pending_kind` 随状态库持久化并原样恢复），
    // 只有旧记录才回退配置默认。此前一律取 `default_kind()`：默认值恰是内置
    // `sebas` 时，一个 `claude` 等 ACP 会话会被解析成内置槽位 → 拒绝
    // `unknown agent rejected kind=sebas`，重启后所有 ACP 会话都不可续聊。
    let kind = resume_agent_kind(
        router.session_agent_kind(&key).await,
        cfg.acp.default_kind(),
    );
    // （add-agent-settings-and-session-titles 3.1）resume 与 fresh spawn 同
    // 一解析链：config 注册表 miss → agents 表（默认 kind 也可能是 store-only
    // 条目）；两处皆无 → typed unknown-agent 拒绝。
    let agent = match crate::agent_store::resolve_agent_config(cfg, &kind).await {
        Some(a) => a,
        None => {
            let reason = format!("unknown agent '{kind}'：config 注册表与 agents 库均无此 id");
            warn!(%kind, "resume: unknown agent rejected");
            router.fail_spawn(&key, &reason).await;
            return Ok(());
        }
    };
    crate::agent_store::ensure_registered(mgr, &kind, &agent).await;
    let command = agent.command();
    let (session_id, pending, rx, resumed) = match acp_resume_and_activate(
        mgr,
        router,
        &key,
        &old_sid,
        &prompt,
        &kind,
        command,
        agent.work_dir(),
        // webui resume 路径暂无模型参数（创建/中程切换走 POST model）。
        None,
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
    // 同 web_spawn：空 prompt 激活（聚焦拉起休眠会话）期间暂存的提交，走
    // 引擎的正常提交路径，保证提交在 transcript 可见且状态/队列一致。
    if prompt.is_empty() && !pending.is_empty() {
        let combined = pending.join("\n");
        if let Err(e) = router.web_send_message(key.clone(), combined).await {
            warn!(?e, "resume: delivering staged submissions failed");
        }
    } else if let Err(e) = flush_pending_prompts(mgr, &session_id, pending).await {
        warn!(?e, "resume: flush_pending_prompts failed");
    }
    Ok(())
}

/// The agent kind a lazy resume must use: the session's create-time kind when
/// the restored/claimed mapping recorded one, otherwise the configured
/// default. Empty/whitespace-only records are treated as absent (the mapping
/// row never persists those, but a hand-edited store could).
fn resume_agent_kind(recorded: Option<String>, default_kind: &str) -> String {
    recorded
        .filter(|k| !k.trim().is_empty())
        .unwrap_or_else(|| default_kind.to_string())
}

#[cfg(test)]
mod tests {
    use super::resume_agent_kind;

    #[test]
    fn resume_uses_the_sessions_recorded_kind_over_the_default() {
        assert_eq!(
            resume_agent_kind(Some("claude".into()), "sebas"),
            "claude",
            "a restored ACP session must resume under its own agent, not the default"
        );
    }

    #[test]
    fn resume_falls_back_to_the_default_without_a_recorded_kind() {
        assert_eq!(resume_agent_kind(None, "sebas"), "sebas");
        assert_eq!(
            resume_agent_kind(Some("  ".into()), "opencode"),
            "opencode",
            "blank records are absent, not an agent id"
        );
    }
}
