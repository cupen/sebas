//! 单会话回合循环（pi 形状 + object style）。
//!
//! [`Agent`] 有状态：持有模型客户端、工具面、注入钩子与策略门，公开
//! `prompt` / `continue_` / `abort` / `wait_idle` / `reset` / `subscribe`。
//! 多会话、转录落账、审批卡、排队重排**不在**内核——它们留在宿主的
//! `SebasBackend`；内核只负责一轮 turn 的模型 ⇄ 工具循环、策略门、三重预算、
//! 取消安全与事件流。
//!
//! 状态机：Idle → AwaitingModel ⇄ ExecutingTools → Finished / Cancelled / Failed。
//! 继续循环的判定以**内容**为准（响应含 `tool_use` 块），让有状态 fake 也能
//! 驱动多步测试。

use crate::event::{AgentEvent, EventStream, TurnSummary};
use crate::hooks::{AgentHooks, ToolCall};
use crate::message::{Message, ToolErrorKind, ToolOutput};
use crate::policy::{PermissionRequest, Policy, PolicyDecision, gate_category, mode_asks};
use crate::tools::{Tool, ToolCtx};
use sebas_domain::vocabulary::{PermissionDecision, SessionMode};
use sebas_llm::{LlmClient, ToolSchema};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;

mod config;
mod inner;
mod turn;

pub use config::AgentConfig;
use inner::Inner;

/// 只读工具段内并发上限。
const MAX_CONCURRENT_READONLY: usize = 8;
/// 单次模型调用允许携带的最大 token（请求组装参数）。
const MAX_TOKENS_PER_CALL: u32 = 8192;

/// 有状态的单会话 agent。`Clone` 共享同一会话状态（多端可同时持有）。
#[derive(Clone)]
pub struct Agent {
    inner: Arc<Inner>,
}

impl Agent {
    pub fn new(
        llm: Arc<dyn LlmClient>,
        tools: Vec<Arc<dyn Tool>>,
        hooks: Arc<dyn AgentHooks>,
        policy: Arc<dyn Policy>,
        config: AgentConfig,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                llm,
                tools,
                hooks,
                policy,
                config,
                history: Mutex::new(Vec::new()),
                read_files: Arc::new(Mutex::new(HashSet::new())),
                events: EventStream::new(),
                cancel: Mutex::new(CancellationToken::new()),
                turn_lock: AsyncMutex::new(()),
                idle: Notify::new(),
                busy: Mutex::new(false),
            }),
        }
    }

    /// 订阅事件流（每订阅者独立游标）。
    pub fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.inner.events.subscribe()
    }

    /// 提交用户输入并跑完一轮；模型 ⇄ 工具循环的结局在 [`TurnSummary`] 与
    /// 终态事件里。
    pub async fn prompt(&self, text: impl Into<String>) -> TurnSummary {
        self.run_turn(Some(text.into())).await
    }

    /// 在既有历史上继续跑一轮（不追加用户消息）。
    pub async fn continue_(&self) -> TurnSummary {
        self.run_turn(None).await
    }

    /// 取消当前 turn（空闲时无效果）。
    pub fn abort(&self) {
        self.inner
            .cancel
            .lock()
            .expect("cancel token poisoned")
            .cancel();
    }

    /// 等待当前 turn 收尾（空闲即返回）。
    pub async fn wait_idle(&self) {
        loop {
            let notified = self.inner.idle.notified();
            tokio::pin!(notified);
            // 先登记兴趣，再查忙闲——避免「查询与登记之间」漏掉通知。
            notified.as_mut().enable();
            if !*self.inner.busy.lock().expect("busy poisoned") {
                return;
            }
            notified.await;
        }
    }

    /// 清空历史与已读文件（等待进行中的 turn 收尾）。
    pub async fn reset(&self) {
        let _guard = self.inner.turn_lock.lock().await;
        self.inner.history.lock().expect("history poisoned").clear();
        self.inner
            .read_files
            .lock()
            .expect("read files poisoned")
            .clear();
    }

    /// 运行时切模式：对后续门控咨询立即生效，无需 respawn（design D11）。
    pub fn set_mode(&self, mode: SessionMode) {
        self.inner.policy.set_mode(mode);
    }

    pub fn mode(&self) -> SessionMode {
        self.inner.policy.mode()
    }

    /// 已提交的历史（进行中的 turn 期间返回 turn 前的快照）。
    pub fn history(&self) -> Vec<Message> {
        self.inner.history.lock().expect("history poisoned").clone()
    }

    /// 以既有对话作为下一批 turn 的前缀（own-sebas-agent 5e：重建的休眠
    /// 会话在首条消息前种子化历史）。只接受**纯文本**消息（调用方从持久
    /// 转录重建，工具/思考/提示条目已丢弃——没有结构化参数就没有可回传的
    /// `tool_use`/`tool_result`，伪造配对会让上游拒绝整轮请求）。
    ///
    /// 归一化（不变量，调用方无需自己维护）：
    /// - 相邻同角色文本按出现序合并成一条（上游不出现相邻同角色消息）；
    /// - 首条不是 user 的消息丢弃（assistant 起头的历史对上游是半截对话）；
    /// - 按 [`BudgetConfig::max_messages`] / `est_token_budget` 自**最旧**的
    ///   一对起截断（保留最近对话，绝不让种子化历史自己越界）；消息数预算
    ///   预留一条给本轮用户消息。
    ///
    /// 返回实际装入的消息条数；0 = 等价于空历史。
    pub fn seed_history(&self, messages: Vec<Message>) -> usize {
        let mut merged = merge_adjacent_text(messages);
        // assistant 起头 = 半截对话：丢弃直到 user 起头。
        while merged
            .first()
            .is_some_and(|m| m.role != crate::message::Role::User)
        {
            merged.remove(0);
        }
        let budget = &self.inner.config.budget;
        // 预留一条给本轮的用户消息（`run_turn` 的判据是 `>`）。
        let max_messages = budget.max_messages.saturating_sub(1);
        let system = crate::context::ProjectMemory::new(self.inner.config.working_dir.clone())
            .system_prompt();
        while merged.len() > max_messages
            || crate::context::estimate_tokens(&system, &merged) > budget.est_token_budget
        {
            // 成对退役：保持 user 起头的交替序。
            if merged.len() <= 2 {
                merged.clear();
                break;
            }
            merged.drain(0..2);
        }
        let seeded = merged.len();
        *self.inner.history.lock().expect("history poisoned") = merged;
        seeded
    }

    fn tool_ctx(&self, cancel: &CancellationToken) -> ToolCtx {
        ToolCtx {
            workdir: self.inner.config.working_dir.clone(),
            cancel: cancel.clone(),
            read_files: self.inner.read_files.clone(),
        }
    }

    fn tool_schemas(&self) -> Vec<ToolSchema> {
        self.inner
            .tools
            .iter()
            .map(|tool| ToolSchema {
                name: tool.name().to_string(),
                description: format!(
                    "{}{}",
                    tool.description(),
                    crate::tools::RESULT_REWRITE_NOTE
                ),
                parameters: tool.parameters(),
            })
            .collect()
    }

    fn find_tool(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.inner
            .tools
            .iter()
            .find(|tool| tool.name() == name)
            .cloned()
    }

    fn tool_names(&self) -> Vec<&'static str> {
        self.inner.tools.iter().map(|tool| tool.name()).collect()
    }

    /// ToolEnd 文本：错误是数据，失败原因必须让模型看见；同时发结构化孪生事件。
    fn emit_tool_end(&self, call: &ToolCall, out: &ToolOutput) {
        let end_text = match &out.error {
            Some(kind) => format!("{kind}: {}", out.output),
            None => out.output.clone(),
        };
        self.inner.events.tool_end(&call.id, &call.name, &end_text);
        self.inner.events.tool_finish(&call.name, out);
    }

    /// 单次执行：钩子短路 → 策略门控 → 钩子后置改写。
    async fn execute_call(&self, call: &ToolCall, ctx: &ToolCtx) -> ToolOutput {
        let Some(tool) = self.find_tool(&call.name) else {
            return ToolOutput::error(
                ToolErrorKind::InvalidArgs,
                format!(
                    "unknown tool `{}`; available: {}",
                    call.name,
                    self.tool_names().join(", ")
                ),
            );
        };
        if let Some(short_circuit) = self.inner.hooks.before_tool_call(call).await {
            return self.inner.hooks.after_tool_call(call, short_circuit);
        }
        let out = self.gated_execute(tool.as_ref(), call, ctx).await;
        self.inner.hooks.after_tool_call(call, out)
    }

    /// 策略门控执行：Allow 直跑；Deny 可升级（带理由的一次性重试）；Ask 走
    /// 审批——无回答者/超时/取消 → fail closed。每次策略流结果发 `ToolPolicy`
    /// 事件，让消费端区分「策略拒绝」与「工具崩溃」。
    async fn gated_execute(&self, tool: &dyn Tool, call: &ToolCall, ctx: &ToolCtx) -> ToolOutput {
        let policy = &self.inner.policy;
        let category = gate_category(&call.name);
        match policy.evaluate(&call.name, &call.input, &ctx.workdir) {
            PolicyDecision::Allow => tool.execute(call.input.clone(), ctx).await,
            PolicyDecision::Deny { reason } => {
                // 静态拒绝：ask/edit 档可经一次性升级重试；allow/auto 档不问（fail closed）。
                if mode_asks(policy.mode()) {
                    let escalation = format!("denied by policy: {reason} — approve to run once?");
                    if let Some(decision) = self.request_approval(call, &escalation, ctx).await
                        && matches!(
                            decision,
                            PermissionDecision::AllowOnce | PermissionDecision::Escalate { .. }
                        )
                    {
                        self.inner
                            .events
                            .tool_policy(&call.id, &call.name, "escalated");
                        return tool.execute(call.input.clone(), ctx).await;
                    }
                }
                self.inner
                    .events
                    .tool_policy(&call.id, &call.name, "denied");
                ToolOutput::error(
                    ToolErrorKind::Denied {
                        reason: reason.clone(),
                    },
                    format!("refused by policy: {reason}"),
                )
            }
            PolicyDecision::Ask { reason } => {
                // 模式只决定问不问（D11）：该类别不问 → 直接放行。
                if policy.mode().allows_without_asking(category) {
                    return tool.execute(call.input.clone(), ctx).await;
                }
                let Some(decision) = self.request_approval(call, &reason, ctx).await else {
                    self.inner
                        .events
                        .tool_policy(&call.id, &call.name, "unavailable");
                    return ToolOutput::error(
                        ToolErrorKind::Denied {
                            reason: reason.clone(),
                        },
                        format!(
                            "refused by policy: {reason}; no approval answerer reachable (fail closed)"
                        ),
                    );
                };
                match decision {
                    PermissionDecision::AllowOnce => {
                        self.inner
                            .events
                            .tool_policy(&call.id, &call.name, "allowed_once");
                        tool.execute(call.input.clone(), ctx).await
                    }
                    PermissionDecision::AllowSession => {
                        // 本会话精确签名升级进 allowlist：后续同签名静默。
                        policy.allow_session(&call.name, &call.input);
                        self.inner
                            .events
                            .tool_policy(&call.id, &call.name, "allowed_session");
                        tool.execute(call.input.clone(), ctx).await
                    }
                    PermissionDecision::Escalate { .. } => {
                        self.inner
                            .events
                            .tool_policy(&call.id, &call.name, "escalated");
                        tool.execute(call.input.clone(), ctx).await
                    }
                    PermissionDecision::Deny => {
                        self.inner
                            .events
                            .tool_policy(&call.id, &call.name, "denied");
                        ToolOutput::error(
                            ToolErrorKind::Denied {
                                reason: reason.clone(),
                            },
                            format!("refused by policy: operator denied `{}`", call.name),
                        )
                    }
                    // 未知应答不是本 build 能解释的决定：**fail closed**——绝不外放
                    // 工具，也不把它当成允许。
                    PermissionDecision::Unknown(raw) => {
                        self.inner
                            .events
                            .tool_policy(&call.id, &call.name, "unknown_answer");
                        ToolOutput::error(
                            ToolErrorKind::Denied {
                                reason: reason.clone(),
                            },
                            format!(
                                "refused by policy: unrecognized approval answer `{raw}` (fail closed)"
                            ),
                        )
                    }
                }
            }
        }
    }

    /// 审批等待：与取消令牌竞争；超时（策略配置）或取消 → `None`（fail closed）。
    async fn request_approval(
        &self,
        call: &ToolCall,
        reason: &str,
        ctx: &ToolCtx,
    ) -> Option<PermissionDecision> {
        let policy = &self.inner.policy;
        policy.prepare(&call.id);
        self.inner
            .events
            .permission_request(&call.id, &call.name, &call.input, reason);
        let request = PermissionRequest {
            request_id: call.id.clone(),
            tool: call.name.clone(),
            input: call.input.clone(),
            reason: reason.to_string(),
        };
        let timeout = policy.approval_timeout();
        tokio::select! {
            _ = ctx.cancel.cancelled() => None,
            decision = tokio::time::timeout(timeout, policy.approve(&request)) => decision.ok().flatten(),
        }
    }
}

/// 只读工具（并发白名单）——名称即契约；未知工具按写处理（保守串行）。
fn is_readonly_tool(name: &str) -> bool {
    matches!(name, "read" | "glob" | "grep")
}

/// 纯文本视图：任一非文本块 → `None`（这类消息不参与合并，原样保留）。
fn text_only(message: &Message) -> Option<String> {
    let mut text = String::new();
    for block in &message.content {
        match block {
            crate::message::ContentBlock::Text { text: t } => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(t);
            }
            _ => return None,
        }
    }
    Some(text)
}

/// 合并相邻同角色纯文本消息（[`Agent::seed_history`] 的归一化半边）：
/// 相邻段落按出现序用换行连接——上游看到的相邻同角色消息只有一条。
fn merge_adjacent_text(messages: Vec<Message>) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::with_capacity(messages.len());
    for message in messages {
        let Some(text) = text_only(&message) else {
            out.push(message);
            continue;
        };
        if let Some(prev) = out.last_mut()
            && prev.role == message.role
            && let Some(prev_text) = text_only(prev)
        {
            *prev = Message {
                role: message.role,
                content: vec![crate::message::ContentBlock::Text {
                    text: format!("{prev_text}\n{text}"),
                }],
            };
            continue;
        }
        out.push(Message {
            role: message.role,
            content: vec![crate::message::ContentBlock::Text { text }],
        });
    }
    out
}

/// 回合起点按预算从最旧处**成轮**退役历史（`run_turn` 调用）：长会话不会在
/// `max_messages` / `est_token_budget` 上永久卡死（历史只增不减时，每个回合
/// 都会在打模型之前就被预算判据收尾）。
///
/// 只在「纯用户文本消息」处切：其前的 assistant + tool_result 整组退役，
/// 剩余序列仍以 user 起头、tool_use / tool_result 逐对完整——绝不留下孤儿
/// `tool_result`（上游会整轮拒绝）。找不到安全边界（单轮就超预算）时原样
/// 返回，由回合内的预算判据如实收尾。
pub(super) fn trim_history(
    history: &mut Vec<Message>,
    budget: &crate::message::BudgetConfig,
    system: &str,
) {
    while history.len() > budget.max_messages
        || crate::context::estimate_tokens(system, history.as_slice()) > budget.est_token_budget
    {
        let Some(cut) = history
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, m)| is_plain_user_text(m))
            .map(|(i, _)| i)
        else {
            break;
        };
        history.drain(0..cut);
    }
}

/// 纯用户文本消息（不含 `tool_result`）：安全的退役边界。
fn is_plain_user_text(message: &Message) -> bool {
    message.role == crate::message::Role::User
        && message
            .content
            .iter()
            .all(|b| matches!(b, crate::message::ContentBlock::Text { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{FinishReason, TurnOutcome};
    use crate::message::{BudgetConfig, ContentBlock};
    use crate::policy::{PermissionRequest, Policy, PolicyDecision, SandboxMode};
    use crate::tools::fs_ops::WriteTool;
    use crate::tools::{Tool, ToolCtx, Toolset};
    use sebas_domain::vocabulary::SessionMode;
    use sebas_llm::fake::FakeLlmClient;
    use sebas_llm::{LlmEvent, LlmRequest, LlmTurn};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::sync::broadcast;

    // ─── 测试装配 ──────────────────────────────────────────────────────────

    fn agent_with(llm: FakeLlmClient, dir: &std::path::Path) -> Agent {
        agent_with_config(llm, dir, AgentConfig::default())
    }

    fn agent_with_config(
        llm: FakeLlmClient,
        dir: &std::path::Path,
        mut config: AgentConfig,
    ) -> Agent {
        config.working_dir = dir.to_path_buf();
        // 工具行为测试走「不过门」的 allow 档；策略门由 `agent_with_policy` 单测。
        let policy = crate::policy::PolicyEngine::new(Default::default());
        policy.set_mode(SessionMode::Allow);
        Agent::new(
            Arc::new(llm),
            Toolset::six(config.bash_timeout, config.sandbox).into_tools(),
            Arc::new(crate::hooks::NoHooks),
            Arc::new(policy),
            config,
        )
    }

    fn collect(rx: &mut broadcast::Receiver<AgentEvent>) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        events
    }

    fn kinds(events: &[AgentEvent]) -> Vec<String> {
        events
            .iter()
            .map(|e| {
                serde_json::to_value(e).unwrap()["type"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    fn tool_outcomes(events: &[AgentEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolPolicy { outcome, .. } => Some(outcome.clone()),
                _ => None,
            })
            .collect()
    }

    /// 长会话不被预算判据永久卡死：回合起点成轮退役最旧历史，后续回合照常
    /// 打模型（`max_messages` 小到几轮就超）。
    #[tokio::test]
    async fn long_sessions_trim_history_instead_of_wedging() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::stateful(Box::new(|_history: &[sebas_llm::Message]| {
            vec![sebas_llm::ContentBlock::Text { text: "ok".into() }]
        }));
        let mut config = AgentConfig::default();
        config.budget.max_messages = 4;
        let agent = agent_with_config(llm, dir.path(), config);
        for round in 0..6 {
            let summary = agent.prompt(format!("hello {round}")).await;
            assert_eq!(
                summary.outcome,
                TurnOutcome::Finished {
                    reason: FinishReason::EndTurn
                },
                "round {round} must still reach the model"
            );
            assert_eq!(summary.model_calls, 1, "round {round}");
        }
        let history = agent.history();
        assert!(
            history.len() <= 4,
            "history stays within budget: {}",
            history.len()
        );
        assert_eq!(
            history[0].role,
            crate::message::Role::User,
            "trimming keeps a user-led prefix"
        );
    }

    /// 预算收尾留下的未执行调用也回填 tool_result：assistant 消息里的每个
    /// tool_use 都有配对结果，否则下一轮请求会被上游整轮拒绝。
    #[tokio::test]
    async fn unexecuted_tool_calls_still_get_paired_results() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![FakeLlmClient::call_tools(vec![
            (
                "t1",
                "write",
                serde_json::json!({"path": "a.txt", "content": "x"}),
            ),
            ("t2", "read", serde_json::json!({"path": "a.txt"})),
        ])]);
        let mut config = AgentConfig::default();
        config.budget.max_tool_calls = 1;
        let agent = agent_with_config(llm, dir.path(), config);
        let summary = agent.prompt("go").await;
        assert_eq!(summary.tool_calls, 1);
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::Budget { which: "tool_calls" }
            }
        );

        let history = agent.history();
        let uses: Vec<String> = history
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolUse { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        let results: Vec<String> = history
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(uses, vec!["t1".to_string(), "t2".to_string()]);
        for id in &uses {
            assert!(
                results.contains(id),
                "orphan tool_use {id}: results={results:?}"
            );
        }
    }

    // ─── 回合循环与事件序（4.1）─────────────────────────────────────────────

    #[tokio::test]
    async fn multi_step_five_tools_finish_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "write",
                serde_json::json!({"path": "a.txt", "content": "hello world"}),
            )]),
            FakeLlmClient::call_tools(vec![("t2", "read", serde_json::json!({"path": "a.txt"}))]),
            FakeLlmClient::call_tools(vec![(
                "t3",
                "edit",
                serde_json::json!({"path": "a.txt", "old_string": "world", "new_string": "there"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t4",
                "grep",
                serde_json::json!({"pattern": "there"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t5",
                "glob",
                serde_json::json!({"pattern": "*.txt"}),
            )]),
            FakeLlmClient::say("all done"),
        ]);
        let agent = agent_with(llm, dir.path());
        let mut rx = agent.subscribe();
        let summary = agent.prompt("do the thing").await;

        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::EndTurn
            }
        );
        assert_eq!(summary.model_calls, 6);
        assert_eq!(summary.tool_calls, 5);
        let content = std::fs::read_to_string(dir.path().join("a.txt")).unwrap();
        assert_eq!(content, "hello there");

        let events = collect(&mut rx);
        let starts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolStart { tool_name, .. } => Some(tool_name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(starts, vec!["write", "read", "edit", "grep", "glob"]);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::ToolEnd { .. }))
                .count(),
            5
        );
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::TextDelta { delta } if delta == "all done"
        )));
        // 终态 + summary 由内核自己发。
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Finished)));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::SessionSummary { .. }))
        );
    }

    #[tokio::test]
    async fn every_turn_request_carries_memory_injection() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "AGENTS-MARKER-CONTENT").unwrap();
        let systems = Arc::new(Mutex::new(Vec::new()));
        let client = RecordingClient {
            systems: systems.clone(),
            turns: Mutex::new(VecDeque::from(vec![
                FakeLlmClient::say("first"),
                FakeLlmClient::say("second"),
            ])),
        };
        let agent = Agent::new(
            Arc::new(client),
            Toolset::six(Duration::from_secs(10), SandboxMode::Auto).into_tools(),
            Arc::new(crate::hooks::NoHooks),
            Arc::new(crate::policy::PolicyEngine::new(Default::default())),
            AgentConfig {
                working_dir: dir.path().to_path_buf(),
                ..Default::default()
            },
        );
        agent.prompt("one").await;
        agent.prompt("two").await;
        let systems = systems.lock().unwrap();
        assert_eq!(systems.len(), 2);
        assert!(systems.iter().all(|s| s.contains("AGENTS-MARKER-CONTENT")));
    }

    #[tokio::test]
    async fn tool_declaration_cap_truncates_request_at_128() {
        let dir = tempfile::tempdir().unwrap();
        let counts = Arc::new(Mutex::new(Vec::new()));
        let client = RecordingToolsClient {
            tool_counts: counts.clone(),
            turns: Mutex::new(VecDeque::from(vec![FakeLlmClient::say("done")])),
        };
        let many_tools: Vec<Arc<dyn Tool>> = (0..130)
            .map(|_| Arc::new(DummyTool) as Arc<dyn Tool>)
            .collect();
        let agent = Agent::new(
            Arc::new(client),
            many_tools,
            Arc::new(crate::hooks::NoHooks),
            Arc::new(crate::policy::PolicyEngine::new(Default::default())),
            AgentConfig {
                working_dir: dir.path().to_path_buf(),
                ..Default::default()
            },
        );
        agent.prompt("go").await;
        assert_eq!(
            *counts.lock().unwrap(),
            vec![crate::context::MAX_TOOL_DECLARATIONS]
        );
    }

    // ─── 三重预算（4.4）────────────────────────────────────────────────────

    #[tokio::test]
    async fn model_call_budget_ends_as_finished_not_error() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "echo one"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t2",
                "bash",
                serde_json::json!({"command": "echo two"}),
            )]),
        ]);
        let mut rx = {
            let agent = agent_with_config(
                llm,
                dir.path(),
                AgentConfig {
                    budget: BudgetConfig {
                        max_model_calls: 2,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
            let rx = agent.subscribe();
            let summary = agent.prompt("go").await;
            assert_eq!(
                summary.outcome,
                TurnOutcome::Finished {
                    reason: FinishReason::Budget {
                        which: "model_calls"
                    }
                }
            );
            rx
        };
        let events = collect(&mut rx);
        assert!(!events.iter().any(|e| matches!(e, AgentEvent::Error { .. })));
    }

    #[tokio::test]
    async fn tool_call_budget_ends_as_finished_not_error() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "echo one"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t2",
                "bash",
                serde_json::json!({"command": "echo two"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t3",
                "bash",
                serde_json::json!({"command": "echo three"}),
            )]),
        ]);
        let agent = agent_with_config(
            llm,
            dir.path(),
            AgentConfig {
                budget: BudgetConfig {
                    max_tool_calls: 2,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let mut rx = agent.subscribe();
        let summary = agent.prompt("go").await;
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::Budget {
                    which: "tool_calls"
                }
            }
        );
        let events = collect(&mut rx);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::ToolEnd { .. }))
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn deadline_budget_ends_as_finished_not_error() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![FakeLlmClient::call_tools(vec![(
            "t1",
            "bash",
            serde_json::json!({"command": "sleep 1"}),
        )])]);
        let agent = agent_with_config(
            llm,
            dir.path(),
            AgentConfig {
                budget: BudgetConfig {
                    turn_timeout: Duration::from_millis(150),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let summary = agent.prompt("go").await;
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::Budget {
                    which: "turn_deadline"
                }
            }
        );
    }

    #[tokio::test]
    async fn message_budget_ends_turn_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "echo one"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t2",
                "bash",
                serde_json::json!({"command": "echo two"}),
            )]),
            FakeLlmClient::say("never reached"),
        ]);
        let agent = agent_with_config(
            llm,
            dir.path(),
            AgentConfig {
                budget: BudgetConfig {
                    max_messages: 3,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let summary = agent.prompt("go").await;
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::Budget { which: "messages" }
            }
        );
    }

    #[tokio::test]
    async fn token_budget_ends_turn_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "yes word | head -c 2000"}),
            )]),
            FakeLlmClient::say("never reached"),
        ]);
        let agent = agent_with_config(
            llm,
            dir.path(),
            AgentConfig {
                budget: BudgetConfig {
                    est_token_budget: 100,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let summary = agent.prompt("go").await;
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::Budget { which: "tokens" }
            }
        );
    }

    // ─── 取消安全（4.4）────────────────────────────────────────────────────

    #[tokio::test]
    async fn cancel_mid_bash_preserves_history_and_session_reusable() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![FakeLlmClient::call_tools(vec![(
            "t1",
            "bash",
            serde_json::json!({"command": "echo begun; sleep 30"}),
        )])]);
        let agent = agent_with_config(
            llm,
            dir.path(),
            AgentConfig {
                bash_timeout: Duration::from_secs(60),
                ..Default::default()
            },
        );
        let mut rx = agent.subscribe();
        let task = {
            let agent = agent.clone();
            tokio::spawn(async move { agent.prompt("go").await })
        };
        // 等 bash 启动（ToolStart 事件）再取消。
        loop {
            match rx.recv().await {
                Ok(AgentEvent::ToolStart { .. }) => {
                    agent.abort();
                    break;
                }
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(e) => panic!("event stream closed: {e}"),
            }
        }
        let summary = task.await.unwrap();
        assert_eq!(summary.outcome, TurnOutcome::Cancelled);
        // 历史保留：user + assistant(tool_use) + tool_result(取消)。
        let history = agent.history();
        assert_eq!(history.len(), 3);
        assert!(matches!(
            &history[2].content[0],
            ContentBlock::ToolResult { is_error: true, .. }
        ));

        // 同一 agent 再跑一轮 → 正常完成。
        let llm2 = FakeLlmClient::scripted(vec![FakeLlmClient::say("fresh turn")]);
        let agent2 = Agent::new(
            Arc::new(llm2),
            Toolset::six(Duration::from_secs(10), SandboxMode::Auto).into_tools(),
            Arc::new(crate::hooks::NoHooks),
            Arc::new(crate::policy::PolicyEngine::new(Default::default())),
            AgentConfig {
                working_dir: dir.path().to_path_buf(),
                ..Default::default()
            },
        );
        let summary2 = agent2.prompt("again").await;
        assert_eq!(
            summary2.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::EndTurn
            }
        );
    }

    #[tokio::test]
    async fn wait_idle_returns_after_turn_and_reset_clears_history() {
        let dir = tempfile::tempdir().unwrap();
        let llm =
            FakeLlmClient::scripted(vec![FakeLlmClient::say("one"), FakeLlmClient::say("two")]);
        let agent = agent_with(llm, dir.path());
        agent.prompt("a").await;
        agent.wait_idle().await;
        assert_eq!(agent.history().len(), 2);
        agent.reset().await;
        assert!(agent.history().is_empty());
        let summary = agent.prompt("b").await;
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::EndTurn
            }
        );
    }

    // ─── 历史种子化（own-sebas-agent 5e）───────────────────────────────────

    /// 相邻同角色文本合并、assistant 起头被丢弃：种子化历史里不出现相邻
    /// 同角色消息，并且以 user 起头、保持交替序。
    #[tokio::test]
    async fn seed_history_merges_adjacent_text_and_drops_leading_assistant() {
        let dir = tempfile::tempdir().unwrap();
        let agent = agent_with(
            FakeLlmClient::scripted(vec![FakeLlmClient::say("unused")]),
            dir.path(),
        );
        let seeded = agent.seed_history(vec![
            Message {
                role: crate::message::Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "orphan".into(),
                }],
            },
            Message::user_text("first"),
            Message {
                role: crate::message::Role::User,
                content: vec![ContentBlock::Text {
                    text: "second".into(),
                }],
            },
            Message {
                role: crate::message::Role::Assistant,
                content: vec![
                    ContentBlock::Text { text: "a1".into() },
                    ContentBlock::Text { text: "a2".into() },
                ],
            },
        ]);
        assert_eq!(seeded, 2);
        let history = agent.history();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, crate::message::Role::User);
        assert_eq!(
            history[0].content,
            vec![ContentBlock::Text {
                text: "first\nsecond".into()
            }]
        );
        assert_eq!(history[1].role, crate::message::Role::Assistant);
        assert_eq!(
            history[1].content,
            vec![ContentBlock::Text {
                text: "a1\na2".into()
            }]
        );
    }

    /// 预算守卫：种子化历史不超过 `max_messages`（预留本轮一条）且按最旧
    /// 一对截断；token 预算同样自最旧起截断。
    #[tokio::test]
    async fn seed_history_respects_message_and_token_budgets() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = AgentConfig {
            budget: BudgetConfig {
                max_messages: 5,
                ..BudgetConfig::default()
            },
            ..AgentConfig::default()
        };
        let agent = agent_with_config(
            FakeLlmClient::scripted(vec![FakeLlmClient::say("unused")]),
            dir.path(),
            config.clone(),
        );
        let mut messages = Vec::new();
        for i in 0..8 {
            messages.push(Message::user_text(format!("u{i}")));
            messages.push(Message {
                role: crate::message::Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: format!("a{i}"),
                }],
            });
        }
        let seeded = agent.seed_history(messages);
        // max_messages = 5 → 预留一条 = 至多 4 条（成对截断）。
        assert_eq!(seeded, 4, "oldest pairs are dropped first");
        let history = agent.history();
        assert_eq!(history.len(), 4);
        // 保留最近两对（u6/a6, u7/a7）。
        let first_text = match &history[0].content[0] {
            ContentBlock::Text { text } => text.clone(),
            other => panic!("expected text block, got {other:?}"),
        };
        assert_eq!(first_text, "u6");

        // token 预算：极小的预算把全部内容裁掉（连一对都装不下）。
        config.budget.est_token_budget = 1;
        let agent = agent_with_config(
            FakeLlmClient::scripted(vec![FakeLlmClient::say("unused")]),
            dir.path(),
            config,
        );
        let seeded = agent.seed_history(vec![
            Message::user_text("x".repeat(400)),
            Message {
                role: crate::message::Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "y".repeat(400),
                }],
            },
        ]);
        assert_eq!(seeded, 0);
        assert!(agent.history().is_empty());
    }

    // ─── 策略门与四档模式映射（4.2）────────────────────────────────────────

    struct SlowRead {
        concurrent: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for SlowRead {
        fn name(&self) -> &'static str {
            "read"
        }
        fn description(&self) -> String {
            "slow read stub for concurrency testing".into()
        }
        fn parameters(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {}})
        }
        async fn execute(&self, _input: serde_json::Value, _ctx: &ToolCtx) -> ToolOutput {
            let now = self.concurrent.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(120)).await;
            self.concurrent.fetch_sub(1, Ordering::SeqCst);
            ToolOutput::ok("slow-ok")
        }
    }

    /// 脚本化策略：判定/模式委托真引擎，审批按队列回放。
    struct ScriptedPolicy {
        engine: crate::policy::PolicyEngine,
        answers: Mutex<VecDeque<Option<PermissionDecision>>>,
    }

    impl ScriptedPolicy {
        fn new(
            engine: crate::policy::PolicyEngine,
            answers: Vec<Option<PermissionDecision>>,
        ) -> Self {
            Self {
                engine,
                answers: Mutex::new(answers.into()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Policy for ScriptedPolicy {
        fn evaluate(
            &self,
            tool: &str,
            input: &serde_json::Value,
            workdir: &std::path::Path,
        ) -> PolicyDecision {
            self.engine.evaluate(tool, input, workdir)
        }
        fn allow_session(&self, tool: &str, input: &serde_json::Value) {
            self.engine.allow_session(tool, input)
        }
        fn mode(&self) -> SessionMode {
            self.engine.mode()
        }
        fn set_mode(&self, mode: SessionMode) {
            self.engine.set_mode(mode)
        }
        fn approval_timeout(&self) -> Duration {
            self.engine.approval_timeout()
        }
        async fn approve(&self, _request: &PermissionRequest) -> Option<PermissionDecision> {
            self.answers.lock().unwrap().pop_front().flatten()
        }
    }

    fn agent_with_policy(
        llm: FakeLlmClient,
        dir: &std::path::Path,
        policy: Arc<dyn Policy>,
        mode: SessionMode,
    ) -> Agent {
        policy.set_mode(mode);
        Agent::new(
            Arc::new(llm),
            Toolset::six(Duration::from_secs(10), SandboxMode::Firewall).into_tools(),
            Arc::new(crate::hooks::NoHooks),
            policy,
            AgentConfig {
                working_dir: dir.to_path_buf(),
                ..Default::default()
            },
        )
    }

    #[tokio::test]
    async fn allow_once_runs_once_then_asks_again() {
        let dir = tempfile::tempdir().unwrap();
        let policy = Arc::new(ScriptedPolicy::new(
            crate::policy::PolicyEngine::new(Default::default()),
            vec![
                Some(PermissionDecision::AllowOnce),
                Some(PermissionDecision::Deny),
            ],
        ));
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "rm -rf build"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t2",
                "bash",
                serde_json::json!({"command": "rm -rf build"}),
            )]),
            FakeLlmClient::say("done"),
        ]);
        let agent = agent_with_policy(llm, dir.path(), policy, SessionMode::Ask);
        let mut rx = agent.subscribe();
        let summary = agent.prompt("go").await;
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::EndTurn
            }
        );
        let events = collect(&mut rx);
        assert_eq!(
            kinds(&events),
            vec![
                "tool_start",
                "permission_request",
                "tool_policy",
                "tool_end",
                "tool_finish",
                "tool_start",
                "permission_request",
                "tool_policy",
                "tool_end",
                "tool_finish",
                "text_delta",
                "finished",
                "session_summary",
            ]
        );
        assert_eq!(tool_outcomes(&events), vec!["allowed_once", "denied"]);
        // 第二次被拒的结果是结构化数据回填（is_error），循环继续到 done。
        let history = agent.history();
        assert!(matches!(
            &history[history.len() - 2].content[0],
            ContentBlock::ToolResult { is_error: true, .. }
        ));
    }

    #[tokio::test]
    async fn allow_session_absorbs_exact_signature() {
        let dir = tempfile::tempdir().unwrap();
        let policy = Arc::new(ScriptedPolicy::new(
            crate::policy::PolicyEngine::new(Default::default()),
            vec![Some(PermissionDecision::AllowSession)],
        ));
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "rm -rf build"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t2",
                "bash",
                serde_json::json!({"command": "rm -rf build"}),
            )]),
            FakeLlmClient::say("done"),
        ]);
        let agent = agent_with_policy(llm, dir.path(), policy, SessionMode::Ask);
        let mut rx = agent.subscribe();
        agent.prompt("go").await;
        let events = collect(&mut rx);
        // 首次 ask → allowed_session；第二次同签名静默（无 permission_request / tool_policy）。
        assert_eq!(
            kinds(&events),
            vec![
                "tool_start",
                "permission_request",
                "tool_policy",
                "tool_end",
                "tool_finish",
                "tool_start",
                "tool_end",
                "tool_finish",
                "text_delta",
                "finished",
                "session_summary",
            ]
        );
    }

    #[tokio::test]
    async fn ask_without_approver_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        // 无审批回答者：approve 默认 None。
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "rm -rf build"}),
            )]),
            FakeLlmClient::say("noted"),
        ]);
        let agent = agent_with_policy(
            llm,
            dir.path(),
            Arc::new(crate::policy::PolicyEngine::new(Default::default())),
            SessionMode::Ask,
        );
        let mut rx = agent.subscribe();
        let summary = agent.prompt("go").await;
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::EndTurn
            }
        );
        let events = collect(&mut rx);
        assert_eq!(
            kinds(&events),
            vec![
                "tool_start",
                "permission_request",
                "tool_policy",
                "tool_end",
                "tool_finish",
                "text_delta",
                "finished",
                "session_summary",
            ]
        );
        assert!(matches!(
            &events[2],
            AgentEvent::ToolPolicy { outcome, .. } if outcome == "unavailable"
        ));
        let history = agent.history();
        assert!(matches!(
            &history[2].content[0],
            ContentBlock::ToolResult { is_error: true, content, .. } if content.contains("fail closed")
        ));
    }

    #[tokio::test]
    async fn static_deny_escalates_once_with_approval() {
        let dir = tempfile::tempdir().unwrap();
        let policy = Arc::new(ScriptedPolicy::new(
            crate::policy::PolicyEngine::new(crate::policy::PolicyConfig {
                deny: vec![crate::policy::ToolRule::tool("bash")],
                ..Default::default()
            }),
            vec![Some(PermissionDecision::AllowOnce)],
        ));
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "echo escalated-run"}),
            )]),
            FakeLlmClient::say("done"),
        ]);
        let agent = agent_with_policy(llm, dir.path(), policy, SessionMode::Ask);
        let mut rx = agent.subscribe();
        agent.prompt("go").await;
        let events = collect(&mut rx);
        assert_eq!(tool_outcomes(&events), vec!["escalated"]);
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolEnd { result, .. } if result.contains("escalated-run")
        )));
    }

    /// D11：`ask` 每个门控调用都发审批请求。
    #[tokio::test]
    async fn ask_mode_asks_for_destructive_write() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old.txt"), "x").unwrap();
        let policy = Arc::new(ScriptedPolicy::new(
            crate::policy::PolicyEngine::new(Default::default()),
            vec![Some(PermissionDecision::AllowOnce)],
        ));
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "write",
                serde_json::json!({"path": "old.txt", "content": "y"}),
            )]),
            FakeLlmClient::say("done"),
        ]);
        let agent = agent_with_policy(llm, dir.path(), policy, SessionMode::Ask);
        let mut rx = agent.subscribe();
        agent.prompt("go").await;
        let events = collect(&mut rx);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::PermissionRequest { .. }))
                .count(),
            1
        );
        assert_eq!(tool_outcomes(&events), vec!["allowed_once"]);
    }

    /// D11：`edit` 自动放行 write / edit，其余门控类别（bash）仍问。
    #[tokio::test]
    async fn edit_mode_allows_file_writes_but_still_asks_for_bash() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old.txt"), "x").unwrap();
        let policy = Arc::new(ScriptedPolicy::new(
            crate::policy::PolicyEngine::new(Default::default()),
            vec![Some(PermissionDecision::AllowOnce)],
        ));
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "write",
                serde_json::json!({"path": "old.txt", "content": "y"}),
            )]),
            FakeLlmClient::call_tools(vec![(
                "t2",
                "bash",
                serde_json::json!({"command": "rm -rf build"}),
            )]),
            FakeLlmClient::say("done"),
        ]);
        let agent = agent_with_policy(llm, dir.path(), policy, SessionMode::Edit);
        let mut rx = agent.subscribe();
        agent.prompt("go").await;
        let events = collect(&mut rx);
        // write 静默（无 permission_request），bash 仍问一次。
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::PermissionRequest { .. }))
                .count(),
            1
        );
        assert_eq!(tool_outcomes(&events), vec!["allowed_once"]);
    }

    /// D11：`allow` / `auto` 不发审批请求（零审批）。
    #[tokio::test]
    async fn allow_and_auto_modes_emit_zero_approval_requests() {
        for mode in [SessionMode::Allow, SessionMode::Auto] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("old.txt"), "x").unwrap();
            let llm = FakeLlmClient::scripted(vec![
                FakeLlmClient::call_tools(vec![(
                    "t1",
                    "write",
                    serde_json::json!({"path": "old.txt", "content": "y"}),
                )]),
                FakeLlmClient::call_tools(vec![(
                    "t2",
                    "bash",
                    serde_json::json!({"command": "rm -rf build"}),
                )]),
                FakeLlmClient::say("done"),
            ]);
            let agent = agent_with_policy(
                llm,
                dir.path(),
                Arc::new(crate::policy::PolicyEngine::new(Default::default())),
                mode.clone(),
            );
            let mut rx = agent.subscribe();
            agent.prompt("go").await;
            let events = collect(&mut rx);
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, AgentEvent::PermissionRequest { .. })),
                "{mode:?} must not ask: {:?}",
                kinds(&events)
            );
            assert!(tool_outcomes(&events).is_empty());
        }
    }

    // ─── 上下文管理（4.5）与并发工具执行（4.4）────────────────────────────

    #[tokio::test]
    async fn large_tool_result_is_rewritten_in_history_only() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "yes word | head -c 20000"}),
            )]),
            FakeLlmClient::say("done"),
        ]);
        let agent = agent_with_config(
            llm,
            dir.path(),
            AgentConfig {
                bash_timeout: Duration::from_secs(10),
                ..Default::default()
            },
        );
        let mut rx = agent.subscribe();
        agent.prompt("go").await;
        let history = agent.history();
        let stored = match &history[2].content[0] {
            ContentBlock::ToolResult { content, .. } => content,
            other => panic!("expected tool_result, got {other:?}"),
        };
        assert!(
            stored.contains("[truncated:"),
            "{}",
            &stored[..200.min(stored.len())]
        );
        assert!(stored.chars().count() < 8_300, "stored must be bounded");
        // 事件面：ToolEnd 保留改写前版本，无入库标记。
        let events = collect(&mut rx);
        let end_full = events
            .iter()
            .find_map(|e| match e {
                AgentEvent::ToolEnd { result, .. } => Some(result.clone()),
                _ => None,
            })
            .unwrap();
        assert!(
            end_full.chars().count() > 15_000,
            "ToolEnd keeps pre-rewrite text"
        );
        assert!(!end_full.contains("[truncated:"));
    }

    #[tokio::test]
    async fn consecutive_readonly_calls_run_concurrently_in_response_order() {
        let dir = tempfile::tempdir().unwrap();
        let concurrent = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SlowRead {
            concurrent: concurrent.clone(),
            peak: peak.clone(),
        })];
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![
                ("t1", "read", serde_json::json!({})),
                ("t2", "read", serde_json::json!({})),
                ("t3", "read", serde_json::json!({})),
            ]),
            FakeLlmClient::say("done"),
        ]);
        let agent = Agent::new(
            Arc::new(llm),
            tools,
            Arc::new(crate::hooks::NoHooks),
            Arc::new(crate::policy::PolicyEngine::new(Default::default())),
            AgentConfig {
                working_dir: dir.path().to_path_buf(),
                ..Default::default()
            },
        );
        let mut rx = agent.subscribe();
        let started = Instant::now();
        agent.prompt("go").await;
        let elapsed = started.elapsed();
        assert!(peak.load(Ordering::SeqCst) >= 2, "reads must overlap");
        assert!(
            elapsed < Duration::from_millis(300),
            "3x120ms serial would be 360ms; concurrent must be faster: {elapsed:?}"
        );
        let events = collect(&mut rx);
        let order: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolStart { .. } => Some("start"),
                AgentEvent::ToolEnd { .. } => Some("end"),
                _ => None,
            })
            .collect();
        assert_eq!(order, vec!["start", "start", "start", "end", "end", "end"]);
        let history = agent.history();
        let ids: Vec<&String> = history
            .iter()
            .filter_map(|m| match &m.content[0] {
                ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id),
                _ => None,
            })
            .collect();
        assert_eq!(ids, vec!["t1", "t2", "t3"]);
    }

    #[tokio::test]
    async fn write_serializes_against_neighboring_readonly_run() {
        let dir = tempfile::tempdir().unwrap();
        let tools: Vec<Arc<dyn Tool>> = vec![
            Arc::new(SlowRead {
                concurrent: Arc::new(AtomicUsize::new(0)),
                peak: Arc::new(AtomicUsize::new(0)),
            }),
            Arc::new(WriteTool),
        ];
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![
                ("t1", "read", serde_json::json!({})),
                (
                    "t2",
                    "write",
                    serde_json::json!({"path": "w.txt", "content": "x"}),
                ),
                ("t3", "read", serde_json::json!({})),
            ]),
            FakeLlmClient::say("done"),
        ]);
        let agent = Agent::new(
            Arc::new(llm),
            tools,
            Arc::new(crate::hooks::NoHooks),
            Arc::new(crate::policy::PolicyEngine::new(Default::default())),
            AgentConfig {
                working_dir: dir.path().to_path_buf(),
                ..Default::default()
            },
        );
        let mut rx = agent.subscribe();
        agent.prompt("go").await;
        let events = collect(&mut rx);
        let order: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolStart { tool_name, .. } => Some(match tool_name.as_str() {
                    "read" => "r",
                    _ => "w",
                }),
                AgentEvent::ToolEnd { tool_name, .. } => Some(match tool_name.as_str() {
                    "read" => "R",
                    _ => "W",
                }),
                _ => None,
            })
            .collect();
        assert_eq!(order, vec!["r", "R", "w", "W", "r", "R"]);
        assert!(dir.path().join("w.txt").exists(), "write must have run");
    }

    #[tokio::test]
    async fn unknown_tool_is_error_data_not_crash() {
        let dir = tempfile::tempdir().unwrap();
        let llm = FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![("t1", "nonexistent", serde_json::json!({}))]),
            FakeLlmClient::say("ok, noted"),
        ]);
        let agent = agent_with(llm, dir.path());
        let summary = agent.prompt("go").await;
        assert_eq!(
            summary.outcome,
            TurnOutcome::Finished {
                reason: FinishReason::EndTurn
            }
        );
        let history = agent.history();
        assert!(matches!(
            &history[2].content[0],
            ContentBlock::ToolResult { content, is_error: true, .. }
                if content.contains("unknown tool")
        ));
    }

    // ─── 记录型客户端 ─────────────────────────────────────────────────────

    struct RecordingClient {
        systems: Arc<Mutex<Vec<String>>>,
        turns: Mutex<VecDeque<LlmTurn>>,
    }

    #[async_trait::async_trait]
    impl LlmClient for RecordingClient {
        async fn stream_turn(
            &self,
            req: &LlmRequest,
            _sink: &(dyn Fn(LlmEvent) + Send + Sync),
        ) -> Result<LlmTurn, sebas_llm::LlmError> {
            self.systems.lock().unwrap().push(req.system.clone());
            self.turns
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| sebas_llm::LlmError::terminal("recording script exhausted"))
        }
    }

    struct RecordingToolsClient {
        tool_counts: Arc<Mutex<Vec<usize>>>,
        turns: Mutex<VecDeque<LlmTurn>>,
    }

    #[async_trait::async_trait]
    impl LlmClient for RecordingToolsClient {
        async fn stream_turn(
            &self,
            req: &LlmRequest,
            _sink: &(dyn Fn(LlmEvent) + Send + Sync),
        ) -> Result<LlmTurn, sebas_llm::LlmError> {
            self.tool_counts.lock().unwrap().push(req.tools.len());
            self.turns
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| sebas_llm::LlmError::terminal("script exhausted"))
        }
    }

    struct DummyTool;

    #[async_trait::async_trait]
    impl Tool for DummyTool {
        fn name(&self) -> &'static str {
            "dummy"
        }
        fn description(&self) -> String {
            "dummy tool for tool-cap testing".into()
        }
        fn parameters(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {}})
        }
        async fn execute(&self, _input: serde_json::Value, _ctx: &ToolCtx) -> ToolOutput {
            ToolOutput::ok("ok")
        }
    }
}
