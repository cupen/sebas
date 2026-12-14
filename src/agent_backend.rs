//! The native-agent session backend (openspec/changes/own-sebas-agent tasks
//! 5.1–5.3, design N5): the in-process kernel [`Agent`] behind the WebUI's
//! [`SessionBackend`] seam, plus the composite backend that lets one dashboard
//! host both execution backends (the Claude Code bridge and the built-in
//! kernel) selectable per spawn.
//!
//! Mapping conventions:
//! - native sessions live under `ChannelKey`s on the `feishu` channel (the
//!   reference is a bare `agent-{8-hex}` chat id, no `\0` thread part — the
//!   composite routes on that prefix);
//! - each kernel `AgentEvent` from the session pump updates the transcript
//!   (prompt / streamed text / tool traces, one `TurnEntry` per flush) and
//!   republishes a session `Updated` event;
//! - gated calls surface as [`PermissionNotice`]s on the review-card feed;
//!   operator decisions round-trip through the kernel's shared `ApproverHub`.


use crate::provider_slot::{ProviderSlot, ProviderSource};
use sebas_agent::tools::Toolset;
use sebas_agent::{
    Agent, AgentConfig, AgentEvent, BudgetConfig, NoHooks, PolicyConfig, PolicyEngine,
    SandboxMode, Tool,
};
use sebas_channels::ChannelKey;
use sebas_channels::card::AppUsage;
use sebas_dispatch::{
    PendingApproval, PendingSubmission, SessionEvent, SessionIdentity, SessionInfo,
    SessionTerminalHook, SessionTerminalTask, TurnEntry, TurnStreamEvent, count_chat_messages,
};
use sebas_domain::session::CardPhase;
use sebas_domain::vocabulary::SessionMode;
use sebas_llm::{LlmClient, LlmError, LlmEvent, LlmRequest, LlmTurn};
use sebas_models::checkpoint::SessionCheckpointRow;
use sebas_models::session_map::SessionMapRow;
use sebas_webui::session_backend::{
    CloseReport, PermissionDecision, PermissionNotice, Reachability, SessionBackend,
    SessionRejection,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{RwLock, broadcast};

/// One live native session: kernel agent + its rendered transcript.
struct NativeSession {
    /// 单会话内核（回合循环 / 工具 / 策略门 / 取消）。
    ///
    /// （own-sebas-agent 5e）`None` = **休眠**会话（启动恢复 / 归档恢复）：
    /// 转录与映射已在场，内核尚未装配——provider 注册表可能为空，或者操作者
    /// 还没发第一条消息。首条消息经 [`NativeAgentBackend::claim_kernel`] 懒
    /// 建内核后翻成 `Some`。
    agent: Option<Agent>,
    /// 会话级模型 id 单元：`set_session_model` 写入，内核对后续 turn 生效。
    /// 休眠会话也存在（模型选择在懒建内核之前就可生效）。
    model_cell: Arc<Mutex<String>>,
    /// 内核会话 id（`agent-{8-hex}`；`turn_log` 的键）。
    session_id: String,
    workdir: Option<String>,
    prompt: String,
    /// Rendered transcript entries (turn-content retrieval source).
    /// fix-webui-streaming-liveness 2.1（D2）：文本 delta 逐条落账——与 IM 桥
    /// （`native_dispatch_bridge`）和 ACP 引擎同粒度，不再攒到回合/工具边界
    /// 整块 flush。日志（本 vec）仍是唯一事实。
    transcript: Vec<TurnEntry>,
    /// rail-declutter-unread D1/D2：可见回复段数改为**派生**口径——
    /// `count_chat_messages`（相邻连续 markdown 条目合并为一段，ACP 面同
    /// 款），逐 delta 落账后不再按 flush 次数累计。
    /// （wire-webui-sebas-agent-e2e）会话级模型 override。`None` = 走内核默认；
    /// 设置后下一次 turn 起用，新值即时生效。
    current_model_override: Option<String>,
    /// 装配期的可用模型清单（来自 provider 注册表）。`info()` 透出。
    available_models: Vec<String>,
    /// 装配期的默认模型 id（provider 注册表），与内核 SessionConfig 共用。
    default_model: String,
    /// 会话级控制面模式（`ask`/`edit`/`allow`/`auto`）：`set_session_mode`
    /// 写入内核策略门，立即对后续门控生效（无需 respawn）。
    mode: SessionMode,
    /// （own-sebas-agent 5e）休眠真值：`true` = 内核尚未装配（启动恢复 /
    /// 归档恢复），`info()` 据此如实报告 `dormant`——会话可读、可继续，
    /// 但没有任何回合在跑。首条消息认领内核后翻 `false`。
    dormant: bool,
    /// （own-sebas-agent 5e）宿主侧在飞近似：prompt 提交置位、
    /// 终态事件（Finished / Error）复位。内核侧串行队列——排队中的下一条
    /// prompt 开轮时宿主没有事件可依，此标志可能在「排队连跑」窗口里落后
    /// 真实一拍；cancel 的 Idle 拒绝按它判定（内核对空闲 cancel 本就无效果，
    /// 会话无损，只是拒绝文案可能偏保守）。
    in_flight: bool,
    /// （extend-test-model-scenarios 3.4）本轮是否已落过**可见输出**条目
    /// （正文/thinking/工具/错误）。空闲态收到 prompt 开新一轮时复位；
    /// 回合收尾（`AE::SessionSummary`）时仍为假 = 零输出回合，按域层文案
    /// 追加一条 `notice` 合成提示，回合在时间线上不再不可见地消失。
    ///
    /// 与 ACP 面的差异：原生转录没有 `prompt` 条目（操作者提交不走内核
    /// 事件），因此判据不是「最后一条 prompt 之后」而是宿主侧的开轮标志。
    /// 排队连跑（busy 时再提交）沿用在飞近似的同一取舍：标志只在空闲开轮
    /// 时复位，排队轮次的零输出不单独补提示。
    turn_visible_output: bool,
    /// （fix-webui-qa-round8 2.2；2.2 review 补修）宿主**持有的**排队提交栈：
    /// busy 时的提交只入本队列、不直送内核（直送会让 remove/move 撤不掉已
    /// 进内核串行队列的提交）。队列由 pump 驱动推进：回合终态（Finished /
    /// Error，含取消）+ 该回合的 summary 落账（零输出判定完结）后，弹出
    /// 队头置 in_flight 并投递内核——与 ACP 面的队列推进语义对齐。空闲
    /// 提交立即开轮不入队（它在飞，不在栈上）；`close` / 终态拆除随会话
    /// 清空。remove/move 因此对队列内容有完整否决权。
    pending_queue: Vec<PendingSubmission>,
    /// （fix-webui-qa-round11 1.2，design D1）卡相位真值：回合开始 →
    /// `OnIt`、正常结束 → `Done`、失败 → `CrossMark`。与 ACP 卡态同一
    /// 词汇、同一元数据通道（`SessionInfo.phase`）——`SessionStatus::derive`
    /// 继续单点派生，native 会话不再因「输入恒空」永远落在 Queued。
    /// `None` = 尚无任何回合（占位创建 / 恢复），诚实呈 Queued。
    card_phase: Option<CardPhase>,
    /// （fix-webui-qa-round11 1.2）首条用户消息预览（行命名锚定值，与 ACP
    /// `first_prompt_preview` 同语义）：spawn 首条 prompt 或占位创建后的
    /// 第一条 `message()` 落定，后续消息绝不移动它。
    first_prompt_preview: Option<String>,
    /// （add-local-usage-statistics 3.1）会话累计 usage（快照芯片的数据源，
    /// 与 ACP 卡态 `usage` 同一呈现面）：逐回合 `SessionSummary` 累计（跨
    /// 回合求和、`None` 保 None）。`None` = 从未有 token 上报（门控语义：
    /// 不冒充全零，快照 `usage` 保持缺席）。
    session_usage: Option<sebas_domain::usage::TurnTokenUsage>,
    /// （own-sebas-agent 5e）操作者设置的会话 label（行命名第一顺位）；
    /// 随 session_map 行持久化，跨重启保持。
    label: Option<String>,
    /// （own-sebas-agent 5e）会话推进的 beads 任务 id（任务中心关联）；
    /// 随 session_map 行持久化。
    task_id: Option<String>,
    /// （sebas-9wyq）最近一次完成的回合结算状态（200/499/500）。会话终态
    /// 联动据此判定「最后一轮正常完成」——与 ACP 引擎的 `last_turn_status`
    /// 同口径；尚无完成回合 / 恢复出来的休眠会话为 `None`。
    last_turn_status: Option<u16>,
    /// （sebas-9wyq）最近一次会话活动时刻（秒）：任务终态联动的「最新会话」
    /// 裁决需要跨执行体比较，native 不能再让 `info()` 每次读都返回 `now()`。
    last_active_unix: i64,
}

/// （sebas-9wyq）内置会话关闭前的终态联动候选：只含 native 自己能裁决的
/// 事实；「同任务最新会话」要跨 ACP/native 比较，由 `DualSessionBackend`
/// 裁决后调用终态钩子。
pub struct NativeTerminalCandidate {
    pub task_id: String,
    pub project_dir: Option<String>,
    pub actor: Option<String>,
    pub last_active_unix: i64,
}

impl NativeSession {
    /// （sebas-9wyq）会话活动打点：任务终态联动按「最近活跃」判定最新会话。
    fn touch(&mut self) {
        self.last_active_unix = chrono::Utc::now().timestamp();
    }

    /// Append one content entry (position assigned monotonically from the
    /// transcript length) and return the landed entry for the live turn
    /// event. The clone keeps the transcript authoritative; the returned
    /// entry rides the broadcast.
    /// `title` / `tool_use_id` 仅工具条目携带（fold-tool-calls-into-process-
    /// tree 3.2）：一等 tool 条目 = `element_type = "tool"` + 结构化标题 +
    /// 上游 call id，其余条目两参恒 `None`。
    fn push_entry(
        &mut self,
        element_type: &str,
        content: String,
        title: Option<String>,
        tool_use_id: Option<String>,
    ) -> TurnEntry {
        let entry = TurnEntry {
            position: self.transcript.len() as u64,
            kind: sebas_domain::session::TurnKind::Content,
            element_type: sebas_domain::session::TurnElementType::from_wire(element_type),
            content,
            created_at_unix: chrono::Utc::now().timestamp().max(0) as u64,
            title,
            tool_use_id,
            failure_class: None,
        };
        self.touch();
        self.transcript.push(entry.clone());
        entry
    }

    /// （fix-webui-qa-round8 2.1）操作者提交的 prompt 条目（与 ACP `seed_card`
    /// 等价）：内核事件里没有「用户说了什么」——宿主在投递内核前把它落进
    /// 转录（`kind = "prompt"`），native 转录不再「只见回复不见提问」。
    fn push_prompt_entry(&mut self, content: String) -> TurnEntry {
        let entry = TurnEntry {
            position: self.transcript.len() as u64,
            kind: sebas_domain::session::TurnKind::Prompt,
            element_type: sebas_domain::session::TurnElementType::Markdown,
            content,
            created_at_unix: chrono::Utc::now().timestamp().max(0) as u64,
            title: None,
            tool_use_id: None,
            failure_class: None,
        };
        self.touch();
        self.transcript.push(entry.clone());
        entry
    }

    /// 单条转录条目的 turn 流广播（pump `land` 与宿主侧投递共用：日志是
    /// 唯一事实，广播只是增量补充——Lagged 由消费端按快照收敛）。
    fn broadcast_entry(
        turn_events: &broadcast::Sender<TurnStreamEvent>,
        key: &ChannelKey,
        entry: TurnEntry,
    ) {
        let _ = turn_events.send(TurnStreamEvent {
            channel: key.channel_str().to_string(),
            key: key.reference.clone(),
            entries: vec![entry],
        });
    }

    /// （fix-webui-qa-round8 2.2）影子队列视图：position 重算为投递序下标
    /// （与 ACP 面同语义——视图即投影，不持久内部序号）。
    fn pending_view(&self) -> Vec<PendingSubmission> {
        self.pending_queue
            .iter()
            .enumerate()
            .map(|(i, p)| PendingSubmission {
                id: p.id,
                text: p.text.clone(),
                position: i,
                disposition: p.disposition,
                priority: p.priority,
            })
            .collect()
    }

    /// 可见回复段数（派生口径，与 ACP 面一致）：连续 markdown 合并一段、
    /// error 逐条计、prompt/thinking/tool 不计。
    fn msg_count(&self) -> u64 {
        count_chat_messages(&self.transcript)
    }

    fn info(&self, key: &ChannelKey, parked_approvals: u32) -> SessionInfo {
        // Native keys are feishu-channel `agent-{8-hex}` references with no
        // thread part; feed the flattened SessionInfo directly off the key.
        SessionInfo {
            channel: key.channel_str().to_string(),
            key: key.reference.clone(),
            session_id: Some(self.session_id.clone()),
            // （own-sebas-agent 5e）休眠真值：恢复出来的会话在内核装配前
            // 如实报告 dormant（可读、可继续，但没有回合在跑），首条消息
            // 认领内核后翻回 active。`SessionStatus::derive` 让 dormant 压过
            // 陈旧的卡相位（不冒充 Working）。
            status: if self.dormant {
                sebas_domain::session::SessionPhase::Dormant
            } else {
                sebas_domain::session::SessionPhase::Active
            },
            // （fix-webui-qa-round11 1.2，design D1）卡相位随回合真值回填
            // （OnIt/Done/CrossMark）——`SessionStatus::derive` 的输入不再是
            // 恒空，native 会话与 ACP 同一派生单点推进 Working/Done/Failed；
            // None（占位创建、尚无回合）诚实落 Queued。
            phase: self.card_phase.clone(),
            user_prompt: Some(self.prompt.clone()),
            last_active_unix: chrono::Utc::now().timestamp(),
            project_dir: self.workdir.clone(),
            // wire-webui-sebas-agent-e2e: 原生内核可用模型来自装配期的环境
            // 变量清单；当前模型取会话级 override，缺省为内核默认。
            // （5e）恢复会话在 provider 注册表为空时没有默认模型：不投空串
            // （前端的模型选择面会把空串当有效选项），如实缺席。
            current_model: self
                .current_model_override
                .clone()
                .filter(|m| !m.is_empty())
                .or_else(|| Some(self.default_model.clone()).filter(|m| !m.is_empty())),
            available_models: Some(self.available_models.clone()),
            // 内置 `sebas` 执行体的身份（own-sebas-agent 5.2）：助手回合据此
            // 经 `/api/agents` 解析到 catalog 行，不再落 null。
            agent_kind: Some("sebas".into()),
            // 原生内核 usage（add-local-usage-statistics 3.1）：快照 `usage`
            // 从恒 None 改为如实携带——逐回合 summary 累计的中立计数折算成
            // 芯片形状（`AppUsage`）。从未上报的会话保持 None（门控语义）。
            usage: self.session_usage.as_ref().map(|u| AppUsage {
                model: u.model.clone(),
                total_input: u.input_tokens.unwrap_or(0),
                total_output: u.output_tokens.unwrap_or(0),
            }),
            // wire-webui-sebas-agent-e2e D4：内置会话在快照/事件中自带执行体标。
            backend: Some("sebas".into()),
            // （fix-webui-qa-round8 2.2）native 会话的待执行栈 = 宿主影子队列
            // （提交即记、终态帧对账推进）。pending-stack 据此在 native 会话
            // 上与 ACP 同样可渲染；空队列不上 wire 语义不变。
            pending: self.pending_view(),
            // 原生内核会话跑在主控本机，没有节点维度。
            remote: None,
            // （add-agent-mode-selection）native 内核持有自己的策略门：模式
            // 由 `set_session_mode` 写入，立即对后续门控生效。
            desired_mode: self.mode.clone(),
            effective_mode: Some(self.mode.clone()),
            // rail-declutter-unread D1：可见回复段数——派生口径（2.1 随逐
            // delta 落账切换），transcript 是唯一事实。
            msg_count: self.msg_count(),
            // （session-slash-commands 2.3）native 内核无命令发现——
            // AgentEvent 词汇不动，命令表恒空（composer 不渲染面板、
            // `/` 前缀按普通文本放行的诚实退化）。
            available_commands: Vec::new(),
            // fix-pending-queue-liveness 2.3 + fix-webui-qa-round11 1.2：回合
            // 占用事实 = 宿主在飞近似 ∨ 泊车审批在等（与 ACP 的 WORKING ∨
            // 泊车同表）。composer 的停止钮据此对 native in-flight 回合出现。
            turn_engaged: self.in_flight || parked_approvals > 0,
            spawn_failure_reason: None,
            parked_approvals,
            // （own-sebas-agent 5e）操作者命名与任务关联随会话持久化并透出。
            label: self.label.clone().filter(|l| !l.is_empty()),
            // （fix-webui-qa-round11 1.2）首条消息预览随行下发——行命名链的
            // 锚定数据源，native 会话首条消息后不再「未命名会话」。
            first_prompt_preview: self.first_prompt_preview.clone().filter(|p| !p.is_empty()),
            // （agent-task-center 1.2 + own-sebas-agent 5e）任务关联由创建
            // 请求带入、随会话持久化（此前 native 恒 None）。
            task_id: self.task_id.clone().filter(|t| !t.is_empty()),
        }
    }

    /// （own-sebas-agent 5e）会话 → `session_map` 行（一行即一个持久化映射）。
    /// 恒为可持久形态：native 会话没有 ACP 的 spawn 占位/spawn-failed 窗口，
    /// 休眠也带着确定的 `session_id`。`awaiting_first_prompt` 恒 false——
    /// 0-turn 占位恢复成 **dormant 空会话**（首条消息照常认领内核），不进
    /// spawning 相位，因此不触发启动期的 spawn 重投。
    fn session_row(&self, key: &ChannelKey) -> SessionMapRow {
        SessionMapRow {
            chat_id: key.channel_str().to_string(),
            thread_id: Some(key.reference.clone()),
            session_id: self.session_id.clone(),
            last_active_unix: chrono::Utc::now().timestamp(),
            project_dir: self.workdir.clone(),
            acp_session_id: None,
            current_model: self
                .current_model_override
                .clone()
                .filter(|m| !m.is_empty())
                .or_else(|| Some(self.default_model.clone()).filter(|m| !m.is_empty())),
            pending_kind: Some("sebas".into()),
            pending_model: None,
            pending_mode: None,
            desired_mode: self.mode.as_str().to_string(),
            label: self.label.clone().filter(|l| !l.is_empty()),
            prompt_preview: self.first_prompt_preview.clone().filter(|p| !p.is_empty()),
            awaiting_first_prompt: false,
            task_id: self.task_id.clone().filter(|t| !t.is_empty()),
        }
    }

    /// （own-sebas-agent 5e）会话 → checkpoint 行（转录 + 会话级 usage）。
    ///
    /// 与引擎侧同一「空壳不落行」口径：既无转录、又从未上报 token 的会话
    /// 没有可恢复内容，不制造空行。泊车审批**不持久化**：内核随进程消亡，
    /// 重启后内核里没有对应请求可答——恢复泊车只会制造永远答不掉的审查卡
    /// （诚实的形态是会话可继续、审批已随中断消失）。
    fn checkpoint_row(&self) -> Option<SessionCheckpointRow> {
        let (usage_in, usage_out, usage_reported) = match &self.session_usage {
            Some(u) => (
                u.input_tokens.unwrap_or(0),
                u.output_tokens.unwrap_or(0),
                u.reports_any_tokens(),
            ),
            None => (0, 0, false),
        };
        if self.transcript.is_empty() && !usage_reported {
            return None;
        }
        Some(SessionCheckpointRow {
            session_id: self.session_id.clone(),
            updated_at: chrono::Utc::now().timestamp(),
            transcript_json: serde_json::to_string(&self.transcript)
                .unwrap_or_else(|_| "[]".into()),
            parked_json: "[]".into(),
            usage_in: usage_in as i64,
            usage_out: usage_out as i64,
            usage_reported,
        })
    }

    /// （own-sebas-agent 5e / Phase 2）持久转录 → 内核历史种子：只重建**文本**
    /// 对话。
    ///
    /// - `prompt` 条目 → user 文本；
    /// - 助手 markdown 条目 → assistant 文本：native 转录**逐 delta 落账**
    ///   （2.1/D2），连续碎片原样拼回一句——逐条 trim 再换行拼接会把
    ///   `"Hello, wor"` / `"ld!"` 拼成断词，把片段间的空格吃掉；中间隔着
    ///   被跳过的条目（工具 / 思考 / 合成行）才算两段，用空行分段；
    /// - tool / notice / error / model-change / thinking 条目**整体跳过**：
    ///   工具条目只有渲染后的 markdown 与 call id，没有结构化参数——伪造
    ///   `tool_use` 会让上游拒绝整轮请求，伪造 `tool_result` 更是编造事实；
    /// - native 面的回合摘录、审批/策略/错误行以 markdown 形态落账（没有
    ///   独立 element type），按渲染前缀识别并跳过：这些不是操作者或助手
    ///   说过的话（识别到的合成行同时是分段边界；代价是恰好以这些前缀
    ///   开头的真实回答会丢掉首段）。
    ///
    /// 尾部未获回复的 user 提示从种子里去掉：调用方马上要追加本轮的新
    /// 用户消息，留着会让上游看到两条相邻 user 消息。
    fn seed_messages(&self) -> Vec<sebas_llm::Message> {
        use sebas_domain::session::{TurnElementType, TurnKind};
        const SYNTHETIC_MARKDOWN_PREFIXES: [&str; 4] = ["🗒 ", "⏳ ", "🛡 ", "⚠ "];
        let mut messages: Vec<sebas_llm::Message> = Vec::new();
        let mut block = String::new();
        let mut gap = false;
        for entry in &self.transcript {
            match (entry.kind.clone(), entry.element_type.clone()) {
                (TurnKind::Prompt, _) => {
                    flush_assistant_block(&mut messages, &mut block, &mut gap);
                    let content = entry.content.trim();
                    if !content.is_empty() {
                        messages.push(sebas_llm::Message::user_text(content));
                    }
                }
                (TurnKind::Content, TurnElementType::Markdown) => {
                    if SYNTHETIC_MARKDOWN_PREFIXES
                        .iter()
                        .any(|p| entry.content.trim().starts_with(p))
                    {
                        // 合成行不是助手说的话：整条丢弃并断开当前段。
                        gap = true;
                        continue;
                    }
                    if gap && !block.is_empty() {
                        block.push_str("\n\n");
                    }
                    gap = false;
                    // 原样拼接：片段首尾的空白是流的一部分。
                    block.push_str(&entry.content);
                }
                // thinking / tool / notice / error / model_change / 其它：
                // 不重建（见方法文档），但断开当前段。
                _ => gap = true,
            }
        }
        flush_assistant_block(&mut messages, &mut block, &mut gap);
        if messages
            .last()
            .is_some_and(|m| m.role == sebas_llm::Role::User)
        {
            messages.pop();
        }
        messages
    }
}

/// 封口一个助手正文段：trim 后空段丢弃，非空则作为一条 assistant 文本入列。
fn flush_assistant_block(
    messages: &mut Vec<sebas_llm::Message>,
    block: &mut String,
    gap: &mut bool,
) {
    let text = block.trim();
    if !text.is_empty() {
        messages.push(sebas_llm::Message {
            role: sebas_llm::Role::Assistant,
            content: vec![sebas_llm::ContentBlock::Text {
                text: text.to_string(),
            }],
        });
    }
    block.clear();
    *gap = false;
}

/// 会话键是否属于内置 `sebas` 执行体（feishu 通道 + `agent-*` reference）。
///
/// 复合后端按它路由，启动恢复按它把 `session_map` 行分成「原生自己回放」
/// 与「引擎回放」两半——两侧必须是同一个判据。
pub(crate) fn is_native_reference(channel: &str, reference: &str) -> bool {
    channel == "feishu" && reference.starts_with("agent-")
}

/// checkpoint 行的转录 JSON → 条目。空串按空表（与引擎侧同口径）；坏行
/// 告警后按丢失处理，绝不因单行损坏阻塞恢复。
fn decode_transcript(json: &str) -> Vec<TurnEntry> {
    if json.is_empty() {
        return Vec::new();
    }
    match serde_json::from_str(json) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!(error = %e, "native checkpoint 转录反序列化失败，按丢失处理");
            Vec::new()
        }
    }
}

/// （own-sebas-agent 5e）native 会话的 session_map 行落盘：经既有状态库端口
/// （`DbStateEngine::save_session_entry`）提交——绝不另开存储。引擎未装配
/// （测试夹具）时静默 no-op；写失败只告警（内存态不受影响，重启按上次已
/// 提交状态恢复）。
async fn persist_session_row(row: SessionMapRow) {
    let Some(engine) = sebas_dispatch::state_store::engine() else {
        return;
    };
    if let Err(e) = engine.save_session_entry(row).await {
        tracing::warn!(error = %e, "native session_map 落库失败（内存态不受影响）");
    }
}

/// （own-sebas-agent 5e）native 转录 checkpoint 落盘：直接经
/// `DbStateEngine::save_session_checkpoint` 写行——**不走**
/// `router.push_transcript_entry`，否则同一 native 会话会在引擎侧多出一份
/// 影子转录（快照/详情双列）。
async fn persist_checkpoint(row: Option<SessionCheckpointRow>) {
    let Some(row) = row else { return };
    let Some(engine) = sebas_dispatch::state_store::engine() else {
        return;
    };
    if let Err(e) = engine.save_session_checkpoint(row).await {
        tracing::warn!(error = %e, "native session checkpoint 落库失败（下个回合边界重试）");
    }
}

/// 会话被移除（close / 终态拆除）：持久映射行与 checkpoint 行一并删除——
/// 重启后不得复活。幂等（无行 = no-op）。
async fn drop_persisted(key: &ChannelKey, session_id: &str) {
    let Some(engine) = sebas_dispatch::state_store::engine() else {
        return;
    };
    if let Err(e) = engine
        .delete_session_entry(key.channel_str().to_string(), Some(key.reference.clone()))
        .await
    {
        tracing::warn!(error = %e, "native session_map 行删除失败");
    }
    if let Err(e) = engine.delete_session_checkpoint(session_id).await {
        tracing::warn!(error = %e, "native session checkpoint 删除失败");
    }
}

/// The in-process backend over the native agent kernel.
pub struct NativeAgentBackend {
    /// 共享内核装配面（LLM / 工具 / 审批枢纽 / 策略配置）。
    assembly: Arc<KernelAssembly>,
    /// Encoded key → session. Encoded keys are the URL-safe form the WebUI
    /// routes already use.
    sessions: Arc<RwLock<HashMap<String, NativeSession>>>,
    /// Lifecycle + review-card events for the WebUI relay.
    events: broadcast::Sender<SessionEvent>,
    /// 实时回合内容（fix-webui-streaming-liveness 2.1，D2）：native 面的
    /// turn 事件流——transcript 每落一条就广播一次，webui WS 以 `turn.append`
    /// 转播。Lagged 只丢增量（快照收敛），消费端不断链。
    turn_events: broadcast::Sender<TurnStreamEvent>,
    /// Gated-call feed (review cards).
    notices: broadcast::Sender<PermissionNotice>,
    /// 泊车审批读模型（native 侧）：encoded key → request_id → 审批行。pump
    /// 在 `PermissionRequest` 事件登记，回合终态（Finished/Error）、close 与
    /// 决策投递成功时清除；`pending_approvals` 据此枚举。webui 打开/刷新会话
    /// 经它重建审批面，不再依赖一次性 WS 推送（与 ACP 读模型同契约）——
    /// fake-provider 秒回的回合里推送会先于页面挂载到达，没有这层兜底，
    /// native 审批卡在竞态下永久丢失。
    pending_approvals: Arc<RwLock<HashMap<String, HashMap<String, PendingApproval>>>>,
    /// （fix-webui-qa-round8 2.2）影子队列条目的稳定 id 源（后端级单调，跨
    /// 会话唯一——remove/move 按 `(key, id)` 寻址）。
    next_pending_id: std::sync::atomic::AtomicU64,
    /// 内核会话 id 源（`agent-{8-hex}`；内核本身不带会话身份，由宿主发布）。
    next_session_id: std::sync::atomic::AtomicU64,
    /// （add-local-usage-statistics 3.2）native 直连回合的本地落账 sink：
    /// pump 在 `SessionSummary` 帧结算一行交它。`None` = 本装配经 router
    /// （`SEBAS_AGENT_ROUTER_URL` 已注入，router 已记）→ 不本地记（design
    /// D1 双算规避的写入侧分叉）。装配晚于构造（run.rs 顺序），走 `RwLock`
    /// 注入；sink 是廉价 Clone（通道发送端 + 查询句柄），按值存。
    local_usage: std::sync::RwLock<Option<crate::usage_local::LocalUsageSink>>,
}

/// 内核装配面：LLM 通道 / 工具面 / 审批枢纽 / 策略配置。每个会话从它派生
/// 一个有状态 [`Agent`]——多会话、转录落账、审批卡、排队重排留在宿主。
pub struct KernelAssembly {
    /// 当前可服务内核的 provider（**活槽**）：`/api/summary` 报告可达后
    /// 操作者注册 provider，spawn 在此重读——两者同源，无需重启。
    provider: std::sync::RwLock<ProviderSlot>,
    /// （own-sebas-agent 5e，bd sebas-h2ge）当前 provider 的注册表名：
    /// 内核回合的本地用量行必须带非空 `provider`。生产路径由
    /// [`Self::apply_provider`] 从解析结果写入；注入装配（测试/宿主自读
    /// 注册表）可经 [`Self::with_provider_name`] 点名——缺省 `None` =
    /// 装配方没声称任何 provider 身份（不伪造名字）。
    provider_name: std::sync::RwLock<Option<String>>,
    /// 槽位来源：注入装配的 [`Self::refresh`] 是无操作（不覆盖测试/宿主
    /// 注入的客户端）。
    provider_source: ProviderSource,
    tools: Vec<Arc<dyn Tool>>,
    /// 共享审批枢纽：`answer_permission` 的 request_id 直投这里。
    hub: Arc<sebas_agent::policy::ApproverHub>,
    policy_config: PolicyConfig,
    bash_timeout: Duration,
    sandbox: SandboxMode,
    /// 新会话的默认控制面模式（生产恒 `ask`；测试可注入 `allow` 免审批）。
    default_mode: SessionMode,
}

impl KernelAssembly {
    /// 从 provider 注册表装配内核（own-sebas-agent 5.4）：端点、凭据与模型面
    /// 全部来自 settings.db 的 providers——与 `/api/summary` 的可用性判定
    /// 同源，杜绝「报可达却建不出会话」。空注册表 → 槽位不可达（操作者
    /// 语言，只指向「设置 → 模型」），每个 spawn 诚实拒绝；配置 provider
    /// 后经 [`Self::refresh`] 无需重启即可用。
    pub async fn from_env(bash_timeout: Duration) -> Arc<Self> {
        let sandbox = agent_sandbox_mode();
        let assembly = Self::build(
            ProviderSlot::unavailable(),
            ProviderSource::Registry,
            Toolset::six(bash_timeout, sandbox).into_tools(),
            bash_timeout,
            sandbox,
            SessionMode::Ask,
        );
        let persisted = sebas_dispatch::state_store::load_async().await;
        assembly.apply_provider(crate::provider_resolution::resolve_from_registry(
            &persisted,
        ));
        assembly
    }

    /// 用注入的 LLM / 工具面装配（测试与宿主自读 provider 注册表）。
    pub fn new(
        llm: Arc<dyn LlmClient>,
        tools: Vec<Arc<dyn Tool>>,
        bash_timeout: Duration,
        sandbox: SandboxMode,
        default_model: impl Into<String>,
    ) -> Arc<Self> {
        Self::new_with_mode(
            llm,
            tools,
            bash_timeout,
            sandbox,
            default_model,
            SessionMode::Ask,
        )
    }

    /// 同 [`Self::new`]，但显式指定新会话的默认模式（测试注入 `allow`
    /// 以跳过审批门；生产恒走 [`Self::from_env`] 的 `ask`）。
    pub fn new_with_mode(
        llm: Arc<dyn LlmClient>,
        tools: Vec<Arc<dyn Tool>>,
        bash_timeout: Duration,
        sandbox: SandboxMode,
        default_model: impl Into<String>,
        default_mode: SessionMode,
    ) -> Arc<Self> {
        Self::build(
            ProviderSlot::injected(llm, default_model.into()),
            ProviderSource::Injected,
            tools,
            bash_timeout,
            sandbox,
            default_mode,
        )
    }

    /// 装配面构造单点：provider 槽初值 + 来源 + 工具面 / 策略面。
    fn build(
        provider: ProviderSlot,
        provider_source: ProviderSource,
        tools: Vec<Arc<dyn Tool>>,
        bash_timeout: Duration,
        sandbox: SandboxMode,
        default_mode: SessionMode,
    ) -> Arc<Self> {
        Arc::new(Self {
            provider: std::sync::RwLock::new(provider),
            provider_name: std::sync::RwLock::new(None),
            provider_source,
            tools,
            hub: sebas_agent::policy::ApproverHub::new(),
            policy_config: PolicyConfig::default(),
            bash_timeout,
            sandbox,
            default_mode,
        })
    }

    /// （own-sebas-agent 5e）注入装配的 provider 身份（本地用量账本的
    /// `provider` 列）：生产路径由 [`Self::apply_provider`] 从注册表解析结果
    /// 写入；注入装配（测试/宿主）可显式点名。幂等覆盖。
    pub fn with_provider_name(self: Arc<Self>, name: impl Into<String>) -> Arc<Self> {
        *self
            .provider_name
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(name.into());
        self
    }

    /// 当前 provider 的注册表名（`None` = 装配方未声称身份）。
    pub(crate) fn active_provider_name(&self) -> Option<String> {
        self.provider_name
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 整体替换 provider 槽（纯写）：`None` → 死槽 + 操作者语言 cause；
    /// `Some` → 该 provider 的客户端与模型面。读侧同步拷贝，绝不跨 `.await`
    /// 持锁。
    pub(crate) fn apply_provider(
        &self,
        resolved: Option<crate::provider_resolution::ResolvedProvider>,
    ) {
        // （5e）provider 身份与槽位同一次写入：用量账本的 provider 列读它。
        *self
            .provider_name
            .write()
            .unwrap_or_else(|e| e.into_inner()) = resolved.as_ref().map(|p| p.name.clone());
        *self.provider.write().unwrap_or_else(|e| e.into_inner()) =
            ProviderSlot::resolved(resolved);
    }

    /// 重读 provider 注册表并写槽（own-sebas-agent 5.4）：操作者在进程启动
    /// 后注册 provider 时，下一次 spawn / 可达性判定即生效，无需重启。注入
    /// 装配是**无操作**——测试与宿主注入的客户端不被空注册表覆盖。
    pub async fn refresh(&self) {
        if self.provider_source == ProviderSource::Injected {
            return;
        }
        let persisted = sebas_dispatch::state_store::load_async().await;
        self.apply_provider(crate::provider_resolution::resolve_from_registry(
            &persisted,
        ));
    }

    /// 当前不可达原因（`None` = 可服务新会话）。
    pub(crate) fn unavailable_cause(&self) -> Option<String> {
        self.provider
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .cause()
    }

    /// 当前模型面（provider 注册表的模型面）。
    pub(crate) fn available_models(&self) -> Vec<String> {
        self.provider
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .available_models()
    }

    /// 当前默认模型 id（会话未显式选择时对所有 turn 生效）。
    pub(crate) fn default_model(&self) -> String {
        self.provider
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .default_model()
    }

    /// 审批投递面：feishu 桥与 webui 后端共享同一个枢纽（request_id 直投）。
    pub(crate) fn hub(&self) -> &Arc<sebas_agent::policy::ApproverHub> {
        &self.hub
    }

    /// 派生一个会话的内核 agent 与它的模型单元。模型单元让
    /// `set_session_model` 对后续 turn 立即生效（`AgentConfig.model` 不可变，
    /// 由 [`SessionLlm`] 在请求边界改写）。
    pub(crate) fn session_agent(&self, workdir: PathBuf) -> (Agent, Arc<Mutex<String>>) {
        let model_cell = Arc::new(Mutex::new(self.default_model()));
        let agent = self.session_agent_with_cell(workdir, model_cell.clone());
        (agent, model_cell)
    }

    /// 同 [`Self::session_agent`]，但复用调用方已有的模型单元（own-sebas-agent
    /// 5e：恢复会话懒建内核时，`set_session_model` 在休眠期写入的 override
    /// 必须对内核生效——两个单元会漂移，所以只认会话自己那一个）。
    ///
    /// 契约：单元的初值由调用方负责（通常是会话当前模型或默认模型）；
    /// 本方法只把 `SessionLlm` 包上它，不改写它的值。
    pub(crate) fn session_agent_with_cell(
        &self,
        workdir: PathBuf,
        model_cell: Arc<Mutex<String>>,
    ) -> Agent {
        let (llm, default_model) = {
            let provider = self.provider.read().unwrap_or_else(|e| e.into_inner());
            (provider.llm(), provider.default_model())
        };
        let llm: Arc<dyn LlmClient> = Arc::new(SessionLlm {
            inner: llm,
            model: model_cell,
        });
        let policy = Arc::new(
            PolicyEngine::new(self.policy_config.clone()).with_approver(self.hub.clone()),
        );
        Agent::new(
            llm,
            self.tools.clone(),
            Arc::new(NoHooks),
            policy,
            AgentConfig {
                model: default_model,
                budget: BudgetConfig::default(),
                bash_timeout: self.bash_timeout,
                sandbox: self.sandbox,
                working_dir: workdir,
            },
        )
    }
}

/// 会话级模型改写：内核请求的 `model` 每 turn 现读单元（运行时切换立即生效）。
struct SessionLlm {
    inner: Arc<dyn LlmClient>,
    model: Arc<Mutex<String>>,
}

#[async_trait::async_trait]
impl LlmClient for SessionLlm {
    async fn stream_turn(
        &self,
        req: &LlmRequest,
        sink: &(dyn Fn(LlmEvent) + Send + Sync),
    ) -> Result<LlmTurn, LlmError> {
        // 先取模型再释放锁——绝不跨 await 持 std 锁。
        let model = self.model.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut req = req.clone();
        req.model = model;
        self.inner.stream_turn(&req, sink).await
    }
}

// 无凭据时的占位 LLM 客户端随活槽位迁入 [`crate::provider_slot`]：
// `NativeAgentBackend::spawn` 先按 `unavailable_cause()` 拒绝，占位客户端
// 永远不被调用。
impl NativeAgentBackend {
    /// Build the backend from the environment. Without credentials the backend
    /// reports honestly degraded: every spawn rejects with the cause.
    pub async fn from_env(bash_timeout: Duration) -> Arc<Self> {
        Self::with_assembly(KernelAssembly::from_env(bash_timeout).await)
    }

    /// Inject an already-configured assembly behind an `Arc`（webui、通道
    /// server 与 feishu 桥共享同一个内核装配面）。
    pub fn with_assembly(assembly: Arc<KernelAssembly>) -> Arc<Self> {
        let (events, _) = broadcast::channel(256);
        let (turn_events, _) = broadcast::channel(256);
        let (notices, _) = broadcast::channel(64);
        Arc::new(Self {
            assembly,
            sessions: Arc::new(RwLock::new(HashMap::new())),
            events,
            turn_events,
            notices,
            pending_approvals: Arc::new(RwLock::new(HashMap::new())),
            next_pending_id: std::sync::atomic::AtomicU64::new(1),
            next_session_id: std::sync::atomic::AtomicU64::new(1),
            local_usage: std::sync::RwLock::new(None),
        })
    }

    /// 暴露内嵌的内核装配面（供 feishu 原生桥共享同一执行面）。
    pub fn assembly(&self) -> Arc<KernelAssembly> {
        self.assembly.clone()
    }

    /// （sebas-9wyq）会话关闭前的终态联动候选：无在飞回合、任务关联非空、
    /// 最近完成回合正常收尾（200）才返回。跨执行体的「同任务最新会话」判定
    /// 与钩子调用在 `DualSessionBackend`（只有它能同时看见两侧的会话）。
    pub async fn terminal_candidate(&self, key: &ChannelKey) -> Option<NativeTerminalCandidate> {
        let encoded = Self::encode_key(key);
        let g = self.sessions.read().await;
        let session = g.get(&encoded)?;
        if session.in_flight {
            return None;
        }
        let task_id = session.task_id.clone().filter(|t| !t.trim().is_empty())?;
        if session.last_turn_status != Some(crate::usage_local::TURN_STATUS_FINISHED) {
            return None;
        }
        Some(NativeTerminalCandidate {
            task_id,
            project_dir: session.workdir.clone(),
            // 内置会话绑定的 agent kind 恒为 `sebas`（落 bd 审计 actor）。
            actor: Some("sebas".into()),
            last_active_unix: session.last_active_unix,
        })
    }

    /// （sebas-9wyq）同任务是否存在比 `after` 更新的 native 会话（排除正在
    /// 关闭的会话键）。ACP 侧的同任务比较由 `DualSessionBackend` 合并。
    pub async fn has_newer_native_session_for_task(
        &self,
        closing: &ChannelKey,
        task_id: &str,
        after: i64,
    ) -> bool {
        let closing_encoded = Self::encode_key(closing);
        let g = self.sessions.read().await;
        g.iter().any(|(encoded, session)| {
            *encoded != closing_encoded
                && session.task_id.as_deref() == Some(task_id)
                && session.last_active_unix > after
        })
    }

    /// 发布一个新的内核会话 id（`agent-{8-hex}`）：内核单会话无身份，参考形
    /// 由宿主生成（单调计数混入纳秒时间，跨进程重启也不易撞）。
    fn new_session_id(&self) -> String {
        let n = self
            .next_session_id
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let nanos = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default() as u64;
        format!(
            "agent-{:08x}",
            (nanos ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15)) as u32
        )
    }

    /// （add-local-usage-statistics 3.2）装配点注入 native 直连回合的本地
    /// 落账 sink（run.rs 按 `SEBAS_AGENT_ROUTER_URL` 门控后传入；`None` =
    /// 经 router 的装配，不本地记）。幂等覆盖（重复 set 以最后一次为准）。
    pub fn set_local_usage(&self, sink: Option<crate::usage_local::LocalUsageSink>) {
        *self.local_usage.write().unwrap_or_else(|e| e.into_inner()) = sink;
    }

    /// 会话键编码走 `sebas-channels` 的唯一实现（canonical URL-safe
    /// `channel\0reference` percent 形）。此前这里是 ChannelKey 的 JSON
    /// 字符串形——`permission.requested` 帧把它原样透传（api.rs 不再加工），
    /// 与 webui 路由/turn 流的编码形不一致，review-card 的精确匹配永远丢弃
    /// native 审批卡；ACP 通路（InProcessBackend 中继）经 `encode_session_key`
    /// 产出编码形，两条通路必须在 wire 上同形（webui-ws-rpc 契约）。
    fn encode_key(key: &ChannelKey) -> String {
        sebas_channels::key::encode_session_key(key)
    }

    async fn session_info(&self, encoded: &str) -> Option<SessionInfo> {
        // 泊车数先取（pending_approvals 与 sessions 无同时持锁——读守卫在
        // 语句末即释放，锁序 sessions → pending_approvals 不变）。
        let parked = self.parked_count(encoded).await;
        let g = self.sessions.read().await;
        g.get(encoded)
            .map(|s| s.info(&Self::decode_agent_key(encoded), parked))
    }

    /// （fix-webui-qa-round11 1.2）某会话的泊车审批数：`info()` 的
    /// `parked_approvals` / `turn_engaged` 泊车维度输入（waiting 投影与
    /// composer 停止钮同源）。
    async fn parked_count(&self, encoded: &str) -> u32 {
        self.pending_approvals
            .read()
            .await
            .get(encoded)
            .map(|m| m.len() as u32)
            .unwrap_or(0)
    }

    /// encode_key 的逆：严格解码（无 NUL / 非法转义 → None）。退路保持旧
    /// 语义（整串当作 feishu reference）——只服务防御性输入，正常键全部
    /// 出自 [`Self::encode_key`]，必可解码。
    fn decode_agent_key(encoded: &str) -> ChannelKey {
        sebas_channels::key::decode_session_key(encoded)
            .unwrap_or_else(|| ChannelKey::new("feishu", encoded))
    }

    /// Drive one native session: kernel events → transcript + lifecycle
    /// events + review-card notices. Runs until the session task dies.
    ///
    /// fix-webui-streaming-liveness 2.1（D2）：transcript 的每一次落账都同步
    /// 广播一条 `TurnStreamEvent`（逐 delta、逐工具痕迹），webui 据此实时
    /// 呈现——transcript 与 turn 流由同一段代码产出，粒度天然一致。broadcast
    /// `send` 是同步的，锁内发送不会阻塞 pump。
    #[allow(clippy::too_many_arguments)]
    async fn pump(
        mut rx: broadcast::Receiver<AgentEvent>,
        key: ChannelKey,
        encoded: String,
        sessions: Arc<RwLock<HashMap<String, NativeSession>>>,
        events: broadcast::Sender<SessionEvent>,
        turn_events: broadcast::Sender<TurnStreamEvent>,
        notices: broadcast::Sender<PermissionNotice>,
        pending_approvals: Arc<RwLock<HashMap<String, HashMap<String, PendingApproval>>>>,
        // （add-local-usage-statistics 3.2）native 直连回合的本地落账 sink；
        // `None` = 经 router 的装配（router 已记，不本地记）。
        local_usage: Option<crate::usage_local::LocalUsageSink>,
        // （own-sebas-agent 5e，bd sebas-h2ge）内核装配时解析出的 provider
        // 注册表名：本地账本每回合的 `provider` 列。`None` = 装配方未声称
        // 身份（注入装配）——如实留空，不编造。
        provider_name: Option<String>,
    ) {
        use AgentEvent as AE;
        // transcript 落账 + turn 事件广播的一体化出口（锁内调用）。
        fn land(
            session: &mut NativeSession,
            turn_events: &broadcast::Sender<TurnStreamEvent>,
            key: &ChannelKey,
            element_type: &str,
            content: String,
        ) {
            land_entry(session, turn_events, key, element_type, content, None, None);
        }
        /// fold-tool-calls-into-process-tree 3.2：一等 tool 条目出口——
        /// `element_type = "tool"` + 结构化标题（复用 `sebas_dispatch`
        /// ::tool_entry_title，键序表不复制）+ 上游 call id。
        #[allow(clippy::too_many_arguments)]
        fn land_tool(
            session: &mut NativeSession,
            turn_events: &broadcast::Sender<TurnStreamEvent>,
            key: &ChannelKey,
            content: String,
            title: String,
            tool_use_id: Option<String>,
        ) {
            land_entry(
                session,
                turn_events,
                key,
                "tool",
                content,
                Some(title),
                tool_use_id,
            );
        }
        fn land_entry(
            session: &mut NativeSession,
            turn_events: &broadcast::Sender<TurnStreamEvent>,
            key: &ChannelKey,
            element_type: &str,
            content: String,
            title: Option<String>,
            tool_use_id: Option<String>,
        ) {
            // extend-test-model-scenarios 3.4：可见输出记账（判据与
            // `sebas-dispatch` 引擎面 `turn_has_visible_output` 同表：
            // markdown/thinking/tool/error 且内容非空；notice 本身不算）。
            // tool 与 markdown 同在可见输出表——本 change 把工具痕迹从
            // markdown 升为 tool 条目，记账语义不变（task 3.2）。
            if matches!(element_type, "markdown" | "thinking" | "tool" | "error")
                && !content.is_empty()
            {
                session.turn_visible_output = true;
            }
            let entry = session.push_entry(element_type, content, title, tool_use_id);
            let _ = turn_events.send(TurnStreamEvent {
                channel: key.channel_str().to_string(),
                key: key.reference.clone(),
                entries: vec![entry],
            });
        }
        // （fix-webui-qa-round8 2.2 review 补修）回合终态后由 pump 出队队头
        // 并投递内核：宿主持有队列（busy 提交不直送内核，remove/move 才有
        // 完整否决权）。终态（Finished/Error）与 summary 是**两个事件**——
        // 推进标记与待投递文本必须跨迭代存活：终态置位，下一帧（summary，
        // 零输出判定随之完结）出队队头。出队时点在 summary 落账之后，先复
        // 位判据会把上一轮的可见输出记账清掉。`dispatch` 在锁外投递（prompt
        // 发送在内核 cmd 通道上等待，绝不持锁跨 await）。
        let mut advance_queue = false;
        let mut dispatch: Option<String> = None;
        // （add-local-usage-statistics 3.2）回合终态观察：内核收尾序列是
        // 「终态（Finished/Error）先行、SessionSummary 随后」——落账行的
        // status/error 从这里取（summary 帧自身不携带终态）。消费即清。
        let mut last_terminal: Option<(u16, Option<String>)> = None;
        // （own-sebas-agent 5e）转录 checkpoint 落点：summary 帧（回合所有
        // 内容与 usage 已入账）后写一次。写点在锁外（见循环尾部），且只有
        // 本 pump 写——串行、不会被旧快照覆盖新态。
        let mut checkpoint_due = false;
        // （own-sebas-agent 5e 补修）终态错误的拆除分两步：error 帧只置位
        // （失败条目立即落 checkpoint），拆除本身等 summary 帧——账本行、
        // 回合摘录与 usage 累计都长在 summary 帧上，先拆会让这一回合在账本
        // 里整行缺失（local-usage-capture：失败的回合也必须记一行）。
        let mut terminal_error_seen = false;
        let mut teardown_ready = false;
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            // 锁内只做变更与 frame 计算；发送在锁外（发事件会同步唤醒订阅者）。
            let frame: Option<SessionEvent> = {
                let mut g = sessions.write().await;
                let Some(session) = g.get_mut(&encoded) else {
                    break;
                };
                // （fix-webui-qa-round11 1.2）泊车审批数是 `info()` 的输入之一
                // （waiting 投影 + turn_engaged 的泊车维度）。sessions →
                // pending_approvals 与 PermissionRequest 分支同序，无反向持锁。
                let parked = pending_approvals
                    .read()
                    .await
                    .get(&encoded)
                    .map(|m| m.len() as u32)
                    .unwrap_or(0);
                match ev {
                    AE::TextDelta { delta, .. } => {
                        // D2：逐 delta 落账 + 实时 turn 事件（不再只写
                        // text_buf 攒整块）。段计数走派生口径，不逐 delta 发
                        // Updated——会话状态刷新骑工具/回合边界，正文走
                        // turn.append。
                        land(session, &turn_events, &key, "markdown", delta);
                        None
                    }
                    AE::ThinkingDelta { delta, .. } => {
                        // extend-test-model-scenarios 3.3：thinking 逐段进转录
                        // （`element_type = "thinking"`），前端折叠呈现、与正文
                        // 可区分；`msg_count` 不计思考段。此前 thinking 在原生
                        // 面被直接丢弃，test/thinking 场景无落点。
                        land(session, &turn_events, &key, "thinking", delta);
                        None
                    }
                    AE::ToolProgress { .. } | AE::ToolFinish { .. } => None,
                    AE::ToolStart {
                        tool_name,
                        args,
                        tool_use_id,
                        ..
                    } => {
                        // fold-tool-calls-into-process-tree 3.2：调用条目升为
                        // 一等 tool 条目（📖 参数段 + 结构化标题 + call id），
                        // 不再以 markdown 正文呈现。
                        let args_str = serde_json::to_string_pretty(&args).unwrap_or_default();
                        land_tool(
                            session,
                            &turn_events,
                            &key,
                            format!("📖 **{tool_name}**\n```json\n{args_str}\n```"),
                            sebas_dispatch::tool_entry_title(false, &tool_name, Some(&args)),
                            tool_use_id,
                        );
                        Some(SessionEvent::Updated {
                            session: session.info(&key, parked),
                        })
                    }
                    AE::ToolEnd {
                        tool_name,
                        result,
                        tool_use_id,
                        ..
                    } => {
                        // fold-tool-calls-into-process-tree 3.2：结果条目同为
                        // 一等 tool 条目；ToolEnd wire 无 args → 标题退化
                        // `✓ {tool}`（与 ACP 面同一口径），id 与配对调用相等。
                        land_tool(
                            session,
                            &turn_events,
                            &key,
                            format!("✓ **{tool_name}**\n{result}"),
                            sebas_dispatch::tool_entry_title(true, &tool_name, None),
                            tool_use_id,
                        );
                        Some(SessionEvent::Updated {
                            session: session.info(&key, parked),
                        })
                    }
                    AE::PermissionRequest {
                        request_id,
                        tool_name,
                        args,
                        reason,
                        ..
                    } => {
                        land(
                            session,
                            &turn_events,
                            &key,
                            "markdown",
                            format!("⏳ **{tool_name}** awaits approval — {reason}"),
                        );
                        // 泊车登记（读模型半边）：决策/回合终态负责清除。
                        // 本帧的泊车数在登记后重算（info 帧如实带 1，
                        // waiting/turn_engaged 投影不再等下一次翻转）。
                        pending_approvals
                            .write()
                            .await
                            .entry(encoded.clone())
                            .or_default()
                            .insert(
                                request_id.clone(),
                                PendingApproval {
                                    request_id: request_id.clone(),
                                    tool_name: tool_name.clone(),
                                    args: args.clone(),
                                },
                            );
                        let parked = pending_approvals
                            .read()
                            .await
                            .get(&encoded)
                            .map(|m| m.len() as u32)
                            .unwrap_or(parked);
                        let _ = notices.send(PermissionNotice {
                            request_id,
                            session_id: encoded.clone(),
                            tool_name,
                            args,
                            reason,
                        });
                        Some(SessionEvent::Updated {
                            session: session.info(&key, parked),
                        })
                    }
                    AE::ToolPolicy {
                        tool_name, outcome, ..
                    } => {
                        land(
                            session,
                            &turn_events,
                            &key,
                            "markdown",
                            format!("🛡 **{tool_name}** policy: {outcome}"),
                        );
                        Some(SessionEvent::Updated {
                            session: session.info(&key, parked),
                        })
                    }
                    AE::SessionSummary {
                        turn_ms,
                        model_calls,
                        tool_calls,
                        mut usage,
                        ..
                    } => {
                        // 内核按不可变 `AgentConfig.model` 记账；会话级 override
                        // 在请求边界改写——快照/落账一律以当前模型为准。
                        if let Some(u) = usage.as_mut() {
                            u.model = Some(
                                session
                                    .model_cell
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clone(),
                            );
                        }
                        // extend-test-model-scenarios 3.4：回合正常收尾但本轮零
                        // 可见输出 → 追加域层同文案的 notice 合成提示（与
                        // ACP/IM 引擎面 `append_zero_output_notice_if_empty`
                        // 同语义：真实回合才补，notice 不重复补）。判据在落
                        // summary 之前取，summary 自己不算可见输出。
                        if !session.turn_visible_output {
                            land(
                                session,
                                &turn_events,
                                &key,
                                "notice",
                                sebas_domain::session::ZERO_OUTPUT_NOTICE.to_string(),
                            );
                        }
                        // （add-local-usage-statistics 3.1）快照 usage 的累计：
                        // 逐回合 summary 求和（None 保 None）——芯片在下一帧
                        // Updated 起如实携带；从未上报的会话保持缺席。
                        if let Some(u) = &usage {
                            match session.session_usage.as_mut() {
                                Some(acc) => acc.accumulate(u),
                                None => session.session_usage = Some(u.clone()),
                            }
                        }
                        // （add-local-usage-statistics 3.2/D5）直连回合落账一行：
                        // usage 如实透传（None = 只计请求数），终态取上面观察
                        // 到的收尾；sink 未装配（经 router）= 不本地记。
                        if let Some(sink) = &local_usage {
                            let (status, error) = last_terminal
                                .take()
                                .unwrap_or((crate::usage_local::TURN_STATUS_FINISHED, None));
                            // （own-sebas-agent 5e，bd sebas-h2ge）带上解析出的
                            // provider 名：账本每行必须有非空 provider，空串
                            // 让按 provider 的聚合失去维度。注入装配未声称
                            // 身份时如实留空。
                            sink.record(
                                usage.clone().unwrap_or_default().into_turn_record_for_provider(
                                    crate::usage_local::PROTOCOL_SEBAS,
                                    provider_name.clone().unwrap_or_default(),
                                    status,
                                    turn_ms,
                                    error,
                                ),
                            );
                        }
                        land(
                            session,
                            &turn_events,
                            &key,
                            "markdown",
                            format!(
                                "🗒 turn summary — {model_calls} model calls, {tool_calls} tools, {turn_ms}ms"
                            ),
                        );
                        // （own-sebas-agent 5e）回合边界 = checkpoint 落点：
                        // 本回合的正文/工具/错误与 usage 都已入账。
                        checkpoint_due = true;
                        if terminal_error_seen {
                            // 拆除点在 summary 之后（见循环外的两步说明）：
                            // 账本行、回合摘录与 usage 累计此刻已落定。
                            teardown_ready = true;
                        }
                        // （2.2 review 补修）summary 落账 = 上一轮的零输出判定
                        // 完结：此刻出队队头、置 in_flight 并交由锁外投递内核。
                        // 队列空（最后一轮）则 in_flight 保持 false。
                        // （fix-webui-qa-round11 1.2）出队即下一回合开轮：卡
                        // 相位回 OnIt（Working 真值随 Updated 帧下发）。
                        if advance_queue
                            && let Some(head) = if session.pending_queue.is_empty() {
                                None
                            } else {
                                Some(session.pending_queue.remove(0))
                            }
                        {
                            session.in_flight = true;
                            session.turn_visible_output = false;
                            session.card_phase = Some(CardPhase::OnIt);
                            dispatch = Some(head.text);
                        }
                        Some(SessionEvent::Updated {
                            session: session.info(&key, parked),
                        })
                    }
                    AE::Error {
                        message, terminal, ..
                    } => {
                        // ⚠ 错误行是操作员可见的 agent 产出——进 transcript 并
                        // 走 turn 流。（own-sebas-agent 5e 补修）terminal 错误
                        // **不**拆除映射：它只表示「原样重试这条请求无望」
                        // （`LlmError` 的 terminal 位由类别决定：401/403、协议
                        // 违约等），内核与转录都健在，操作者修好 provider 后同一
                        // 会话必须还能继续。拆除面见循环尾部的
                        // `terminal_teardown` 分支（只拆活绑定，保留记录）。
                        // （fix-webui-qa-round8 7.3）操作者主动取消（内核的
                        // 非 terminal "turn cancelled"）是**中性取消**不是失败：
                        // 落域层统一文案的中性 notice（与 ACP 引擎面同一份
                        // 常量），不再以 ⚠ 错误形态呈现。
                        if message == "turn cancelled" {
                            land(
                                session,
                                &turn_events,
                                &key,
                                "notice",
                                sebas_domain::session::TURN_CANCELLED_NOTICE.to_string(),
                            );
                        } else {
                            land(
                                session,
                                &turn_events,
                                &key,
                                "markdown",
                                format!("⚠ {message}"),
                            );
                        }
                        // workbench-interaction-polish 1.1：turn 终态（含取消
                        // 的非 terminal "turn cancelled"）复位在飞标志。
                        // （fix-webui-qa-round11 1.2）失败回合的卡相位真值 =
                        // CrossMark（SessionStatus::derive 派生 Failed）。取消
                        // 是中性操作，同样终回合——相位落 CrossMark 与 ACP 的
                        // 取消终态一致（可再开新一轮，开轮即回 OnIt）。
                        session.card_phase = Some(CardPhase::CrossMark);
                        // （add-local-usage-statistics 3.2）回合终态观察：非
                        // terminal 的「turn cancelled」= 操作者中性取消（499），
                        // 其余 Error（含 terminal 崩坏）= 失败（500）。
                        let turn_status = if !terminal && message == "turn cancelled" {
                            crate::usage_local::TURN_STATUS_CANCELLED
                        } else {
                            crate::usage_local::TURN_STATUS_FAILED
                        };
                        // （sebas-9wyq）最后一轮完成状态随会话落定，供关闭时的
                        // 任务终态联动裁决（取消/失败不推进任务）。
                        session.last_turn_status = Some(turn_status);
                        last_terminal = Some((turn_status, Some(message.clone())));
                        // 回合已终：内核对悬空审批 fail-closed，泊车登记随之清除。
                        pending_approvals.write().await.remove(&encoded);
                        // （2.2 review 补修）回合已终：排队队头等 summary 落账
                        // 后由本 pump 出队投递（advance_queue）；terminal 错误
                        // 不推进队列——队列随活绑定一起退役，条目逐条上报为
                        // 未执行（见循环尾部），绝不静默丢弃。
                        if terminal {
                            // 失败条目已入转录：立即落 checkpoint（先于任何
                            // 拆除），重启后该回合仍可见。
                            //
                            // `in_flight` 保持 true 直到拆除落定：checkpoint
                            // 落库是 await，窗口内到达的并发提交必须进队列
                            // （而不是直投即将被丢弃的内核）——它们会随拆除
                            // 被逐条上报为未执行，绝不静默丢失。
                            terminal_error_seen = true;
                            checkpoint_due = true;
                        } else {
                            session.in_flight = false;
                            advance_queue = true;
                        }
                        None
                    }
                    AE::Finished => {
                        // 正文已逐 delta 落账（2.1），收尾无积压可 flush；
                        // Updated 仍照发——状态/段计数随快照刷新。
                        session.in_flight = false;
                        // （add-local-usage-statistics 3.2）回合终态观察：
                        // Finished = 完成（200）。
                        last_terminal = Some((crate::usage_local::TURN_STATUS_FINISHED, None));
                        // （sebas-9wyq）正常完成的回合才允许推进任务。
                        session.last_turn_status =
                            Some(crate::usage_local::TURN_STATUS_FINISHED);
                        // （fix-webui-qa-round11 1.2）正常结束的卡相位真值 =
                        // Done（rail/历史/计数随 derive 单点推进 done，native
                        // 会话不再永远 Queued）。
                        session.card_phase = Some(CardPhase::Done);
                        // 回合已终：悬空审批不再待决（fail-closed），清登记。
                        pending_approvals.write().await.remove(&encoded);
                        // （2.2 review 补修）回合已终：排队队头等 summary 落账
                        // 后由本 pump 出队投递（advance_queue）。
                        advance_queue = true;
                        Some(SessionEvent::Updated {
                            session: session.info(&key, parked),
                        })
                    }
                }
            };
            match frame {
                Some(SessionEvent::Updated { .. }) | None => {
                    if let Some(frame) = frame {
                        let _ = events.send(frame);
                    }
                }
                _ => {}
            }
            if dispatch.is_some() {
                // 锁外投递下一轮（队列推进）：`Agent::prompt` 跑完整回合，
                // 孵化而非阻塞 pump 的事件循环。take() 复位标记——下一轮终态
                // 重新置位。
                let text = dispatch.take().expect("checked above");
                let agent = {
                    let g = sessions.read().await;
                    g.get(&encoded).and_then(|s| s.agent.clone())
                };
                if let Some(agent) = agent {
                    tokio::spawn(async move {
                        agent.prompt(text).await;
                    });
                }
            }
            if checkpoint_due {
                checkpoint_due = false;
                // 锁外取快照（短读锁），再 await 写库（不持锁跨 await）。
                let row = {
                    let g = sessions.read().await;
                    g.get(&encoded).and_then(NativeSession::checkpoint_row)
                };
                persist_checkpoint(row).await;
            }
            if teardown_ready {
                // （own-sebas-agent 5e 补修）终态错误只拆**活绑定与运行时
                // 态**：内核、在飞/卡相位、泊车审批与排队提交。持久映射行
                // 与 checkpoint（上面刚写、含失败条目）保留——会话仍在
                // 列表里、详情/转录可取、重启可恢复，与「Terminal error
                // teardown keeps the session browsable」一致。
                //
                // 队列条目在清空前逐条上报为「未执行」：与 ACP 面同一 wire
                // 形态（`session.pending_dropped`，携带 session_id 与
                // dropped[].text），丢弃绝不静默。
                let (info, dropped) = {
                    let mut g = sessions.write().await;
                    let Some(session) = g.get_mut(&encoded) else {
                        break;
                    };
                    session.agent = None;
                    session.in_flight = false;
                    session.turn_visible_output = false;
                    // 与恢复出来的休眠会话同一真值：没有在跑/在排的回合。
                    session.card_phase = None;
                    session.dormant = true;
                    let dropped = std::mem::take(&mut session.pending_queue);
                    (session.info(&key, 0), dropped)
                };
                if !dropped.is_empty() {
                    let _ = events.send(SessionEvent::PendingDropped {
                        channel: key.channel_str().to_string(),
                        key: key.reference.clone(),
                        dropped: dropped
                            .into_iter()
                            .enumerate()
                            .map(|(i, p)| PendingSubmission {
                                id: p.id,
                                text: p.text,
                                position: i,
                                disposition: p.disposition,
                                priority: p.priority,
                            })
                            .collect(),
                    });
                }
                // 不发 Removed：记录不消失；dormant 真值随 Updated 下发，
                // 首条消息经 `claim_kernel` 重建内核（播种持久文本历史）。
                let _ = events.send(SessionEvent::Updated { session: info });
                break;
            }
        }
    }

    /// （fix-webui-qa-round12 4.2，D4）静默应用会话级模型 override：与
    /// [`SessionBackend::set_session_model`] 同一状态迁移（override 写入 +
    /// 内核下发），但**不落** `model_change` 回执条目——会话创建表单的模型
    /// 选定不是「切换」（spec：switch receipts are operator-driven）。返回
    /// None = 无留痕价值（创建时选定 = 内核缺省，from == to，无切换事实）。
    async fn apply_model_override(
        &self,
        key: &ChannelKey,
        model_id: &str,
    ) -> Result<Option<TurnEntry>, SessionRejection> {
        let encoded = Self::encode_key(key);
        let (result, row) = {
            let mut g = self.sessions.write().await;
            let Some(session) = g.get_mut(&encoded) else {
                return Err(SessionRejection::UnknownSession { key: encoded });
            };
            let from = session
                .current_model_override
                .clone()
                .filter(|m| !m.is_empty())
                .or_else(|| Some(session.default_model.clone()).filter(|m| !m.is_empty()));
            session.current_model_override = Some(model_id.to_string());
            // 内核不可变配置 + 请求边界改写：写入模型单元即对后续 turn 生效
            // （休眠会话同理：懒建内核复用同一个单元）。
            *session
                .model_cell
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = model_id.to_string();
            let row = session.session_row(key);
            if from.as_deref() == Some(model_id) {
                (Ok(None), Some(row))
            } else {
                let entry = TurnEntry::model_change(
                    session.transcript.len() as u64,
                    serde_json::json!({ "from": from, "to": model_id }),
                );
                session.touch();
                session.transcript.push(entry.clone());
                (Ok(Some(entry)), Some(row))
            }
        };
        if let Some(row) = row {
            // （own-sebas-agent 5e）模型选择随映射持久化（per-mutation）。
            persist_session_row(row).await;
        }
        result
    }
    /// 建一个内核会话：装配面派生 agent + 模型单元，登记映射、孵 pump、
    /// 非空 prompt 开轮（spawn 与 placeholder 的唯一实现）。
    async fn open_session(
        &self,
        prompt: String,
        project_dir: Option<String>,
        model: Option<String>,
        mode: SessionMode,
        task_id: Option<String>,
    ) -> Result<ChannelKey, SessionRejection> {
        // 每次 spawn 前重读注册表再判定（注入装配的 `refresh()` 是无操作）：
        // 操作者注册 / 改 / 删 provider 后无需重启即生效，让「报告可达」与
        // 「能建会话」同源（own-sebas-agent 5.4）。
        self.assembly.refresh().await;
        if let Some(cause) = self.assembly.unavailable_cause() {
            // fix-webui-detached-status：执行体侧拒绝不再冒充"核心不可达"。
            return Err(SessionRejection::BackendUnavailable {
                backend: "sebas".into(),
                cause,
            });
        }
        let workdir: PathBuf = match project_dir.as_ref() {
            Some(dir) => {
                let p = PathBuf::from(dir);
                if !p.is_dir() {
                    return Err(SessionRejection::UnusableProjectDir);
                }
                p
            }
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };
        let session_id = self.new_session_id();
        // Native sessions live on the feishu channel with a bare
        // `agent-{8-hex}` reference (no thread part).
        let key = ChannelKey::new("feishu", session_id.clone());
        let encoded = Self::encode_key(&key);
        let (agent, model_cell) = self.assembly.session_agent(workdir);
        agent.set_mode(mode.clone());
        if let Some(model_id) = &model {
            *model_cell.lock().unwrap_or_else(|e| e.into_inner()) = model_id.clone();
        }
        let row = {
            let mut g = self.sessions.write().await;
            g.insert(
                encoded.clone(),
                NativeSession {
                    agent: Some(agent),
                    model_cell,
                    session_id,
                    workdir: project_dir.clone(),
                    prompt: prompt.clone(),
                    transcript: Vec::new(),
                    current_model_override: model,
                    available_models: self.assembly.available_models(),
                    default_model: self.assembly.default_model(),
                    mode,
                    // 新建即活跃：内核已在场。
                    dormant: false,
                    // 首条 prompt 即开轮（串行队列空）；占位创建（prompt 空）
                    // 不开轮——首条真实消息经 message() 再开（review 修正：
                    // 空种子回合会在转录顶部留一条空 prompt 条目与空回显）。
                    in_flight: !prompt.trim().is_empty(),
                    // 开轮：可见输出计数从头开始（extend-test-model-scenarios
                    // 3.4，零输出回合补 notice 的判据）。
                    turn_visible_output: false,
                    // （2.2）首条提交立即开轮，不入影子队列。
                    pending_queue: Vec::new(),
                    // （fix-webui-qa-round11 1.2）带 prompt 的 spawn 即开轮：
                    // 卡相位 OnIt、首条消息即命名锚——rail 呈 Working 而非
                    // Queued；占位创建两者皆 None/空（诚实 Queued + 未命名）。
                    card_phase: (!prompt.trim().is_empty()).then_some(CardPhase::OnIt),
                    first_prompt_preview: (!prompt.trim().is_empty()).then_some(prompt.clone()),
                    // （add-local-usage-statistics 3.1）快照 usage 累计从零起步。
                    session_usage: None,
                    // （own-sebas-agent 5e）创建期的任务关联与命名。
                    label: None,
                    task_id: task_id.filter(|t| !t.is_empty()),
                    // （sebas-9wyq）新会话尚无完成回合；活跃时刻从建立起算。
                    last_turn_status: None,
                    last_active_unix: chrono::Utc::now().timestamp(),
                },
            );
            let session = g.get_mut(&encoded).expect("just inserted");
            // （fix-webui-qa-round8 2.1）首条 prompt 与 ACP `seed_card` 等价：
            // 投递内核前落 prompt 条目（操作者的第一条消息在转录里可见）。
            // 占位创建（空 prompt）不落条目、不开轮。
            if !prompt.trim().is_empty() {
                let entry = session.push_prompt_entry(prompt.clone());
                NativeSession::broadcast_entry(&self.turn_events, &key, entry);
            }
            // （own-sebas-agent 5e）创建即落 session_map 行：会话一旦对客户端
            // 可见，映射已经是持久的（per-mutation 持久性）。
            session.session_row(&key)
        };
        persist_session_row(row).await;
        let info = self.session_info(&encoded).await;
        if let Some(info) = info {
            let _ = self.events.send(SessionEvent::Created { session: info });
        }

        // Kernel pump：先订阅（broadcast 只转发订阅后的事件）再首 prompt。
        let (rx, provider_name) = {
            let g = self.sessions.read().await;
            let session = g.get(&encoded).expect("just inserted");
            (
                session
                    .agent
                    .as_ref()
                    .expect("new session has a kernel")
                    .subscribe(),
                self.assembly.active_provider_name(),
            )
        };
        self.spawn_pump(key.clone(), encoded.clone(), rx, provider_name);

        // First prompt drives the first turn（占位创建无 prompt：不开轮）。
        // `Agent::prompt` 跑完整回合才返回——宿主必须孵化，绝不阻塞提交面。
        if !prompt.trim().is_empty() {
            let agent = {
                let g = self.sessions.read().await;
                g.get(&encoded).and_then(|s| s.agent.clone())
            };
            if let Some(agent) = agent {
                tokio::spawn(async move {
                    agent.prompt(prompt).await;
                });
            }
        }
        Ok(key)
    }

    /// 孵化一个会话的内核事件泵（所有 pump 的唯一构造点）：装配面字段在
    /// 孵化时快照（sink / provider 名随装配点先写后服役），真实状态由 Arc
    /// 共享。
    fn spawn_pump(
        &self,
        key: ChannelKey,
        encoded: String,
        rx: broadcast::Receiver<AgentEvent>,
        provider_name: Option<String>,
    ) {
        let sessions = self.sessions.clone();
        let events = self.events.clone();
        let turn_events = self.turn_events.clone();
        let notices = self.notices.clone();
        let pending = self.pending_approvals.clone();
        // （add-local-usage-statistics 3.2）落账 sink 在 pump 孵化时快照：
        // 装配点先 set 再 serve，会话 spawn 必然晚于注入。
        let pump_local_usage = self
            .local_usage
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        tokio::spawn(async move {
            Self::pump(
                rx,
                key,
                encoded,
                sessions,
                events,
                turn_events,
                notices,
                pending,
                pump_local_usage,
                provider_name,
            )
            .await;
        });
    }

    /// （own-sebas-agent 5e）休眠会话的首条消息认领：懒建内核、种子化历史、
    /// 翻 active、孵 pump。已活跃 = 幂等返回。provider 不可达 → 保持 dormant
    /// 并回既有 typed 拒绝（只指向「设置 → 模型」），绝不建半截内核。
    ///
    /// 建内核在写锁内完成（装配面派生是纯计算，不 await），避免两个并发
    /// 提交各建一个内核。
    async fn claim_kernel(&self, encoded: &str) -> Result<(), SessionRejection> {
        {
            let g = self.sessions.read().await;
            match g.get(encoded) {
                None => {
                    return Err(SessionRejection::UnknownSession {
                        key: encoded.to_string(),
                    });
                }
                Some(s) if s.agent.is_some() => return Ok(()),
                Some(_) => {}
            }
        }
        self.assembly.refresh().await;
        if let Some(cause) = self.assembly.unavailable_cause() {
            return Err(SessionRejection::BackendUnavailable {
                backend: "sebas".into(),
                cause,
            });
        }
        let (key, rx, provider_name) = {
            let mut g = self.sessions.write().await;
            let Some(session) = g.get_mut(encoded) else {
                return Err(SessionRejection::UnknownSession {
                    key: encoded.to_string(),
                });
            };
            if session.agent.is_some() {
                return Ok(());
            }
            let workdir = session
                .workdir
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            // 模型单元沿用会话自己那一个：休眠期 `set_session_model` 写入的
            // override 必须对内核生效（两个单元会漂移）。
            let default_model = self.assembly.default_model();
            if !default_model.is_empty() {
                let mut cell = session
                    .model_cell
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if cell.is_empty() {
                    *cell = default_model.clone();
                }
                session.default_model = default_model;
                session.available_models = self.assembly.available_models();
            }
            let agent = self
                .assembly
                .session_agent_with_cell(workdir, session.model_cell.clone());
            agent.set_mode(session.mode.clone());
            // Phase 2：从持久转录重建文本历史。工具条目已丢弃（只有渲染后
            // 文本、没有结构化参数），因此绝不会出现孤儿 `tool_use` id。
            agent.seed_history(session.seed_messages());
            let rx = agent.subscribe();
            session.agent = Some(agent);
            session.dormant = false;
            // 认领即恢复 Active 语义：旧的卡相位（Done/CrossMark）不是
            // 「本回合在飞」，清空后由本轮提交重新置 OnIt。
            session.card_phase = None;
            session.turn_visible_output = false;
            (
                Self::decode_agent_key(encoded),
                rx,
                self.assembly.active_provider_name(),
            )
        };
        self.spawn_pump(key, encoded.to_string(), rx, provider_name);
        Ok(())
    }

    /// （own-sebas-agent 5e）启动恢复：把持久化的 native 映射 + 转录回放成
    /// **休眠**会话（`agent = None`，转录在快照/详情里完整可见）。
    ///
    /// 恢复期不建内核：provider 注册表可能为空（启动早于操作者注册），并且
    /// 操作者可能根本不再打开这个会话——内核在首条消息经 [`Self::claim_kernel`]
    /// 懒建。因此本函数既不碰 LLM，也不伪造可达性。
    ///
    /// 调用方负责把 `session_map` 行与 checkpoint 行按 [`is_native_reference`]
    /// 分区（本函数只接收 native 那一半）。返回恢复出的会话数。
    pub(crate) async fn restore_persisted(
        &self,
        rows: Vec<SessionMapRow>,
        checkpoints: Vec<SessionCheckpointRow>,
    ) -> usize {
        let mut checkpoints: HashMap<String, SessionCheckpointRow> = checkpoints
            .into_iter()
            .map(|c| (c.session_id.clone(), c))
            .collect();
        let default_mode = self.assembly.default_mode.clone();
        let available_models = self.assembly.available_models();
        let default_model = self.assembly.default_model();
        let mut restored: Vec<(String, ChannelKey, NativeSession)> = Vec::new();
        for row in rows {
            // 只认内置执行体的键（与复合后端路由同一判据）。
            let Some(reference) = row
                .thread_id
                .as_deref()
                .filter(|r| is_native_reference(&row.chat_id, r))
            else {
                continue;
            };
            if row.session_id.is_empty() {
                // native 会话恒带确定的 session_id；空 id 的行不是本后端的
                // 产物（防御性丢弃，绝不造一个假身份）。
                tracing::warn!(
                    reference = %reference,
                    "native session_map 行缺 session_id，跳过恢复"
                );
                continue;
            }
            let key = ChannelKey::new(row.chat_id.clone(), reference.to_string());
            let encoded = Self::encode_key(&key);
            let checkpoint = checkpoints.remove(&row.session_id);
            let mut transcript = checkpoint
                .as_ref()
                .map(|c| decode_transcript(&c.transcript_json))
                .unwrap_or_default();
            // 回放即重编 position（0..n 单调）——与引擎侧恢复同口径，详情
            // 投影不依赖历史写入时的编号。
            for (i, entry) in transcript.iter_mut().enumerate() {
                entry.position = i as u64;
            }
            let session_usage = checkpoint.as_ref().filter(|c| c.usage_reported).map(|c| {
                sebas_domain::usage::TurnTokenUsage {
                    model: row.current_model.clone(),
                    input_tokens: Some(c.usage_in.max(0) as u64),
                    output_tokens: Some(c.usage_out.max(0) as u64),
                    cache_read_input_tokens: None,
                    cache_creation_input_tokens: None,
                }
            });
            let current_model_override = row.current_model.clone().filter(|m| !m.is_empty());
            let mode = parse_session_mode(
                Some(row.desired_mode.as_str()),
                default_mode.clone(),
            )
            .unwrap_or_else(|_| default_mode.clone());
            let session = NativeSession {
                // 休眠：内核未装配，首条消息认领。
                agent: None,
                model_cell: Arc::new(Mutex::new(
                    current_model_override.clone().unwrap_or_default(),
                )),
                session_id: row.session_id.clone(),
                workdir: row.project_dir.clone(),
                prompt: row.prompt_preview.clone().unwrap_or_default(),
                transcript,
                current_model_override,
                available_models: available_models.clone(),
                default_model: default_model.clone(),
                mode,
                dormant: true,
                in_flight: false,
                turn_visible_output: false,
                pending_queue: Vec::new(),
                // 泊车审批不持久化（内核随进程消亡，恢复泊车只会制造永远
                // 答不掉的审查卡）。
                card_phase: None,
                first_prompt_preview: row.prompt_preview.filter(|p| !p.is_empty()),
                session_usage,
                label: row.label.filter(|l| !l.is_empty()),
                // （sebas-9wyq）恢复会话沿用持久化的活跃时刻——跨重启后
                // 同任务会话的新旧排序不因恢复动作本身而漂移。
                last_active_unix: row.last_active_unix,
                last_turn_status: None,
                task_id: row.task_id.filter(|t| !t.is_empty()),
            };
            restored.push((encoded, key, session));
        }
        if !checkpoints.is_empty() {
            // 没有映射的 native checkpoint 行：映射已删（或从未成功落地）——
            // 如实告警，恢复期不做复活。
            tracing::warn!(
                count = checkpoints.len(),
                "存在无 native 映射的 checkpoint 行，等待引擎侧孤儿清理"
            );
        }
        let mut infos = Vec::with_capacity(restored.len());
        {
            let mut g = self.sessions.write().await;
            for (encoded, key, session) in restored {
                infos.push(session.info(&key, 0));
                g.insert(encoded, session);
            }
        }
        for session in &infos {
            let _ = self.events.send(SessionEvent::Created {
                session: session.clone(),
            });
        }
        infos.len()
    }
}

#[async_trait::async_trait]
impl SessionBackend for NativeAgentBackend {
    async fn snapshot(&self) -> Vec<SessionInfo> {
        // 泊车数快照先行（读守卫随语句结束释放，不与 sessions 锁重叠持有）。
        let parked: std::collections::HashMap<String, u32> = self
            .pending_approvals
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), v.len() as u32))
            .collect();
        let g = self.sessions.read().await;
        let mut out: Vec<SessionInfo> = g
            .iter()
            .map(|(encoded, s)| {
                s.info(
                    &Self::decode_agent_key(encoded),
                    parked.get(encoded).copied().unwrap_or(0),
                )
            })
            .collect();
        out.sort_by_key(|s| std::cmp::Reverse(s.last_active_unix));
        out
    }

    async fn focused(&self) -> Option<ChannelKey> {
        // The native backend does not track focus; the acp side owns it.
        None
    }

    async fn set_focus(&self, _key: Option<ChannelKey>) {}

    fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    /// 实时回合内容（fix-webui-streaming-liveness 2.1，D2）：native 面自己
    /// 承载 turn 流（pump 逐落账广播），不再依赖 ACP 桥。
    fn subscribe_turn_events(&self) -> broadcast::Receiver<TurnStreamEvent> {
        self.turn_events.subscribe()
    }

    async fn spawn(
        &self,
        prompt: String,
        project_dir: Option<String>,
    ) -> Result<ChannelKey, SessionRejection> {
        self.open_session(
            prompt,
            project_dir,
            None,
            self.assembly.default_mode.clone(),
            None,
        )
        .await
    }

    /// 带 agent 绑定的创建：内置槽位的 agent id 恒为 `"sebas"`（wire 词汇
    /// 不变），模型随创建透传、模式写入内核策略门。
    async fn spawn_with(
        &self,
        prompt: String,
        project_dir: Option<String>,
        agent: &str,
        model: Option<String>,
        mode: Option<String>,
        node: Option<String>,
        task_id: Option<String>,
    ) -> Result<ChannelKey, SessionRejection> {
        if let Some(remote) = remote_node_of(node.as_deref()) {
            return Err(SessionRejection::Unavailable {
                cause: format!("进程内后端不承载远端会话放置（节点 {remote}）"),
            });
        }
        if agent != "sebas" {
            return Err(SessionRejection::BackendUnavailable {
                backend: agent.to_string(),
                cause: "sebas 后端只承载内置槽位（agent id = \"sebas\"）".into(),
            });
        }
        let mode = parse_session_mode(mode.as_deref(), self.assembly.default_mode.clone())?;
        self.open_session(prompt, project_dir, model, mode, task_id)
            .await
    }

    /// 0-turn 占位：建映射但不开轮（空 prompt 不投递内核）。
    async fn create_placeholder(
        &self,
        project_dir: Option<String>,
        agent: &str,
        model: Option<String>,
        mode: Option<String>,
        node: Option<String>,
        task_id: Option<String>,
    ) -> Result<ChannelKey, SessionRejection> {
        if let Some(remote) = remote_node_of(node.as_deref()) {
            return Err(SessionRejection::Unavailable {
                cause: format!("远端会话不能建 0-turn 占位（节点 {remote}）：请直接发送第一条输入"),
            });
        }
        if agent != "sebas" {
            return Err(SessionRejection::BackendUnavailable {
                backend: agent.to_string(),
                cause: "sebas 后端只承载内置槽位（agent id = \"sebas\"）".into(),
            });
        }
        let mode = parse_session_mode(mode.as_deref(), self.assembly.default_mode.clone())?;
        self.open_session(String::new(), project_dir, model, mode, task_id)
            .await
    }

    /// （wire-webui-sebas-agent-e2e）native 会话级模型 override。先写本地
    /// 当前模型字段，再下发内核 `set_model` 命令作用于后续 turn。`model_id`
    /// 不在 `available_models` 内仍接受（与 ACP 行为一致 —— 模型 ID 合法性
    /// 由内核 LLM 客户端实时校验）。
    ///
    /// （fix-webui-qa-round8 5.2 → fix-webui-qa-round12 4.2，D4）操作者显式
    /// 切换：落一条 `model_change` 系统条目（含新旧模型名）——回执只由
    /// 操作者切换产生；会话创建表单的模型选定走
    /// [`NativeAgentBackend::apply_model_override`]（静默，不产生「切换」
    /// 回执）。
    async fn set_session_model(
        &self,
        key: ChannelKey,
        model_id: String,
    ) -> Result<(), SessionRejection> {
        if let Some(entry) = self.apply_model_override(&key, &model_id).await? {
            NativeSession::broadcast_entry(&self.turn_events, &key, entry);
        }
        Ok(())
    }

    /// （add-agent-mode-selection）native 会话级模式：严格解析（未知值 typed
    /// 拒绝，由 API 层转 400），写入内核策略门后对后续门控**立即生效**——
    /// 无需 respawn，也不回滚已放行的动作。
    async fn set_session_mode(
        &self,
        key: ChannelKey,
        mode: String,
    ) -> Result<(), SessionRejection> {
        let encoded = Self::encode_key(&key);
        let parsed = parse_session_mode(Some(&mode), SessionMode::Ask)?;
        let parked = self.parked_count(&encoded).await;
        let (row, frame) = {
            let mut g = self.sessions.write().await;
            let Some(session) = g.get_mut(&encoded) else {
                return Err(SessionRejection::UnknownSession { key: encoded });
            };
            session.mode = parsed.clone();
            // （5e）休眠会话没有内核：模式只写宿主状态，首条消息懒建内核时
            // 经 `agent.set_mode(session.mode)` 一次带入（`claim_kernel`）。
            if let Some(agent) = &session.agent {
                agent.set_mode(parsed);
            }
            (
                session.session_row(&key),
                SessionEvent::Updated {
                    session: session.info(&key, parked),
                },
            )
        };
        // （own-sebas-agent 5e）模式随映射持久化（per-mutation），落库后才广播
        // ——客户端看到的事实一定已经可跨重启恢复。
        persist_session_row(row).await;
        let _ = self.events.send(frame);
        Ok(())
    }

    /// （fix-webui-qa-round8 2.1/2.2；2.2 review 补修）操作者消息投递：
    /// - 提交先落 prompt 条目（与 ACP seed_card 等价，转录不再只见回复）；
    /// - 空闲提交立即开轮（直投内核）；busy 提交**只入宿主影子队列、绝不
    ///   直送内核**——直送会让 remove/move 撤不掉已进内核串行队列的提交
    ///   （「已移除」的提交仍执行，spec 违约）。队头的实际投递归 pump 的
    ///   终态帧（回合结束 → 出队队头 → prompt），与 ACP 面的队列推进语义
    ///   对齐。
    async fn message(&self, key: ChannelKey, message: String) -> Result<(), SessionRejection> {
        let encoded = Self::encode_key(&key);
        // （own-sebas-agent 5e）休眠会话先认领内核：懒建 + 种子化历史 + 孵
        // pump。provider 不可达时保持 dormant 并回既有 typed 拒绝（不建半截
        // 内核、不伪造可达）。活跃会话幂等。
        self.claim_kernel(&encoded).await?;
        // 泊车数先取（读守卫随语句释放；锁序 sessions → pending_approvals）。
        let parked = self.parked_count(&encoded).await;
        let (entry, info_frame, dispatch, row) = {
            // 写锁：in_flight 置位与会话查找同临界区（prompt 只借用 handle）。
            let mut g = self.sessions.write().await;
            let Some(session) = g.get_mut(&encoded) else {
                return Err(SessionRejection::UnknownSession { key: encoded });
            };
            // （fix-webui-qa-round11 1.2）首条消息落命名锚（后续消息绝不
            // 移动它），提交即回卡相位 OnIt——rail 立即呈 Working。
            if session
                .first_prompt_preview
                .as_deref()
                .unwrap_or("")
                .is_empty()
            {
                session.first_prompt_preview = Some(message.clone());
            }
            session.card_phase = Some(CardPhase::OnIt);
            // workbench-interaction-polish 1.1：空闲时这条 prompt 立即开轮。
            let mut dispatch: Option<String> = None;
            if !session.in_flight {
                // 空闲开轮 → 新一轮的零输出判据复位（extend-test-model-scenarios
                // 3.4）。
                session.turn_visible_output = false;
                dispatch = Some(message.clone());
            } else {
                // （fix-webui-qa-round8 2.2）busy 提交 = 宿主暂存（id 由后端
                // 单调源分发；disposition=Turn 与 ACP 面同词汇）。此刻不碰
                // 内核——remove/move 因此对队列内容有完整否决权。
                let id = self
                    .next_pending_id
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                session.pending_queue.push(PendingSubmission {
                    id,
                    text: message.clone(),
                    position: session.pending_queue.len(),
                    disposition: sebas_dispatch::PendingDisposition::Turn,
                    priority: false,
                });
            }
            session.in_flight = true;
            let entry = session.push_prompt_entry(message.clone());
            // 两条分支都发：排队帧带 pending 全量，空闲直投帧带开轮 working 真值
            // ——后续回合必须重新武装 turn_engaged，否则前端终点通知与 rail
            // working 翻转只在首回合成立（fix-webui-qa-round11 3c review）。
            let info_frame = Some(SessionEvent::Updated {
                session: session.info(&key, parked),
            });
            let row = session.session_row(&key);
            (entry, info_frame, dispatch, row)
        };
        // （own-sebas-agent 5e）首条消息落命名锚后先随映射持久化，再广播——
        // 客户端看到的事实一定已经可跨重启恢复。转录本身在回合结束
        // （summary）写 checkpoint：提交即写 checkpoint 会与 pump 的记录竞争
        // 出「旧快照覆盖新态」。
        persist_session_row(row).await;
        NativeSession::broadcast_entry(&self.turn_events, &key, entry);
        if let Some(frame) = info_frame {
            let _ = self.events.send(frame);
        }
        if let Some(text) = dispatch {
            // 空闲直投（锁外）：`Agent::prompt` 跑完整回合，孵化而非阻塞提交面。
            let agent = {
                let g = self.sessions.read().await;
                g.get(&encoded).and_then(|s| s.agent.clone())
            };
            if let Some(agent) = agent {
                tokio::spawn(async move {
                    agent.prompt(text).await;
                });
            }
        }
        Ok(())
    }

    /// （workbench-interaction-polish 1.1）native 会话的取消：未知 key 照旧
    /// typed 拒绝；已知会话按宿主在飞近似判定——空闲拒绝（不伪造成功），
    /// 在飞则下发内核既有 cancel（interrupt；空闲时内核本就无效果）。
    async fn cancel(&self, key: ChannelKey) -> Result<(), SessionRejection> {
        let encoded = Self::encode_key(&key);
        let g = self.sessions.read().await;
        let Some(session) = g.get(&encoded) else {
            return Err(SessionRejection::UnknownSession { key: encoded });
        };
        if !session.in_flight {
            return Err(SessionRejection::Idle { key: encoded });
        }
        // （5e）休眠会话没有在飞回合（in_flight 恒 false），此处必然活跃。
        if let Some(agent) = &session.agent {
            agent.abort();
        }
        Ok(())
    }

    async fn close(&self, key: ChannelKey) -> Result<CloseReport, SessionRejection> {
        let encoded = Self::encode_key(&key);
        let session = {
            let mut g = self.sessions.write().await;
            let Some(session) = g.remove(&encoded) else {
                return Err(SessionRejection::UnknownSession { key: encoded });
            };
            session
        };
        // （5e）休眠会话没有内核；活跃会话先中断在飞回合。
        if let Some(agent) = &session.agent {
            agent.abort();
        }
        // 会话拆除：泊车审批随会话消失（内核 fail-closed，不再待决）。
        self.pending_approvals.write().await.remove(&encoded);
        // （own-sebas-agent 5e）持久映射与 checkpoint 一并删除：关闭是操作者
        // 的显式丢弃，重启后不得复活（幂等，无行 = no-op）。
        drop_persisted(&key, &session.session_id).await;
        // （fix-webui-qa-round8 2.2）影子队列随会话终结清空（映射整体移除，
        // 这里语义自洽；计数不可得——close 的丢弃语义由 ACP 面承载，native
        // 影子队列如实返回 0）。
        Ok(CloseReport::default())
    }

    /// （own-sebas-agent 5e）操作者命名：native 会话此前恒不支持（trait 缺省
    /// 拒绝）。命名只改宿主事实 + 持久行，立即经 Updated 透出；`None`/空串
    /// 清除命名（行命名的下一顺位重新生效）。
    async fn set_session_label(
        &self,
        key: ChannelKey,
        label: Option<String>,
    ) -> Result<(), SessionRejection> {
        let encoded = Self::encode_key(&key);
        let parked = self.parked_count(&encoded).await;
        let (row, frame) = {
            let mut g = self.sessions.write().await;
            let Some(session) = g.get_mut(&encoded) else {
                return Err(SessionRejection::UnknownSession { key: encoded });
            };
            session.label = label.filter(|l| !l.trim().is_empty());
            (
                session.session_row(&key),
                SessionEvent::Updated {
                    session: session.info(&key, parked),
                },
            )
        };
        persist_session_row(row).await;
        let _ = self.events.send(frame);
        Ok(())
    }

    /// （own-sebas-agent 5e）归档恢复：native 侧的 `restore_session`。与 ACP
    /// 引擎侧同一形状（身份四项 + 命名来源 + 转录回放），重建一个**休眠**
    /// 会话——不建内核、不碰 LLM，首条消息照常认领。恢复即持久：映射行与
    /// 转录 checkpoint 一并落库，跨下一次重启仍可恢复。
    ///
    /// 已有同键映射时拒绝（与 `web_restore_session` 的 Conflict 同语义）：
    /// 归档重建不得覆盖活跃/休眠会话，否则内核事件会把旧转录写进新会话。
    async fn restore_session(
        &self,
        key: ChannelKey,
        session_id: Option<String>,
        project_dir: Option<String>,
        transcript: Vec<TurnEntry>,
        identity: SessionIdentity,
        label: Option<String>,
        prompt_preview: Option<String>,
    ) -> Result<(), SessionRejection> {
        if !is_native_reference(key.channel_str(), &key.reference) {
            return Err(SessionRejection::Unavailable {
                cause: format!(
                    "内置 sebas 后端只承载 feishu agent-* 会话键: {}",
                    key.reference
                ),
            });
        }
        let encoded = Self::encode_key(&key);
        let session_id = session_id
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.new_session_id());
        let mode = match identity.desired_mode.as_deref() {
            Some(mode) => parse_session_mode(Some(mode), self.assembly.default_mode.clone())?,
            None => self.assembly.default_mode.clone(),
        };
        let current_model_override = identity.current_model.clone().filter(|m| !m.is_empty());
        let available_models = identity
            .available_models
            .clone()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| self.assembly.available_models());
        let mut transcript = transcript;
        // 回放重排 position（0..n 单调），与引擎侧恢复同口径。
        for (i, entry) in transcript.iter_mut().enumerate() {
            entry.position = i as u64;
        }
        let row = {
            let mut g = self.sessions.write().await;
            if g.contains_key(&encoded) {
                return Err(SessionRejection::Unavailable {
                    cause: format!(
                        "会话映射已存在，拒绝从归档覆盖重建: {}",
                        key.reference
                    ),
                });
            }
            let session = NativeSession {
                // 休眠：归档恢复不预先建内核（provider 可能不可用）。
                agent: None,
                model_cell: Arc::new(Mutex::new(
                    current_model_override.clone().unwrap_or_default(),
                )),
                session_id,
                workdir: project_dir,
                prompt: prompt_preview.clone().unwrap_or_default(),
                transcript,
                current_model_override,
                available_models,
                default_model: self.assembly.default_model(),
                mode,
                dormant: true,
                in_flight: false,
                turn_visible_output: false,
                pending_queue: Vec::new(),
                card_phase: None,
                first_prompt_preview: prompt_preview.filter(|p| !p.is_empty()),
                session_usage: None,
                label: label.filter(|l| !l.is_empty()),
                last_active_unix: chrono::Utc::now().timestamp(),
                last_turn_status: None,
                task_id: None,
            };
            let row = session.session_row(&key);
            g.insert(encoded.clone(), session);
            row
        };
        let checkpoint = {
            let g = self.sessions.read().await;
            g.get(&encoded).and_then(NativeSession::checkpoint_row)
        };
        persist_session_row(row).await;
        persist_checkpoint(checkpoint).await;
        if let Some(info) = self.session_info(&encoded).await {
            let _ = self.events.send(SessionEvent::Created { session: info });
        }
        Ok(())
    }

    /// （fix-webui-qa-round8 2.2）native 待执行栈的读面 = 影子队列。未知会话
    /// typed 拒绝，与 ACP 面同契约。
    async fn pending(&self, key: ChannelKey) -> Result<Vec<PendingSubmission>, SessionRejection> {
        let encoded = Self::encode_key(&key);
        let g = self.sessions.read().await;
        let Some(session) = g.get(&encoded) else {
            return Err(SessionRejection::UnknownSession { key: encoded });
        };
        Ok(session.pending_view())
    }

    /// （fix-webui-qa-round8 2.2）按 id 移除一个未开始的排队提交，成功返回
    /// 操作后的全量影子队列。已知会话 + 未知 id = 类型化 Unknown（与 ACP
    /// 面同词表）；影子队列里的条目都未开始执行（执行中的不在栈上）。
    async fn remove_pending(
        &self,
        key: ChannelKey,
        pending_id: u64,
    ) -> Result<Vec<PendingSubmission>, SessionRejection> {
        let encoded = Self::encode_key(&key);
        let parked = self.parked_count(&encoded).await;
        let frame = {
            let mut g = self.sessions.write().await;
            let Some(session) = g.get_mut(&encoded) else {
                return Err(SessionRejection::UnknownSession { key: encoded });
            };
            let Some(pos) = session
                .pending_queue
                .iter()
                .position(|p| p.id == pending_id)
            else {
                return Err(SessionRejection::PendingRejected {
                    reason: sebas_domain::session::PendingReason::Unknown,
                });
            };
            session.pending_queue.remove(pos);
            let _ = self.events.send(SessionEvent::Updated {
                session: session.info(&key, parked),
            });
            session.pending_view()
        };
        Ok(frame)
    }

    /// （fix-webui-qa-round8 2.2）把一个未开始的提交重排到影子队列的
    /// `to_index` 位置，成功返回操作后的全量影子队列（与 ACP 面同契约）。
    async fn move_pending(
        &self,
        key: ChannelKey,
        pending_id: u64,
        to_index: usize,
    ) -> Result<Vec<PendingSubmission>, SessionRejection> {
        let encoded = Self::encode_key(&key);
        let parked = self.parked_count(&encoded).await;
        let frame = {
            let mut g = self.sessions.write().await;
            let Some(session) = g.get_mut(&encoded) else {
                return Err(SessionRejection::UnknownSession { key: encoded });
            };
            let Some(from) = session
                .pending_queue
                .iter()
                .position(|p| p.id == pending_id)
            else {
                return Err(SessionRejection::PendingRejected {
                    reason: sebas_domain::session::PendingReason::Unknown,
                });
            };
            if to_index >= session.pending_queue.len() {
                return Err(SessionRejection::PendingRejected {
                    reason: sebas_domain::session::PendingReason::OutOfRange,
                });
            }
            let moved = session.pending_queue.remove(from);
            session.pending_queue.insert(to_index, moved);
            let _ = self.events.send(SessionEvent::Updated {
                session: session.info(&key, parked),
            });
            session.pending_view()
        };
        Ok(frame)
    }

    async fn turns(&self, key: ChannelKey, from: u64) -> Result<Vec<TurnEntry>, SessionRejection> {
        let encoded = Self::encode_key(&key);
        let g = self.sessions.read().await;
        let Some(session) = g.get(&encoded) else {
            return Err(SessionRejection::UnknownSession { key: encoded });
        };
        Ok(session
            .transcript
            .iter()
            .filter(|e| e.position >= from)
            .cloned()
            .collect())
    }

    async fn reachability(&self) -> Reachability {
        // 与 [`Self::open_session`] 同一判定：报告与 spawn 同源。启动时注册表
        // 为空、操作者随后注册 provider → 重读一次即翻成可达。
        self.assembly.refresh().await;
        if let Some(cause) = self.assembly.unavailable_cause() {
            // A1.1: this seam only knows "the agent is unavailable right now"
            // — the generic runtime-down shape of the three-way enum.
            return Reachability::Disconnected { cause };
        }
        Reachability::Reachable
    }

    fn permission_requests(&self) -> Option<broadcast::Receiver<PermissionNotice>> {
        Some(self.notices.subscribe())
    }

    /// 泊车审批读模型（native 侧）：登记表按会话枚举。未知会话 → typed
    /// rejection（路由转 404）；已知会话无泊车 = 空表。webui 打开/刷新会话
    /// 据此重建审批面——推送先于页面挂载到达的竞态由这一半边兜住（与 ACP
    /// 读模型同契约，fix-webui-approval-restore-and-session-identity 1.2）。
    async fn pending_approvals(
        &self,
        key: ChannelKey,
    ) -> Result<Vec<PendingApproval>, SessionRejection> {
        let encoded = Self::encode_key(&key);
        {
            let sessions = self.sessions.read().await;
            if !sessions.contains_key(&encoded) {
                return Err(SessionRejection::UnknownSession { key: encoded });
            }
        }
        let g = self.pending_approvals.read().await;
        Ok(g.get(&encoded)
            .map(|approvals| approvals.values().cloned().collect())
            .unwrap_or_default())
    }

    async fn answer_permission(&self, request_id: &str, decision: PermissionDecision) -> bool {
        // 决定词汇已合一（type-session-vocabularies 3.2）：这里不再有手写桥，
        // `PermissionDecision` 与 `ApprovalAnswer` 是**同一个**类型，直投即可。
        // 未知取值**不得**静默解决泊车审批（spec `agent-driver`）→ 如实拒绝投递，
        // 待决请求保持悬空。
        if !decision.is_answerable() {
            eprintln!(
                "agent_backend: 审批 {request_id} 收到未知决定 {:?}，已拒绝投递（审批保持悬空）",
                decision.as_str()
            );
            return false;
        }
        let delivered = self.assembly.hub().answer(request_id, decision);
        if delivered {
            // 决定已投递：从泊车登记移除（读模型不再枚举该请求；迟到推送 /
            // 陈旧读模型行由前端墓碑与 404 expired 语义兜住）。
            let mut g = self.pending_approvals.write().await;
            for approvals in g.values_mut() {
                approvals.remove(request_id);
            }
        }
        delivered
    }
}

/// The composite seam: one dashboard, two execution backends. Spawn routes on
/// the optional backend hint (`"sebas"` → the built-in kernel; anything else
/// → the Claude Code bridge); every other call routes on the key prefix
/// (`agent-*` chat ids belong to native sessions).
/// 节点参数里"真的在远端"的那个值（`None`/空/`local` = 本机）。
///
/// 与 `sebas_webui::session_backend` 的同名私有函数语义一致：本机标识是
/// `projects::LOCAL_NODE_ID`，两边必须同一个词。
fn remote_node_of(node: Option<&str>) -> Option<&str> {
    node.map(str::trim)
        .filter(|n| !n.is_empty() && *n != sebas_webui::projects::LOCAL_NODE_ID)
}

/// 严格解析控制面模式（`ask`/`edit`/`allow`/`auto`）：`None`/空 → 装配默认；
/// 未知值 typed 拒绝，绝不悄悄降级（API 层把它转 400）。
fn parse_session_mode(
    raw: Option<&str>,
    default: SessionMode,
) -> Result<SessionMode, SessionRejection> {
    match raw.map(str::trim) {
        None | Some("") => Ok(default),
        Some(mode) => SessionMode::parse(mode).ok_or_else(|| SessionRejection::Unavailable {
            cause: format!("未知会话模式: {mode}"),
        }),
    }
}

pub struct DualSessionBackend {
    pub acp: Arc<dyn SessionBackend>,
    pub native: Arc<NativeAgentBackend>,
    events: broadcast::Sender<SessionEvent>,
    /// 实时回合内容的合流出口（fix-webui-streaming-liveness 2.1，D2）：
    /// acp 桥与 native pump 两路 turn 流在此合成一条，webui WS 只订阅本后端。
    turn_events: broadcast::Sender<TurnStreamEvent>,
    /// Merged review-card notices from both children (acp + native), so a
    /// Claude/ACP permission request reaches the webui review card through the
    /// same channel as a native gated call.
    notices: broadcast::Sender<PermissionNotice>,
    /// （add-usage-statistics 2.2）config `[router] listen`：usage 聚合反代的
    /// loopback 目标（内嵌 webui 的 backend 就在本进程 = core，直接取数，与
    /// 通道服务端的 usage 分支共用 `router_admin` 同一实现）。`None` =
    /// router 未随部署启用（usage 请求如实回不可达）。
    usage_listen: Option<String>,
    /// （add-local-usage-statistics 2.1）本地用量库查询句柄：`source=local|all`
    /// 聚合在本进程直接执行（core = 本进程），与通道服务端共用
    /// `usage_local::usage_timeseries_outcome` 同一编排单点。`None` = 账本未
    /// 装配（测试装配）——local/all 如实回全零窗口。
    local_usage: Option<sebas_db::writer::StateHandle>,
    /// （sebas-9wyq）内置会话终态 → 任务 `in-review` 联动钩子。与 router 的
    /// `set_session_terminal_hook` 注入同一份实现；内置会话关闭不经引擎，
    /// 由本复合后端完成「同任务最新会话」裁决后调用。
    terminal_hook: std::sync::RwLock<Option<SessionTerminalHook>>,
}

impl DualSessionBackend {
    /// wire-webui-sebas-agent-e2e D4：给 acp 侧转发的事件打执行体标
    /// （native 侧的 info() 自带 `native` 标，无需在此处理）。
    fn stamp_acp_backend(ev: SessionEvent) -> SessionEvent {
        match ev {
            SessionEvent::Created { mut session } => {
                session.backend = Some("acp".into());
                SessionEvent::Created { session }
            }
            SessionEvent::Updated { mut session } => {
                session.backend = Some("acp".into());
                SessionEvent::Updated { session }
            }
            other => other,
        }
    }

    pub fn new(acp: Arc<dyn SessionBackend>, native: Arc<NativeAgentBackend>) -> Arc<Self> {
        Self::with_usage_sources(acp, native, None, None)
    }

    /// （add-usage-statistics 2.2 / add-local-usage-statistics 4.1）带 usage
    /// 双源取数面的构造：run.rs 装配内嵌 webui 时传入（core = 本进程，聚合
    /// 直接在本进程执行）。`local_usage` = 本地账本查询句柄；`usage_listen` =
    /// config `[router] listen`（`None` = router 未随部署启用）。
    pub fn with_usage_sources(
        acp: Arc<dyn SessionBackend>,
        native: Arc<NativeAgentBackend>,
        local_usage: Option<sebas_db::writer::StateHandle>,
        usage_listen: Option<String>,
    ) -> Arc<Self> {
        let (events, _) = broadcast::channel(256);
        let (turn_events, _) = broadcast::channel(256);
        let (notices, _) = broadcast::channel(64);
        // Merge both children's lifecycle streams into one relay.
        {
            let tx = events.clone();
            let mut rx = acp.subscribe();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = tx.send(Self::stamp_acp_backend(ev));
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
        }
        {
            let tx = events.clone();
            let mut rx = native.subscribe();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = tx.send(ev);
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
        }
        // fix-webui-streaming-liveness 2.1（D2）：合流两路 turn 流——acp 桥
        // （内嵌形态即 engine 的 transcript 广播）与 native pump。Lagged 只丢
        // 增量（快照收敛），不断链。
        {
            let tx = turn_events.clone();
            let mut rx = acp.subscribe_turn_events();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = tx.send(ev);
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
        }
        {
            let tx = turn_events.clone();
            let mut rx = native.subscribe_turn_events();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = tx.send(ev);
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
        }
        // Merge both children's permission-notice streams into one relay, so
        // review cards from either backend surface on the same feed.
        if let Some(mut rx) = acp.permission_requests() {
            let tx = notices.clone();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(notice) => {
                            let _ = tx.send(notice);
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
        }
        if let Some(mut rx) = native.permission_requests() {
            let tx = notices.clone();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(notice) => {
                            let _ = tx.send(notice);
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
        }
        Arc::new(Self {
            acp,
            native,
            events,
            turn_events,
            notices,
            usage_listen,
            local_usage,
            terminal_hook: std::sync::RwLock::new(None),
        })
    }

    /// （sebas-9wyq）会话终态 → 任务联动的统一钩子装配点（run.rs 与
    /// `DispatchHandle::set_session_terminal_hook` 注入同一份实例）。
    pub fn set_session_terminal_hook(&self, hook: SessionTerminalHook) {
        *self
            .terminal_hook
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    /// （sebas-9wyq）内置会话关闭的任务终态联动裁决：native 自身满足三条
    /// （无在飞回合 / 有 task_id / 最后一轮 200）后，再跨两个执行体确认
    /// 本会话是同任务的最新活跃会话（按 `last_active_unix`，与引擎同一
    /// 口径；同秒并列按 spec 已知边界放行，`bd update` 幂等）。
    async fn native_terminal_task_on_close(&self, key: &ChannelKey) -> Option<SessionTerminalTask> {
        let candidate = self.native.terminal_candidate(key).await?;
        // ACP 侧：同任务的非 native 会话是否更新（快照里的 native 回放行
        // 不是自己的事实源，与 Dual::snapshot 的去重判据同一份）。
        let acp_newer = self.acp.snapshot().await.iter().any(|s| {
            !is_native_reference(&s.channel, &s.key)
                && s.task_id.as_deref() == Some(candidate.task_id.as_str())
                && s.last_active_unix > candidate.last_active_unix
        });
        if acp_newer {
            return None;
        }
        if self
            .native
            .has_newer_native_session_for_task(key, &candidate.task_id, candidate.last_active_unix)
            .await
        {
            return None;
        }
        Some(SessionTerminalTask {
            channel: key.channel_str().to_string(),
            key: key.reference.clone(),
            task_id: candidate.task_id,
            project_dir: candidate.project_dir,
            actor: candidate.actor,
            reason: "closed",
        })
    }

    /// Native keys are feishu-channel `agent-*` references; everything else
    /// (including feishu chat keys and web keys) routes to the ACP bridge.
    /// Public: the core channel server uses the same predicate for its
    /// web-key existence pre-check (native sessions live outside the router
    /// map and would otherwise be wrongly rejected as unknown).
    pub fn is_native(key: &ChannelKey) -> bool {
        is_native_reference(key.channel_str(), &key.reference)
    }

    /// workbench-agent-wire-fix D2：wire 只认 agent id——`[acp.agents.*]`
    /// 配置键名（非空、不含命名空间分隔符）或保留值 `"sebas"`。旧词汇
    /// （`acp`/`acp:<slug>`/缺省）一律 typed rejection；id 是否已配置由
    /// ACP 侧的 agent kinds 把关，这里只看词汇形式。
    fn validate_agent_id(agent: &str) -> Result<(), SessionRejection> {
        let legacy = agent == "acp" || agent.starts_with("acp:");
        let valid = !legacy && (agent == "sebas" || (!agent.is_empty() && !agent.contains(':')));
        if valid {
            Ok(())
        } else {
            Err(SessionRejection::BackendUnavailable {
                backend: agent.to_string(),
                cause: "agent 必须是配置的 agent id 或 \"sebas\"（旧 backend 词汇已退役）".into(),
            })
        }
    }

    fn route(&self, key: &ChannelKey) -> &dyn SessionBackend {
        if Self::is_native(key) {
            self.native.as_ref()
        } else {
            self.acp.as_ref()
        }
    }

    /// （own-sebas-agent 5.1）内置 `native` 槽位的执行体状态：按 provider
    /// 注册表判定——至少一个 provider 能解析出 endpoint + key 即可达。不探测
    /// 二进制、不 spawn 子进程；不可达时 cause 只指向配置面（Settings → Models）。
    async fn native_body(&self) -> sebas_webui::session_backend::ExecutionBodyStatus {
        let (ok, cause) = crate::provider_resolution::registry_ready_live().await;
        sebas_webui::session_backend::ExecutionBodyStatus {
            name: "sebas".into(),
            ok,
            cause,
        }
    }
}

#[async_trait::async_trait]
impl SessionBackend for DualSessionBackend {
    async fn snapshot(&self) -> Vec<SessionInfo> {
        let mut all = self.acp.snapshot().await;
        // （own-sebas-agent 5e）读模型去重：feishu `agent-*` 键归内置执行体
        // 所有（路由判据与 `is_native` 同一份）。启动恢复后同一个键可能同时
        // 出现在「引擎回放的 Dormant 行」与「native 回放的休眠会话」里——
        // 以 native 为唯一 owner，ACP 侧那一份在这里剔除，`GET /api/sessions`
        // 里每个键只出现一次（native 的 info() 自带 backend=sebas 标）。
        all.retain(|s| !is_native_reference(&s.channel, &s.key));
        // D4：acp 侧条目在快照出口统一打标（native 侧的 info() 自带 native 标）。
        for s in all.iter_mut() {
            if s.backend.is_none() {
                s.backend = Some("acp".into());
            }
        }
        all.extend(self.native.snapshot().await);
        all.sort_by_key(|s| std::cmp::Reverse(s.last_active_unix));
        all
    }

    async fn focused(&self) -> Option<ChannelKey> {
        self.acp.focused().await
    }

    async fn set_focus(&self, key: Option<ChannelKey>) {
        match key {
            Some(k) if Self::is_native(&k) => self.native.set_focus(Some(k)).await,
            other => self.acp.set_focus(other).await,
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    // 聚焦即拉起（workbench-live-conversation-flow 3.1）：native 会话无
    // 子进程生命周期（内核即进程），activate 恒为无操作。
    async fn activate(&self, key: ChannelKey) -> Result<bool, SessionRejection> {
        if Self::is_native(&key) {
            return Ok(false);
        }
        self.acp.activate(key).await
    }

    // 回合内容流（fix-webui-streaming-liveness 2.1，D2）：acp 桥与 native
    // pump 两路在此合流（`new()` 里的中继任务），订阅端拿到单一出口。
    fn subscribe_turn_events(&self) -> broadcast::Receiver<sebas_dispatch::TurnStreamEvent> {
        self.turn_events.subscribe()
    }

    // make-core-own-provider-data 3.1：状态库域不属于任何一个执行体（provider
    // /aliases/settings/projects 是 core 持有的共享数据）。复合后端
    // 必须转发到承载状态库的一侧（acp 桥，内嵌形态即 InProcessBackend→
    // engine），否则内嵌 webui 的 provider 管理面会误报不可达。native 侧
    // 不持有状态库。
    async fn state_snapshot(&self, domain: &str) -> Option<serde_json::Value> {
        self.acp.state_snapshot(domain).await
    }

    async fn state_mutate(&self, domain: &str, payload: serde_json::Value) -> Result<(), String> {
        self.acp.state_mutate(domain, payload).await
    }

    // add-fetch-models：抓取 op 与状态库域同归属（core 持有的共享数据面），
    // 复合后端转发到承载状态库的一侧。
    async fn fetch_provider_models(&self, provider: &str) -> Result<Vec<String>, String> {
        self.acp.fetch_provider_models(provider).await
    }

    /// 单模型检查 op：与抓取同归属（只读、core 持有的共享数据面），转发到
    /// 承载状态库的一侧。
    async fn check_provider_model(
        &self,
        provider: &str,
        model: &str,
    ) -> Result<sebas_provider::probe::ModelCheck, String> {
        self.acp.check_provider_model(provider, model).await
    }

    /// （add-usage-statistics 2.2 / add-local-usage-statistics 4.1）usage 聚合
    /// 三口径：本复合后端跑在 core 进程内，与通道服务端的 usage 分支共用
    /// `usage_local::usage_timeseries_outcome` 同一编排单点（单一实现防两侧
    /// 漂移）。`source=router` 保持既有反代语义（不可达 → 结构化 cause）；
    /// `local` 纯本地聚合；`all` 本地聚合 + 尽力反代合并，router 不可达仍
    /// 200 且响应带 `router_cause`（`Ok` 半边，不是错误）。
    async fn usage_timeseries(
        &self,
        source: &str,
        granularity: &str,
        days: u32,
        tz_offset: i32,
    ) -> Result<serde_json::Value, sebas_webui::session_backend::UsageQueryError> {
        use sebas_webui::session_backend::UsageQueryError;
        let params = sebas_domain::usage::parse_params(
            Some(granularity),
            Some(&days.to_string()),
            Some(&tz_offset.to_string()),
        )
        .map_err(|e| UsageQueryError::RouterError {
            status: 400,
            message: e.to_string(),
        })?;
        match crate::usage_local::usage_timeseries_outcome(
            self.local_usage.as_ref(),
            self.usage_listen.as_deref(),
            source,
            params,
            chrono::Utc::now(),
        )
        .await
        {
            crate::usage_local::UsageQueryOutcome::Ok(payload) => Ok(payload),
            crate::usage_local::UsageQueryOutcome::RouterError { status, body } => {
                Err(UsageQueryError::RouterError {
                    status,
                    message: body
                        .get("error")
                        .and_then(|e| e.as_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("router 应答状态 {status}")),
                })
            }
            crate::usage_local::UsageQueryOutcome::RouterUnreachable { cause } => {
                Err(UsageQueryError::RouterUnreachable { cause })
            }
        }
    }

    async fn spawn(
        &self,
        prompt: String,
        project_dir: Option<String>,
    ) -> Result<ChannelKey, SessionRejection> {
        self.acp.spawn(prompt, project_dir).await
    }

    async fn spawn_with(
        &self,
        prompt: String,
        project_dir: Option<String>,
        agent: &str,
        model: Option<String>,
        mode: Option<String>,
        node: Option<String>,
        task_id: Option<String>,
    ) -> Result<ChannelKey, SessionRejection> {
        // 远端放置由 core 的节点链路负责（5.1）；这个复合后端只承载主控本机的
        // 两种执行体。远端节点到这里说明调用路径走错了——如实拒绝，不悄悄在本机
        // 建一个会话（那会让操作者以为任务跑在目标机器上）。
        if let Some(remote) = remote_node_of(node.as_deref()) {
            return Err(SessionRejection::Unavailable {
                cause: format!("进程内后端不承载远端会话放置（节点 {remote}）"),
            });
        }
        Self::validate_agent_id(agent)?;
        if agent == "sebas" {
            // （own-sebas-agent 5.1）内置槽位跑进程内内核：不再是 ACP 侧
            // 子进程驱动，会话 key 取 feishu `agent-*` 形态。
            return self
                .native
                .spawn_with(prompt, project_dir, "sebas", model, mode, None, task_id)
                .await;
        }
        // agent id 即 kind（D2）：ACP 侧按配置键名钉住 kind。模型 id
        // （add-acp-model-selection）随 spawn 透传。
        else {
            // 已经确认是本机会话，向下转发时节点参数就是 `None`。mode
            // （add-agent-mode-selection）对 ACP 侧随 spawn 透传（只有 claude
            // 驱动会把它落成 `--permission-mode`）。
            self.acp
                .spawn_with(prompt, project_dir, agent, model, mode, None, task_id)
                .await
        }
    }

    /// 0-turn placeholder: route to the backend that would own the session,
    /// so neither spawns an agent child for an empty prompt (P2).
    async fn create_placeholder(
        &self,
        project_dir: Option<String>,
        agent: &str,
        model: Option<String>,
        mode: Option<String>,
        node: Option<String>,
        task_id: Option<String>,
    ) -> Result<ChannelKey, SessionRejection> {
        if let Some(remote) = remote_node_of(node.as_deref()) {
            return Err(SessionRejection::Unavailable {
                cause: format!("进程内后端不承载远端会话放置（节点 {remote}）"),
            });
        }
        Self::validate_agent_id(agent)?;
        if agent == "sebas" {
            // （5.1）占位创建同样落在内核（0-turn，不 spawn 子进程）。
            return self
                .native
                .create_placeholder(project_dir, "sebas", model, mode, None, task_id)
                .await;
        } else {
            self.acp
                .create_placeholder(project_dir, agent, model, mode, None, task_id)
                .await
        }
    }

    async fn message(&self, key: ChannelKey, message: String) -> Result<(), SessionRejection> {
        self.route(&key).message(key, message).await
    }

    async fn close(&self, key: ChannelKey) -> Result<CloseReport, SessionRejection> {
        // （sebas-9wyq）内置会话的显式关闭是任务进入评审的终态入口：引擎
        // 侧只裁决 ACP 会话，native 会话此前永不触发联动。条件与钩子调用
        // 都在关闭前的同一份会话事实上裁决，关闭成功后才真正发 `bd`。
        let pending = if Self::is_native(&key) {
            self.native_terminal_task_on_close(&key).await
        } else {
            None
        };
        let result = self.route(&key).close(key).await;
        if result.is_ok()
            && let Some(task) = pending
        {
            let hook = self
                .terminal_hook
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(hook) = hook {
                hook(task);
            }
        }
        result
    }

    /// 归档恢复（fix-webui-qa-defects 2.2）：按 key 分发到归属执行体后端。
    /// （3.2）会话身份随恢复链路透传给归属后端；（round4 3.1）命名来源
    /// （label / prompt_preview）一并透传。
    async fn restore_session(
        &self,
        key: ChannelKey,
        session_id: Option<String>,
        project_dir: Option<String>,
        transcript: Vec<TurnEntry>,
        identity: SessionIdentity,
        label: Option<String>,
        prompt_preview: Option<String>,
    ) -> Result<(), SessionRejection> {
        self.route(&key)
            .restore_session(
                key,
                session_id,
                project_dir,
                transcript,
                identity,
                label,
                prompt_preview,
            )
            .await
    }

    /// 待批审批读模型（fix-webui-approval-restore-and-session-identity 1.2）：
    /// 按 key 分发到归属执行体后端。
    async fn pending_approvals(
        &self,
        key: ChannelKey,
    ) -> Result<Vec<PendingApproval>, SessionRejection> {
        self.route(&key).pending_approvals(key).await
    }

    // fix-webui-qa-defects-round5 1.1（D2）：待执行队列管理面按 key 转发到
    // 承载子后端（内嵌形态即 acp 桥的 InProcessBackend）。此前三者落入
    // trait 默认实现恒返 Unavailable——裸 core 内嵌 WebUI 的排队重排/移除
    // 恒 503 的根因。native 会话无队列：转发后落其诚实类型化失败
    // （pending 空表 / remove·move 的 Unavailable），不在此层另造说辞。
    async fn pending(&self, key: ChannelKey) -> Result<Vec<PendingSubmission>, SessionRejection> {
        self.route(&key).pending(key).await
    }

    async fn remove_pending(
        &self,
        key: ChannelKey,
        pending_id: u64,
    ) -> Result<Vec<PendingSubmission>, SessionRejection> {
        self.route(&key).remove_pending(key, pending_id).await
    }

    async fn move_pending(
        &self,
        key: ChannelKey,
        pending_id: u64,
        to_index: usize,
    ) -> Result<Vec<PendingSubmission>, SessionRejection> {
        self.route(&key)
            .move_pending(key, pending_id, to_index)
            .await
    }

    /// 会话命名（fix-webui-approval-restore-and-session-identity 5.1）：按 key
    /// 分发到归属执行体后端。
    async fn set_session_label(
        &self,
        key: ChannelKey,
        label: Option<String>,
    ) -> Result<(), SessionRejection> {
        self.route(&key).set_session_label(key, label).await
    }

    async fn cancel(&self, key: ChannelKey) -> Result<(), SessionRejection> {
        self.route(&key).cancel(key).await
    }

    async fn set_session_model(
        &self,
        key: ChannelKey,
        model_id: String,
    ) -> Result<(), SessionRejection> {
        // wire-webui-sebas-agent-e2e：按 key 分发。原生 key 路由到内核，
        // ACP key 走既有 InProcessBackend 的 Out::SendAcp SetModel。
        self.route(&key).set_session_model(key, model_id).await
    }

    /// （add-agent-mode-selection）按 key 分发：ACP key 走 InProcessBackend
    /// 的 `Out::SendAcp SetMode`（claude 驱动运行时切换）；native key 落到
    /// 内核后端的诚实不可用（native 不承载 mode）。
    async fn set_session_mode(
        &self,
        key: ChannelKey,
        mode: String,
    ) -> Result<(), SessionRejection> {
        self.route(&key).set_session_mode(key, mode).await
    }

    async fn turns(&self, key: ChannelKey, from: u64) -> Result<Vec<TurnEntry>, SessionRejection> {
        self.route(&key).turns(key, from).await
    }

    async fn reachability(&self) -> Reachability {
        // 整体可达性 = session authority（core）是否可达，跟 acp 侧一致；
        // 某个执行体自身不可用（如 native 缺凭据）不是"core 不可达"，
        // 由 execution_bodies 逐体如实上报，不拉低整体门禁误伤 acp。
        self.acp.reachability().await
    }

    async fn execution_bodies(
        &self,
    ) -> Option<Vec<sebas_webui::session_backend::ExecutionBodyStatus>> {
        // A1.1：三类不可达对逐体上报同义——body 不可用，cause 原样透传。
        let to_body = |name: &str, r: Reachability| match r {
            Reachability::Reachable => sebas_webui::session_backend::ExecutionBodyStatus {
                name: name.into(),
                ok: true,
                cause: None,
            },
            Reachability::StartupFailed { cause }
            | Reachability::AuthRejected { cause }
            | Reachability::Disconnected { cause } => {
                sebas_webui::session_backend::ExecutionBodyStatus {
                    name: name.into(),
                    ok: false,
                    cause: Some(cause),
                }
            }
        };
        let acp = to_body("acp", self.acp.reachability().await);
        // （embed-pi-agent-runtime 4.5）内置槽位是进程内 embedded pi：可达性
        // 只看 provider 注册表（至少一个 provider 能解析 endpoint + key），
        // 不探测二进制、不跑 `pi auth check`；不可达 cause 指向 Settings →
        // Models。不再读 `NativeAgentBackend::reachability`（内核凭据维度已从
        // 内置槽位消失）。
        let native = self.native_body().await;
        Some(vec![acp, native])
    }

    fn permission_requests(&self) -> Option<broadcast::Receiver<PermissionNotice>> {
        Some(self.notices.subscribe())
    }

    async fn answer_permission(&self, request_id: &str, decision: PermissionDecision) -> bool {
        if self
            .native
            .answer_permission(request_id, decision.clone())
            .await
        {
            return true;
        }
        self.acp.answer_permission(request_id, decision).await
    }
}

/// bash 沙箱档位解析（design N2 配置面）。
fn agent_sandbox_mode() -> SandboxMode {
    match std::env::var("SEBAS_AGENT_BASH_SANDBOX").as_deref() {
        Ok("firewall") => SandboxMode::Firewall,
        _ => SandboxMode::Auto,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sebas_acp::session::{DriverCommand, DriverEvent, Decision};
    use sebas_llm::fake::FakeLlmClient;
    use sebas_channels::ChannelKey;
    use sebas_dispatch::engine::Out;
    use sebas_dispatch::state::{Mapping, SessionMap};

    /// 测试装配：注入的 LLM + 六件套工具面 + 共享审批枢纽（策略默认 Ask）。
    fn assembly(llm: FakeLlmClient) -> Arc<KernelAssembly> {
        KernelAssembly::new(
            Arc::new(llm),
            Toolset::six(Duration::from_secs(10), SandboxMode::Firewall).into_tools(),
            Duration::from_secs(10),
            SandboxMode::Firewall,
            "claude-sonnet-4-5",
        )
    }

    fn manager() -> Arc<KernelAssembly> {
        // 脚本化：先破坏面 bash（→ Ask），再收尾文本。
        assembly(FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "t1",
                "bash",
                serde_json::json!({"command": "rm -rf build"}),
            )]),
            FakeLlmClient::say("gated call was approved"),
        ]))
    }

    /// 注册表源的装配面：初值是死槽，来源为 `Registry`（`refresh()` 会重读
    /// 注册表）。测试不依赖真实状态库——槽位由用例显式 `apply_provider` 决定。
    fn registry_assembly() -> Arc<KernelAssembly> {
        KernelAssembly::build(
            crate::provider_slot::ProviderSlot::unavailable(),
            crate::provider_slot::ProviderSource::Registry,
            Toolset::six(Duration::from_secs(10), SandboxMode::Firewall).into_tools(),
            Duration::from_secs(10),
            SandboxMode::Firewall,
            SessionMode::Ask,
        )
    }

    /// （own-sebas-agent 5.4 修复）注入装配的 `refresh()` 是**无操作**：不读
    /// 注册表、不覆盖注入的客户端——测试与宿主自读注册表的装配绝不被空注册
    /// 表打死；注入的 fake 仍驱动回合。
    #[tokio::test]
    async fn injected_assembly_refresh_is_a_noop() {
        let assembly = plain_manager();
        assert_eq!(assembly.unavailable_cause(), None);
        assert_eq!(
            assembly.available_models(),
            vec!["claude-sonnet-4-5".to_string()]
        );
        assert_eq!(assembly.default_model(), "claude-sonnet-4-5");

        // 无注册表在场也必须是 no-op（不得把注入装配打成不可达）。
        assembly.refresh().await;

        assert_eq!(
            assembly.unavailable_cause(),
            None,
            "refresh 不得把注入装配打死"
        );
        assert_eq!(
            assembly.available_models(),
            vec!["claude-sonnet-4-5".to_string()]
        );
        assert_eq!(assembly.default_model(), "claude-sonnet-4-5");

        // 注入的 fake 仍绑定在槽位上：一整轮照常跑出脚本化回答。
        let backend = NativeAgentBackend::with_assembly(assembly);
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("injected assembly still spawns");
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let turns = backend.turns(key.clone(), 0).await.unwrap();
                if turns.iter().any(|t| t.content.contains("turn answer")) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        assert!(
            turns.iter().any(|t| t.content.contains("turn answer")),
            "injected fake LLM must still drive the turn: {turns:?}"
        );
        backend.close(key).await.unwrap();
    }

    /// （own-sebas-agent 5.4 修复）注册表源的活槽位整体替换：空注册表（死槽
    /// + 操作者语言 cause）↔ 可解析 provider（模型面 / 默认模型就位、可派生
    /// 会话）。
    #[tokio::test]
    async fn registry_sourced_slot_tracks_apply_provider() {
        let assembly = registry_assembly();

        // 空注册表：死槽 + 操作者语言 cause，无模型面。
        assembly.apply_provider(None);
        assert_eq!(
            assembly.unavailable_cause().as_deref(),
            Some(crate::provider_resolution::SEBAS_NO_PROVIDER_CAUSE)
        );
        assert!(assembly.available_models().is_empty());
        assert_eq!(assembly.default_model(), "");

        // 可解析 provider：整体替换为端点 + 凭据 + 模型面。
        assembly.apply_provider(Some(crate::provider_resolution::ResolvedProvider {
            name: "deepseek".into(),
            base_url: "https://api.deepseek.com/anthropic".into(),
            api_key: "sk-ds".into(),
            default_model: "ds-chat".into(),
            available_models: vec!["ds-chat".into(), "ds-reasoner".into()],
            fake: false,
        }));

        assert_eq!(assembly.unavailable_cause(), None);
        assert_eq!(
            assembly.available_models(),
            vec!["ds-chat".to_string(), "ds-reasoner".to_string()]
        );
        assert_eq!(assembly.default_model(), "ds-chat");

        // 槽位可派生会话：模型单元即解析出的默认模型（不跑回合、不碰网络）。
        let ws = tempfile::tempdir().unwrap();
        let (_agent, model_cell) = assembly.session_agent(ws.path().to_path_buf());
        assert_eq!(
            *model_cell.lock().unwrap_or_else(|e| e.into_inner()),
            "ds-chat"
        );
    }

    /// （own-sebas-agent 5.4 修复）spawn 与可用性同源：启动时注册表为空 →
    /// `open_session` 以 typed cause 拒绝；操作者随后把 provider 写进注册表，
    /// 下一次 spawn 重读即放行——无需重启。
    #[tokio::test]
    async fn open_session_rechecks_registry_after_provider_registration() {
        // 空注册表（内存引擎，无网络、无真实状态库）。
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let assembly = registry_assembly();
        let backend = NativeAgentBackend::with_assembly(assembly.clone());

        // 空注册表 → 执行体不可用，cause 是操作者语言。
        let rejected = backend
            .open_session(String::new(), None, None, SessionMode::Ask, None)
            .await
            .expect_err("空注册表必须拒绝");
        match rejected {
            SessionRejection::BackendUnavailable { backend, cause } => {
                assert_eq!(backend, "sebas");
                assert_eq!(cause, crate::provider_resolution::SEBAS_NO_PROVIDER_CAUSE);
            }
            other => panic!("expected BackendUnavailable, got {other:?}"),
        }

        // 操作者经写路径注册 provider → 下一次 spawn 重读注册表即放行（空
        // prompt = 占位创建，不开轮、不碰网络）。
        let engine = sebas_dispatch::state_store::engine().expect("memory engine installed");
        sebas_dispatch::state_store::providers_mutation(
            engine,
            &serde_json::json!({
                "op": "put",
                "name": "deepseek",
                "item": {
                    "base_url": "https://api.deepseek.com/anthropic",
                    "api_key": "sk-ds",
                    "models": ["ds-chat"],
                },
            }),
        )
        .await
        .expect("register provider");
        let key = backend
            .open_session(String::new(), None, None, SessionMode::Ask, None)
            .await
            .expect("注册 provider 后必须可建会话");
        assert_eq!(key.channel_str(), "feishu");
        assert_eq!(assembly.default_model(), "ds-chat", "槽位跟随注册表");
        backend.close(key).await.unwrap();
    }

    #[tokio::test]
    async fn native_spawn_prompts_and_permission_round_trips() {
        let backend = NativeAgentBackend::with_assembly(manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");

        // 审查卡流：拿到 request_id 后回填 allow-once。
        let mut notices = backend.permission_requests().expect("native has notices");
        let notice = tokio::time::timeout(Duration::from_secs(10), notices.recv())
            .await
            .expect("notice timeout")
            .expect("notice");
        assert_eq!(notice.tool_name, "bash");
        // 会话键是 canonical URL-safe 编码形（webui 路由/turn 流/ACP 通路的
        // 同一 wire 形，webui-ws-rpc 契约）；JSON 字符串形会让 review-card
        // 的精确匹配永远丢弃 native 审批卡。
        assert_eq!(
            notice.session_id,
            sebas_channels::key::encode_session_key(&key),
            "session id is the canonical encoded key"
        );
        assert!(
            notice.session_id.starts_with("feishu%00agent-"),
            "native notice session_id must be the URL-safe encoded shape, got {:?}",
            notice.session_id
        );
        // 泊车审批读模型：决策前枚举到该请求，决策投递后清空。
        let parked = backend
            .pending_approvals(key.clone())
            .await
            .expect("read model");
        assert_eq!(parked.len(), 1, "the gated call is parked");
        assert_eq!(parked[0].request_id, notice.request_id);
        assert_eq!(parked[0].tool_name, "bash");
        assert!(
            backend
                .answer_permission(&notice.request_id, PermissionDecision::AllowOnce)
                .await,
            "answer must reach the pending request"
        );
        let parked = backend
            .pending_approvals(key.clone())
            .await
            .expect("read model");
        assert!(
            parked.is_empty(),
            "answered request must leave the registry"
        );

        // turn 收尾后的 transcript：策略事件 + 完成文本可见。
        let deadline = Duration::from_secs(10);
        let _ = tokio::time::timeout(deadline, async {
            loop {
                let turns = backend.turns(key.clone(), 0).await.unwrap();
                let joined: String = turns.iter().map(|t| t.content.clone()).collect();
                if joined.contains("gated call was approved") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;

        // turns：transcript 里能看到审批与工具痕迹。
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        let joined: String = turns.iter().map(|t| t.content.clone()).collect();
        assert!(
            joined.contains("bash"),
            "tool trace in transcript: {joined}"
        );
        assert!(
            joined.contains("policy"),
            "policy event in transcript: {joined}"
        );
        assert!(
            joined.contains("gated call was approved"),
            "completion text in transcript: {joined}"
        );

        // close 后 sessions 清空。
        assert!(backend.close(key).await.is_ok());
        assert!(backend.snapshot().await.is_empty());
    }

    // （session-slash-commands 2.3）native 路径确认：AgentEvent 词汇不动、
    // native 会话快照的命令表恒空——composer 据此不渲染命令面板、`/` 前缀
    // 按普通文本放行（诚实退化）。
    #[tokio::test]
    async fn native_session_snapshot_has_no_command_surface() {
        let backend = NativeAgentBackend::with_assembly(manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        let info = backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("native session in snapshot");
        assert!(
            info.available_commands.is_empty(),
            "native sessions must never advertise commands: {:?}",
            info.available_commands
        );
        backend.close(key).await.unwrap();
    }

    /// 纯文本脚本 manager：一回合一段收尾文本，无工具、无审批卡。
    fn plain_manager() -> Arc<KernelAssembly> {
        assembly(FakeLlmClient::scripted(vec![FakeLlmClient::say(
            "turn answer",
        )]))
    }

    async fn info_for(backend: &NativeAgentBackend, key: &ChannelKey) -> SessionInfo {
        backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == *key)
            .expect("native session in snapshot")
    }

    /// （fix-webui-qa-round11 1.2，design D1）native 生命周期真值回填：
    /// 开轮 → 卡相位 OnIt（`SessionStatus::derive` 读 Working、turn_engaged
    /// 真——composer 停止钮的数据源）；正常结束 → Done；首条消息落命名锚
    /// 且后续消息绝不移动它。派生保持 `SessionStatus::derive` 单点。
    #[tokio::test]
    async fn native_session_backfills_card_phase_and_title() {
        let backend = NativeAgentBackend::with_assembly(plain_manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn(
                "first message".into(),
                Some(ws.path().to_string_lossy().into()),
            )
            .await
            .expect("spawn");

        // 开轮即 OnIt：spawn 返回后快照读 Working（不是 Queued）。
        let info = info_for(&backend, &key).await;
        assert_eq!(info.phase, Some(CardPhase::OnIt), "spawn 开轮即 OnIt");
        assert_eq!(info.status, sebas_domain::session::SessionPhase::Active);
        assert_eq!(
            sebas_webui::models::SessionStatus::derive(&info.status, info.phase.as_ref()),
            sebas_webui::models::SessionStatus::Working,
        );
        assert!(info.turn_engaged, "在飞事实随开轮置真（停止钮数据源）");
        assert_eq!(
            info.first_prompt_preview.as_deref(),
            Some("first message"),
            "首条消息即命名锚"
        );

        // 回合正常结束 → Done、在飞复位；命名锚不动。
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if info_for(&backend, &key).await.phase == Some(CardPhase::Done) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("turn must settle to Done");
        let info = info_for(&backend, &key).await;
        assert_eq!(
            sebas_webui::models::SessionStatus::derive(&info.status, info.phase.as_ref()),
            sebas_webui::models::SessionStatus::Done,
            "native 会话结束后 derive 单点读 Done"
        );
        assert!(!info.turn_engaged, "终态在飞复位");
        assert_eq!(info.first_prompt_preview.as_deref(), Some("first message"));

        // 第二条消息：开新一轮（回 OnIt），命名锚仍是首条。
        backend
            .message(key.clone(), "second message".into())
            .await
            .expect("message");
        let info = info_for(&backend, &key).await;
        assert_eq!(info.phase, Some(CardPhase::OnIt));
        assert!(info.turn_engaged);
        assert_eq!(
            info.first_prompt_preview.as_deref(),
            Some("first message"),
            "后续消息绝不移动命名锚"
        );
        backend.close(key).await.unwrap();
    }

    /// 占位创建（空 prompt）诚实呈 Queued（无相位、未命名、不在飞）；
    /// 首条 `message()` 落相位与命名锚——rail/历史/计数不再被恒空输入钉死。
    #[tokio::test]
    async fn placeholder_native_session_stays_queued_until_first_message() {
        let backend = NativeAgentBackend::with_assembly(plain_manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn(String::new(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");

        let info = info_for(&backend, &key).await;
        assert_eq!(info.phase, None, "占位创建无回合 → 无卡相位");
        assert_eq!(
            sebas_webui::models::SessionStatus::derive(&info.status, info.phase.as_ref()),
            sebas_webui::models::SessionStatus::Queued,
        );
        assert!(!info.turn_engaged);
        assert!(info.first_prompt_preview.is_none(), "尚无消息 → 未命名");

        backend
            .message(key.clone(), "hello".into())
            .await
            .expect("message");
        let info = info_for(&backend, &key).await;
        assert_eq!(info.phase, Some(CardPhase::OnIt));
        assert_eq!(
            sebas_webui::models::SessionStatus::derive(&info.status, info.phase.as_ref()),
            sebas_webui::models::SessionStatus::Working,
        );
        assert_eq!(info.first_prompt_preview.as_deref(), Some("hello"));
        backend.close(key).await.unwrap();
    }

    // rail-declutter-unread 1.1（native 侧）：msg_count 在 transcript flush
    // 处累计——一回合的流式正文（一次 flush）计 1，工具痕迹（📖/✓）不计；
    // 第二回合再 +1。badge 数据源的单测钉住口径。
    #[tokio::test]
    async fn native_msg_count_counts_reply_flushes_not_tool_noise() {
        let backend = NativeAgentBackend::with_assembly(manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");

        // 回合一：bash 工具调用（gated，先放行；2 条痕迹）+ 收尾文本（1 次
        // flush）。
        let mut notices = backend.permission_requests().expect("native has notices");
        let notice = tokio::time::timeout(Duration::from_secs(10), notices.recv())
            .await
            .expect("notice timeout")
            .expect("notice");
        assert!(
            backend
                .answer_permission(&notice.request_id, PermissionDecision::AllowOnce)
                .await,
            "decision must reach the pending request"
        );
        let deadline = Duration::from_secs(10);
        let _ = tokio::time::timeout(deadline, async {
            loop {
                let turns = backend.turns(key.clone(), 0).await.unwrap();
                let joined: String = turns.iter().map(|t| t.content.clone()).collect();
                if joined.contains("gated call was approved") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        let info = backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("native session in snapshot");
        // fold-tool-calls-into-process-tree 3.3：工具痕迹升为一等 tool 条目
        // 后，`count_chat_messages` 对它与 ACP 面同口径——tool 不计数但打断
        // markdown 连续段。段落变为：⏳ 审批痕迹一段 + 🛡 策略痕迹与收尾正文
        // 一段 = 2（工具痕迹自身恒 0——「tool traces must not add」不回归；
        // 增量来自 markdown 段被 tool 打断，非工具计数）。
        assert_eq!(
            info.msg_count, 2,
            "tool traces add nothing; the approval trace and the policy+reply run count one each"
        );

        backend.close(key).await.unwrap();
    }

    #[tokio::test]
    async fn dual_routes_on_backend_hint_and_prefix() {
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let dual = DualSessionBackend::new(acp, NativeAgentBackend::with_assembly(manager()));
        // （own-sebas-agent 5.1）agent=native 跑进程内内核：新会话落
        // feishu/agent-* 形态（与 webui 的 native 会话同一 key 空间）。
        let key = dual
            .spawn_with(
                "go".into(),
                None,
                "sebas",
                Some("m-spawn".into()),
                None,
                None,
                None,
            )
            .await
            .expect("spawn native");
        assert!(
            DualSessionBackend::is_native(&key),
            "native 新会话必须是 feishu/agent-* 形态: {:?}",
            key.reference
        );
        assert_eq!(key.channel_str(), "feishu", "native 新会话走 feishu 通道");
        // 默认（无 hint）→ acp 路径：agent 前缀之外的 key。
        // D2：agent 必填——"claude" 在测试配置中不存在，但词汇合法；路由
        // 到 acp 侧（key 非 native 前缀即为断言点）。
        let acp_key = dual
            .spawn_with("hi".into(), None, "claude", None, None, None, None)
            .await
            .expect("spawn acp");
        assert!(!DualSessionBackend::is_native(&acp_key));
    }

    /// legacy `agent-*` key 仍按前缀路由到内核（resume/归档读路径），
    /// 新建 native 会话也落同一 key 空间（own-sebas-agent 5.1）。
    #[tokio::test]
    async fn legacy_native_key_still_routes_to_kernel() {
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let native = NativeAgentBackend::with_assembly(manager());
        let dual = DualSessionBackend::new(acp, native.clone());
        // legacy key：在 native 后端上真实建会话（模拟既有内核会话）。
        let legacy = native
            .spawn("legacy".into(), None)
            .await
            .expect("legacy kernel session");
        assert!(
            DualSessionBackend::is_native(&legacy),
            "legacy key 仍是 agent-*"
        );
        // 该 key 的 turns 从内核后端读（内核会话在双后端快照里可见）。
        let turns = dual.turns(legacy.clone(), 0).await.expect("kernel turns");
        assert!(
            turns
                .iter()
                .any(|t| t.kind == sebas_domain::session::TurnKind::Prompt)
        );
        assert!(
            dual.snapshot()
                .await
                .iter()
                .any(|s| s.channel_key() == legacy),
            "legacy 内核会话仍在快照"
        );
    }

    /// （embed-pi-agent-runtime 4.5）内置槽位可达性按 provider 注册表判定：
    /// 空注册表 → ok=false 且 cause 指向 Settings → Models（不提安装 / 二进制
    /// / env 变量名）；有可解析 endpoint+key 的 provider → ok=true 且无 cause。
    #[tokio::test]
    async fn native_body_follows_provider_presence() {
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let native = NativeAgentBackend::with_assembly(manager());

        // 空注册表 → 不可达 + 配置面 cause。
        {
            let _engine = sebas_dispatch::test_engine::install_fresh();
            let dual = DualSessionBackend::new(acp.clone(), native.clone());
            let bodies = dual.execution_bodies().await.unwrap();
            let native_body = bodies.iter().find(|b| b.name == "sebas").unwrap();
            assert!(!native_body.ok, "空注册表 → native 不可达: {native_body:?}");
            let cause = native_body.cause.as_deref().unwrap_or_default();
            assert_eq!(cause, crate::provider_resolution::SEBAS_NO_PROVIDER_CAUSE);
            assert!(!cause.contains("安装"), "cause 不提安装面: {cause}");
            assert!(!cause.contains("pi 未安装"), "cause 不提二进制: {cause}");
            assert!(
                !cause.contains("SEBAS_AGENT_PROVIDER_API_KEY"),
                "cause 不含 env 标识: {cause}"
            );
        }

        // 有可解析 provider → 可达、无 cause。
        {
            let mut providers = std::collections::BTreeMap::new();
            providers.insert(
                "deepseek".to_string(),
                serde_json::json!({
                    "base_url": "https://api.deepseek.com/anthropic",
                    "api_key": "sk-ds-ready",
                    "models": ["ds-chat"],
                })
                .as_object()
                .cloned()
                .expect("provider item is a JSON object"),
            );
            let state = sebas_dispatch::state_store::PersistedState {
                providers,
                default_selection: Some(sebas_domain::provider::DefaultSelection::new(
                    "deepseek",
                )),
                ..Default::default()
            };
            let (_engine, _guard) = sebas_dispatch::test_engine::install_fresh_with(state);
            let dual = DualSessionBackend::new(acp, native);
            let bodies = dual.execution_bodies().await.unwrap();
            let native_body = bodies.iter().find(|b| b.name == "sebas").unwrap();
            assert!(
                native_body.ok,
                "有可解析 provider → native 可达: {native_body:?}"
            );
            assert!(
                native_body.cause.is_none(),
                "可达时无 cause: {native_body:?}"
            );
        }
    }

    // wire-webui-sebas-agent-e2e 2.2 / make-pi-the-builtin-agent 1.1：
    // set_session_model 按 key 分发——**legacy** native key（feishu/agent-*）
    // 命中内核（override 反映在快照 current_model），unknown key 返回 typed
    // rejection；新建 native 会话走 web key（ACP 侧 pi），不再进内核。
    #[tokio::test]
    async fn dual_set_session_model_routes_legacy_native_key_and_rejects_unknown() {
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let native = NativeAgentBackend::with_assembly(manager());
        let dual = DualSessionBackend::new(acp, native.clone());

        // legacy native key：直接在内核后端建会话（模拟既有内核会话）。
        let ws = tempfile::tempdir().unwrap();
        let key = native
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("legacy kernel session");
        assert!(DualSessionBackend::is_native(&key));
        let mut notices = dual.permission_requests().expect("dual has notices");
        let notice = tokio::time::timeout(Duration::from_secs(10), notices.recv())
            .await
            .expect("notice timeout")
            .expect("notice");
        assert!(
            dual.answer_permission(&notice.request_id, PermissionDecision::AllowOnce)
                .await,
            "decision must reach the pending request"
        );
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let turns = dual.turns(key.clone(), 0).await.unwrap();
                let joined: String = turns.iter().map(|t| t.content.clone()).collect();
                if joined.contains("gated call was approved") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;

        dual.set_session_model(key.clone(), "m-kernel".into())
            .await
            .expect("legacy native set_model must reach the kernel");
        let info = dual
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("native session in snapshot");
        assert_eq!(
            info.current_model.as_deref(),
            Some("m-kernel"),
            "override must show up in the session snapshot"
        );

        // unknown key（native 前缀但不存在）→ typed rejection，且不建会话。
        let bogus = ChannelKey::new("feishu", "agent-doesnotexist");
        match dual.set_session_model(bogus, "m-x".into()).await {
            Err(SessionRejection::UnknownSession { .. }) => {}
            other => panic!("expected UnknownSession, got {other:?}"),
        }
        assert_eq!(dual.snapshot().await.len(), 1, "no session may be created");
    }

    // fix-webui-qa-defects-round5 1.1：pending 管理面按 key 转发。acp 会话的
    // move/remove 到达 acp 桥（类型化 PendingRejected——转发前会落在复合层
    // 默认 Unavailable、WebUI 恒 503）；native 会话无队列，得到其诚实失败
    // （pending 空表 / remove·move 的 Unavailable）。
    #[tokio::test]
    async fn dual_pending_management_routes_by_key() {
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let dual = DualSessionBackend::new(acp, NativeAgentBackend::with_assembly(manager()));

        // acp 侧（web key 路由到 InProcessBackend）：未知会话/id 同形为
        // PendingRejected::Unknown（桥的类型化拒绝原样透传）。
        let acp_key = ChannelKey::new("web", "web-round5-pending");
        for op in [
            dual.remove_pending(acp_key.clone(), 7).await.err().unwrap(),
            dual.move_pending(acp_key.clone(), 7, 0)
                .await
                .err()
                .unwrap(),
        ] {
            assert!(
                matches!(op, SessionRejection::PendingRejected { .. }),
                "acp-hosted session must reach the acp bridge, got {op:?}"
            );
        }
        assert!(
            dual.pending(acp_key).await.unwrap().is_empty(),
            "acp-side pending read must come from the bridge, not a composite default"
        );

        // native 侧（fix-webui-qa-round8 2.2）：pending 管理面 = 宿主影子
        // 队列——未知会话一律类型化 UnknownSession（不再落 trait 默认的
        // Unavailable）；已存在会话无排队提交 = 空表。
        let native_key = ChannelKey::new("feishu", "agent-round5native");
        match dual.pending(native_key.clone()).await {
            Err(SessionRejection::UnknownSession { .. }) => {}
            other => panic!("unknown native session must reject, got {other:?}"),
        }
        for op in [
            dual.remove_pending(native_key.clone(), 7)
                .await
                .err()
                .unwrap(),
            dual.move_pending(native_key.clone(), 7, 0)
                .await
                .err()
                .unwrap(),
        ] {
            match &op {
                SessionRejection::UnknownSession { .. } => {}
                other => panic!("unknown native session must reject queue ops, got {other:?}"),
            }
        }
    }

    // workbench-agent-wire-fix D2：wire 词汇收紧后，旧 backend 值与非法
    // agent id 一律 typed rejection 且不建会话。
    #[tokio::test]
    async fn invalid_agent_values_reject_without_session() {
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let dual = DualSessionBackend::new(acp, NativeAgentBackend::with_assembly(manager()));

        // 词汇形式非法：driver 命名空间残留（acp:*）、空串。
        for agent in ["acp", "acp:claude", ""] {
            let err = dual
                .spawn_with("hi".into(), None, agent, None, None, None, None)
                .await
                .expect_err("legacy/empty agent value must reject");
            match &err {
                SessionRejection::BackendUnavailable { backend, .. } => {
                    assert_eq!(backend, agent);
                }
                other => panic!("expected BackendUnavailable, got {other:?}"),
            }
            assert!(
                err.to_string().contains("执行体不可用"),
                "wording must name the backend, not the core: {err}"
            );
        }
        // 占位创建同受校验；且全程未产生任何会话。
        assert!(
            dual.create_placeholder(None, "acp:claude", None, None, None, None)
                .await
                .is_err()
        );
        assert!(
            dual.snapshot().await.is_empty(),
            "no session may be created"
        );

        // 合法 agent id（含大小写敏感的普通 id、native）放行路由。
        for agent in ["opencode", "sebas"] {
            dual.spawn_with("hi".into(), None, agent, None, None, None, None)
                .await
                .unwrap_or_else(|e| panic!("agent {agent:?} must route: {e}"));
        }
    }

    // （own-sebas-agent 5.1）内置槽位跑进程内内核：native spawn 建 feishu
    // `agent-*` 会话（不再是 ACP 侧 web key）；`execution_bodies` 的 native
    // 条目仍按 provider 注册表判定（空注册表 → 不可达 + 配置面 cause）。
    #[tokio::test(flavor = "multi_thread")]
    async fn native_slot_runs_on_kernel_and_body_follows_provider_registry() {
        // 空 provider 注册表：native 条目必须如实不可达、cause 指向配置面。
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let native = NativeAgentBackend::with_assembly(manager());
        let dual = DualSessionBackend::new(acp, native);

        // 注入的内核装配面凭据齐全 → spawn 成功，落到 feishu 内核会话。
        let key = dual
            .spawn_with("hi".into(), None, "sebas", None, None, None, None)
            .await
            .expect("native must spawn a kernel session");
        assert_eq!(key.channel_str(), "feishu", "native 新会话走 feishu 通道");
        assert!(
            DualSessionBackend::is_native(&key),
            "native 会话键是 agent-* 前缀: {:?}",
            key.reference
        );

        // execution_bodies 的 native 条目按 provider 注册表判定：空注册表 →
        // 不可达且 cause 指向 Settings → Models。
        let bodies = dual.execution_bodies().await.unwrap();
        let native_body = bodies.iter().find(|b| b.name == "sebas").unwrap();
        assert!(!native_body.ok, "空注册表 → native 不可达: {native_body:?}");
        let cause = native_body.cause.as_deref().unwrap_or_default();
        assert_eq!(
            cause,
            crate::provider_resolution::SEBAS_NO_PROVIDER_CAUSE,
            "cause 指向配置面"
        );
        assert!(
            !cause.contains("SEBAS_AGENT_PROVIDER_API_KEY"),
            "native 条目的 cause 不再提内核 env: {cause}"
        );
    }

    /// 出站接收端必须保活：router 发送在通道关闭时会 panic。
    async fn make_router() -> sebas_dispatch::DispatchHandle {
        let (router, mut out_rx) =
            sebas_dispatch::DispatchHandle::new(sebas_dispatch::SessionMap::new());
        tokio::spawn(async move { while out_rx.recv().await.is_some() {} });
        router
    }

    /// acp 会话权限经 dual 后端往返：acp 后端转出 PermissionNotice，dual 的
    /// `answer_permission` 先试 native（无匹配 → false）再回退到 acp（活路径），
    /// 最终经 `Out::SendAcp` 回路由出 `PermissionReply`。
    #[tokio::test]
    async fn acp_permission_round_trips_through_dual_backend() {
        let map = SessionMap::new();
        let key = ChannelKey::feishu("oc_dual", None);
        map.insert(key.clone(), Mapping::active("s1"))
            .await
            .unwrap();
        let (router, mut out_rx) = sebas_dispatch::DispatchHandle::new(map);

        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(router.clone()),
        );
        let dual =
            DualSessionBackend::new(acp.clone(), NativeAgentBackend::with_assembly(manager()));

        // 订阅 acp 后端审查卡流，再触发权限请求。
        let mut notices = acp.permission_requests().expect("acp has notices");
        router
            .dispatch_acp_event(DriverEvent::PermissionRequest {
                session_id: "s1".into(),
                request_id: "claude:toolu_dual".into(),
                tool_name: "Bash".into(),
                args: serde_json::json!({"cmd": "ls"}),
            })
            .await;

        let notice = tokio::time::timeout(Duration::from_secs(5), notices.recv())
            .await
            .expect("notice timeout")
            .expect("notice");
        assert_eq!(notice.request_id, "claude:toolu_dual");

        // dual.answer_permission：native 无匹配 → acp 回退命中（返回 true）。
        assert!(
            dual.answer_permission(&notice.request_id, PermissionDecision::AllowOnce)
                .await,
            "acp fallback must answer the pending request"
        );

        // 回路由：排掉权限卡（SendCard）后取到 PermissionReply。
        let reply = loop {
            let got = tokio::time::timeout(Duration::from_millis(500), out_rx.recv())
                .await
                .expect("permission reply not received in time")
                .expect("channel closed");
            if matches!(got, Out::SendAcp { .. }) {
                break got;
            }
        };
        match reply {
            Out::SendAcp {
                cmd:
                    DriverCommand::PermissionReply {
                        request_id,
                        decision,
                        ..
                    },
                ..
            } => {
                assert_eq!(request_id, "claude:toolu_dual");
                assert!(matches!(decision, Decision::AllowOnce));
            }
            other => panic!("expected SendAcp PermissionReply, got {other:?}"),
        }
    }

    // ── fix-webui-streaming-liveness 2.1：pump 期间可见增量事件 ────────────

    /// 一轮两段文本的脚本 turn：kernel 逐段回调 TextDelta，宿主 pump 逐条
    /// 落账并广播 turn 事件。
    fn two_chunk_turn() -> sebas_llm::LlmTurn {
        sebas_llm::LlmTurn {
            content: vec![
                sebas_llm::ContentBlock::Text {
                    text: "chunk one ".into(),
                },
                sebas_llm::ContentBlock::Text {
                    text: "chunk two".into(),
                },
            ],
            stop_reason: sebas_llm::StopReason::EndTurn,
            // （add-local-usage-statistics 3.1）脚本 turn 不上报 usage（全
            // None = 只计请求数的诚实形态）。
            usage: Default::default(),
        }
    }

    #[tokio::test]
    async fn native_pump_streams_turn_events_during_the_turn() {
        // D2：delta 落账即广播——两段文本作为**独立帧**先于回合收尾标记
        // （🗒 turn summary，kernel 回合结束才发）到达，position 单调、内容与
        // transcript 一致（文本不再攒到回合边界整块 flush——旧实现下两段会
        // 合成收尾时刻的一条整块条目，turn 流压根不存在）。
        let manager = assembly(FakeLlmClient::scripted(vec![two_chunk_turn()]));
        let backend = NativeAgentBackend::with_assembly(manager);
        // 先订阅 turn 流，再 spawn（broadcast 只转发订阅后的事件）。
        let mut turns = backend.subscribe_turn_events();
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");

        let deadline = Duration::from_secs(10);
        let mut streamed: Vec<TurnEntry> = Vec::new();
        loop {
            let event = tokio::time::timeout(deadline, turns.recv())
                .await
                .expect("event timeout")
                .expect("turn stream open");
            for entry in event.entries {
                let is_summary = entry.content.contains("turn summary");
                streamed.push(entry);
                if is_summary {
                    // 回合收尾标记到达：流式窗口结束。
                    break;
                }
            }
            if streamed.iter().any(|e| e.content.contains("turn summary")) {
                break;
            }
        }

        // 两段文本 = 两条独立 turn 事件，先于收尾标记到达。汇总行只钉前缀：
        // 耗时字段随机器负载波动（0/1ms），精确匹配会间歇性翻红。
        // （fix-webui-qa-round8 2.1）spawn 的 prompt 条目先行（position 0），
        // 两段正文增量与其后各后移一位。
        let contents: Vec<&str> = streamed.iter().map(|e| e.content.as_str()).collect();
        assert_eq!(
            &contents[..3],
            &["go", "chunk one ", "chunk two"],
            "prompt first, then deltas as separate live entries: {streamed:?}"
        );
        assert!(
            contents[3].starts_with("🗒 turn summary — 1 model calls, 0 tools, ")
                && contents[3].ends_with("ms"),
            "turn-end marker content unexpected: {streamed:?}"
        );
        assert_eq!(
            streamed.iter().map(|e| e.position).collect::<Vec<_>>(),
            vec![0, 1, 2, 3],
            "positions assigned monotonically"
        );

        // transcript（快照面）与 turn 流完全一致——同一段代码产出。
        let snapshotted = backend.turns(key.clone(), 0).await.unwrap();
        assert_eq!(snapshotted, streamed, "turn stream == transcript");

        backend.close(key).await.unwrap();
    }

    // ── extend-test-model-scenarios 3.3/3.4：thinking 落账与零输出提示 ──────

    /// 一段 thinking + 一段正文的脚本 turn（`test/thinking` 的 wire 形状）。
    fn thinking_turn() -> sebas_llm::LlmTurn {
        sebas_llm::LlmTurn {
            content: vec![
                sebas_llm::ContentBlock::Thinking {
                    thinking: "weighing the options".into(),
                },
                sebas_llm::ContentBlock::Text {
                    text: "final answer".into(),
                },
            ],
            stop_reason: sebas_llm::StopReason::EndTurn,
            usage: Default::default(),
        }
    }

    /// 收集一轮的 turn 流（到 turn summary 收尾标记为止）。
    async fn collect_turn(turns: &mut broadcast::Receiver<TurnStreamEvent>) -> Vec<TurnEntry> {
        let deadline = Duration::from_secs(10);
        let mut streamed: Vec<TurnEntry> = Vec::new();
        loop {
            let event = tokio::time::timeout(deadline, turns.recv())
                .await
                .expect("event timeout")
                .expect("turn stream open");
            let mut done = false;
            for entry in event.entries {
                if entry.content.contains("turn summary") {
                    done = true;
                }
                streamed.push(entry);
            }
            if done {
                return streamed;
            }
        }
    }

    fn backend_with(llm: FakeLlmClient) -> Arc<NativeAgentBackend> {
        NativeAgentBackend::with_assembly(assembly(llm))
    }

    /// （add-local-usage-statistics 3.1）快照 `usage` 如实携带：上报了 token
    /// 的回合把 summary 累计折算进 `SessionInfo.usage`（芯片形状）；从未上报
    /// 的会话保持 `None`（门控语义：不冒充全零）。
    #[tokio::test]
    async fn native_session_snapshot_carries_reported_usage_and_none_otherwise() {
        let backend = backend_with(FakeLlmClient::scripted(vec![
            FakeLlmClient::say_with_usage("done", 5, 8),
        ]));
        let mut turns = backend.subscribe_turn_events();
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        // 等回合收尾标记（🗒 summary 落账先于其 Updated 广播）。
        let deadline = Duration::from_secs(10);
        loop {
            let event = tokio::time::timeout(deadline, turns.recv())
                .await
                .expect("event timeout")
                .expect("turn stream open");
            if event
                .entries
                .iter()
                .any(|e| e.content.contains("turn summary"))
            {
                break;
            }
        }
        let snapshotted = backend.snapshot().await;
        let mine = snapshotted
            .iter()
            .find(|s| s.key == key.reference)
            .expect("native session in snapshot");
        let usage = mine
            .usage
            .as_ref()
            .expect("reported usage rides the snapshot");
        assert_eq!(
            usage.model.as_deref(),
            Some("claude-sonnet-4-5"),
            "reported model rides the snapshot"
        );
        assert_eq!(usage.total_input, 5);
        assert_eq!(usage.total_output, 8);

        // 对照组：无 usage 的回合，快照 usage 保持缺席。
        let backend2 = backend_with(FakeLlmClient::scripted(vec![two_chunk_turn()]));
        let mut turns2 = backend2.subscribe_turn_events();
        let ws2 = tempfile::tempdir().unwrap();
        let key2 = backend2
            .spawn("go".into(), Some(ws2.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        loop {
            let event = tokio::time::timeout(deadline, turns2.recv())
                .await
                .expect("event timeout")
                .expect("turn stream open");
            if event
                .entries
                .iter()
                .any(|e| e.content.contains("turn summary"))
            {
                break;
            }
        }
        let snapshotted = backend2.snapshot().await;
        let mine = snapshotted
            .iter()
            .find(|s| s.key == key2.reference)
            .expect("native session in snapshot");
        assert!(
            mine.usage.is_none(),
            "unreported session must not fake zeros: {:?}",
            mine.usage
        );
    }

    #[tokio::test]
    async fn native_pump_projects_thinking_as_its_own_entry() {
        // 3.3：thinking delta 落一条 `element_type = "thinking"` 条目（此前
        // 原生面直接丢弃），顺序在正文之前，且不计入可见回复段数。
        let backend = backend_with(FakeLlmClient::scripted(vec![thinking_turn()]));
        let mut turns = backend.subscribe_turn_events();
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");

        let streamed = collect_turn(&mut turns).await;
        let kinds: Vec<(&str, &str)> = streamed
            .iter()
            .map(|e| (e.element_type.as_str(), e.content.as_str()))
            .collect();
        // （fix-webui-qa-round8 2.1）spawn 的 prompt 条目先行，其后 thinking
        // 仍以独立条目先于正文落账。
        assert_eq!(
            &kinds[..3],
            &[
                ("markdown", "go"),
                ("thinking", "weighing the options"),
                ("markdown", "final answer")
            ],
            "thinking must land as its own entry before the text: {streamed:?}"
        );
        // 汇总行的耗时字段随机器负载波动（0/1ms），只钉前缀不钉 ms 值。
        let summary = kinds[3].1;
        assert!(
            kinds[3].0 == "markdown"
                && summary.starts_with("🗒 turn summary — 1 model calls, 0 tools, ")
                && summary.ends_with("ms"),
            "turn summary entry unexpected: {streamed:?}"
        );
        // 可见回复段数（派生口径）不数 thinking。
        let snapshotted = backend.turns(key.clone(), 0).await.unwrap();
        assert_eq!(snapshotted, streamed, "turn stream == transcript");
        backend.close(key).await.unwrap();
    }

    #[tokio::test]
    async fn native_pump_appends_zero_output_notice_for_a_silent_turn() {
        // 3.4：回合正常收尾但零可见输出 → 在收尾标记之前补一条 `notice`
        // 合成提示（与 ACP 引擎面同文案、同 element_type）。
        let silent = sebas_llm::LlmTurn {
            content: vec![],
            stop_reason: sebas_llm::StopReason::EndTurn,
            usage: Default::default(),
        };
        let backend = backend_with(FakeLlmClient::scripted(vec![silent]));
        let mut turns = backend.subscribe_turn_events();
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");

        let streamed = collect_turn(&mut turns).await;
        // （fix-webui-qa-round8 2.1）spawn 的 prompt 条目先行：通知与摘要各后移一位。
        assert_eq!(
            streamed.len(),
            3,
            "prompt, notice then summary: {streamed:?}"
        );
        assert_eq!(streamed[0].kind, sebas_domain::session::TurnKind::Prompt);
        assert_eq!(
            streamed[1].element_type,
            sebas_domain::vocabulary::TurnElementType::Notice
        );
        assert_eq!(streamed[1].position, 1);
        assert!(
            streamed[1].content.contains("回合已结束且无输出"),
            "notice text comes from the shared domain constant: {}",
            streamed[1].content
        );
        assert!(
            streamed[2].content.contains("turn summary"),
            "turn-end marker still lands after the notice: {streamed:?}"
        );
        // notice 不是可见回复段：本轮唯一计入的 markdown 是收尾摘要，notice
        // 贡献 0（`count_chat_messages` 跳过 notice）。
        let info = backend
            .session_info(&NativeAgentBackend::encode_key(&key))
            .await
            .expect("session info");
        assert_eq!(
            info.msg_count, 1,
            "only the turn-summary markdown counts; the notice adds no segment"
        );
        backend.close(key).await.unwrap();
    }

    #[tokio::test]
    async fn native_pump_skips_the_notice_when_the_turn_had_output() {
        // 3.4 对照面：有正文的正常回合不补 notice（避免把正常回合染成零输出）。
        let backend = backend_with(FakeLlmClient::scripted(vec![two_chunk_turn()]));
        let mut turns = backend.subscribe_turn_events();
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");

        let streamed = collect_turn(&mut turns).await;
        assert!(
            streamed
                .iter()
                .all(|e| e.element_type != sebas_domain::vocabulary::TurnElementType::Notice),
            "a turn with text must not carry a zero-output notice: {streamed:?}"
        );
        backend.close(key).await.unwrap();
    }

    /// fold-tool-calls-into-process-tree 3.2：webui 面的工具痕迹升为一等
    /// tool 条目——`element_type = "tool"` + 结构化标题（`Read · <path>`
    /// 形态）+ 调用/结果相等的 call id；且 `turn_visible_output` 记账语义
    /// 不变（`tool` 与 `markdown` 同在可见输出表：纯工具回合不补零输出
    /// notice）。
    #[tokio::test]
    async fn native_tool_traces_land_as_first_class_tool_entries() {
        let backend = backend_with(FakeLlmClient::scripted(vec![
            FakeLlmClient::call_tools(vec![(
                "tc-read-9",
                "read",
                serde_json::json!({"path": "src/lib.rs"}),
            )]),
            FakeLlmClient::say("done after read"),
        ]));
        let mut turns = backend.subscribe_turn_events();
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");

        let streamed = collect_turn(&mut turns).await;
        let tools: Vec<_> = streamed
            .iter()
            .filter(|e| e.element_type == sebas_domain::vocabulary::TurnElementType::Tool)
            .collect();
        assert_eq!(
            tools.len(),
            2,
            "call + result both land as tool entries: {streamed:?}"
        );
        assert_eq!(
            tools[0].tool_use_id.as_deref(),
            Some("tc-read-9"),
            "invocation carries the upstream call id"
        );
        assert_eq!(
            tools[0].title.as_deref(),
            Some("read · src/lib.rs"),
            "structured title reuses the dispatch key-order rule"
        );
        assert_eq!(
            tools[1].tool_use_id.as_deref(),
            Some("tc-read-9"),
            "result carries the pairing id"
        );
        assert_eq!(tools[1].title.as_deref(), Some("✓ read"));
        // 记账语义不变：本轮可见输出 = 工具条目（非空），收尾不得补零输出
        // notice（tool 与 markdown 同在可见输出表）。
        assert!(
            streamed
                .iter()
                .all(|e| e.element_type != sebas_domain::vocabulary::TurnElementType::Notice),
            "a tool-only turn is visible output, never zero-output: {streamed:?}"
        );
        backend.close(key).await.unwrap();
    }

    // ── fix-webui-streaming-liveness 2.2：webui 面 × IM 桥面对账 ───────────

    #[tokio::test]
    async fn native_transcript_parity_between_webui_face_and_im_bridge_face() {
        // 同一脚本（多段文本）分别经 webui 面（NativeAgentBackend pump）与
        // IM 桥面（native_dispatch_bridge → router turn_log）驱动，两侧
        // transcript 条目序列必须一致——spec「webui 面与 IM 面对流式粒度
        // SHALL 一致」的验收，钉住 2.1 改动的逐 delta 落账路径。
        //
        // 脚本刻意不含 gated 工具：⏳/🛡/🗒 审批与回合摘要是 webui 面独有
        // 的过程呈现（IM 桥的 pump 本就不渲染这些 AgentEvent，属既有呈现
        // 差异、不属流式粒度）；本对账钉的是内容生产路径（delta 落账）。
        let make_manager = || assembly(FakeLlmClient::scripted(vec![two_chunk_turn()]));

        // ── webui 面：spawn → 等收尾文本落账。
        let backend = NativeAgentBackend::with_assembly(make_manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("webui spawn");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let joined: String = backend
                    .turns(key.clone(), 0)
                    .await
                    .unwrap()
                    .iter()
                    .map(|e| e.content.clone())
                    .collect();
                if joined.contains("turn summary") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("webui turn must complete");
        let webui_turns = backend.turns(key.clone(), 0).await.unwrap();

        // ── IM 桥面：prompt → 等落账。
        use sebas_dispatch::native_bridge::NativeSessionBridge;
        let (router, mut out_rx) =
            sebas_dispatch::DispatchHandle::new(sebas_dispatch::state::SessionMap::new());
        tokio::spawn(async move { while out_rx.recv().await.is_some() {} });
        let bridge = crate::native_dispatch_bridge::DispatchNativeBridge::new(
            make_manager(),
            router.clone(),
        );
        let bridge_key = sebas_channels::ChannelKey::new("feishu", "agent-parity");
        bridge.clone().prompt(bridge_key.clone(), "go".into());
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if router.session_exists(&bridge_key).await {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("bridge session registered");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let turns = router
                    .session_turns(&bridge_key, 0)
                    .await
                    .unwrap_or_default();
                let joined: String = turns.iter().map(|e| e.content.clone()).collect();
                if joined.contains("chunk two") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("bridge turn must complete");
        let bridge_turns = router
            .session_turns(&bridge_key, 0)
            .await
            .unwrap_or_default();

        // ── 对账：两侧的流式内容条目（position/kind/element_type/content）
        // 全等；webui 面允许在此之外多出它独有的回合摘要呈现（🗒 SessionSummary，
        // IM 桥的 pump 本就不渲染该事件——既有呈现差异，不属流式粒度）。
        assert!(!webui_turns.is_empty(), "webui face must have transcript");
        // （fix-webui-qa-round8 2.1）webui 面独有操作者 prompt 条目（seed 等
        // 价，IM 桥的 pump 不渲染提交本身）——对账只比内容条目（kind=content）。
        let webui_content: Vec<&TurnEntry> = webui_turns
            .iter()
            .filter(|e| e.kind == sebas_domain::session::TurnKind::Content)
            .collect();
        // position 不进内容对账：webui 面的 prompt 条目让内容条目整体后移
        // 一位（两侧各自单调），其余（kind/element_type/content）逐条全等。
        let semantic_content =
            |e: &TurnEntry| (e.kind.clone(), e.element_type.clone(), e.content.clone());
        assert_eq!(
            webui_content[..bridge_turns.len()]
                .iter()
                .map(|e| semantic_content(e))
                .collect::<Vec<_>>(),
            bridge_turns
                .iter()
                .map(semantic_content)
                .collect::<Vec<_>>(),
            "webui face and IM bridge face must render identical streamed transcripts"
        );
        assert!(
            webui_content[bridge_turns.len()..]
                .iter()
                .all(|e| e.content.contains("turn summary")),
            "webui-only extras must be presentation traces only: {:?}",
            &webui_turns[bridge_turns.len()..]
        );

        backend.close(key).await.unwrap();
    }

    // ── fix-webui-qa-round8：native 转录补全 / 影子队列 / 模型留痕 / 取消中性 ──

    struct SlowTool;

    #[async_trait::async_trait]
    impl sebas_agent::tools::Tool for SlowTool {
        fn name(&self) -> &'static str {
            "slow"
        }
        fn description(&self) -> String {
            "slow stub for queue-window testing".into()
        }
        fn parameters(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {}})
        }
        async fn execute(
            &self,
            _input: serde_json::Value,
            _ctx: &sebas_agent::tools::ToolCtx,
        ) -> sebas_agent::ToolOutput {
            tokio::time::sleep(Duration::from_millis(400)).await;
            sebas_agent::ToolOutput::ok("slow-ok")
        }
    }

    /// 免审批（`allow` 模式）+ 慢工具：turn 1 卡在工具执行窗口，为影子
    /// 队列的「提交即记 → 终态推进」提供确定性在飞窗。
    fn slow_manager() -> Arc<KernelAssembly> {
        KernelAssembly::new_with_mode(
            Arc::new(FakeLlmClient::scripted(vec![
                FakeLlmClient::call_tools(vec![("t1", "slow", serde_json::json!({}))]),
                FakeLlmClient::say("turn1 done"),
                FakeLlmClient::say("turn2 done"),
                FakeLlmClient::say("turn3 done"),
            ])),
            vec![Arc::new(SlowTool)],
            Duration::from_secs(10),
            SandboxMode::Firewall,
            "claude-sonnet-4-5",
            SessionMode::Allow,
        )
    }

    async fn wait_until_content(backend: &NativeAgentBackend, key: &ChannelKey, needle: &str) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let turns = backend.turns(key.clone(), 0).await.unwrap();
                if turns.iter().any(|t| t.content.contains(needle)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("content deadline");
    }

    /// （2.1）native 会话转录为操作者提交渲染 prompt 条目：spawn 首条与
    /// message 追加都在回复之前（`kind = "prompt"`，内容 = 提交原文）。
    #[tokio::test]
    async fn native_transcript_renders_operator_prompts() {
        let backend = NativeAgentBackend::with_assembly(slow_manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn(
                "first message".into(),
                Some(ws.path().to_string_lossy().into()),
            )
            .await
            .expect("spawn");
        // spawn 同步落账：返回即可断言首条 prompt 条目。
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        assert_eq!(turns[0].kind, sebas_domain::session::TurnKind::Prompt);
        assert_eq!(turns[0].content, "first message");

        // 追加消息同样先落 prompt 条目（在飞窗口内提交）。
        backend
            .message(key.clone(), "second message".into())
            .await
            .unwrap();
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        assert!(
            turns
                .iter()
                .any(|t| t.kind == sebas_domain::session::TurnKind::Prompt
                    && t.content == "second message"),
            "the appended submission lands a prompt entry: {turns:?}"
        );
        backend.close(key).await.unwrap();
    }

    /// （2.2）影子队列三相：busy 提交即记入（pending 可见）→ 终态帧对账
    /// 推进（队头弹出）→ 会话终结清空（未知会话拒绝）。remove/move 的可用
    /// 子集一并在在飞窗内断言。
    #[tokio::test]
    async fn native_shadow_queue_records_advances_and_clears() {
        let backend = NativeAgentBackend::with_assembly(slow_manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        // 等 turn 1 进入慢工具窗口（transcript 出现工具痕迹即已开轮）。
        wait_until_content(&backend, &key, "slow").await;

        // 相位 1（记入）：在飞提交进入影子队列，快照 pending 非空、投递序。
        backend
            .message(key.clone(), "q-first".into())
            .await
            .unwrap();
        backend
            .message(key.clone(), "q-second".into())
            .await
            .unwrap();
        let view = backend.pending(key.clone()).await.expect("pending read");
        let texts: Vec<&str> = view.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, vec!["q-first", "q-second"], "投递序");
        let info = backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("native session in snapshot");
        assert_eq!(
            info.pending.len(),
            2,
            "SessionInfo.pending exposes the shadow queue"
        );

        // 可用子集：重排 + 移除。q-second 上移到队头，再移除它。
        let view = backend
            .move_pending(key.clone(), view[1].id, 0)
            .await
            .expect("move");
        assert_eq!(view[0].text, "q-second");
        let view = backend
            .remove_pending(key.clone(), view[0].id)
            .await
            .expect("remove");
        assert_eq!(view.len(), 1);
        assert_eq!(view[0].text, "q-first");
        // 未知 id → 类型化 Unknown。
        let err = backend
            .remove_pending(key.clone(), u64::MAX)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            SessionRejection::PendingRejected {
                reason: sebas_domain::session::PendingReason::Unknown
            }
        ));

        // 相位 2（推进）：turn 1 终态 + summary 落账后，pump 出队队头并投递
        // 内核（宿主驱动）——q-first 开轮执行，队列随之清空；被移除的
        // q-second 不再执行（其应答文本永不出现）。
        wait_until_content(&backend, &key, "turn1 done").await;
        wait_until_content(&backend, &key, "turn2 done").await;
        let view = backend.pending(key.clone()).await.expect("pending read");
        assert!(view.is_empty(), "terminal frames drain the shadow queue");
        // 被移除条目的执行否决：给足轮转时间后其应答仍不在转录里。
        tokio::time::sleep(Duration::from_millis(600)).await;
        let joined: String = backend
            .turns(key.clone(), 0)
            .await
            .unwrap()
            .iter()
            .map(|t| t.content.clone())
            .collect();
        assert!(
            !joined.contains("turn3 done"),
            "the removed submission must never execute: {joined}"
        );

        // 相位 3（清空）：close 后未知会话拒绝。
        backend.close(key.clone()).await.unwrap();
        let err = backend.pending(key).await.unwrap_err();
        assert!(matches!(err, SessionRejection::UnknownSession { .. }));
    }

    /// （2.2 review 补修）忙时入队两条 → 按序执行：remove 撤不掉的队头在
    /// pump 终态推进下先开轮，次条随后——宿主持有队列的顺序语义与 ACP 面
    /// 一致，且每条排队提交的应答都真实到达。
    #[tokio::test]
    async fn native_shadow_queue_executes_in_order_after_the_turn() {
        let backend = NativeAgentBackend::with_assembly(slow_manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        wait_until_content(&backend, &key, "slow").await;
        backend
            .message(key.clone(), "s-first".into())
            .await
            .unwrap();
        backend
            .message(key.clone(), "s-second".into())
            .await
            .unwrap();

        // 两条排队提交按队序各开一轮：turn1（慢工具）→ s-first → s-second。
        wait_until_content(&backend, &key, "turn1 done").await;
        wait_until_content(&backend, &key, "turn2 done").await;
        wait_until_content(&backend, &key, "turn3 done").await;

        // 执行顺序钉死：turn1 的应答先于 s-first 的应答，s-first 先于
        // s-second（队列推进逐条出队，绝不插队/并发开轮）。
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        let position_of = |needle: &str| {
            turns
                .iter()
                .find(|t| t.content.contains(needle))
                .map(|t| t.position)
                .unwrap_or_else(|| panic!("{needle} missing"))
        };
        let (p1, p2, p3) = (
            position_of("turn1 done"),
            position_of("turn2 done"),
            position_of("turn3 done"),
        );
        assert!(
            p1 < p2 && p2 < p3,
            "queue order must be respected: {p1} {p2} {p3}"
        );
        let view = backend.pending(key.clone()).await.expect("pending read");
        assert!(view.is_empty(), "the queue drains after both turns");
        backend.close(key).await.unwrap();
    }

    /// （5.2）native override 路径的模型切换留痕：条目含新旧模型名，from 取
    /// 当前生效模型（override 或内核默认）。
    #[tokio::test]
    async fn native_model_override_lands_model_change_entry() {
        let backend = NativeAgentBackend::with_assembly(slow_manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        wait_until_content(&backend, &key, "slow").await;

        backend
            .set_session_model(key.clone(), "test/long".into())
            .await
            .expect("set model");
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        let entry = turns
            .iter()
            .find(|e| e.element_type.as_str() == "model_change")
            .expect("model_change entry");
        let payload: serde_json::Value =
            serde_json::from_str(&entry.content).expect("payload is JSON");
        assert_eq!(payload["from"], "claude-sonnet-4-5", "from = 内核默认模型");
        assert_eq!(payload["to"], "test/long");

        // 二次切换：from = 上一次的 override 值。
        backend
            .set_session_model(key.clone(), "test/text".into())
            .await
            .expect("set model again");
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        let entries: Vec<&TurnEntry> = turns
            .iter()
            .filter(|e| e.element_type.as_str() == "model_change")
            .collect();
        assert_eq!(entries.len(), 2);
        let payload: serde_json::Value =
            serde_json::from_str(&entries[1].content).expect("payload is JSON");
        assert_eq!(payload["from"], "test/long");
        assert_eq!(payload["to"], "test/text");
        backend.close(key).await.unwrap();
    }

    /// （7.3）操作者取消 = 中性「已取消」条目（notice），不再是 ⚠ 错误形态。
    #[tokio::test]
    async fn native_cancel_lands_a_neutral_notice() {
        let backend = NativeAgentBackend::with_assembly(slow_manager());
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        wait_until_content(&backend, &key, "slow").await;
        backend.cancel(key.clone()).await.expect("cancel in flight");
        wait_until_content(&backend, &key, "回合已取消").await;
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        let entry = turns
            .iter()
            .find(|e| e.content.contains("回合已取消"))
            .expect("cancel notice");
        assert_eq!(
            entry.element_type.as_str(),
            "notice",
            "中性 notice，不是错误"
        );
        backend.close(key).await.unwrap();
    }

    // ---- own-sebas-agent 5e：内置会话跨重启存活 ----

    /// 手工 native 映射行（形状与 `session_row` 落库一致）。`project_dir`
    /// 恒 None（飞书通道豁免项目归属）。
    fn native_row(reference: &str, session_id: &str) -> SessionMapRow {
        SessionMapRow {
            chat_id: "feishu".into(),
            thread_id: Some(reference.into()),
            session_id: session_id.into(),
            last_active_unix: 1,
            project_dir: None,
            acp_session_id: None,
            current_model: None,
            pending_kind: Some("sebas".into()),
            pending_model: None,
            pending_mode: None,
            desired_mode: "ask".into(),
            label: None,
            prompt_preview: Some("restored prompt".into()),
            awaiting_first_prompt: false,
            task_id: None,
        }
    }

    fn native_checkpoint(session_id: &str, transcript: Vec<TurnEntry>) -> SessionCheckpointRow {
        SessionCheckpointRow {
            session_id: session_id.into(),
            updated_at: 1,
            transcript_json: serde_json::to_string(&transcript).expect("transcript JSON"),
            parked_json: "[]".into(),
            usage_in: 0,
            usage_out: 0,
            usage_reported: false,
        }
    }

    /// 等指定会话的 native checkpoint 落库（pump 在回合 summary 帧后写）。
    /// 按 session_id 过滤：并行用例共享同一个进程级内存引擎，库里可能另有
    /// 其他用例的行。
    async fn wait_until_checkpoint_written(session_id: &str) {
        let ok = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let rows = match sebas_dispatch::state_store::engine() {
                    Some(engine) => engine.load_session_checkpoints().await.unwrap_or_default(),
                    None => Vec::new(),
                };
                if rows.iter().any(|row| row.session_id == session_id) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(ok.is_ok(), "native checkpoint 必须随回合边界落库");
    }

    /// 直开本地账本读 `provider` 列（writer 是异步的：调用方轮询）。
    fn read_ledger_providers(path: &std::path::Path) -> Vec<String> {
        let conn = sebas_db::conn::open(path).expect("open usage db");
        let mut stmt = conn
            .prepare("SELECT provider FROM local_usage_records ORDER BY id")
            .expect("prepare");
        stmt.query_map([], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect")
    }

    /// 账本行的 status（库/表尚未出现时返回空表——配合轮询）。
    fn read_ledger_statuses(path: &std::path::Path) -> Vec<i64> {
        if !path.exists() {
            return Vec::new();
        }
        let Ok(conn) = sebas_db::conn::open(path) else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare("SELECT status FROM local_usage_records ORDER BY id")
        else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |row| row.get::<_, i64>(0)) else {
            return Vec::new();
        };
        rows.filter_map(|r| r.ok()).collect()
    }

    /// 1.1/1.2/1.4/1.7：创建、命名、任务关联随映射持久化；转录随回合边界
    /// 写 checkpoint；新进程恢复成休眠会话（快照如实 Dormant、转录可读）；
    /// 首条消息懒建内核翻 active 并继续转录。
    #[tokio::test]
    async fn native_session_persists_and_restores_dormant() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let ws = tempfile::tempdir().unwrap();
        let dir = ws.path().to_string_lossy().into_owned();
        let first = NativeAgentBackend::with_assembly(assembly(FakeLlmClient::scripted(vec![
            FakeLlmClient::say("first answer"),
        ])));
        let key = first
            .spawn_with(
                "q1".into(),
                Some(dir),
                "sebas",
                None,
                None,
                None,
                Some("bd-42".into()),
            )
            .await
            .expect("spawn built-in session");
        wait_until_content(&first, &key, "first answer").await;
        let session_id = first
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .and_then(|s| s.session_id)
            .expect("native session id");
        wait_until_checkpoint_written(&session_id).await;
        first
            .set_session_label(key.clone(), Some("nightly".into()))
            .await
            .expect("operator label");

        // 并行用例共享进程级内存引擎：只取本会话的行（按 thread_id /
        // session_id 过滤，按数量断言会把别的用例的行算进来）。
        let engine = sebas_dispatch::state_store::engine().expect("engine installed");
        let rows: Vec<SessionMapRow> = engine
            .load_session_map()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.thread_id.as_deref() == Some(key.reference.as_str()))
            .collect();
        assert_eq!(rows.len(), 1, "one native mapping row");
        assert_eq!(rows[0].pending_kind.as_deref(), Some("sebas"));
        assert_eq!(rows[0].task_id.as_deref(), Some("bd-42"));
        assert_eq!(rows[0].label.as_deref(), Some("nightly"));
        assert_eq!(rows[0].prompt_preview.as_deref(), Some("q1"));
        let checkpoints: Vec<SessionCheckpointRow> = engine
            .load_session_checkpoints()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.session_id == session_id)
            .collect();
        assert_eq!(checkpoints.len(), 1, "transcript checkpoint persisted");

        // 模拟进程重启：旧后端直接丢弃（不 close——close 是显式丢弃）。
        drop(first);

        let restarted = NativeAgentBackend::with_assembly(assembly(FakeLlmClient::scripted(vec![
            FakeLlmClient::say("second answer"),
        ])));
        let mut restored_events = restarted.subscribe();
        assert_eq!(restarted.restore_persisted(rows, checkpoints).await, 1);
        // 恢复即广播 Created：detached 前端不等轮询即收敛。
        let saw_created = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                match restored_events.recv().await {
                    Ok(SessionEvent::Created { session }) => {
                        return session.channel_key() == key;
                    }
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .expect("Created event within timeout");
        assert!(saw_created, "restore 必发 Created 且键一致");

        let snapshot = restarted.snapshot().await;
        let listed: Vec<&SessionInfo> =
            snapshot.iter().filter(|s| s.channel_key() == key).collect();
        assert_eq!(listed.len(), 1, "restored key 只出现一次");
        let info = listed[0];
        assert_eq!(info.status, sebas_domain::session::SessionPhase::Dormant);
        assert_eq!(info.label.as_deref(), Some("nightly"));
        assert_eq!(info.task_id.as_deref(), Some("bd-42"));
        assert_eq!(info.backend.as_deref(), Some("sebas"));

        let turns = restarted
            .turns(key.clone(), 0)
            .await
            .expect("dormant transcript readable");
        assert!(
            turns.iter().any(|t| t.content.contains("first answer")),
            "persisted transcript replayed: {turns:?}"
        );

        // 首条消息：认领内核、翻 active、继续转录。
        restarted
            .message(key.clone(), "q2".into())
            .await
            .expect("first message claims the kernel");
        wait_until_content(&restarted, &key, "second answer").await;
        let info = restarted
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("session still listed");
        assert_eq!(info.status, sebas_domain::session::SessionPhase::Active);
        let turns = restarted.turns(key.clone(), 0).await.unwrap();
        assert!(turns.iter().any(|t| {
            t.kind == sebas_domain::session::TurnKind::Prompt && t.content == "q2"
        }));
        assert!(turns.iter().any(|t| t.content.contains("second answer")));
        restarted.close(key).await.unwrap();
    }

    /// 1.2 前置：native checkpoint 行**不**被 `restore_session_checkpoints`
    /// 的孤儿清理删掉——映射在场（Dormant 也按 transcript 寻址 id 命中）。
    /// run.rs 另把 native 行从引擎回放里分区出去（不复制 turn_log），本用例
    /// 钉住「即使交给引擎清理，映射在场也不删」这一道闸。
    #[tokio::test]
    async fn native_checkpoint_survives_restore_prune_when_mapping_exists() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let reference = "agent-00c0ffee";
        let row = native_row(reference, reference);
        let checkpoint = native_checkpoint(
            reference,
            vec![TurnEntry::model_change(
                0,
                serde_json::json!({"from": "a", "to": "b"}),
            )],
        );
        let engine = sebas_dispatch::state_store::engine().expect("engine installed");
        engine.save_session_entry(row.clone()).await.unwrap();
        engine
            .save_session_checkpoint(checkpoint.clone())
            .await
            .unwrap();

        let map = SessionMap::restore_rows(vec![row], 8);
        let (router, mut out_rx) = sebas_dispatch::DispatchHandle::new(map);
        tokio::spawn(async move { while out_rx.recv().await.is_some() {} });
        let (restored, pruned) = router
            .restore_session_checkpoints(vec![checkpoint])
            .await;
        assert_eq!(pruned, 0, "映射在场 → 不是孤儿行");
        assert_eq!(restored, 1);
        let rows: Vec<SessionCheckpointRow> = engine
            .load_session_checkpoints()
            .await
            .unwrap()
            .into_iter()
            .filter(|row| row.session_id == reference)
            .collect();
        assert_eq!(rows.len(), 1, "行仍在库里");
        assert_eq!(rows[0].session_id, reference);
    }

    /// 1.5：读模型去重——同一个键既是引擎回放的 Dormant 行、又是 native
    /// 回放的休眠会话时，`snapshot` 只列一次，owner 是 native（`backend =
    /// sebas`）。
    #[tokio::test]
    async fn dual_snapshot_lists_restored_native_key_exactly_once() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let reference = "agent-0ddba11";
        let row = native_row(reference, reference);
        let map = SessionMap::restore_rows(vec![row.clone()], 8);
        let (router, mut out_rx) = sebas_dispatch::DispatchHandle::new(map);
        tokio::spawn(async move { while out_rx.recv().await.is_some() {} });
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(router),
        );
        let native = NativeAgentBackend::with_assembly(assembly(FakeLlmClient::scripted(vec![
            FakeLlmClient::say("unused"),
        ])));
        assert_eq!(native.restore_persisted(vec![row], vec![]).await, 1);
        let dual = DualSessionBackend::new(acp, native);

        let key = ChannelKey::new("feishu", reference);
        let listed: Vec<SessionInfo> = dual
            .snapshot()
            .await
            .into_iter()
            .filter(|s| s.channel_key() == key)
            .collect();
        assert_eq!(listed.len(), 1, "同一个键只出现一次");
        assert_eq!(
            listed[0].backend.as_deref(),
            Some("sebas"),
            "native 是唯一 owner"
        );
        assert_eq!(
            listed[0].status,
            sebas_domain::session::SessionPhase::Dormant
        );
    }

    /// 1.3：provider 注册表为空时恢复不 panic、不投默认模型、不伪造可达；
    /// 首条消息保持既有 typed 拒绝（只指向设置面），会话仍休眠。
    #[tokio::test]
    async fn restore_without_provider_stays_dormant_and_rejects_honestly() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let assembly = registry_assembly();
        assembly.apply_provider(None);
        let backend = NativeAgentBackend::with_assembly(assembly);

        let reference = "agent-0badf00d";
        let row = native_row(reference, reference);
        let checkpoint = native_checkpoint(
            reference,
            vec![TurnEntry::model_change(
                0,
                serde_json::json!({"from": "a", "to": "b"}),
            )],
        );
        assert_eq!(
            backend.restore_persisted(vec![row], vec![checkpoint]).await,
            1,
            "空注册表也能恢复（不建内核）"
        );
        let key = ChannelKey::new("feishu", reference);
        let info = backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("restored session listed");
        assert_eq!(info.status, sebas_domain::session::SessionPhase::Dormant);
        assert_eq!(info.current_model, None, "空注册表不投默认模型");

        let err = backend
            .message(key.clone(), "go".into())
            .await
            .expect_err("provider 不可用必须 typed 拒绝");
        match err {
            SessionRejection::BackendUnavailable { backend, cause } => {
                assert_eq!(backend, "sebas");
                assert_eq!(cause, crate::provider_resolution::SEBAS_NO_PROVIDER_CAUSE);
            }
            other => panic!("expected BackendUnavailable, got {other:?}"),
        }
        let info = backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("session survives the rejected message");
        assert_eq!(
            info.status,
            sebas_domain::session::SessionPhase::Dormant,
            "拒绝不伪装存活"
        );
        assert!(matches!(
            backend.reachability().await,
            Reachability::Disconnected { .. }
        ));
    }

    /// Phase 2：恢复后的首条消息把持久转录种子化进内核历史（prompt →
    /// user、助手 markdown → assistant，合成行/工具/摘要整体跳过），首个
    /// LLM 请求携带合并后的交替消息序列。
    #[tokio::test]
    async fn restored_session_seeds_kernel_history_on_first_message() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let ws = tempfile::tempdir().unwrap();
        let dir = ws.path().to_string_lossy().into_owned();
        let first = NativeAgentBackend::with_assembly(assembly(FakeLlmClient::scripted(vec![
            FakeLlmClient::say("first answer"),
        ])));
        let key = first
            .spawn("q1".into(), Some(dir))
            .await
            .expect("spawn built-in session");
        wait_until_content(&first, &key, "first answer").await;
        let session_id = first
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .and_then(|s| s.session_id)
            .expect("native session id");
        wait_until_checkpoint_written(&session_id).await;
        let engine = sebas_dispatch::state_store::engine().expect("engine installed");
        let rows: Vec<SessionMapRow> = engine
            .load_session_map()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.thread_id.as_deref() == Some(key.reference.as_str()))
            .collect();
        let checkpoints: Vec<SessionCheckpointRow> = engine
            .load_session_checkpoints()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.session_id == session_id)
            .collect();
        drop(first);

        let seen: Arc<Mutex<Vec<Vec<sebas_llm::Message>>>> = Arc::new(Mutex::new(Vec::new()));
        let recorder = seen.clone();
        let llm = FakeLlmClient::stateful(Box::new(move |history: &[sebas_llm::Message]| {
            recorder.lock().unwrap().push(history.to_vec());
            vec![sebas_llm::ContentBlock::Text {
                text: "second answer".into(),
            }]
        }));
        let restarted = NativeAgentBackend::with_assembly(assembly(llm));
        restarted.restore_persisted(rows, checkpoints).await;
        restarted
            .message(key.clone(), "q2".into())
            .await
            .expect("first message claims the kernel");
        wait_until_content(&restarted, &key, "second answer").await;

        // 锁守卫先释放（后面还要 await close）。
        let captured = seen.lock().unwrap().clone();
        let first_request = captured.first().expect("first LLM request captured");
        let texts: Vec<(sebas_llm::Role, String)> = first_request
            .iter()
            .map(|m| {
                let text = m
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        sebas_llm::ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("");
                (m.role, text)
            })
            .collect();
        assert!(
            texts.iter().any(|(role, text)| {
                *role == sebas_llm::Role::User && text.contains("q1")
            }),
            "persisted prompt seeded as user turn: {texts:?}"
        );
        assert!(
            texts.iter().any(|(role, text)| {
                *role == sebas_llm::Role::Assistant && text.contains("first answer")
            }),
            "persisted answer seeded as assistant turn: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|(role, text)| *role == sebas_llm::Role::User && text == "q2"),
            "current prompt appended: {texts:?}"
        );
        assert!(
            !texts.windows(2).any(|w| w[0].0 == w[1].0),
            "adjacent same-role texts merged: {texts:?}"
        );
        assert!(
            !texts.iter().any(|(_, text)| text.starts_with("🗒 ")),
            "synthetic turn summary skipped: {texts:?}"
        );
        restarted.close(key).await.unwrap();
    }

    /// 逐 delta 落账的助手正文在恢复时**原样拼回一句**：逐条 trim 再换行
    /// 拼接会把片段边界变成断词与多余换行（`"Hello, "` + `"world!"` →
    /// `"Hello,\nworld!"`）。合成行仍整条跳过。
    #[tokio::test]
    async fn restored_session_seeds_streamed_fragments_verbatim() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let ws = tempfile::tempdir().unwrap();
        let dir = ws.path().to_string_lossy().into_owned();
        let first = NativeAgentBackend::with_assembly(assembly(FakeLlmClient::stateful(
            Box::new(|_history: &[sebas_llm::Message]| {
                vec![
                    sebas_llm::ContentBlock::Text {
                        text: "Hello, ".into(),
                    },
                    sebas_llm::ContentBlock::Text {
                        text: "world! ".into(),
                    },
                    sebas_llm::ContentBlock::Text {
                        text: "How are you?".into(),
                    },
                ]
            }),
        )));
        let key = first
            .spawn("q1".into(), Some(dir))
            .await
            .expect("spawn built-in session");
        wait_until_content(&first, &key, "How are you?").await;
        let session_id = first
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .and_then(|s| s.session_id)
            .expect("native session id");
        wait_until_checkpoint_written(&session_id).await;
        let engine = sebas_dispatch::state_store::engine().expect("engine installed");
        let rows: Vec<SessionMapRow> = engine
            .load_session_map()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.thread_id.as_deref() == Some(key.reference.as_str()))
            .collect();
        let checkpoints: Vec<SessionCheckpointRow> = engine
            .load_session_checkpoints()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.session_id == session_id)
            .collect();
        drop(first);

        let seen: Arc<Mutex<Vec<Vec<sebas_llm::Message>>>> = Arc::new(Mutex::new(Vec::new()));
        let recorder = seen.clone();
        let llm = FakeLlmClient::stateful(Box::new(move |history: &[sebas_llm::Message]| {
            recorder.lock().unwrap().push(history.to_vec());
            vec![sebas_llm::ContentBlock::Text {
                text: "second answer".into(),
            }]
        }));
        let restarted = NativeAgentBackend::with_assembly(assembly(llm));
        restarted.restore_persisted(rows, checkpoints).await;
        restarted
            .message(key.clone(), "q2".into())
            .await
            .expect("first message claims the kernel");
        wait_until_content(&restarted, &key, "second answer").await;

        let captured = seen.lock().unwrap().clone();
        let first_request = captured.first().expect("first LLM request captured");
        let assistant: Vec<String> = first_request
            .iter()
            .filter(|m| m.role == sebas_llm::Role::Assistant)
            .map(|m| {
                m.content
                    .iter()
                    .filter_map(|b| match b {
                        sebas_llm::ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect();
        assert_eq!(
            assistant,
            vec!["Hello, world! How are you?".to_string()],
            "流式碎片必须原样拼回一句（合成行仍整条跳过）: {assistant:?}"
        );
        restarted.close(key).await.unwrap();
    }

    /// 1.9（bd sebas-h2ge）：内置回合的本地账本行携带解析出的 provider 名
    /// （非空），不再让按 provider 的聚合丢维度。
    #[tokio::test]
    async fn native_turn_records_resolved_provider_in_the_usage_ledger() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("usage_local.db");
        let sink = crate::usage_local::LocalUsageSink::spawn(
            &db,
            crate::usage_local::LocalRetentionPolicy {
                prune_interval_secs: 0,
                ..Default::default()
            },
        )
        .expect("usage sink");
        let assembly = assembly(FakeLlmClient::scripted(vec![FakeLlmClient::say(
            "ledger answer",
        )]))
        .with_provider_name("deepseek");
        let backend = NativeAgentBackend::with_assembly(assembly);
        backend.set_local_usage(Some(sink.clone()));
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("go".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        wait_until_content(&backend, &key, "ledger answer").await;

        let mut providers: Vec<String> = Vec::new();
        let committed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                providers = read_ledger_providers(&db);
                if !providers.is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(committed.is_ok(), "usage row committed");
        assert_eq!(
            providers[0], "deepseek",
            "provider 列非空且为解析出的注册表名"
        );
        backend.close(key).await.unwrap();
    }

    /// 终态错误的回合仍落一行本地账本（local-usage-capture：失败的回合也必须
    /// 记请求）。拆除曾抢在 summary 帧之前，账本行、回合摘录与 usage 累计
    /// 一并缺失。
    #[tokio::test]
    async fn terminal_error_still_records_the_usage_ledger_row() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("usage_local.db");
        let sink = crate::usage_local::LocalUsageSink::spawn(
            &db,
            crate::usage_local::LocalRetentionPolicy {
                prune_interval_secs: 0,
                ..Default::default()
            },
        )
        .expect("usage sink");
        let llm = Arc::new(TerminalOnceClient::new());
        let assembly = KernelAssembly::new(
            llm.clone(),
            Toolset::six(Duration::from_secs(10), SandboxMode::Firewall).into_tools(),
            Duration::from_secs(10),
            SandboxMode::Firewall,
            "claude-sonnet-4-5",
        );
        let backend = NativeAgentBackend::with_assembly(assembly);
        backend.set_local_usage(Some(sink.clone()));
        let ws = tempfile::tempdir().unwrap();
        let key = backend
            .spawn("q1".into(), Some(ws.path().to_string_lossy().into()))
            .await
            .expect("spawn");
        llm.release_first_turn();

        let mut statuses: Vec<i64> = Vec::new();
        let committed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                statuses = read_ledger_statuses(&db);
                if !statuses.is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(committed.is_ok(), "终态错误也必须落一行账本");
        assert_eq!(
            statuses[0],
            i64::from(crate::usage_local::TURN_STATUS_FAILED),
            "失败回合的账本行状态 = 500"
        );
        backend.close(key).await.unwrap();
    }

    /// 1.8：归档恢复走 native 的 `restore_session`——休眠重建（不建内核）、
    /// 身份四项 + 命名来源带回、转录重编 position、恢复即持久；同键再次恢复
    /// 被拒（不覆盖已有会话）。
    #[tokio::test]
    async fn native_restore_session_rebuilds_a_dormant_session() {
        use sebas_domain::session::{TurnElementType, TurnKind};

        let _engine = sebas_dispatch::test_engine::install_fresh();
        let backend = NativeAgentBackend::with_assembly(assembly(FakeLlmClient::scripted(vec![
            FakeLlmClient::say("unused"),
        ])));
        let key = ChannelKey::new("feishu", "agent-0feed123");
        let transcript = vec![TurnEntry {
            position: 9,
            kind: TurnKind::Prompt,
            element_type: TurnElementType::Markdown,
            content: "archived q".into(),
            created_at_unix: 1,
            title: None,
            tool_use_id: None,
            failure_class: None,
        }];
        let identity = SessionIdentity {
            agent_kind: Some("sebas".into()),
            desired_mode: Some("allow".into()),
            current_model: Some("m1".into()),
            available_models: Some(vec!["m1".into()]),
        };
        backend
            .restore_session(
                key.clone(),
                Some("agent-0feed123".into()),
                None,
                transcript,
                identity,
                Some("archived".into()),
                Some("archived q".into()),
            )
            .await
            .expect("archive restore");

        let info = backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("restored session listed");
        assert_eq!(info.status, sebas_domain::session::SessionPhase::Dormant);
        assert_eq!(info.label.as_deref(), Some("archived"));
        assert_eq!(info.current_model.as_deref(), Some("m1"));
        assert_eq!(info.desired_mode, SessionMode::Allow);
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].position, 0, "回放重编 position");
        assert_eq!(turns[0].content, "archived q");

        // 恢复即持久：映射行与 checkpoint 行都在库里。
        let engine = sebas_dispatch::state_store::engine().expect("engine installed");
        let rows: Vec<SessionMapRow> = engine
            .load_session_map()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.thread_id.as_deref() == Some(key.reference.as_str()))
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label.as_deref(), Some("archived"));
        let checkpoints: Vec<SessionCheckpointRow> = engine
            .load_session_checkpoints()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.session_id == "agent-0feed123")
            .collect();
        assert_eq!(checkpoints.len(), 1, "归档转录随恢复落库");

        // 同键再次恢复：拒绝覆盖（不产生两个 owner）。
        let err = backend
            .restore_session(
                key.clone(),
                None,
                None,
                Vec::new(),
                SessionIdentity::default(),
                None,
                None,
            )
            .await
            .expect_err("既有映射必须拒绝覆盖");
        assert!(matches!(err, SessionRejection::Unavailable { .. }));
        backend.close(key).await.unwrap();
    }

    /// 先返回一次终态鉴权错误、之后正常回话的假客户端。首回合被闸门扣住，
    /// 测试得以在该回合在飞时提交第二条（进宿主队列）。
    struct TerminalOnceClient {
        calls: std::sync::atomic::AtomicUsize,
        release: tokio::sync::Semaphore,
    }

    impl TerminalOnceClient {
        fn new() -> Self {
            Self {
                calls: std::sync::atomic::AtomicUsize::new(0),
                release: tokio::sync::Semaphore::new(0),
            }
        }

        fn release_first_turn(&self) {
            self.release.add_permits(1);
        }
    }

    #[async_trait::async_trait]
    impl sebas_llm::LlmClient for TerminalOnceClient {
        async fn stream_turn(
            &self,
            _req: &sebas_llm::LlmRequest,
            sink: &(dyn Fn(sebas_llm::LlmEvent) + Send + Sync),
        ) -> Result<sebas_llm::LlmTurn, sebas_llm::LlmError> {
            if self
                .calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                == 0
            {
                // provider 凭据错误：401/403 属终态类别（`LlmErrorKind::
                // Authentication` → `terminal = true`）。
                let _permit = self.release.acquire().await.expect("semaphore");
                return Err(sebas_llm::LlmError::new(
                    sebas_llm::LlmErrorKind::Authentication,
                    "401 invalid api key",
                ));
            }
            let text = "recovered answer".to_string();
            // 与 `FakeLlmClient` 同姿态：正文经 sink 逐段回调（内核按 delta
            // 落账），返回值只是同一轮的完整装配。
            sink(sebas_llm::LlmEvent::TextDelta(text.clone()));
            Ok(sebas_llm::LlmTurn::without_usage(
                vec![sebas_llm::ContentBlock::Text { text }],
                sebas_llm::StopReason::EndTurn,
            ))
        }
    }

    /// （own-sebas-agent 5e 补修）终态 LLM 错误（401）只拆**活绑定**：映射
    /// 行、含失败条目的 checkpoint 与转录都保留，快照呈 dormant（列表不消失、
    /// 重启可恢复），不发 `Removed`；排队提交逐条上报未执行；操作者修好
    /// provider 后同一会话（同 key、同 session id）重建内核并完成新回合。
    #[tokio::test]
    async fn terminal_error_keeps_the_session_browsable_and_resumable() {
        let _engine = sebas_dispatch::test_engine::install_fresh();
        let ws = tempfile::tempdir().unwrap();
        let dir = ws.path().to_string_lossy().into_owned();
        let llm = Arc::new(TerminalOnceClient::new());
        let assembly = KernelAssembly::new(
            llm.clone(),
            Toolset::six(Duration::from_secs(10), SandboxMode::Firewall).into_tools(),
            Duration::from_secs(10),
            SandboxMode::Firewall,
            "claude-sonnet-4-5",
        );
        let backend = NativeAgentBackend::with_assembly(assembly);
        let mut events = backend.subscribe();
        let key = backend.spawn("q1".into(), Some(dir)).await.expect("spawn");
        let session_id = backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .and_then(|s| s.session_id.clone())
            .expect("native session id");

        // 首回合仍扣在上游：此刻提交第二条 → 进宿主队列（在飞）。
        backend
            .message(key.clone(), "q2".into())
            .await
            .expect("queued submission");
        llm.release_first_turn();

        // 等拆除落定：快照呈 dormant（既不消失，也不冒充 active）。
        let landed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let listed = backend
                    .snapshot()
                    .await
                    .into_iter()
                    .find(|s| s.channel_key() == key);
                match listed {
                    Some(info)
                        if info.status == sebas_domain::session::SessionPhase::Dormant =>
                    {
                        return info;
                    }
                    None => panic!("终态错误不得把会话从列表移除"),
                    _ => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        })
        .await
        .expect("terminal teardown lands dormant");
        assert_eq!(landed.session_id.as_deref(), Some(session_id.as_str()));
        assert_eq!(landed.backend.as_deref(), Some("sebas"));

        // 可见失败条目在转录里（内置体的错误文案约定是 ⚠ markdown 正文）。
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        assert!(
            turns.iter().any(|t| {
                t.element_type.as_str() == "markdown"
                    && t.content.starts_with("⚠ ")
                    && t.content.contains("401 invalid api key")
            }),
            "失败条目须点名原因: {turns:?}"
        );

        // 持久面：映射行与含失败条目的 checkpoint 都还在。
        wait_until_checkpoint_written(&session_id).await;
        let engine = sebas_dispatch::state_store::engine().expect("engine installed");
        let rows: Vec<SessionMapRow> = engine
            .load_session_map()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.thread_id.as_deref() == Some(key.reference.as_str()))
            .collect();
        assert_eq!(rows.len(), 1, "终态错误不得删除映射行");
        assert_eq!(rows[0].session_id, session_id);
        let checkpoints: Vec<SessionCheckpointRow> = engine
            .load_session_checkpoints()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.session_id == session_id)
            .collect();
        assert_eq!(checkpoints.len(), 1);
        assert!(
            checkpoints[0].transcript_json.contains("401 invalid api key"),
            "checkpoint 必须包含失败条目: {}",
            checkpoints[0].transcript_json
        );

        // 广播面：PendingDropped 如实上报 q2 未执行；全程没有 Removed。
        let deadline = tokio::time::Instant::now() + Duration::from_millis(400);
        let mut dropped_texts: Vec<String> = Vec::new();
        let mut removed = false;
        while let Ok(recv) = tokio::time::timeout_at(deadline, events.recv()).await {
            match recv {
                Ok(sebas_domain::session::SessionEvent::PendingDropped { dropped, .. }) => {
                    dropped_texts.extend(dropped.into_iter().map(|p| p.text));
                }
                Ok(sebas_domain::session::SessionEvent::Removed { .. }) => removed = true,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(!removed, "终态错误不得广播 session.removed");
        assert!(
            dropped_texts.iter().any(|t| t == "q2"),
            "被丢弃的提交必须逐条上报: {dropped_texts:?}"
        );

        // provider 修好后的首条消息：同一 key 重建内核并完成回合。
        backend
            .message(key.clone(), "q3".into())
            .await
            .expect("kernel rebuilt lazily");
        wait_until_content(&backend, &key, "recovered answer").await;
        let info = backend
            .snapshot()
            .await
            .into_iter()
            .find(|s| s.channel_key() == key)
            .expect("session still listed");
        assert_eq!(info.status, sebas_domain::session::SessionPhase::Active);
        assert_eq!(info.session_id.as_deref(), Some(session_id.as_str()));
        let turns = backend.turns(key.clone(), 0).await.unwrap();
        assert!(turns.iter().any(|t| {
            t.kind == sebas_domain::session::TurnKind::Prompt && t.content == "q3"
        }));
        assert!(turns.iter().any(|t| t.content.contains("recovered answer")));

        backend.close(key).await.unwrap();
    }

    // ---- sebas-9wyq：内置 sebas 会话也是一个任务推进主体 ----

    /// 记录型终态钩子。
    fn recording_terminal_hook() -> (
        SessionTerminalHook,
        Arc<Mutex<Vec<sebas_dispatch::SessionTerminalTask>>>,
    ) {
        let calls: Arc<Mutex<Vec<sebas_dispatch::SessionTerminalTask>>> =
            Arc::new(Mutex::new(Vec::new()));
        let sink = calls.clone();
        let hook: SessionTerminalHook = Arc::new(move |task| {
            sink.lock().expect("terminal sink").push(task);
        });
        (hook, calls)
    }

    /// 正例：内置 sebas 会话在正常完成回合后被操作者关闭 → 触发一次
    /// `in-review` 联动（task_id / project_dir / actor=sebas / reason=closed）。
    #[tokio::test]
    async fn closing_a_builtin_task_session_invokes_the_task_terminal_hook() {
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let native = NativeAgentBackend::with_assembly(plain_manager());
        let dual = DualSessionBackend::new(acp, native.clone());
        let (hook, calls) = recording_terminal_hook();
        dual.set_session_terminal_hook(hook);
        let ws = tempfile::tempdir().unwrap();
        let dir = ws.path().to_string_lossy().to_string();

        let key = dual
            .spawn_with(
                "go".into(),
                Some(dir.clone()),
                "sebas",
                None,
                None,
                None,
                Some("bd-42".into()),
            )
            .await
            .expect("spawn builtin task session");
        // 正常完成的一轮 = native 侧三条裁决全部成立。
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if native.terminal_candidate(&key).await.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("native turn must finish normally before close");

        dual.close(key.clone()).await.expect("close");
        let calls = calls.lock().expect("calls");
        assert_eq!(
            calls.len(),
            1,
            "内置会话关闭必须触发一次任务联动: {calls:?}"
        );
        assert_eq!(calls[0].task_id, "bd-42");
        assert_eq!(calls[0].reason, "closed");
        assert_eq!(calls[0].actor.as_deref(), Some("sebas"));
        assert_eq!(calls[0].project_dir.as_deref(), Some(dir.as_str()));
    }

    /// 反例：同任务已有更新的内置会话时，关闭较旧会话不得回溯改任务状态。
    #[tokio::test]
    async fn an_older_builtin_task_session_does_not_advance_the_task() {
        let acp: Arc<dyn SessionBackend> = Arc::new(
            sebas_webui::session_backend::InProcessBackend::new(make_router().await),
        );
        let native = NativeAgentBackend::with_assembly(plain_manager());
        let dual = DualSessionBackend::new(acp, native.clone());
        let (hook, calls) = recording_terminal_hook();
        dual.set_session_terminal_hook(hook);

        let key_a = dual
            .spawn_with(
                "go".into(),
                None,
                "sebas",
                None,
                None,
                None,
                Some("bd-42".into()),
            )
            .await
            .expect("spawn first task session");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if native.terminal_candidate(&key_a).await.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("first turn must finish normally");
        // 秒级粒度：等过秒界，第二条会话的 last_active 才严格更大。
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let key_b = dual
            .create_placeholder(None, "sebas", None, None, None, Some("bd-42".into()))
            .await
            .expect("newer builtin task session");

        dual.close(key_a).await.expect("close older session");
        assert!(
            calls.lock().expect("calls").is_empty(),
            "关闭较旧的内置会话不得把任务推进到评审"
        );
        dual.close(key_b).await.expect("close newer session");
    }
}
