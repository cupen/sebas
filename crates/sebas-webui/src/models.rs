//! Data models for the WebUI dashboard.

use sebas_domain::session::{CardPhase, SessionPhase};
use serde::Serialize;

/// The operator-facing status of a session: one of six words, derived from
/// `(MappingState, phase)` by [`SessionStatus::derive`].
///
/// This exists because `phase` carries *Feishu reaction names* — `Get`,
/// `OnIt`, `CrossMark` — which are an implementation detail of how the
/// router decorates a chat card. Rendering them raw is how `OnIt` ended up
/// on the operator's screen as a status. The projection lives here rather
/// than in minijinja so there is exactly one copy of the mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionStatus {
    Starting,
    Queued,
    Working,
    Done,
    Failed,
    Dormant,
    /// （add-remote-execution-node 8.4）会话**在等人批**，不是在干活。
    ///
    /// 它由 `remote.parked_approvals > 0` 投影而来，不是 mapping 的原始状态：
    /// 一个进程活着、有悬空审批的远端的会话，其底层 status 仍是 active——
    /// 直接呈现 active 会让操作者以为它在跑。
    Waiting,
}

impl SessionStatus {
    /// Derive from a mapping state discriminant and the raw card phase.
    ///
    /// `state` is `"active"`, `"spawning"` or `"dormant"`; `phase` is a
    /// `sebas_dispatch::card_state::phase` constant, or empty when the router has no
    /// card state for the session yet. An active session with no phase is
    /// Queued, not Working: the child process exists but has not produced
    /// anything, and claiming otherwise would be a lie the operator acts on.
    pub fn derive(phase: &SessionPhase, card: Option<&CardPhase>) -> Self {
        // （type-session-vocabularies 2.3）入参是共享类型而非字符串：新增一个
        // `SessionPhase` / `CardPhase` 取值会让这里**编译失败**（穷尽匹配），
        // 不再静默落进字符串兜底。取值与派生词表的对应关系逐字未变。
        match phase {
            SessionPhase::Spawning => Self::Starting,
            SessionPhase::Dormant => Self::Dormant,
            // fail-fast-on-startup-errors：spawn 失败的会话诚实呈现为 Failed
            // （而非继续假装 Starting/Queued）。
            SessionPhase::SpawnFailed => Self::Failed,
            // Active，以及其余一切相位（含未知取值），都落到卡相位上。
            SessionPhase::Active
            | SessionPhase::Idle
            | SessionPhase::WaitingApproval
            | SessionPhase::Exited
            | SessionPhase::Closed
            | SessionPhase::Terminated
            | SessionPhase::Failed
            | SessionPhase::Unknown(_) => match card {
                Some(CardPhase::OnIt) => Self::Working,
                Some(CardPhase::Done) => Self::Done,
                Some(CardPhase::CrossMark) => Self::Failed,
                // "Get"（已接收）、未知卡相位、以及无卡态都表示「还没有东西」。
                Some(CardPhase::Get) | Some(CardPhase::Unknown(_)) | None => Self::Queued,
            },
        }
    }

    /// The word shown to the operator.
    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "Starting",
            Self::Queued => "Queued",
            Self::Working => "Working",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Dormant => "Dormant",
            Self::Waiting => "Waiting",
        }
    }

    /// Lowercase slug, used as the `data-status` attribute the stylesheet and
    /// the endpoint tests both key off.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Queued => "queued",
            Self::Working => "working",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Dormant => "dormant",
            Self::Waiting => "waiting",
        }
    }

    /// A shape, so status survives greyscale and colour-blindness — colour is
    /// never the only channel.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Starting => "◇",
            Self::Queued => "▹",
            Self::Working => "▶",
            Self::Done => "✓",
            Self::Failed => "✕",
            Self::Dormant => "·",
            Self::Waiting => "⏸",
        }
    }

    /// （add-remote-execution-node 8.4）把「有悬空审批」投影进状态词。
    ///
    /// 只把**非终态**改成 Waiting：一个已经 Done/Failed 的会话不该因为历史
    /// 上留了一条没答的审批就看起来还在等人。底层 `status` 不变（active 计数
    /// 照旧），变的是呈现。
    pub fn with_parked_approvals(self, parked: u32) -> Self {
        if parked == 0 {
            return self;
        }
        match self {
            Self::Done | Self::Failed => self,
            _ => Self::Waiting,
        }
    }
}

/// Shorten a long identifier by eliding its middle, keeping both ends.
///
/// Both ends matter for these ids: the prefix identifies the kind and the
/// suffix is what actually distinguishes two sessions, so end-truncation
/// (`text-overflow: ellipsis`) would hide the discriminating part. Callers
/// must still put the full value in a `title` attribute.
///
/// Operates on chars, not bytes, so a multi-byte id cannot be split mid
/// character.
pub fn middle_truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    // One char of the budget goes to the ellipsis itself.
    let keep = max.saturating_sub(1);
    let head = keep / 2 + keep % 2;
    let tail = keep / 2;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// A single session row for the dashboard / session list.
#[derive(Debug, Clone, Serialize)]
pub struct SessionRow {
    /// URL-encoded session key (`channel\0reference`).
    pub encoded_key: String,
    pub channel: String,
    pub reference: String,
    /// The ACP session_id, if active/dormant.
    pub session_id: Option<String>,
    /// `session_id` with its middle elided, for display. The full value goes
    /// in the cell's `title`.
    pub session_id_short: Option<String>,
    /// "active", "spawning", or "dormant". Retained for the session counts
    /// and the JSON summary; not rendered as a status word.
    pub status: &'static str,
    /// Operator-facing status word, e.g. "Working".
    pub status_label: &'static str,
    /// Lowercase slug for `data-status`, e.g. "working".
    pub status_slug: &'static str,
    /// Shape channel for the status, e.g. "▶".
    pub status_glyph: &'static str,
    /// Human-readable relative time.
    pub last_active: String,
    /// Unix timestamp backing `last_active`. Exposed so clients can sort
    /// without re-parsing the rendered string.
    pub last_active_unix: i64,
    /// True if this session is the WebUI's currently focused one. The
    /// template renders an "active" indicator and gates the Switch button.
    pub is_active: bool,
    /// 绑定项目的稳定 id（`proj-<12hex>`，workbench-agent-wire-fix 2.5）。
    /// `None` = inbox（飞书来源或未绑项目）。原始 path 不是 wire 标识。
    pub project_id: Option<String>,
    /// A short preview of the session's first user message, used by the
    /// agent sidebar as a display label when no project_dir is set.
    pub prompt_preview: Option<String>,
    /// （fix-webui-approval-restore-and-session-identity 5.1，design D6）操作者
    /// 设置的会话 label；`None`/缺省 = 未设置（行命名回退首条 prompt 预览）。
    /// `#[serde(default, skip_serializing_if)]` 兼容旧快照，None 不上 wire。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// 当前生效的模型 id（add-acp-model-selection）；`None` = agent 无模型面。
    pub current_model: Option<String>,
    /// 该会话可选的模型 id 列表（agent 的 configOptions）。创建会话表单用它
    /// 作为下拉数据源（取最近一个暴露模型列表的会话）。
    pub available_models: Option<Vec<String>>,
    /// 会话创建时绑定的执行后端 kind（add-composer-agent-binding）；
    /// `None` = 配置的默认 kind。
    pub agent_kind: Option<String>,
    /// （wire-webui-sebas-agent-e2e D4）会话所属执行体（"acp"/"sebas"，
    /// 由复合后端打标）；`None` = 未打标。
    pub backend: Option<String>,
    /// （workbench-turn-queue 7.4）待生效提交条数——Rail 关闭确认对话框
    /// 点名「将丢弃 N 条」的数据源。
    pub pending_count: usize,
    /// （add-remote-execution-node 8.x）远端会话的节点/mode/悬空审批呈现信息。
    /// 直接透传 core 的 [`sebas_dispatch::RemoteSessionView`]：`None` = 主控本机
    /// 会话（节点维度对它不存在），**不伪造**一个 `online`。
    pub remote: Option<sebas_dispatch::RemoteSessionView>,
    /// （add-agent-mode-selection）操作者期望的 mode（控制面词汇）。
    /// （session-parallel-liveness-and-unread-polish 3.2，design D5b）**非空**
    /// `String`（缺省 `'ask'`）：wire/内存/UI 四层同一份字符串，无 null 路径
    /// 也无「null 读成 ask」的读侧投影——迁移在 core restore 点完成。
    pub desired_mode: String,
    /// （add-agent-mode-selection）执行体回报的实际生效 mode；`None` = 未声称
    /// 生效（与 desired 的差异如实可见）。
    pub effective_mode: Option<String>,
    /// （rail-declutter-unread D1）服务端累计的可见回复段数——rail 会话行
    /// 未读徽标 = `msg_count − 浏览器读锚`。随 `session.updated` 广播 +
    /// rail 10s 轮询兜底。
    pub msg_count: u64,
    /// （session-parallel-liveness-and-unread-polish 1.3）spawn 失败原因原文
    /// （`SessionInfo` 同名字段透传）。`None`/缺键 = 非 spawn-failed 会话；
    /// 失败会话行/详情据此就地呈现原因（session-lifecycle delta「failed
    /// spawn names the cause」）。非失败会话键不上 wire。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spawn_failure_reason: Option<String>,
    /// （session-slash-commands 2.2）agent 自广告的会话命令表（composer
    /// 命令面板数据源）。空 = 无命令面板（native 等诚实退化）。`#[serde(
    /// default, skip_serializing_if)]`：旧 core 报文无键 → 空表；本侧表空 →
    /// 键不上 wire（旧前端看到的形状不变）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_commands: Vec<sebas_acp::AvailableCommand>,
    /// （fix-pending-queue-liveness 2.3）「回合占用」的引擎事实（WORKING ∨
    /// 泊车 ∨ spawn 窗口）。提交控件的排队/停止形态据此判定；只在 `true`
    /// 时上 wire——键缺省 = 旧 core 组合，前端回退 `status_slug === 'working'`
    /// 判定（design D3 / Migration Plan）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub turn_engaged: bool,
    /// （add-webui-round7-gaps 1.1）会话累计 token 用量（引擎快照透传）。
    /// `None` = 引擎尚无 usage 事件（通用 ACP 无 token 上报——前端如实标
    /// 「未上报」，不以 0 冒充）；None 不上 wire。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<sebas_channels::AppUsage>,
    /// （agent-task-center 6.1/8.4）会话推进的 beads 任务 id；`None` = 非任务
    /// 会话（None 不上 wire——旧前端看到的行形状不变）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

/// Dashboard overview data.
#[derive(Debug, Clone, Serialize)]
pub struct DashboardData {
    pub active_count: usize,
    pub dormant_count: usize,
    pub spawning_count: usize,
    pub total_sessions: usize,
    /// Human-readable uptime, e.g. "2d 3h 14m". Formerly a raw second count
    /// labelled "Uptime (s)", which made the operator do the arithmetic.
    pub uptime: String,
    pub recent_sessions: Vec<SessionRow>,
    /// Summary of the WebUI's currently focused session, if any.
    pub active_session: Option<serde_json::Value>,
    /// URL-encoded key of the active session (shortcut for the template).
    pub active_session_key: Option<String>,
}

/// Router info for the settings page.
#[derive(Debug, Clone, Serialize, Default)]
pub struct RouterInfo {
    pub listen: Option<String>,
    pub provider_count: usize,
    pub debug: bool,
    /// 是否配置了鉴权（restore-webui-auth D2/D4）：`[service.webui] auth` 为
    /// `"rbac"` 或 `"token"` 时为 true，缺省/`""` 为 false。装配方按真实模式
    /// 写入——前端判模式走 `GET /api/auth/me`（恒 200 且区分三态），本字段
    /// 只回答「有没有开鉴权」。
    pub has_auth: bool,
    /// Provider names and their base URLs.
    pub providers: Vec<ProviderInfo>,
}

/// A single provider's info for display.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderInfo {
    pub name: String,
    /// 派生 preset 名；`None` = 自定义 provider。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub base_url_anthropic: Option<String>,
    pub base_url_openai_chat: Option<String>,
    pub base_url_openai_responses: Option<String>,
}

/// Card config data for the settings page.
#[derive(Debug, Clone, Serialize)]
pub struct CardConfigInfo {
    pub theme_color: String,
    pub fold_long_output: bool,
    pub thinking_display: String,
    pub max_user_text_chars: usize,
    pub max_tool_output_chars: usize,
}

/// One conversation entry on the session payload（workbench-conversation-view
/// 1.1，design D1/D2）：`GET /api/sessions/{key}` 与 summary 聚焦会话的
/// 有序条目序列中的一条。`kind` 是「谁说的」（prompt = 操作员提交，content =
/// agent 侧产出），`element_type` 是渲染类型（markdown/thinking/tool/error）；
/// 两侧同序，客户端无需按时间戳重建顺序。
#[derive(Debug, Clone, Serialize)]
pub struct ConversationEntryView {
    /// 0-based monotonic transcript position.
    pub position: u64,
    /// `"prompt"` | `"content"`.
    pub kind: String,
    /// `"markdown"` | `"thinking"` | `"tool"` | `"error"`.
    pub element_type: String,
    pub content: String,
    /// Unix seconds when the entry was appended. Anchors the client's
    /// seen-boundary seam to a stable identity that doesn't change when an
    /// earlier card refreshes in place.
    pub created_at_unix: u64,
    /// （workbench-agent-identity-and-process-folds 1.1）工具条目的结构化
    /// 折叠标题（`Read · src/main.rs` / `✓ Read · …`，core 构造，原样透传）。
    /// `None` = 旧条目无标题，前端回退通用标签；序列化时省略键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// （fix-webui-qa-defects 5.2，design D5）错误条目的失败分类
    /// （`spawn` | `stall` | `generic`），前端气泡标签按类如实渲染，不再
    /// 一律写死「spawn failed」。`None` = 旧条目，前端回退中性标签。
    /// 序列化时省略键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_class: Option<String>,
    /// （fold-tool-calls-into-process-tree 4.5）工具条目的上游 call id，
    /// 原样透传给前端（按 id 把调用与结果配对成一块）。`None` = 旧条目，
    /// 序列化时省略键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
}

/// 唯一显式转换（add-domain-layer 3.4，spec「presentation views no longer
/// re-list canonical fields」）：`ConversationEntryView` 的字段全部来自
/// canonical [`sebas_dispatch::TurnEntry`]，经此命名转换产出，不再手写
/// 逐字段罗列。
impl From<&sebas_dispatch::TurnEntry> for ConversationEntryView {
    fn from(t: &sebas_dispatch::TurnEntry) -> Self {
        Self {
            position: t.position,
            kind: t.kind.as_str().to_string(),
            element_type: t.element_type.as_str().to_string(),
            content: t.content.clone(),
            created_at_unix: t.created_at_unix,
            title: t.title.clone(),
            tool_use_id: t.tool_use_id.clone(),
            failure_class: t.failure_class.clone(),
        }
    }
}

impl ConversationEntryView {
    /// 未知遗留 `element_type` 归一为 markdown、内容不丢；thinking / tool /
    /// error / notice 原样透传（conversation-view 1.1/1.3、
    /// close-acceptance-blind-spots 4.2：前端靠它折叠 thinking、收工具组、
    /// 渲染错误气泡，notice 是零输出提示的中性信息条分支）。
    pub(crate) fn with_normalized_element_type(mut self) -> Self {
        if !matches!(
            sebas_domain::session::TurnElementType::from_wire(&self.element_type),
            sebas_domain::session::TurnElementType::Thinking
                | sebas_domain::session::TurnElementType::Tool
                | sebas_domain::session::TurnElementType::Error
                | sebas_domain::session::TurnElementType::Notice
                // （fix-webui-qa-findings D2）模式切换契约条目保持一等词表：
                // 不再归一为 generic markdown——前端 transcript 按独立条目
                // 类型渲染（权限 spec「first-class entry, not folded into
                // generic markdown」）。
                | sebas_domain::session::TurnElementType::PermissionModeResult
                // （fix-webui-qa-round8 1.1/5.2 review 补修）升级降级与模型
                // 切换留痕同为一等契约词——不在此列会被归一成 markdown，
                // 前端的中性系统条目渲染（含 testid）在快照路径整体丢失
                // （turn.append 直推保留原词、快照路径被洗掉，正是「推送在
                // 场即绿、开卷重挂即红」的劈叉形态）。
                | sebas_domain::session::TurnElementType::EscalateDowngrade
                | sebas_domain::session::TurnElementType::ModelChange
        ) {
            self.element_type = "markdown".to_string();
        }
        self
    }
}

/// 唯一显式转换（add-domain-layer 3.4）：[`SessionRow`] 的行字段全部由
/// canonical `SessionInfo` 投影产出。`is_active` 是**调用方上下文**（聚焦态
/// 比较），不属 SessionInfo 本身——转换后由 `build_session_rows` 覆盖。
impl From<&sebas_dispatch::SessionInfo> for SessionRow {
    fn from(info: &sebas_dispatch::SessionInfo) -> Self {
        // raw status 词表（含 spawn-failed 特判，与计数桶语义一致——
        // DashboardData 的计数由 build_session_rows 读 status 桶统计）。
        let status: &'static str = match info.status {
            SessionPhase::Active => "active",
            SessionPhase::Dormant => "dormant",
            // spawn-failed 不再被吞进 spawning：行上的 raw status 与派生 slug
            // 都必须如实呈现失败态（SessionStatus::derive 有专门分支）。
            SessionPhase::SpawnFailed => "spawn-failed",
            // 其余相位（含未知取值）都归入 spawning——既有的字符串兜底语义
            // 逐字保留，但现在是穷尽匹配：新增相位必须在这里表态。
            SessionPhase::Spawning
            | SessionPhase::Idle
            | SessionPhase::WaitingApproval
            | SessionPhase::Exited
            | SessionPhase::Closed
            | SessionPhase::Terminated
            | SessionPhase::Failed
            | SessionPhase::Unknown(_) => "spawning",
        };
        let derived = SessionStatus::derive(&info.status, info.phase.as_ref())
            // 8.4：有悬空审批的会话**在等**，不是在跑。（review 3c 补口）
            // 泊车维度本地/远端合并：本地读 parked_approvals，远端读 remote。
            .with_parked_approvals(match info.remote.as_ref() {
                Some(r) => r.parked_approvals,
                None => info.parked_approvals,
            });
        Self {
            encoded_key: crate::routes::encode_channel_key(&info.channel, &info.key),
            channel: info.channel.clone(),
            reference: info.key.clone(),
            session_id: info.session_id.clone(),
            session_id_short: info.session_id.as_deref().map(|s| middle_truncate(s, 18)),
            status,
            status_label: derived.label(),
            status_slug: derived.slug(),
            status_glyph: derived.glyph(),
            last_active: crate::routes::format_relative_time(info.last_active_unix),
            last_active_unix: info.last_active_unix,
            is_active: false,
            // 8.1 会话归属项目按 `(节点, 路径)`：远端会话的 project_dir 若按
            // 本机公式算 id，会挂到「本机同路径项目」下。
            project_id: crate::projects::project_id_for_session(info),
            // （fix-webui-qa-findings DD2，fix-webui-qa-round6 2.1）行命名预览
            // 只认**首条**用户消息锚定值（first_prompt_preview——引擎在首条
            // 消息落转写时捕获并随会话行持久化）。user_prompt 回退已删除：
            // user_prompt 是「当前回合」语义（crash/cancel 后跟随最新回合
            // prompt），绝不再进行名。无锚定值 = 尚无消息（占位会话），由
            // 前端按「未命名会话」呈现。
            prompt_preview: info.first_prompt_preview.clone().filter(|p| !p.is_empty()),
            // （5.1，design D6）label 随行下发。
            label: info.label.clone(),
            current_model: info.current_model.clone(),
            available_models: info.available_models.clone(),
            agent_kind: info.agent_kind.clone(),
            backend: info.backend.clone(),
            pending_count: info.pending.len(),
            remote: info.remote.clone(),
            desired_mode: info.desired_mode.as_str().to_string(),
            effective_mode: info.effective_mode.as_ref().map(|m| m.as_str().to_string()),
            // rail-declutter-unread 1.2：未读徽标的服务端计数随行下发。
            msg_count: info.msg_count,
            // （session-parallel-liveness-and-unread-polish 1.3）spawn 失败
            // 原因随行透传；None 不上 wire。
            spawn_failure_reason: info.spawn_failure_reason.clone(),
            available_commands: info.available_commands.clone(),
            turn_engaged: info.turn_engaged,
            // （add-webui-round7-gaps 1.1）用量随行透传（None 不上 wire）。
            usage: info.usage.clone(),
            // （agent-task-center 6.1）任务关联随行透传（None 不上 wire）。
            task_id: info.task_id.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SessionStatus;
    use sebas_domain::session::{CardPhase, SessionPhase};

    /// （type-session-vocabularies 4.3）**重构前写下的转录**回归：黄金样本里的
    /// 7 条条目（覆盖全部六种 `element_type` + 一条 prompt）反序列化后逐条渲染，
    /// 渲染结果必须与重构前逐条一致。
    ///
    /// 这是「读取既有转录」的机械闸门：词汇类型化只许改类型，不许改渲染。比对
    /// 输出随测试打印（`cargo test -- --nocapture`）。
    #[test]
    fn golden_transcript_renders_unchanged() {
        use super::ConversationEntryView;
        let doc: serde_json::Value = serde_json::from_str(include_str!(
            "../../sebas-domain/src/golden_session_vocabulary.json"
        ))
        .expect("黄金样本是合法 JSON");
        let entries = doc["turn_entries"].as_array().expect("turn_entries 数组");

        // 重构前的渲染基线 `(kind, element_type)`。
        let baseline = [
            ("prompt", "markdown"),
            ("content", "markdown"),
            ("content", "thinking"),
            ("content", "tool"),
            ("content", "error"),
            ("content", "notice"),
            // fix-webui-qa-findings D2：`permission_mode_result` 保持一等条目
            // 类型（不再归一为 markdown——权限 spec「first-class entry」）。
            ("content", "permission_mode_result"),
            // fold-tool-calls-into-process-tree 2.2：新增的带 title/tool_use_id
            // 工具条目（可选字段演进样本）——渲染仍是一等 tool 条目。
            ("content", "tool"),
        ];
        assert_eq!(entries.len(), baseline.len(), "黄金转录条目数变了");

        let mut compared = Vec::new();
        for (sample, (want_kind, want_element)) in entries.iter().zip(baseline) {
            let entry: sebas_dispatch::TurnEntry =
                serde_json::from_value(sample.clone()).expect("转录条目可反序列化");
            let view = ConversationEntryView::from(&entry).with_normalized_element_type();
            compared.push(format!(
                "pos={} raw={:<22} rendered=({}, {})",
                entry.position,
                sample["element_type"].as_str().unwrap_or("?"),
                view.kind,
                view.element_type
            ));
            assert_eq!(
                view.kind,
                want_kind,
                "kind 渲染变了:\n{}",
                compared.join("\n")
            );
            assert_eq!(
                view.element_type,
                want_element,
                "element_type 渲染变了:\n{}",
                compared.join("\n")
            );
            assert_eq!(view.content, entry.content, "内容不得丢");
        }
        // 比对输出（`--nocapture` 可见）。
        eprintln!("重构前转录渲染比对：\n{}", compared.join("\n"));
    }

    /// （fix-webui-qa-round8 1.1/5.2 review 补修）一等契约条目穿过 detail
    /// 投影时**不得**被归一成 markdown：升级降级（`escalate_downgrade`）与
    /// 模型切换留痕（`model_change`）的独立渲染（含 testid）依赖原词上
    /// wire。turn.append 直推保留原词、快照路径曾把两者洗掉——「推送在场
    /// 即绿、开卷重挂即红」的劈叉形态由此产生。
    #[test]
    fn contract_entry_types_survive_detail_normalization() {
        for raw in ["escalate_downgrade", "model_change"] {
            let entry = sebas_dispatch::TurnEntry {
                position: 0,
                kind: sebas_domain::session::TurnKind::Content,
                element_type: sebas_domain::session::TurnElementType::from_wire(raw),
                content: r#"{"from":"a","to":"b"}"#.to_string(),
                created_at_unix: 0,
                title: None,
                tool_use_id: None,
                failure_class: None,
            };
            let view =
                crate::models::ConversationEntryView::from(&entry).with_normalized_element_type();
            assert_eq!(
                view.element_type, raw,
                "contract type {raw} must not be normalized to generic markdown"
            );
        }
    }

    /// Every input the router can produce, including the two that used to
    /// leak a Feishu reaction name onto the screen (`Get`, `OnIt`) and the
    /// `Active` + empty case that must read Queued rather than Working.
    #[test]
    fn derives_every_status_row() {
        let cases = [
            (SessionPhase::Spawning, None, SessionStatus::Starting),
            (
                SessionPhase::Active,
                Some(CardPhase::Get),
                SessionStatus::Queued,
            ),
            (
                SessionPhase::Active,
                Some(CardPhase::OnIt),
                SessionStatus::Working,
            ),
            (
                SessionPhase::Active,
                Some(CardPhase::Done),
                SessionStatus::Done,
            ),
            (
                SessionPhase::Active,
                Some(CardPhase::CrossMark),
                SessionStatus::Failed,
            ),
            (SessionPhase::Active, None, SessionStatus::Queued),
            (SessionPhase::Dormant, None, SessionStatus::Dormant),
        ];
        for (state, phase, want) in cases {
            assert_eq!(
                SessionStatus::derive(&state, phase.as_ref()),
                want,
                "state={state:?} phase={phase:?}"
            );
        }
    }

    /// A dormant session keeps a stale phase in card state; the mapping state
    /// must win, or a closed session would still read "Working".
    #[test]
    fn mapping_state_outranks_a_stale_phase() {
        assert_eq!(
            SessionStatus::derive(&SessionPhase::Dormant, Some(&CardPhase::OnIt)),
            SessionStatus::Dormant
        );
        assert_eq!(
            SessionStatus::derive(&SessionPhase::Spawning, Some(&CardPhase::OnIt)),
            SessionStatus::Starting
        );
    }

    /// add-remote-execution-node 8.4：悬空审批把非终态投影为 Waiting（在等人，
    /// 不是在跑）；终态不因一条历史悬空审批而被改写；0 条不改变任何东西。
    #[test]
    fn parked_approvals_project_a_waiting_status() {
        assert_eq!(
            SessionStatus::Working.with_parked_approvals(2),
            SessionStatus::Waiting
        );
        assert_eq!(
            SessionStatus::Queued.with_parked_approvals(1),
            SessionStatus::Waiting
        );
        assert_eq!(
            SessionStatus::Starting.with_parked_approvals(1),
            SessionStatus::Waiting
        );
        // 终态不被改写：会话已经结束了。
        assert_eq!(
            SessionStatus::Done.with_parked_approvals(1),
            SessionStatus::Done
        );
        assert_eq!(
            SessionStatus::Failed.with_parked_approvals(1),
            SessionStatus::Failed
        );
        // 没有悬空审批 = 原状态。
        assert_eq!(
            SessionStatus::Working.with_parked_approvals(0),
            SessionStatus::Working
        );
    }

    /// Both ends of an id survive truncation, and the result never exceeds
    /// the budget — the point of eliding the middle rather than the tail.
    #[test]
    fn middle_truncate_keeps_both_ends() {
        use super::middle_truncate;
        // Short enough to pass through untouched.
        assert_eq!(middle_truncate("abc", 18), "abc");
        assert_eq!(
            middle_truncate("012345678901234567", 18),
            "012345678901234567"
        );

        let long = "sess_01H2XABCDEFGHJKMNPQRSTVWXYZ";
        let out = middle_truncate(long, 18);
        assert_eq!(out.chars().count(), 18, "must fit the budget exactly");
        assert!(out.starts_with("sess_"), "prefix lost: {out}");
        assert!(out.ends_with("VWXYZ"), "discriminating suffix lost: {out}");
        assert!(out.contains('\u{2026}'));

        // Multi-byte input must not be split mid character.
        let cjk = "\u{4f1a}\u{8bdd}\u{6807}\u{8bc6}\u{7b26}\u{4f1a}\u{8bdd}\u{6807}\u{8bc6}\u{7b26}\u{4f1a}\u{8bdd}\u{6807}\u{8bc6}\u{7b26}";
        assert_eq!(middle_truncate(cjk, 7).chars().count(), 7);
    }

    /// The slug is the `data-status` contract shared with the stylesheet and
    /// the endpoint tests, and the glyph is the non-colour channel. Both must
    /// be distinct per status or the board becomes ambiguous in greyscale.
    #[test]
    fn slugs_and_glyphs_are_distinct() {
        let all = [
            SessionStatus::Starting,
            SessionStatus::Queued,
            SessionStatus::Working,
            SessionStatus::Done,
            SessionStatus::Failed,
            SessionStatus::Dormant,
            SessionStatus::Waiting,
        ];
        let mut slugs: Vec<_> = all.iter().map(|s| s.slug()).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), all.len(), "slugs collide");

        let mut glyphs: Vec<_> = all.iter().map(|s| s.glyph()).collect();
        glyphs.sort_unstable();
        glyphs.dedup();
        assert_eq!(glyphs.len(), all.len(), "glyphs collide");

        for s in all {
            assert_eq!(s.slug(), s.label().to_lowercase(), "slug must match label");
        }
    }
}

#[cfg(test)]
mod conversion_tests {
    use super::*;

    fn info() -> sebas_dispatch::SessionInfo {
        sebas_dispatch::SessionInfo {
            channel: "web".into(),
            key: "web-7".into(),
            session_id: Some("sess_long_id_abcdef".into()),
            status: "active".into(),
            phase: Some("OnIt".into()),
            user_prompt: Some("提示词".into()),
            last_active_unix: 1_700_000_000,
            project_dir: Some("/tmp/proj".into()),
            current_model: Some("m".into()),
            available_models: Some(vec!["m".into()]),
            agent_kind: Some("claude".into()),
            usage: None,
            backend: Some("acp".into()),
            pending: vec![],
            remote: None,
            desired_mode: "edit".into(),
            effective_mode: Some("edit".into()),
            msg_count: 3,
            available_commands: vec![],
            turn_engaged: true,
            spawn_failure_reason: None,
            parked_approvals: 0,
            label: Some("标签".into()),
            first_prompt_preview: None,
            task_id: None,
        }
    }

    /// add-domain-layer 3.4：行形状由单一 From 转换产出；派生词
    /// （status/slug/glyph/encoded_key/project_id）逐字钉住。
    #[test]
    fn session_row_from_info_projects_every_field() {
        let row = SessionRow::from(&info());
        assert_eq!(row.encoded_key, "web%00web-7");
        assert_eq!(row.channel, "web");
        assert_eq!(row.reference, "web-7");
        assert_eq!(row.status, "active");
        assert_eq!(row.status_slug, "working");
        assert_eq!(row.status_label, "Working");
        assert_eq!(row.status_glyph, "▶");
        assert_eq!(row.session_id_short.as_deref(), Some("sess_long…d_abcdef"));
        assert!(!row.is_active, "is_active 是调用方上下文，缺省 false");
        // spawn-failed 的失败态如实投影。
        let mut failed = info();
        failed.status = "spawn-failed".into();
        failed.spawn_failure_reason = Some("炸了".into());
        let row = SessionRow::from(&failed);
        assert_eq!(row.status, "spawn-failed");
        assert_eq!(row.status_slug, "failed");
        assert_eq!(row.spawn_failure_reason.as_deref(), Some("炸了"));
    }

    /// 会话行序列化形状（api_endpoints_test 响应形状的单元侧镜像）。
    #[test]
    fn session_row_serialized_shape_is_pinned() {
        let row = SessionRow::from(&info());
        let v = serde_json::to_value(&row).unwrap();
        assert_eq!(v["encoded_key"], "web%00web-7");
        assert_eq!(v["status_slug"], "working");
        assert_eq!(v["label"], "标签");
        assert_eq!(v["turn_engaged"], true);
        // skip_serializing_if：非失败会话的失败原因键不上 wire。
        assert!(v.get("spawn_failure_reason").is_none());
        assert!(v.get("available_commands").is_none());
    }

    /// 对话条目视图与 canonical TurnEntry 逐字段等价。
    #[test]
    fn conversation_entry_view_from_turn_entry() {
        let t = sebas_dispatch::TurnEntry {
            position: 2,
            kind: "content".into(),
            element_type: "tool".into(),
            content: "📖".into(),
            created_at_unix: 42,
            title: Some("Read · a".into()),
            tool_use_id: Some("tc-1".into()),
            failure_class: None,
        };
        let view = ConversationEntryView::from(&t);
        assert_eq!(view.position, 2);
        assert_eq!(view.kind, "content");
        assert_eq!(view.element_type, "tool");
        assert_eq!(view.created_at_unix, 42);
        assert_eq!(view.title.as_deref(), Some("Read · a"));
        assert_eq!(view.tool_use_id.as_deref(), Some("tc-1"));
        assert!(view.failure_class.is_none());
    }
}
