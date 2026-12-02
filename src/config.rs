use crate::error::{Result, SebasError};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub feishu: FeishuConfig,
    #[serde(default)]
    pub acp: AcpConfig,
    #[serde(default)]
    pub dispatch: DispatchConfig,
    #[serde(default)]
    pub card: sebas_feishu::cards::CardConfig,
    #[serde(default)]
    pub media: MediaConfig,
    #[serde(default)]
    pub log: LogConfig,
    /// 受管服务的三节配置（simplify-service-config）：`[service.core]` /
    /// `[service.webui]` / `[service.router]`。旧的 `[watchdog.*]` 同名节
    /// 警告忽略（见 `warn_deprecated_watchdog_keys`）。
    #[serde(default)]
    pub service: ServiceConfig,
    /// watchdog 自身的运维配置：`[watchdog.im]` / `[watchdog.upgrade]` /
    /// `[watchdog.storage]` 与裸 `max_spawn_failures`（前缀保留 watchdog）。
    #[serde(default)]
    pub watchdog: WatchdogConfig,
    #[serde(default)]
    pub node_link: NodeLinkConfig,
    /// 工作区根目录（add-workspace-root）：机器级项目 containment 边界。
    /// 缺省段 = 装配点回退进程 cwd 并告警；`SEBAS_WORKSPACE_ROOT` env 优先。
    /// 顶层无 `deny_unknown_fields`，旧二进制忽略新键、新二进制忽略旧键，
    /// 双向滚动升级都不碎。
    #[serde(default)]
    pub workspace: WorkspaceConfig,
    /// 操作者级 skill 仓（add-agent-skills D5）：一行可选覆盖，无 enabled /
    /// per-backend 开关——目录缺失当空仓处理，投影面向「所有有落点的 backend」。
    #[serde(default)]
    pub skills: SkillsConfig,
    /// 本地回合用量账本的保留期（add-local-usage-statistics D2，
    /// `[usage_local]` 键族）。默认与 router 侧同值（30 天 / 20 万行 / 每小时），
    /// 独立可配——与 `[router]` 的 usage_* 键互不引用。顶层无
    /// `deny_unknown_fields`：旧二进制忽略本段、新二进制对段内未知键拒绝。
    #[serde(default)]
    pub usage_local: UsageLocalConfig,
}

/// `[usage_local]`：本地账本（usage_local.db）的保留期双闸 + 后台清理间隔。
/// 三个键语义与 `[router]` 的 usage_* 同款；`0` 分别表示关闭对应闸/间隔。
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageLocalConfig {
    /// 时间闸：早于该窗口（天）的本地记录被后台清理。`0` = 关闭时间闸。
    #[serde(default = "default_usage_local_retention_days")]
    pub retention_days: u64,
    /// 行数闸：行数超过该上限时清理最旧记录。`0` = 关闭行数闸。
    #[serde(default = "default_usage_local_max_rows")]
    pub max_rows: u64,
    /// 后台清理间隔（秒）。`0` = 关闭后台清理。
    #[serde(default = "default_usage_local_prune_interval_secs")]
    pub prune_interval_secs: u64,
}

impl Default for UsageLocalConfig {
    fn default() -> Self {
        Self {
            retention_days: default_usage_local_retention_days(),
            max_rows: default_usage_local_max_rows(),
            prune_interval_secs: default_usage_local_prune_interval_secs(),
        }
    }
}

impl UsageLocalConfig {
    /// 折算成 sink 的保留期策略（默认值与 router 侧 RetentionPolicy 同源）。
    pub fn policy(&self) -> crate::usage_local::LocalRetentionPolicy {
        crate::usage_local::LocalRetentionPolicy {
            retention_days: self.retention_days,
            max_rows: self.max_rows,
            prune_interval_secs: self.prune_interval_secs,
        }
    }
}

fn default_usage_local_retention_days() -> u64 {
    30
}
fn default_usage_local_max_rows() -> u64 {
    200_000
}
fn default_usage_local_prune_interval_secs() -> u64 {
    3600
}

/// 顶层 `[skills]` 段（add-agent-skills D5）：只有仓路径一个可选键。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SkillsConfig {
    /// skill 仓目录覆盖；缺省 `~/.agents/skills`。支持 `~` 展开（with_expanded_paths
    /// 管线）；空白视同未配置（全仓空值语义一致）。
    #[serde(default)]
    pub dir: Option<String>,
}

/// skill 仓缺省路径（proposal/design D5）。
pub const DEFAULT_SKILLS_DIR: &str = "~/.agents/skills";

/// 顶层 `[workspace]` 段（add-workspace-root D1）：workspace root 是机器级
/// 概念——webui 只是执法者之一，节点没有 `[watchdog.webui]` 节，放顶层使
/// 「这台机器的项目根」只配一次。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorkspaceConfig {
    /// 项目根目录。支持 `~` 展开（with_expanded_paths 管线）；按字面量保存、
    /// 不 canonicalize——范围判定（`within_workspace_root`）两侧同规范。
    #[serde(default)]
    pub root: Option<String>,
}

/// Wrapper for all ACP agent configs. TOML section `[acp.<agent>]` nests here.
/// Multi-agent: `default` names the kind used when a session does not request
/// one; `agents` maps an open kind slug to its driver-backed config.
/// `deny_unknown_fields` rejects legacy blocks like `[acp.claude]` at parse
/// time instead of silently dropping them.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcpConfig {
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub agents: std::collections::HashMap<String, AgentConfig>,
}

/// One configured agent, tagged by driver. `Claude` drives the dedicated
/// Claude Code path; `Acp` drives any native-ACP agent via a launch command;
/// `Pi` drives the pi coding agent over its own headless RPC protocol
/// (`pi --mode rpc`), which is not ACP.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "driver", rename_all = "snake_case")]
pub enum AgentConfig {
    Claude(AcpClaudeConfig),
    Acp {
        command: Vec<String>,
        #[serde(default = "default_startup_timeout")]
        startup_timeout_secs: u64,
        #[serde(default = "default_idle_kill")]
        idle_kill_secs: u64,
        /// 产品展示名（可选，仅用于 UI 呈现；缺省 = agent 键名本身）。
        #[serde(default)]
        display: Option<String>,
    },
    Pi(AcpPiConfig),
}

/// pi agent 的配置形态（add-pi-driver）：镜像 `AcpClaudeConfig` 的 spawn
/// 关键字段（path/args/sessions_dir/work_dir/两超时），因为 pi 与 claude 同为
/// 「专用驱动 + 自有协议」而非通用 ACP 的 `command` 形态。
#[derive(Debug, Clone, Deserialize)]
pub struct AcpPiConfig {
    #[serde(default = "default_pi_path")]
    pub path: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default = "default_pi_sessions_dir")]
    pub sessions_dir: String,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default = "default_startup_timeout")]
    pub startup_timeout_secs: u64,
    #[serde(default = "default_idle_kill")]
    pub idle_kill_secs: u64,
}

impl Default for AcpPiConfig {
    fn default() -> Self {
        Self {
            path: default_pi_path(),
            args: vec![],
            display: None,
            sessions_dir: default_pi_sessions_dir(),
            work_dir: None,
            startup_timeout_secs: default_startup_timeout(),
            idle_kill_secs: default_idle_kill(),
        }
    }
}

impl AgentConfig {
    /// 本定义的完整 launch argv（claude → path + args；acp → command；
    /// pi → path + args）。
    pub fn command(&self) -> Vec<String> {
        match self {
            AgentConfig::Claude(c) => {
                let mut v = vec![c.path.clone()];
                v.extend(c.args.clone());
                v
            }
            AgentConfig::Acp { command, .. } => command.clone(),
            AgentConfig::Pi(c) => {
                let mut v = vec![c.path.clone()];
                v.extend(c.args.clone());
                v
            }
        }
    }

    /// 静态 launch 策略标签：`"claude"` / `"acp"` / `"pi"`。
    pub fn driver_tag(&self) -> &'static str {
        match self {
            AgentConfig::Claude(_) => "claude",
            AgentConfig::Acp { .. } => "acp",
            AgentConfig::Pi(_) => "pi",
        }
    }

    /// 产品展示名（可选 display 字段；缺省 None 由 catalog 层按 id 推导）。
    pub fn display(&self) -> Option<String> {
        match self {
            AgentConfig::Claude(c) => c.display.clone(),
            AgentConfig::Acp { display, .. } => display.clone(),
            AgentConfig::Pi(c) => c.display.clone(),
        }
    }

    /// The configured work directory (claude and pi carry one).
    pub fn work_dir(&self) -> Option<String> {
        match self {
            AgentConfig::Claude(c) => c.work_dir.clone(),
            AgentConfig::Pi(c) => c.work_dir.clone(),
            AgentConfig::Acp { .. } => None,
        }
    }

    /// The startup timeout for this agent definition.
    pub fn startup_timeout(&self) -> std::time::Duration {
        let secs = match self {
            AgentConfig::Claude(c) => c.startup_timeout_secs,
            AgentConfig::Acp {
                startup_timeout_secs,
                ..
            } => *startup_timeout_secs,
            AgentConfig::Pi(c) => c.startup_timeout_secs,
        };
        std::time::Duration::from_secs(secs.max(1))
    }

    /// The idle-kill timeout for this agent definition (0 = never expire).
    pub fn idle_kill_secs(&self) -> u64 {
        match self {
            AgentConfig::Claude(c) => c.idle_kill_secs,
            AgentConfig::Acp { idle_kill_secs, .. } => *idle_kill_secs,
            AgentConfig::Pi(c) => c.idle_kill_secs,
        }
    }

    /// pi agent 实例的 sessions 目录（`--session-dir` 的注入源）；其余
    /// driver 无此字段（`None`）。
    pub fn pi_sessions_dir(&self) -> Option<String> {
        match self {
            AgentConfig::Pi(c) => Some(c.sessions_dir.clone()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct FeishuConfig {
    /// 显式启用开关（feishu 可选，make-feishu-optional-webui-primary）：
    /// - `Some(true)`：强制接入（凭据不完整会在 validate 报错）。
    /// - `Some(false)`：强制不接入（即使凭据齐全也不起飞书）。
    /// - `None`（缺省）：回退历史隐式判定 = `app_id` 与 `app_secret` 双非空。
    #[serde(default)]
    pub enabled: Option<bool>,
    // serde-default（空串）让 TOML 缺字段时解析不报错，把「必填」判定留给
    // validate() —— 这样 env 覆盖（SEBAS_FEISHU_APP_ID/SECRET）才有机会
    // 在 validate 前补齐字段（openspec/specs/cli-service/spec.md env > TOML）。
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub app_secret: String,
    #[serde(default)]
    pub owner_id: String,
    #[serde(default = "default_chat_types")]
    pub allowed_chat_types: Vec<String>,
    /// Optional message sent to each restored chat on daemon startup.
    /// Empty (default) = nothing sent.
    #[serde(default)]
    pub hello_msg: String,
    /// 机器人名称（用于群聊 @ 检测）。群聊中只有 @ 了机器人的消息才会被处理。
    /// 空字符串 = 不检查 @（处理所有消息）。
    #[serde(default)]
    pub bot_name: String,
    /// 飞书**新**会话的默认执行体开关（make-feishu-optional-webui-primary）。
    ///
    /// **退休（make-pi-the-builtin-agent 1.3，design D5）**：内置 `native` 槽位已
    /// 改指 pi driver（ACP 侧），飞书新会话不再进进程内内核——本键保留仅为配置
    /// 兼容（旧 config 不因未知键报错），但不再影响路由。内核仅服务 legacy
    /// `agent-*` 会话（既有会话的 resume/续聊读路径）。
    #[serde(default)]
    pub native_default: bool,
}

impl FeishuConfig {
    /// feishu 是否启用：显式 `enabled` 优先；缺省回退历史隐式判定
    /// （app_id 与 app_secret 双非空 = 接入，sebas-2ty）。
    pub fn is_enabled(&self) -> bool {
        self.enabled
            .unwrap_or(!self.app_id.is_empty() && !self.app_secret.is_empty())
    }

    /// feishu 是否启用：app_id 与 app_secret 同时非空。
    /// 两者同时为空 = 不接入飞书（feishu 可选，sebas-2ty）。
    /// 保持历史命名，内部委托给显式开关优先的 `is_enabled`。
    pub fn enabled(&self) -> bool {
        self.is_enabled()
    }
}

impl Default for FeishuConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            app_id: String::new(),
            app_secret: String::new(),
            owner_id: String::new(),
            allowed_chat_types: default_chat_types(),
            hello_msg: String::new(),
            bot_name: String::new(),
            native_default: false,
        }
    }
}

/// 飞书真实 wire 值只有 "p2p"（私聊）和 "group"（群聊）；"private" 是
/// 字段缺失时的本地缺省幻影值（events.rs），过滤侧另做 private↔p2p
/// 别名归一化兜底。sebas-5y5：旧默认 ["private","group"] 按字面匹配
/// 会把所有真实私聊消息静默丢弃。
fn default_chat_types() -> Vec<String> {
    vec!["p2p".into(), "group".into()]
}

#[derive(Debug, Clone, Deserialize)]
pub struct AcpClaudeConfig {
    #[serde(default = "default_claude_path")]
    pub path: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// 产品展示名（workbench-agent-wire-fix 3.1，可选）：仅用于 UI 呈现，
    /// 不是 wire 标识；缺省由目录层回退 agent id 本身
    /// （fix-webui-qa-defects 7.1：不再按 driver 推导 "Claude Code"）。
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default = "default_sessions_dir")]
    pub sessions_dir: String,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default = "default_startup_timeout")]
    pub startup_timeout_secs: u64,
    #[serde(default = "default_idle_kill")]
    pub idle_kill_secs: u64,
    /// （add-claude-model-slots 1.2）claude 模型档位映射：结构化 TOML table
    /// ——键为档位名（`fable`/`opus`/`sonnet`/`haiku`）+ `default` 键。`None`
    /// （键缺省）= 未配置（回退内置别名表）。旧裸数组形态（`models = [...]`）
    /// 在解析期以点名 `models` 键的错误拒绝（不静默容忍）。
    #[serde(default, deserialize_with = "deserialize_claude_models")]
    pub models: Option<sebas_models::agent::ModelSlotMapping>,
}

impl Default for AcpClaudeConfig {
    fn default() -> Self {
        Self {
            path: default_claude_path(),
            args: vec![],
            display: None,
            sessions_dir: default_sessions_dir(),
            work_dir: None,
            startup_timeout_secs: default_startup_timeout(),
            idle_kill_secs: default_idle_kill(),
            models: None,
        }
    }
}

impl AcpClaudeConfig {
    /// （add-claude-model-slots 1.2/D3）本 agent 实例生效的模型词汇，单一
    /// 归一出处：有映射 → `default` + 启用档（强弱序）；无映射 → 内置别名表。
    pub fn resolved_models(&self) -> Vec<String> {
        match &self.models {
            Some(m) => m.resolved_aliases(),
            None => sebas_acp::claude::builtin_claude_models(),
        }
    }
}

/// （add-claude-model-slots 1.2）`[acp.agents.<id>]` 的 `models` 键反序列化：
/// 只接受结构化映射 table；旧裸数组在解析期以点名 `models` 键的错误拒绝。
fn deserialize_claude_models<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<sebas_models::agent::ModelSlotMapping>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;
    let raw = toml::Value::deserialize(deserializer)?;
    let json = serde_json::to_value(&raw).map_err(D::Error::custom)?;
    match json {
        serde_json::Value::Object(_) => serde_json::from_value::<
            sebas_models::agent::ModelSlotMapping,
        >(json)
            .map(Some)
            .map_err(|e| {
                D::Error::custom(format!(
                    "`models` 键形态非法：{e}（期望档位名 fable/opus/sonnet/haiku + default 键）"
                ))
            }),
        other => Err(D::Error::custom(format!(
            "`models` 键期望结构化映射 table（档位名 fable/opus/sonnet/haiku + default 键），\
             得到 {other}；旧裸数组形态已不再支持"
        ))),
    }
}

fn default_claude_path() -> String {
    "claude".into()
}
fn default_sessions_dir() -> String {
    "~/.claude/sessions".into()
}
/// pi 二进制缺省名（`pi` 在 PATH 上）。
fn default_pi_path() -> String {
    "pi".into()
}
/// pi 会话目录缺省（pi 自身文档的默认落点；与
/// `sebas_pi_embedded::DEFAULT_PI_SESSIONS_DIR` / `sebas_models` 常量同值——
/// 都是「pi 缺省」的如实镜像）。
fn default_pi_sessions_dir() -> String {
    "~/.pi/agent/sessions".into()
}
fn default_startup_timeout() -> u64 {
    30
}
fn default_idle_kill() -> u64 {
    172800
}

impl AcpConfig {
    /// The kind used when a session does not request one.
    ///
    /// Resolution order (add-pi-driver D6): an explicit `default` always wins;
    /// with no explicit default and exactly one configured agent that agent is
    /// the implicit default; with **no agents at all** the fallback chain is
    /// probed at parse time (`pi` → `claude`) and recorded in `default`, so
    /// this only reaches the hardcoded `"pi"` when nothing was configured and
    /// no fallback binary resolved (the historical failure case — validation
    /// then reports `pi` as unreachable rather than silently picking another).
    pub fn default_kind(&self) -> &str {
        self.default.as_deref().unwrap_or(DEFAULT_FALLBACK_KIND)
    }

    /// The executable (argv[0]) of the default agent, for reachability checks.
    /// When the default kind has no configured entry (the zero-agent fallback),
    /// the kind name itself is the binary to probe.
    fn default_kind_binary(&self) -> String {
        self.command_for(self.default_kind())
            .and_then(|mut v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.remove(0))
                }
            })
            .unwrap_or_else(|| self.default_kind().to_string())
    }

    /// The full argv (executable + args) for an agent kind, if configured.
    pub fn command_for(&self, kind: &str) -> Option<Vec<String>> {
        self.agents.get(kind).map(AgentConfig::command)
    }

    /// 静态 launch 策略标签（配置层概念，不上 wire；workbench-agent-wire-fix
    /// D3/A）：`"claude"` 或 `"acp"`。未知 kind 返回空串。
    pub fn driver_tag_of(&self, kind: &str) -> String {
        self.agents
            .get(kind)
            .map(|a| a.driver_tag().to_string())
            .unwrap_or_default()
    }

    /// 产品展示名（可选 display 字段；缺省 None 由 catalog 层按 driver 推导）。
    pub fn display_for(&self, kind: &str) -> Option<String> {
        self.agents.get(kind).and_then(AgentConfig::display)
    }

    /// The configured work directory for an agent kind (Claude only for now).
    pub fn work_dir_for(&self, kind: &str) -> Option<String> {
        self.agents.get(kind).and_then(AgentConfig::work_dir)
    }

    /// The startup timeout for an agent kind.
    pub fn startup_timeout_for(&self, kind: &str) -> std::time::Duration {
        self.agents
            .get(kind)
            .map(AgentConfig::startup_timeout)
            .unwrap_or_else(|| std::time::Duration::from_secs(default_startup_timeout().max(1)))
    }

    /// The idle-kill timeout for an agent kind (0 = never expire).
    pub fn idle_kill_for(&self, kind: &str) -> u64 {
        self.agents
            .get(kind)
            .map(AgentConfig::idle_kill_secs)
            .unwrap_or_else(default_idle_kill)
    }

    /// Resolve the implicit default when no explicit `default` is set
    /// (add-pi-driver D6). Resolution order:
    ///
    /// 1. exactly one agent configured → that agent;
    /// 2. several agents configured → the first of the priority chain
    ///    (`pi` → `claude`) that **is configured**; if neither is, the
    ///    alphabetically-first configured agent (deterministic — never leaves a
    ///    multi-agent config without a default, which would otherwise fail
    ///    startup by probing an unconfigured binary);
    /// 3. no agents configured → the built-in kind is the process-internal pi
    ///    slot (embed-pi-agent-runtime): never probe a binary, always resolve to
    ///    [`DEFAULT_FALLBACK_KIND`]. Availability is reported separately by the
    ///    provider registry, not by startup validation.
    ///
    /// Idempotent; called once in `parse`.
    fn apply_implicit_default(&mut self) {
        if self.default.is_some() {
            return;
        }
        if self.agents.len() == 1 {
            let only = self.agents.keys().next().cloned().unwrap_or_default();
            if !only.is_empty() {
                self.default = Some(only);
            }
            return;
        }
        if !self.agents.is_empty() {
            // 多 agent：优先链中「已配置」者，否则取字典序最小的已配置 agent
            // （确定性），绝不留下未设 default 的多 agent 配置。
            let chosen = DEFAULT_FALLBACK_KINDS
                .iter()
                .find(|k| self.agents.contains_key(**k))
                .map(|k| (*k).to_string())
                .or_else(|| self.agents.keys().min().cloned());
            if let Some(kind) = chosen {
                self.default = Some(kind);
            }
            return;
        }
        let probed = probe_fallback_kind();
        tracing::info!(
            kind = %probed,
            "no agent configured; fallback default resolved by probing pi then claude"
        );
        self.default = Some(probed.to_string());
    }
}

/// 多 agent 未设 default 时的优先链（pi 优先，claude 兜底）。
pub const DEFAULT_FALLBACK_KINDS: [&str; 2] = ["pi", "claude"];
/// 零 agent 配置的兜底 kind：内置 PI 槽位是进程内 embedded，恒存在。
pub const DEFAULT_FALLBACK_KIND: &str = "pi";

/// 零 agent 配置的回退 kind。**不再探测二进制**（embed-pi-agent-runtime：
/// 内置 pi 是进程内执行体，可用性只看 provider 配置），恒为
/// [`DEFAULT_FALLBACK_KIND`]。
fn probe_fallback_kind() -> &'static str {
    DEFAULT_FALLBACK_KIND
}

/// persist-session-map 3.3（design D5）：`[dispatch]` 段显式拒绝未知键——
/// 退休的 `state_file` 残留在配置里会以未知键**报错**启动失败，而不是
/// 「能解析但不生效」的假键（后者会让操作员误以为配置仍生效）。与 `[acp]`
/// 段同一裁决；无发布版，滚动升级兼容不是约束。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchConfig {
    #[serde(default = "default_channel_buffer")]
    pub channel_buffer: usize,
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent_sessions: usize,
    /// （fix-pending-queue-liveness 1.2）回合停滞看门狗阈值（秒）：WORKING
    /// 会话在无泊车审批、且持续该时长**没有任何事件**到达时，引擎强制把回合
    /// 收尾到终态、drain 待执行队列，并发出 warn 通知。`0` = 关闭看门狗。
    /// 默认 600（10 分钟）：claude 驱动自带的 hang 升级链（5m 静默 →
    /// interrupt ×3 → SIGTERM）先于它触发，看门狗只兜驱动判不了的场景。
    #[serde(default = "default_turn_stall_timeout")]
    pub turn_stall_timeout: u64,
    /// （fix-webui-qa-round9 1.2，session-transcript-durability）会话面
    /// checkpoint 周期（秒）：转录/泊车审批/会话级 usage 的周期兜底落盘
    /// 间隔。审批事件另有即时 checkpoint，不受本值影响。`0` = 关闭周期
    /// 兜底（事件驱动即时 checkpoint 仍生效）。默认 30（spec：不超过
    /// 30 秒一次）。
    #[serde(default = "default_checkpoint_interval_secs")]
    pub checkpoint_interval_secs: u64,
}

impl Default for DispatchConfig {
    fn default() -> Self {
        Self {
            channel_buffer: default_channel_buffer(),
            max_concurrent_sessions: default_max_concurrent(),
            turn_stall_timeout: default_turn_stall_timeout(),
            checkpoint_interval_secs: default_checkpoint_interval_secs(),
        }
    }
}

fn default_channel_buffer() -> usize {
    256
}
fn default_max_concurrent() -> usize {
    32
}
fn default_turn_stall_timeout() -> u64 {
    600
}
fn default_checkpoint_interval_secs() -> u64 {
    30
}

fn default_node_link_listen() -> String {
    "127.0.0.1:9878".into()
}
fn default_node_link_token_ttl_secs() -> u64 {
    900
}

/// 执行节点入站链路（add-remote-execution-node）。
///
/// 默认**关**：这是一个新的网络入站面，必须显式打开。默认只监听回环——
/// 把它暴露到别的网络接口是部署决策（TLS 由部署方终止）。
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct NodeLinkConfig {
    /// 是否开放节点入站端点。
    #[serde(default)]
    pub enabled: bool,
    /// 监听地址（须为 `IP:PORT`；不接受域名，避免启动期解析歧义）。
    #[serde(default = "default_node_link_listen")]
    pub listen: String,
    /// 节点注册表文件；缺省为状态目录下的 `nodes.json`（single-state-dir
    /// 4.2，从 config 文件同目录迁来——唯一默认位置变化的落点）。
    #[serde(default)]
    pub registry_file: Option<String>,
    /// 首次启动（无节点且无待用 token）自动签发的配对 token 的有效期（秒）。
    /// bootstrap token 只用于把第一台节点接进来，之后管理入口接手。
    #[serde(default = "default_node_link_token_ttl_secs")]
    pub bootstrap_token_ttl_secs: u64,
}

impl Default for NodeLinkConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            listen: default_node_link_listen(),
            registry_file: None,
            bootstrap_token_ttl_secs: default_node_link_token_ttl_secs(),
        }
    }
}

/// 注册表路径推导（single-state-dir 4.2）：显式配置键优先（优先级不变，
/// tilde 展开），否则落在**状态目录**下的 `nodes.json`（此前默认是 config
/// 文件同目录——那是唯一发生迁移的落点，design D7）。
pub fn node_link_registry_path(
    registry_file: Option<&str>,
    _config_path: &std::path::Path,
) -> std::path::PathBuf {
    match registry_file {
        Some(p) if !p.trim().is_empty() => std::path::PathBuf::from(expand_tilde(p)),
        _ => sebas_domain::state_paths::StatePath::NodeRegistry.resolve(),
    }
}

impl NodeLinkConfig {
    /// 以已知 config 文件路径解析注册表位置。
    pub fn registry_path(&self, config_path: &std::path::Path) -> std::path::PathBuf {
        node_link_registry_path(self.registry_file.as_deref(), config_path)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct MediaConfig {
    #[serde(default = "default_download_dir")]
    pub download_dir: String,
    #[serde(default = "default_max_file_size")]
    pub max_file_size: u64,
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            download_dir: default_download_dir(),
            max_file_size: default_max_file_size(),
        }
    }
}

fn default_download_dir() -> String {
    // unify-sebas-home 4.1：media 下载缓存收编进 sebas home
    // （`<SEBAS_HOME>/cache/downloads`），不再落 `~/.cache/sebas`。serde
    // 缺省在 config 装载期求值——env 在场即生效；显式 `[media] download_dir`
    // 键照旧覆盖。返回值已是绝对路径（sebas_home 内部展开 tilde），后续
    // expand_tilde 对绝对路径是空操作。
    sebas_domain::state_paths::StatePath::MediaDownloads
        .resolve()
        .display()
        .to_string()
}
fn default_max_file_size() -> u64 {
    52_428_800
}

#[derive(Debug, Clone, Deserialize)]
pub struct LogConfig {
    #[serde(default = "default_log_level")]
    pub level: String,
    #[serde(default)]
    pub file: Option<String>,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: default_log_level(),
            file: None,
        }
    }
}

fn default_log_level() -> String {
    "info".into()
}

/// 受管服务三节的配置载体（simplify-service-config）：core / webui /
/// router 的配置节更名 `[watchdog.*]` → `[service.*]`；im/upgrade/storage
/// 保留 `[watchdog.*]` 前缀，仍在 [`WatchdogConfig`]。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServiceConfig {
    #[serde(default)]
    pub core: ServiceCoreConfig,
    #[serde(default)]
    pub webui: ServiceWebUiConfig,
    #[serde(default)]
    pub router: ServiceRouterConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WatchdogConfig {
    #[serde(default)]
    pub upgrade: WatchdogUpgradeConfig,
    #[serde(default)]
    pub storage: WatchdogStorageConfig,
    #[serde(default)]
    pub im: WatchdogImConfig,
    /// 受管服务连续 spawn 失败上限（fail-fast-on-startup-errors D1）：同一
    /// 服务连续 spawn 失败（或 ready 前 early-fatal 退出）达到该值 → 服务进入
    /// `failed-startup` 终态、watchdog 以 EX_TEMPFAIL (75) 退出，不再无限重试。
    /// 默认 3；`WatchdogConfig::default()` 与 TOML 缺省共用同一来源。
    #[serde(default = "default_max_spawn_failures")]
    pub max_spawn_failures: u32,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            upgrade: Default::default(),
            storage: Default::default(),
            im: Default::default(),
            max_spawn_failures: default_max_spawn_failures(),
        }
    }
}

fn default_max_spawn_failures() -> u32 {
    3
}

/// `sebas run` 模式下 core 子进程（会话核心 + ACP）的路径配置。
/// core 恒启动（enable-core-by-default）：无 `enabled` 开关，watchdog
/// 无条件拉起并监督；旧的 `enabled` 键被忽略并告警（见
/// `warn_deprecated_watchdog_keys`）。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServiceCoreConfig {
    /// core session channel 的 Unix socket 路径（openspec/changes/
    /// add-core-session-channel）。空/缺省 → `<SEBAS_HOME>/run/core.sock`
    /// （unify-sebas-home D4；XDG_RUNTIME_DIR 不再参与）。
    #[serde(default)]
    pub channel_path: Option<String>,
    /// core session channel 的握手 secret 文件路径（harden-core-channel-deployment
    /// D1）。空/缺省 → `<config 文件所在目录>/core.secret`。core 自动武装时把
    /// 本次启动的 secret 原子写入该文件（0600），无 env 注入的通道客户端
    /// （standalone webui / im / router 订阅）按 env → 文件顺序发现密钥。
    #[serde(default)]
    pub secret_file: Option<String>,
}

/// 解析 core session channel 的 secret 文件路径（D1 纯函数）：
/// `[service.core] secret_file` 显式键优先（`~` 由 with_expanded_paths 展开）；
/// 缺省推导为 `<config 文件所在目录>/core.secret`。双进程（core 与客户端）
/// 读同一份 `-c` config，路径天然一致；沙箱用自己的 config，隔离天然成立。
pub fn core_secret_file_path(
    secret_file: Option<&str>,
    config_path: &std::path::Path,
) -> std::path::PathBuf {
    match secret_file {
        Some(p) if !p.trim().is_empty() => std::path::PathBuf::from(expand_tilde(p)),
        _ => {
            let dir = config_path
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            dir.join("core.secret")
        }
    }
}

impl ServiceCoreConfig {
    /// 以已知 config 文件路径解析 secret 文件位置（`core_secret_file_path`
    /// 的方法形态，调用方不必拆字段）。
    pub fn secret_file_path(&self, config_path: &std::path::Path) -> std::path::PathBuf {
        core_secret_file_path(self.secret_file.as_deref(), config_path)
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ServiceWebUiConfig {
    /// Let watchdog own the WebUI lifecycle. 默认开：watchdog 唯一默认启动
    /// 的服务，其余（core/router）由 WebUI 服务页按需启停。
    #[serde(default = "default_webui_enabled")]
    pub enabled: bool,
    /// Bind address. Phase 2.3 tightens non-loopback security.
    #[serde(default = "default_webui_host")]
    pub host: String,
    /// Bind port for watchdog-owned WebUI.
    #[serde(default = "default_webui_port")]
    pub port: u16,
    /// 登录鉴权总开关（add-webui-auth-switch）。默认 true：凭据存在即强制
    /// 登录。测试/联调环境可设 false 全路由免登录；关闭时非 loopback bind
    /// 一律拒绝（见 webui_cmd 的安全门）。
    #[serde(default = "default_webui_auth")]
    pub auth: bool,
    /// 归档保留期（天）。默认 30；过期归档在 webui 启动时及每次列表请求时
    /// 删除（add-project-session-actions）。配置项归属 `[service.webui]`
    /// （webui 配置的现唯一归属地，无独立 `[webui]` 顶层节）。
    #[serde(default = "default_archive_retention_days")]
    pub archive_retention_days: u64,
    /// 任务中心开关（agent-task-center 11.1）。默认 true：项目任务面板
    /// （`/api/projects/{id}/tasks/*` 与 `tasks.watch` WS 订阅）可用。关闭
    /// 时任务面 503 并点名配置键，其余 WebUI 面不受影响。任务中心依赖本机
    /// `bd` CLI（beads ≥ 1.3.4）；`bd` 缺失时任务面板内联显示安装指引，
    /// 与本开关无关。
    #[serde(default = "default_task_center_enabled")]
    pub task_center_enabled: bool,
    // 兼容性（add-workspace-root）：未标 `deny_unknown_fields`，旧键
    // `allowed_roots` 出现在配置里被静默忽略、解析不报错——白名单机制已由
    // 单一 workspace root 接管（顶层 `[workspace] root` / `SEBAS_WORKSPACE_ROOT`）。
}

impl Default for ServiceWebUiConfig {
    fn default() -> Self {
        Self {
            enabled: default_webui_enabled(),
            host: default_webui_host(),
            port: default_webui_port(),
            auth: default_webui_auth(),
            archive_retention_days: default_archive_retention_days(),
            task_center_enabled: default_task_center_enabled(),
        }
    }
}

fn default_archive_retention_days() -> u64 {
    30
}

fn default_task_center_enabled() -> bool {
    true
}

/// 解析生效的 workspace root（add-workspace-root，spec「解析顺序」）：
/// `SEBAS_WORKSPACE_ROOT` 环境变量 > 配置项 `[workspace] root` > 回退进程
/// cwd。返回 `(根, 是否回退)`；回退时**装配点**应打一条启动告警（D5：判定
/// 函数本身不打日志——它被高频调用，告警是启动期事实）。env / config 取值
/// 按字面量保存（`~` 展开只走 config 管线，见 `with_expanded_paths`），是否
/// canonicalize 由范围判定函数负责——`within_workspace_root` 两侧同规范。
/// 空值语义与全仓一致：空白/纯空白字符串视同未配置。
pub fn resolve_workspace_root(
    env: Option<&str>,
    config_root: Option<&str>,
    cwd: &std::path::Path,
) -> (std::path::PathBuf, bool) {
    let explicit = env
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            config_root
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from)
        });
    match explicit {
        Some(root) => (root, false),
        None => (cwd.to_path_buf(), true),
    }
}

/// add-system-dir-denylist 3.1：workspace root 解析为系统目录时打启动 warn
/// （不阻断——名单对 root 只提示不执法，注册层才是执法线）。判定与注册
/// 执法同源（sebas_webui::fs::is_system_dir，双侧 canonicalize 精确匹配），
/// 抽成小函数供两处装配点（run.rs core --webui / webui_cmd.rs 独立 webui）
/// 共用与直测。
pub(crate) fn warn_if_workspace_root_is_system_dir(root: &std::path::Path) {
    if sebas_webui::fs::is_system_dir(root) {
        let msg = format!(
            "workspace root 解析为系统目录 {}；系统目录不可注册为项目，且此配置下注册围栏形同虚设——建议改指具体工作区（[workspace] root 或 SEBAS_WORKSPACE_ROOT）",
            root.display()
        );
        tracing::warn!("{msg}");
        eprintln!("warning: {msg}");
    }
}

fn default_webui_enabled() -> bool {
    true
}

fn default_webui_auth() -> bool {
    true
}

fn default_webui_host() -> String {
    "127.0.0.1".into()
}

fn default_webui_port() -> u16 {
    9797
}

/// watchdog 模式下 router 子进程的开关（默认关：未 opt-in 不 spawn）。
/// router 只以独立进程存在（unify-router-process-shape）：手工
/// `sebas router` 或本开关开启后的 watchdog 受管子进程，同一入口；
/// 内嵌形态（`core --router`）已删除（sebas-08c）。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServiceRouterConfig {
    #[serde(default)]
    pub enabled: bool,
}

/// `[watchdog.im]`：独立 IM 服务（`sebas im`）的托管开关。缺省跟随飞书
/// 启用判定（`[feishu] enabled` 或隐式回退）；显式给出时以显式值为准
/// （extract-im-service，spec feishu-option / watchdog）。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WatchdogImConfig {
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WatchdogUpgradeConfig {
    /// GitHub 仓库（owner/repo）
    #[serde(default = "default_github_repo")]
    pub github_repo: String,
    /// release 更新（下载 + 校验 + 安装）的 updater 子进程超时（秒）。
    #[serde(default = "default_updater_timeout")]
    pub updater_timeout_secs: u64,
    /// dev 更新（cargo build --release）的 updater 子进程超时（秒）。
    /// 编译整个 workspace 可耗时数分钟，故默认远大于 release 路径。
    #[serde(default = "default_dev_build_timeout")]
    pub dev_build_timeout_secs: u64,
}

impl Default for WatchdogUpgradeConfig {
    fn default() -> Self {
        Self {
            github_repo: default_github_repo(),
            updater_timeout_secs: default_updater_timeout(),
            dev_build_timeout_secs: default_dev_build_timeout(),
        }
    }
}

impl WatchdogUpgradeConfig {
    /// updater 子进程超时：dev 走编译路径，给足编译时间；release 只下载安装。
    pub fn updater_timeout(&self, dev: bool) -> std::time::Duration {
        let secs = if dev {
            self.dev_build_timeout_secs
        } else {
            self.updater_timeout_secs
        };
        std::time::Duration::from_secs(secs.max(1))
    }
}

/// 二期移出的能力在配置里留下的段/键（lean-workbench-phase1 D11 /
/// single-process-workbench「Retired configuration is tolerated」）。
///
/// router 网关、watchdog、飞书、节点链路、独立 core 会话通道（通道路径与
/// 握手密钥）、webui 登录——这些能力整体搬到二期，配置里残留的段/键不再
/// 被产品消费。本 change 的收尾阶段会把这些字段从 typed 结构里删除；在那
/// 之前，本扫描是「写了但没人读」的唯一可见性来源：命中即由
/// [`warn_retired_config_keys`] 打**一条**警告点名全部被忽略的键。
///
/// 解析本身不受影响（旧配置必须照常启动是规格要求）。保留段照旧走
/// `deny_unknown_fields`——本扫描只处理**退休键**，不替保留段兜底打错的键。
fn retired_config_keys(raw: &str) -> Vec<String> {
    let Ok(value) = raw.parse::<toml::Table>() else {
        return Vec::new(); // 语法错误由主 parse 报错，这里不抢戏
    };
    let mut hits: Vec<String> = Vec::new();

    // 顶层整节退休：router / feishu / node_link。
    for section in ["router", "feishu", "node_link"] {
        if value.contains_key(section) {
            hits.push(section.to_string());
        }
    }

    // `[watchdog]` 整节退休（含 upgrade / storage / im / core / webui / router
    // 各子表与裸 `max_spawn_failures`）：点名段本身 + 每个在场的子键。
    if let Some(watchdog) = value.get("watchdog").and_then(|v| v.as_table()) {
        hits.push("watchdog".to_string());
        for key in watchdog.keys() {
            hits.push(format!("watchdog.{key}"));
        }
    }

    if let Some(service) = value.get("service").and_then(|v| v.as_table()) {
        // `[service.router]` 整节退休（独立 router 进程随二期移出）。
        if service.contains_key("router") {
            hits.push("service.router".to_string());
        }
        // `[service.core]` 只剩「通道路径 + 握手密钥」两键，随 core 会话通道
        // 一起退休（单进程没有进程间通道）。
        if let Some(core) = service.get("core").and_then(|v| v.as_table()) {
            for key in ["channel_path", "secret_file"] {
                if core.contains_key(key) {
                    hits.push(format!("service.core.{key}"));
                }
            }
        }
        // `[service.webui] auth` 退休（本阶段无登录）。
        if let Some(webui) = service.get("webui").and_then(|v| v.as_table())
            && webui.contains_key("auth")
        {
            hits.push("service.webui.auth".to_string());
        }
    }

    hits.sort();
    hits.dedup();
    hits
}

fn warn_retired_config_keys(raw: &str) {
    let hits = retired_config_keys(raw);
    if hits.is_empty() {
        return;
    }
    // 同 warn_unknown_webui_keys：parse 可能早于 tracing 初始化，stderr 兜底，
    // 确保「配置写了但没人读」当场可见。
    let msg = format!(
        "config 含已移出二期的配置段/键（本阶段忽略；删除后不再告警）：{}",
        hits.join(", ")
    );
    tracing::warn!("{msg}");
    eprintln!("warning: {msg}");
}

/// [service.webui] 未知键点名（webui auth e2e 复盘）：该节承载 auth 开关，
/// serde 刻意不拒绝未知键（旧二进制读新配置的前向兼容），代价是键名打错
/// 或写错节都静默落回默认——`auth` 误配的症状（首启设置页翻登录页）与
/// 「开关开着」完全同貌，无从排查。启动期把被忽略的键点名，误配当场可见。
fn warn_unknown_webui_keys(raw: &str) {
    let unknown = unknown_webui_keys(raw);
    if !unknown.is_empty() {
        // 同 warn_deprecated_watchdog_keys：tracing 可能尚未初始化，stderr 兜底。
        let msg = format!(
            "config [service.webui] has unknown field(s) ({}) ignored: typo or removed key - a miswritten `auth` key silently means auth stays on",
            unknown.join(", ")
        );
        tracing::warn!("{msg}");
        eprintln!("warning: {msg}");
    }
}

/// 纯收集（测试锚点）：raw 中 `[service.webui]` 表内不在已知字段集的键。
fn unknown_webui_keys(raw: &str) -> Vec<String> {
    const KNOWN: [&str; 6] = [
        "enabled",
        "host",
        "port",
        "auth",
        "archive_retention_days",
        "task_center_enabled",
    ];
    let Ok(v) = toml::from_str::<toml::Value>(raw) else {
        return Vec::new(); // 解析失败由主 parse 报错，这里不抢戏
    };
    v.get("service")
        .and_then(|s| s.get("webui"))
        .and_then(|w| w.as_table())
        .map(|table| {
            table
                .keys()
                .filter(|k| !KNOWN.contains(&k.as_str()))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn default_github_repo() -> String {
    "cupen/sebas".into()
}
fn default_updater_timeout() -> u64 {
    600
}
fn default_dev_build_timeout() -> u64 {
    1800
}

#[derive(Debug, Clone, Deserialize)]
pub struct WatchdogStorageConfig {
    /// 数据存放目录（二进制、版本备份）
    #[serde(default)]
    pub data_dir: String,
    /// 保留的旧版本数量
    #[serde(default = "default_keep_versions")]
    pub keep_versions: u32,
}

impl Default for WatchdogStorageConfig {
    fn default() -> Self {
        Self {
            data_dir: String::new(),
            keep_versions: default_keep_versions(),
        }
    }
}

fn default_keep_versions() -> u32 {
    1
}

impl Config {
    /// Parse TOML, apply env overrides, validate required fields, expand
    /// `~` paths. Priority per openspec/specs/cli-service/spec.md: CLI flags > env vars > TOML >
    /// defaults (CLI flags are applied by the caller before/after this).
    pub fn parse(s: &str) -> Result<Self> {
        warn_retired_config_keys(s);
        warn_unknown_webui_keys(s);
        let mut cfg: Config =
            toml::from_str(s).map_err(|e| SebasError::Config(format!("toml parse: {e}")))?;
        cfg.acp.apply_implicit_default();
        cfg.apply_env_overrides();
        cfg.validate()?;
        cfg.warn_ignored_pi_launch_keys();
        Ok(cfg.with_expanded_paths())
    }

    /// （embed-pi-agent-runtime 4.4）`driver = "pi"` 的 agent 已改为进程内
    /// embedded：`path` / `args` 保留解析但**不再参与启动**。启动期点名被
    /// 忽略的键（含 agent id），只告警、不拒绝启动（spec
    /// 「pi agent configuration ignores launch keys」）。
    ///
    /// `sessions_dir` / `work_dir` / `display` / 超时键仍按原义生效。
    ///
    /// `pub(crate)`：core 的配置在 `main` 里先于 `init_tracing` 解析（告警会
    /// 被静默丢弃），`run::run` 须在 subscriber 装好后再调一次（3c-fix）。
    pub(crate) fn warn_ignored_pi_launch_keys(&self) {
        for (name, agent) in &self.acp.agents {
            let AgentConfig::Pi(pi) = agent else {
                continue;
            };
            let mut ignored: Vec<&str> = Vec::new();
            if pi.path != default_pi_path() {
                ignored.push("path");
            }
            if !pi.args.is_empty() {
                ignored.push("args");
            }
            if ignored.is_empty() {
                continue;
            }
            tracing::warn!(
                agent = %name,
                ignored = ?ignored,
                "[acp.agents.{name}] driver = \"pi\" 已改为进程内 embedded：{} 已忽略（不参与启动）",
                ignored.join(" / ")
            );
        }
    }

    /// env vars override TOML for the sensitive/ops fields (openspec/specs/cli-service/spec.md).
    /// Empty values are ignored so `SEBAS_X=` never blanks a configured
    /// credential. Runs BEFORE `validate` so env can satisfy required
    /// fields on a host without a config file.
    fn apply_env_overrides(&mut self) {
        if let Ok(v) = std::env::var("SEBAS_FEISHU_APP_ID")
            && !v.is_empty()
        {
            self.feishu.app_id = v;
        }
        if let Ok(v) = std::env::var("SEBAS_FEISHU_APP_SECRET")
            && !v.is_empty()
        {
            self.feishu.app_secret = v;
        }
        if let Ok(v) = std::env::var("SEBAS_LOG_LEVEL")
            && !v.is_empty()
        {
            self.log.level = v;
        }
        if let Ok(v) = std::env::var("SEBAS_NODE_LINK_LISTEN")
            && !v.is_empty()
        {
            self.node_link.listen = v;
        }
    }

    fn validate(&self) -> Result<()> {
        // 节点链路：开着就必须是一个可 bind 的 IP:PORT —— 启动期就报错，
        // 而不是等到 ready 之后由 arm 失败（那时已经在服务中了）。
        if self.node_link.enabled
            && self
                .node_link
                .listen
                .parse::<std::net::SocketAddr>()
                .is_err()
        {
            return Err(crate::error::SebasError::Config(format!(
                "[node_link] listen {:?} 不是 IP:PORT（不接受域名）",
                self.node_link.listen
            )));
        }
        // feishu 是可选项（sebas-2ty）：app_id/app_secret 同时为空 = 不接入
        // 飞书（`sebas core` 以无飞书模式运行；watchdog 下 core 服务默认不
        // 启动）。只配其一属于半配置，明确报错而不是静默半启用。
        if self.feishu.app_id.is_empty() != self.feishu.app_secret.is_empty() {
            return Err(SebasError::Config(
                "feishu.app_id 与 feishu.app_secret 必须同时配置；同时留空 = 不启用飞书".into(),
            ));
        }
        // 显式开关（make-feishu-optional-webui-primary）：enabled = true 但凭据
        // 不完整 = 半配置意图，拒绝启动；enabled = false 而凭据齐全 = 以显式
        // 值为准（不接入），交给 run.rs 记日志提示，这里不算错误。
        if self.feishu.enabled == Some(true)
            && (self.feishu.app_id.is_empty() || self.feishu.app_secret.is_empty())
        {
            return Err(SebasError::Config(
                "feishu.enabled = true 但 app_id/app_secret 未完整配置；\
                 请同时填写凭据，或设 enabled = false（显式停用）"
                    .into(),
            ));
        }
        // owner_id 决策（sebas-nya）：维持**可选**，偏离 openspec/specs/cli-service/spec.md 的必填。
        // 依据：openspec/specs/cli-service/spec.md 同时写明「只有 3 个必填字段」只是设计原则，而实际
        // 部署（config/config.toml）以 owner_id = "" 运行单用户机器人；
        // 空值语义 = 跳过 owner 过滤。风险（任何飞书用户都可驱动 bot）在
        // run::run 启动时以 warn 提示，并在 config.toml.example 文档化。
        self.validate_agent_args()?;
        Ok(())
    }

    /// claude-driver agent 的 `args` argv 保真（fix-webui-qa-defects 6.1，
    /// design D4）：内部 flag-map 无法表达位置参数，运行期只会 warn 后丢弃
    /// ——「配置写了、子进程没收到」的静默失效。解析期直接拒绝：点名参数
    /// 并给出键值形式示例。判定与 driver 的 `args_to_extra_args` 配对规则
    /// 同构（`--flag` 后紧跟的非 `--` 令牌是它的值；其余无 `--` 前缀令牌
    /// 一律按位置参数拒绝——含单 `-` 形态，driver 的键化同样表达不了）。
    fn validate_agent_args(&self) -> Result<()> {
        for (name, agent) in &self.acp.agents {
            let AgentConfig::Claude(cfg) = agent else {
                continue;
            };
            let args = &cfg.args;
            let mut i = 0;
            while i < args.len() {
                if args[i].starts_with("--") {
                    // 键值配对：跳过 `--flag` 与它消费的值（非 `--` 前缀）。
                    if matches!(args.get(i + 1), Some(v) if !v.starts_with("--")) {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                return Err(SebasError::Config(format!(
                    "[acp.agents.{name}] args 含位置参数 {:?}：\
                     位置参数不会到达子进程 argv（会被静默丢弃），\
                     请改用键值形式（如 args = [\"--scenario\", \"thinking\"]）",
                    args[i]
                )));
            }
        }
        Ok(())
    }

    /// Environmental startup checks (openspec/specs/cli-service/spec.md) that need a real
    /// filesystem and PATH — kept OUT of `parse` so unit tests can
    /// validate pure config on hosts without a claude binary. `run::run`
    /// calls this before touching the network or spawning anything.
    ///
    /// 1. 目录可写性：media.download_dir、log.file 父目录（缺失则创建；
    ///    创建/探测失败 → 友好 Config 错误，不 panic）。persist-session-map
    ///    3.3：state_file 父目录检查随该键退休——会话映射落在状态库，无
    ///    独立文件。
    /// 2. ACP 子进程二进制可达：绝对路径查存在+可执行位；裸名字扫 PATH。
    pub fn validate_runtime(&self) -> Result<()> {
        check_dir_writable(
            std::path::Path::new(&self.media.download_dir),
            "media.download_dir",
        )?;
        if let Some(f) = &self.log.file
            && let Some(parent) = std::path::Path::new(f).parent()
        {
            check_dir_writable(parent, "log.file 父目录")?;
        }
        // （embed-pi-agent-runtime 4.x）pi 是进程内 embedded 执行体：不依赖
        // 任何外部二进制，`path`/`args` 不参与启动——显式跳过二进制探测，
        // 「主机没有 pi 也能起 core」是 spec 的硬要求。
        let default_kind = self.acp.default_kind();
        if default_kind != "pi" && self.acp.driver_tag_of(default_kind) != "pi" {
        check_binary_reachable(&self.acp.default_kind_binary())?;
        }
        Ok(())
    }

    fn with_expanded_paths(mut self) -> Self {
        if let Some(ref f) = self.service.core.secret_file {
            self.service.core.secret_file = Some(expand_tilde(f));
        }
        for agent in self.acp.agents.values_mut() {
            if let AgentConfig::Claude(c) = agent {
                c.sessions_dir = expand_tilde(&c.sessions_dir);
                if let Some(ref wd) = c.work_dir {
                    c.work_dir = Some(expand_tilde(wd));
                }
            }
        }
        self.media.download_dir = expand_tilde(&self.media.download_dir);
        if let Some(ref d) = self.skills.dir {
            self.skills.dir = Some(expand_tilde(d));
        }
        if let Some(ref root) = self.workspace.root {
            self.workspace.root = Some(expand_tilde(root));
        }
        if let Some(ref f) = self.log.file {
            self.log.file = Some(expand_tilde(f));
        }
        self
    }

    /// skill 仓目录（已展开 `~`）：`[skills] dir` 非空优先，缺省回退
    /// `~/.agents/skills`。返回的是路径字符串；目录缺失不是错误（空仓语义，
    /// 由 `skills::scan_store` 按空列表处理）。
    pub fn skills_dir(&self) -> String {
        self.skills
            .dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(expand_tilde)
            .unwrap_or_else(|| expand_tilde(DEFAULT_SKILLS_DIR))
    }
}

/// openspec/specs/cli-service/spec.md: the directory must exist (create it if missing) and accept
/// a probe file. The probe is created and removed immediately — it proves
/// writability for the state file / downloads / log file we create later.
fn check_dir_writable(dir: &std::path::Path, what: &str) -> Result<()> {
    std::fs::create_dir_all(dir)
        .map_err(|e| SebasError::Config(format!("{what} {} 创建失败: {e}", dir.display())))?;
    let probe = dir.join(format!(".sebas-write-probe-{}", std::process::id()));
    let probe_result = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&probe)
        .map(|_| ());
    let _ = std::fs::remove_file(&probe);
    probe_result.map_err(|e| SebasError::Config(format!("{what} {} 不可写: {e}", dir.display())))
}

/// openspec/specs/cli-service/spec.md: the ACP child binary must be reachable — an absolute (or
/// relative-with-separator) path is checked directly, a bare name is
/// resolved against PATH. Either way the file must exist and be executable.
fn check_binary_reachable(path: &str) -> Result<()> {
    #[cfg(unix)]
    let is_executable = |p: &std::path::Path| -> bool {
        if !p.is_file() {
            return false;
        }
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(p)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        }
    };

    // Windows：npm 全局安装的 CLI 是「无扩展名 sh 脚本 + .cmd 包装」，不能按
    // Unix 可执行位语义校验——解析成实际可 spawn 的形态再验存在性，与 spawn
    // 侧同一判定（否则校验放行、spawn 报 program not found，见 win_exe 模块）。
    #[cfg(not(unix))]
    let found = {
        let spawnable = |p: &std::path::Path| {
            p.extension().is_some_and(|e| {
                ["exe", "cmd", "bat"].contains(&e.to_string_lossy().to_ascii_lowercase().as_str())
            })
        };
        let resolved_string = sebas_acp::resolve_windows_executable(path);
        let resolved = std::path::Path::new(&resolved_string);
        let file_ok = |cand: &std::path::Path| cand.is_file() && spawnable(cand);
        // 裸名字（无分隔符）：spawn 侧 CreateProcess 按 PATH 搜索，校验侧用
        // 同一判定——逐 PATH 目录核对存在性。否则 CWD 相对的 is_file 恒假，
        // PATH 可达的裸名二进制（如 cmd.exe）被误拒
        // （红灯 = tests/config_test.rs
        // validate_runtime_accepts_reachable_binary_and_writable_dirs）。
        if resolved.parent().is_some_and(|d| d.as_os_str().is_empty()) {
            std::env::var_os("PATH")
                .map(|paths| {
                    std::env::split_paths(&paths)
                        .any(|dir| file_ok(&dir.join(resolved.file_name().unwrap_or_default())))
                })
                .unwrap_or(false)
        } else {
            file_ok(resolved)
        }
    };

    #[cfg(unix)]
    let found = if path.contains('/') {
        is_executable(std::path::Path::new(path))
    } else {
        std::env::var_os("PATH")
            .map(|paths| std::env::split_paths(&paths).any(|dir| is_executable(&dir.join(path))))
            .unwrap_or(false)
    };
    if !found {
        return Err(SebasError::Config(format!(
            "找不到 ACP agent 二进制 '{path}'。请安装该 CLI（claude 需以 ACP 模式运行的包装），\
             或在 [acp.agents.<name>] path/command 配置可执行文件的绝对路径。"
        )));
    }
    Ok(())
}

/// Appended to every default tracing filter: the third-party openlark WS
/// client logs its full connect URL (incl. access_key/ticket) at info.
pub(crate) const LOG_FILTER_QUIET: &str = ",openlark_client=warn";

/// Default filter when neither RUST_LOG nor [log] level is configured.
pub(crate) const DEFAULT_LOG_FILTER: &str = "info,openlark_client=warn";

// `expand_tilde` 唯一实现在 `sebas_domain::prim`（add-domain-layer 2.4）；
// 本模块经 `use` 保持既有调用点不变。
pub use sebas_domain::prim::expand_tilde;

#[cfg(test)]
mod tests {
    use super::*;

    // ── embed-pi-agent-runtime 4.4：pi 的 launch 键解析但不再参与启动 ──────

    /// 捕获进程内 tracing 输出的最小 writer（`with_default` 作用域，不碰全局）。
    #[derive(Clone, Default)]
    struct CapturedLog(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for CapturedLog {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLog {
        type Writer = CapturedLog;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    fn parse_capturing_warnings(raw: &str) -> (Config, String) {
        let log = CapturedLog::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .finish();
        let cfg = tracing::subscriber::with_default(subscriber, || {
            Config::parse(raw).expect("pi launch keys still parse")
        });
        let out = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        (cfg, out)
    }

    #[test]
    fn pi_launch_keys_parse_but_warn_as_ignored() {
        let (cfg, log) = parse_capturing_warnings(
            r#"[acp.agents.pi]
driver = "pi"
path = "/opt/pi/bin/pi"
args = ["--provider", "anthropic"]
sessions_dir = "/srv/pi-sessions"
"#,
        );
        let AgentConfig::Pi(pi) = cfg.acp.agents.get("pi").expect("pi agent parsed") else {
            panic!("driver=pi must parse to AgentConfig::Pi");
        };
        // 字段保留解析（path / args 仍在，launch 阶段被忽略）。
        assert_eq!(pi.path, "/opt/pi/bin/pi");
        assert_eq!(pi.args, vec!["--provider".to_string(), "anthropic".into()]);
        assert_eq!(pi.sessions_dir, "/srv/pi-sessions");

        // 启动告警点名 agent 与两个被忽略的键。
        assert!(log.contains("已忽略"), "warn must fire: {log}");
        assert!(log.contains("path") && log.contains("args"), "{log}");
        assert!(log.contains("pi"), "{log}");
    }

    #[test]
    fn default_pi_launch_keys_stay_quiet() {
        let (cfg, log) = parse_capturing_warnings(
            r#"[acp.agents.pi]
driver = "pi"
"#,
        );
        assert!(matches!(cfg.acp.agents.get("pi"), Some(AgentConfig::Pi(_))));
        assert!(
            !log.contains("已忽略"),
            "defaults must not warn about ignored keys: {log}"
        );
    }

    // ── fix-webui-qa-defects 6.1（design D4）：claude args argv 保真 ────────

    #[test]
    fn positional_claude_arg_is_rejected_at_parse_time() {
        let err = Config::parse(
            "[acp.agents.claude]
driver = \"claude\"
args = [\"thinking\"]
",
        )
        .expect_err("位置参数必须在解析期拒绝");
        let msg = format!("{err}");
        assert!(msg.contains("thinking"), "错误点名参数: {msg}");
        assert!(
            msg.contains("--scenario") && msg.contains("thinking"),
            "错误给出键值形式示例: {msg}"
        );
        assert!(msg.contains("acp.agents.claude"), "错误点名配置键: {msg}");
    }

    #[test]
    fn keyed_claude_args_parse() {
        let cfg = Config::parse(
            "[acp.agents.claude]
driver = \"claude\"
args = [\"--scenario\", \"thinking\"]
",
        )
        .expect("键值形式的 args 必须通过解析");
        let AgentConfig::Claude(c) = cfg.acp.agents.get("claude").expect("agent present") else {
            panic!("claude agent");
        };
        assert_eq!(
            c.args,
            vec!["--scenario".to_string(), "thinking".to_string()]
        );
    }

    #[test]
    fn mixed_args_flag_value_and_trailing_flags_parse() {
        // `--flag value` 消费值对；值以 `--` 开头时不消费（与 driver 的
        // flag-map 配对规则同构，值归属下一个 flag）。
        let cfg = Config::parse(
            "[acp.agents.claude]
driver = \"claude\"
args = [\"--verbose\", \"--model\", \"opus\"]
",
        )
        .expect("混排 args 必须通过解析");
        let AgentConfig::Claude(c) = cfg.acp.agents.get("claude").unwrap() else {
            panic!("claude agent");
        };
        assert_eq!(c.args.len(), 3);
    }

    #[test]
    fn positional_after_a_value_pair_is_also_rejected() {
        let err = Config::parse(
            "[acp.agents.claude]
driver = \"claude\"
args = [\"--model\", \"opus\", \"thinking\"]
",
        )
        .expect_err("值对之后的位置参数同样拒绝");
        assert!(format!("{err}").contains("thinking"));
    }

    #[test]
    fn acp_driver_agent_args_are_not_checked() {
        // 通用 ACP driver 的 command 本就是 argv 数组，无 flag-map 问题。
        let cfg = Config::parse(
            "[acp.agents.open]
driver = \"acp\"
command = [\"opencode\", \"positional-ok\"]
",
        )
        .expect("acp driver 不受 args 检查约束");
        assert!(cfg.acp.agents.contains_key("open"));
    }

    #[test]
    fn legacy_positional_configs_now_fail_loudly_instead_of_silently_dropping() {
        // 释放说明点名（design Risks）：此前静默失效的配置现在启动报错。
        let err = Config::parse(
            "[acp.agents.claude]
driver = \"claude\"
args = [\"verbose\"]
",
        )
        .expect_err("无 -- 前缀的旧配置必须显式报错");
        assert!(format!("{err}").contains("verbose"));
    }

    #[test]
    fn skills_dir_default_and_override() {
        // add-agent-skills 3.2：缺省回退 ~/.agents/skills（已展开 ~），`[skills]
        // dir` 覆盖生效。Windows 反斜杠不能裸写进 TOML basic string，路径归一
        // 为正斜杠。
        let cfg = Config::parse("").expect("空配置应可解析");
        let default_dir = cfg.skills_dir();
        assert!(!default_dir.starts_with("~"), "~ 必须已展开: {default_dir}");
        assert!(
            default_dir.replace('\\', "/").ends_with(".agents/skills"),
            "缺省必须是 ~/.agents/skills: {default_dir}"
        );

        let tmp = tempfile::tempdir().unwrap();
        let override_dir = tmp.path().join("my-skills");
        // TOML 里写正斜杠（Windows 反斜杠不能裸写进 basic string）；配置按
        // 字面量保存，skills_dir() 原样返回正斜杠形式。
        let override_toml = override_dir.display().to_string().replace('\\', "/");
        let cfg = Config::parse(&format!("[skills]\ndir = \"{override_toml}\"\n"))
            .expect("[skills] dir 应可解析");
        assert_eq!(cfg.skills_dir(), override_toml, "显式覆盖生效");

        // 空白取值视同未配置（全仓空值语义一致），回退缺省。
        let cfg = Config::parse("[skills]\ndir = \"   \"\n").expect("空白 dir 应可解析");
        assert_eq!(cfg.skills_dir(), default_dir);
    }

    #[test]
    fn media_download_dir_default_follows_sebas_home_and_override_wins() {
        // unify-sebas-home 4.1：media 下载缓存缺省 `<SEBAS_HOME>/cache/
        // downloads`（不再 `~/.cache/sebas/downloads`）；`[media]
        // download_dir` 键照旧优先；空白取值视同未配置。serde 缺省在 parse
        // 期读 env——动 env 的用例持锁串行并保存/恢复。
        let lock = crate::home_env_test_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let saved_home = std::env::var("SEBAS_HOME").ok();
        let saved_alias = std::env::var("SEBAS_STATE_DIR").ok();
        let pin = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("SEBAS_HOME", pin.path());
            std::env::remove_var("SEBAS_STATE_DIR");
        }
        let norm = |s: String| s.replace('\\', "/");
        let cfg = Config::parse("").expect("空配置应可解析");
        assert_eq!(
            norm(cfg.media.download_dir),
            norm(pin.path().join("cache/downloads").display().to_string()),
            "缺省 = <SEBAS_HOME>/cache/downloads"
        );
        // 显式键覆盖生效。
        let elsewhere = tempfile::tempdir().unwrap();
        let override_dir = norm(elsewhere.path().join("dl").display().to_string());
        let cfg = Config::parse(&format!("[media]\ndownload_dir = \"{override_dir}\"\n"))
                .expect("[media] download_dir 应可解析");
        assert_eq!(norm(cfg.media.download_dir), override_dir, "显式覆盖生效");
        // （注：`[media] download_dir` 没有空白归一语义——显式空白值按字面
        // 量保留，与 `skills_dir` 的 trim 语义不同；缺省只看键缺不缺。）
        unsafe {
            match saved_home {
                Some(v) => std::env::set_var("SEBAS_HOME", v),
                None => std::env::remove_var("SEBAS_HOME"),
            }
            match saved_alias {
                Some(v) => std::env::set_var("SEBAS_STATE_DIR", v),
                None => std::env::remove_var("SEBAS_STATE_DIR"),
            }
        }
        drop(lock);
    }

    #[test]
    fn webui_enabled_by_default_and_router_disabled() {
        // watchdog 默认服务面（enable-core-by-default）：core 恒启动（无
        // enabled 开关），webui 默认开，router 默认关。
        let cfg = Config::parse("").expect("空配置应可解析（feishu 可选）");
        assert!(cfg.service.webui.enabled, "webui 应默认启用");
        assert!(!cfg.service.router.enabled, "router 应默认停用");
        assert!(!cfg.feishu.enabled(), "无凭证时 feishu 应视为未启用");
        assert!(
            cfg.workspace.root.is_none(),
            "workspace root 缺省 = None（装配点回退 cwd 并告警）"
        );
        assert!(
            cfg.service.core.secret_file.is_none(),
            "secret_file 缺省 = None（由 core_secret_file_path 推导）"
        );
    }

    #[test]
    fn retired_config_keys_are_named_and_parse_succeeds() {
        // lean-workbench-phase1 2.5 / single-process-workbench「Retired
        // configuration is tolerated」：带**全部**退休段/键的配置必须照常
        // 解析（旧配置可加载），且退休扫描把每个被忽略的键点名（一条警告
        // 的键集合）；保留键仍按原语义生效。
        let raw = r#"
[router]
listen = "127.0.0.1:8787"

[watchdog.upgrade]
updater_timeout_secs = 5

[watchdog.storage]
data_dir = "/tmp/x"

[feishu]
enabled = false

[service.router]
enabled = true

[service.core]
channel_path = "/tmp/core.sock"
secret_file = "/tmp/core.secret"

[node_link]
enabled = true

[service.webui]
auth = false
port = 9877

[media]
download_dir = "/tmp/downloads"

[workspace]
root = "/tmp/work"

[skills]
dir = "/tmp/skills"

[log]
level = "debug"

[usage_local]
retention_days = 7
"#;
        let cfg = Config::parse(raw).expect("含全部退休键的配置必须能解析");

        let hits = retired_config_keys(raw);
        for expected in [
            "router",
            "watchdog",
            "watchdog.upgrade",
            "watchdog.storage",
            "feishu",
            "service.router",
            "service.core.channel_path",
            "service.core.secret_file",
            "node_link",
            "service.webui.auth",
        ] {
            assert!(
                hits.iter().any(|h| h == expected),
                "warning must name {expected}: {hits:?}"
            );
        }

        // 保留键照常生效。
        assert_eq!(cfg.service.webui.host, "127.0.0.1");
        assert_eq!(cfg.service.webui.port, 9877);
        assert_eq!(cfg.media.download_dir, "/tmp/downloads");
        assert_eq!(cfg.workspace.root.as_deref(), Some("/tmp/work"));
        assert_eq!(cfg.skills.dir.as_deref(), Some("/tmp/skills"));
        assert_eq!(cfg.log.level, "debug");
        assert_eq!(cfg.usage_local.retention_days, 7);
    }

    #[test]
    fn clean_config_has_no_retired_keys() {
        // 保留段/键零误报：退休扫描只点名退休能力，不把现行键当退休。
        let raw = r#"
[service.webui]
host = "127.0.0.1"
port = 9797

[media]
download_dir = "/tmp/downloads"

[workspace]
root = "/tmp/work"

[skills]
dir = "/tmp/skills"

[log]
level = "info"

[usage_local]
retention_days = 30
"#;
        assert!(
            retired_config_keys(raw).is_empty(),
            "retained keys must not be flagged: {:?}",
            retired_config_keys(raw)
        );
    }

    #[test]
    fn unknown_key_in_retained_section_still_fails() {
        // 保留段仍走 `deny_unknown_fields`：打错/未声明的键不能被退休扫描
        // 静默吞掉（退休容忍只管退休键，不放松保留段的严格性）。
        assert!(
            Config::parse("[dispatch]\nbogus_key = 1\n").is_err(),
            "[dispatch] 未知键必须仍报错"
        );
        assert!(
            Config::parse("[usage_local]\nbogus_key = 1\n").is_err(),
            "[usage_local] 未知键必须仍报错"
        );
        assert!(
            Config::parse("[acp]\nbogus_key = 1\n").is_err(),
            "[acp] 未知键必须仍报错"
        );
    }

    #[test]
    fn secret_file_path_explicit_key_wins() {
        // harden-core-channel-deployment 1.1：`[service.core] secret_file`
        // 显式键优先于缺省推导。TOML 值用正斜杠——Windows 反斜杠路径在
        // basic string 里是 `\U` 转义起点，会解析失败。
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let explicit = dir.path().join("keys/channel.key");
        // TOML basic string 不能裸写反斜杠（`\U` 是 unicode 转义），Windows
        // 路径归一为正斜杠——std::path 在 Windows 上同样接受。
        let explicit_toml = explicit.display().to_string().replace('\\', "/");
        let cfg = Config::parse(&format!(
            "[service.core]\nsecret_file = \"{}\"\n",
            explicit_toml
        ))
        .expect("secret_file 键应可解析");
        assert_eq!(
            cfg.service.core.secret_file_path(&config_path),
            explicit,
            "显式键必须原样（已展开）生效"
        );
    }

    #[test]
    fn secret_file_path_defaults_to_config_dir() {
        // 缺省推导 = `<config 文件所在目录>/core.secret`——沙箱用自己目录下的
        // config，secret 文件随之隔离，绝不落进真实 ~/.sebas（D1）。
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("nested").join("config.toml");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let cfg = Config::parse("").expect("空配置应可解析");
        assert_eq!(
            cfg.service.core.secret_file_path(&config_path),
            dir.path().join("nested").join("core.secret"),
            "缺省 secret 文件必须与 config 文件同目录"
        );
        // 空/空白字符串视同未配置（与 channel_path 的空值语义一致）。
        let cfg_blank = Config::parse("[service.core]\nsecret_file = \"\"\n").unwrap();
        assert_eq!(
            cfg_blank.service.core.secret_file_path(&config_path),
            dir.path().join("nested").join("core.secret"),
            "空字符串 secret_file 回退缺省推导"
        );

        // unify-sebas-home 2.2：home 缺省形态——config 用 `-c` 缺省
        // （<SEBAS_HOME>/config.toml）时，secret 随「与 config 同目录」规则
        // 一起落 home 根（<SEBAS_HOME>/core.secret）。
        let lock = crate::home_env_test_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let saved_home = std::env::var("SEBAS_HOME").ok();
        let saved_alias = std::env::var("SEBAS_STATE_DIR").ok();
        let home = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("SEBAS_HOME", home.path());
            std::env::remove_var("SEBAS_STATE_DIR");
        }
        let home_config = sebas_domain::state_paths::default_config_path();
        let cfg_home = Config::parse("").expect("空配置应可解析");
        assert_eq!(
            cfg_home.service.core.secret_file_path(&home_config),
            home.path().join("core.secret"),
            "config 缺省（home 根）时 secret 同落 home 根"
        );
        unsafe {
            match saved_home {
                Some(v) => std::env::set_var("SEBAS_HOME", v),
                None => std::env::remove_var("SEBAS_HOME"),
            }
            match saved_alias {
                Some(v) => std::env::set_var("SEBAS_STATE_DIR", v),
                None => std::env::remove_var("SEBAS_STATE_DIR"),
            }
        }
        drop(lock);
    }

    #[test]
    fn workspace_root_section_parses() {
        // add-workspace-root 1.1：顶层 `[workspace] root` 解析 + `~` 展开
        // （with_expanded_paths 经由 Config::parse 的既有展开管线生效）。
        // 注意 Windows 反斜杠不能裸写进 TOML basic string，归一为正斜杠。
        let cfg = Config::parse(
            r#"
[workspace]
root = "~/projects"
"#,
        )
        .expect("[workspace] root 应可解析");
        let root = cfg.workspace.root.as_deref().expect("root 应在场");
        assert!(!root.starts_with("~"), "~ 必须已展开: {root}");
    }

    #[test]
    fn legacy_allowed_roots_key_is_ignored() {
        // add-workspace-root：白名单机制退役。旧配置带 `allowed_roots` 键
        // 必须静默忽略（解析不报错），范围约束改由 workspace root 接管。
        let cfg = Config::parse(
            r#"
[service.webui]
allowed_roots = ["~/work", "/srv/projects"]
"#,
        )
        .expect("含 allowed_roots 旧键的配置必须照常解析");
        assert!(
            cfg.workspace.root.is_none(),
            "旧键不得被解读为 workspace root"
        );
    }

    #[test]
    fn resolve_workspace_root_env_beats_config_beats_cwd() {
        // add-workspace-root 1.4：三态解析——env 优先 / 配置次之 / 双缺省
        // 回退 cwd 并置回退 flag（装配点据此打告警）。
        let cwd = std::path::Path::new("/process/cwd");

        let (root, fell_back) =
            resolve_workspace_root(Some("/env/root"), Some("/config/root"), cwd);
        assert_eq!(root, std::path::PathBuf::from("/env/root"), "env 优先");
        assert!(!fell_back, "env 生效时不算回退");

        let (root, fell_back) = resolve_workspace_root(None, Some("/config/root"), cwd);
        assert_eq!(root, std::path::PathBuf::from("/config/root"), "配置次之");
        assert!(!fell_back, "配置生效时不算回退");

        let (root, fell_back) = resolve_workspace_root(None, None, cwd);
        assert_eq!(root, cwd, "双缺省回退进程 cwd");
        assert!(fell_back, "回退必须置 flag 供装配点告警");

        // 空值语义：空白字符串视同未配置（与全仓 env/config 空值约定一致）。
        let (root, fell_back) = resolve_workspace_root(Some("  "), Some(""), cwd);
        assert_eq!(root, cwd, "空白取值视同未配置");
        assert!(fell_back);
    }

    #[test]
    fn warn_if_workspace_root_is_system_dir_flags_denylist_hits_only() {
        // add-system-dir-denylist 3.1：告警判定与注册执法同源。函数无返回值
        // （可观察行为是 stderr/tracing 告警），这里钉两态谓词 + 装配函数
        // 不 panic：unix 用 `/` 断言命中分支，tempdir 与不存在路径是放行分支。
        assert!(
            sebas_webui::fs::is_system_dir(std::path::Path::new("/")),
            "unix `/` must hit the denylist (warn branch)"
        );
        let t = tempfile::tempdir().unwrap();
        assert!(
            !sebas_webui::fs::is_system_dir(t.path()),
            "tempdir under /tmp must pass (silent branch)"
        );
        warn_if_workspace_root_is_system_dir(std::path::Path::new("/"));
        warn_if_workspace_root_is_system_dir(t.path());
        warn_if_workspace_root_is_system_dir(std::path::Path::new("/no/such/root"));
    }

    #[test]
    fn feishu_optional_but_not_half_configured() {
        // 同时留空 = 不启用飞书，合法。
        let both_empty = Config::parse("").expect("同时留空应可解析");
        assert!(!both_empty.feishu.enabled());

        // 只配其一 = 半配置，明确报错。
        let only_id = Config::parse(
            r#"
[feishu]
app_id = "cli_a1b2"
"#,
        );
        assert!(only_id.is_err(), "只配 app_id 必须报错");
        let only_secret = Config::parse(
            r#"
[feishu]
app_secret = "s"
"#,
        );
        assert!(only_secret.is_err(), "只配 app_secret 必须报错");

        // 同时配置 = 启用。
        let both = Config::parse(
            r#"
[feishu]
app_id = "cli_a1b2"
app_secret = "s"
"#,
        )
        .expect("完整 feishu 配置应可解析");
        assert!(both.feishu.enabled());
    }

    #[test]
    fn feishu_explicit_enabled_switch_four_states() {
        // 态 1：enabled = false + 凭据齐全 → 显式关闭优先（不接入）。
        let off_with_creds = Config::parse(
            r#"
[feishu]
enabled = false
app_id = "cli_a1b2"
app_secret = "s"
"#,
        )
        .expect("enabled=false + 凭据应可解析");
        assert!(
            !off_with_creds.feishu.is_enabled(),
            "显式 false 应优先于凭据"
        );

        // 态 2：enabled = true + 凭据缺失 → 配置错误拒绝启动。
        let on_no_creds = Config::parse(
            r#"
[feishu]
enabled = true
"#,
        );
        assert!(on_no_creds.is_err(), "enabled=true 但无凭据必须报错");
        assert!(
            on_no_creds
                .err()
                .unwrap()
                .to_string()
                .contains("enabled = true"),
            "报错应指明开关与凭据不匹配"
        );

        // 态 3：缺省 + 凭据空 → 不接入（历史行为）。
        let default_no_creds = Config::parse("").expect("空配置可解析");
        assert!(!default_no_creds.feishu.is_enabled(), "缺省+空凭据应不接入");

        // 态 4：缺省 + 凭据齐全 → 接入（历史隐式判定回退）。
        let default_with_creds = Config::parse(
            r#"
[feishu]
app_id = "cli_a1b2"
app_secret = "s"
"#,
        )
        .expect("缺省+凭据可解析");
        assert!(
            default_with_creds.feishu.is_enabled(),
            "缺省回退隐式判定应接入"
        );
    }

    #[test]
    fn watchdog_webui_explicit_disabled_wins() {
        let raw = r#"
[service.webui]
enabled = false
"#;
        let cfg = Config::parse(raw).expect("显式关闭应可解析");
        assert!(!cfg.service.webui.enabled, "显式 false 应优先于默认值");
    }

    #[test]
    fn watchdog_webui_auth_defaults_true() {
        let cfg = Config::parse("").expect("空配置应可解析");
        assert!(
            cfg.service.webui.auth,
            "鉴权开关缺省必须为 true（生产安全底线）"
        );
    }

    #[test]
    fn watchdog_webui_auth_explicit_false_wins() {
        let raw = r#"
[service.webui]
auth = false
"#;
        let cfg = Config::parse(raw).expect("显式关鉴权应可解析");
        assert!(!cfg.service.webui.auth, "显式 false 应优先于默认值");
    }

    #[test]
    fn unknown_webui_keys_are_named_for_the_operator() {
        // 键名打错（auht）：parse 仍成功（前向兼容刻意宽容），但键被点名。
        let raw = "[service.webui]\nauht = false\n";
        assert!(Config::parse(raw).is_ok());
        assert_eq!(unknown_webui_keys(raw), vec!["auht".to_string()]);
        // 已退役的 allowed_roots 同样被点名（静默忽略 → 启动期可见）。
        let legacy = "[service.webui]\nallowed_roots = [\"/tmp\"]\n";
        assert_eq!(
            unknown_webui_keys(legacy),
            vec!["allowed_roots".to_string()]
        );
        // 干净配置零误报：全字段 + 缺节都不在名单上。
        let clean = "[service.webui]\nenabled = true\nhost = \"127.0.0.1\"\nport = 9797\nauth = false\narchive_retention_days = 30\n";
        assert!(unknown_webui_keys(clean).is_empty());
        assert!(unknown_webui_keys("[feishu]\nenabled = false\n").is_empty());
    }

    #[test]
    fn watchdog_webui_default_enabled() {
        // 无 watchdog.webui 段 → 默认启用
        let raw = r#"
[feishu]
app_id = "a"
app_secret = "b"
"#;
        let cfg = Config::parse(raw).expect("config parses");
        assert!(cfg.service.webui.enabled, "默认 webui 应启用");
        assert_eq!(cfg.service.webui.host, "127.0.0.1");
        assert_eq!(cfg.service.webui.port, 9797);
    }

    #[test]
    fn watchdog_webui_explicit_disabled() {
        let raw = r#"
[feishu]
app_id = "a"
app_secret = "b"

[service.webui]
enabled = false
"#;
        let cfg = Config::parse(raw).expect("config parses");
        assert!(!cfg.service.webui.enabled, "显式 false 应关闭");
    }

    #[test]
    fn watchdog_webui_custom_port() {
        let raw = r#"
[feishu]
app_id = "a"
app_secret = "b"

[service.webui]
port = 9798
"#;
        let cfg = Config::parse(raw).expect("config parses");
        assert!(cfg.service.webui.enabled, "未显式 disabled 应启用");
        assert_eq!(cfg.service.webui.port, 9798);
    }

    #[test]
    fn node_link_defaults_are_off_and_loopback() {
        let cfg = Config::parse("").expect("空配置应解析");
        assert!(!cfg.node_link.enabled, "新的网络入站面必须显式打开");
        assert_eq!(cfg.node_link.listen, "127.0.0.1:9878");
        assert_eq!(cfg.node_link.bootstrap_token_ttl_secs, 900);
        assert!(cfg.node_link.registry_file.is_none());
    }

    #[test]
    fn node_link_section_parses() {
        let raw = r#"
[node_link]
enabled = true
listen = "0.0.0.0:9999"
registry_file = "/var/lib/sebas/nodes.json"
bootstrap_token_ttl_secs = 120
"#;
        let cfg = Config::parse(raw).expect("config parses");
        assert!(cfg.node_link.enabled);
        assert_eq!(cfg.node_link.listen, "0.0.0.0:9999");
        assert_eq!(cfg.node_link.bootstrap_token_ttl_secs, 120);
        assert_eq!(
            cfg.node_link
                .registry_path(std::path::Path::new("/etc/sebas/config.toml")),
            std::path::PathBuf::from("/var/lib/sebas/nodes.json")
        );
    }

    /// single-state-dir 4.2：无配置键时 nodes.json 从**状态目录**派生
    /// （「配置键 > 目录派生 > 默认」中的后两级——目录派生就是 sebas home
    /// 解析，未设变量时落在默认 ~/.sebas）。这是唯一发生迁移的落点
    /// （此前默认是 config 文件同目录）。unify-sebas-home 后 SEBAS_STATE_DIR
    /// 是兼容别名（仍生效），SEBAS_HOME 是正名——env 用例共用
    /// [`crate::home_env_test_lock`]。
    #[test]
    fn node_link_registry_defaults_inside_the_state_dir() {
        let lock = crate::home_env_test_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let pin = tempfile::tempdir().unwrap();
        let saved = std::env::var_os("SEBAS_STATE_DIR");
        // SEBAS_HOME 是正名（优先级高于兼容别名 SEBAS_STATE_DIR）：外层 env
        // 若已设它，钉 SEBAS_STATE_DIR 会被无视——先摘下，末尾还原。
        let saved_home = std::env::var_os("SEBAS_HOME");
        unsafe {
            std::env::remove_var("SEBAS_HOME");
            std::env::set_var("SEBAS_STATE_DIR", pin.path());
        }
        let cfg = Config::parse("[node_link]\nenabled = true\n").expect("config parses");
        let derived = cfg
            .node_link
            .registry_path(std::path::Path::new("/etc/sebas/config.toml"));
        match &saved {
            Some(v) => unsafe { std::env::set_var("SEBAS_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("SEBAS_STATE_DIR") },
        }
        assert_eq!(
            derived,
            pin.path().join("nodes.json"),
            "缺省落在状态目录（映射表派生）"
        );

        // 未设任何变量时派生落在默认状态目录 ~/.sebas（迁移后的新位置）。
        let saved = std::env::var_os("SEBAS_STATE_DIR");
        unsafe { std::env::remove_var("SEBAS_STATE_DIR") };
        let derived = cfg
            .node_link
            .registry_path(std::path::Path::new("/etc/sebas/config.toml"));
        let expected = sebas_domain::state_paths::StatePath::NodeRegistry.resolve();
        match &saved {
            Some(v) => unsafe { std::env::set_var("SEBAS_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("SEBAS_STATE_DIR") },
        }
        match &saved_home {
            Some(v) => unsafe { std::env::set_var("SEBAS_HOME", v) },
            None => unsafe { std::env::remove_var("SEBAS_HOME") },
        }
        assert_eq!(derived, expected, "目录派生与映射表一致");
        drop(lock);
    }

    #[test]
    fn node_link_bad_listen_is_rejected_before_startup() {
        let err = Config::parse("[node_link]\nenabled = true\nlisten = \"localhost:9878\"\n")
            .expect_err("域名监听地址应在解析期被拒");
        let msg = format!("{err:?}");
        assert!(msg.contains("IP:PORT"), "{msg}");
    }

    #[test]
    fn node_link_disabled_tolerates_any_listen() {
        // 没开就不校验：避免让一个没启用的段把进程拦在启动门外。
        assert!(Config::parse("[node_link]\nlisten = \"weird\"\n").is_ok());
    }

    // ── add-pi-driver：pi 配置形态与默认解析链 ──

    /// pi agent 段解析：镜像 claude 形态的字段（path/args/sessions_dir/
    /// work_dir/两超时），driver 标签为 `pi`，且显式 default 生效。
    #[test]
    fn pi_agent_parses_with_claude_shaped_fields() {
        let cfg = Config::parse(
            r#"
[acp]
default = "pi"

[acp.agents.pi]
driver = "pi"
path = "/opt/pi/bin/pi"
sessions_dir = "/srv/pi-sessions"
work_dir = "/srv/work"
startup_timeout_secs = 45
"#,
        )
        .expect("pi agent config parses");
        let agent = cfg.acp.agents.get("pi").expect("pi agent present");
        assert_eq!(agent.driver_tag(), "pi");
        assert_eq!(cfg.acp.default_kind(), "pi");
        assert_eq!(agent.command(), vec!["/opt/pi/bin/pi".to_string()]);
        assert_eq!(agent.work_dir().as_deref(), Some("/srv/work"));
        assert_eq!(agent.pi_sessions_dir().as_deref(), Some("/srv/pi-sessions"));
        assert_eq!(agent.startup_timeout(), std::time::Duration::from_secs(45));
    }

    /// pi 段缺省值：path 回退 `pi`、sessions_dir 回退 pi 的默认落点。
    #[test]
    fn pi_agent_defaults_are_pi_named() {
        let cfg =
            Config::parse("[acp.agents.pi]\ndriver = \"pi\"\n").expect("bare pi agent parses");
        let agent = cfg.acp.agents.get("pi").unwrap();
        assert_eq!(agent.command(), vec!["pi".to_string()]);
        assert_eq!(
            agent.pi_sessions_dir().as_deref(),
            Some("~/.pi/agent/sessions")
        );
    }

    /// 未知 driver 标签仍在解析期被拒（封闭集新增 pi 后，其余仍报错）。
    #[test]
    fn unknown_driver_tag_is_still_rejected() {
        let err = Config::parse("[acp.agents.x]\ndriver = \"foobar\"\n")
            .expect_err("unknown driver must fail parse");
        let msg = format!("{err:?}");
        assert!(msg.contains("foobar") || msg.contains("driver"), "{msg}");
    }

    /// 单 agent 隐式默认不受影响：只配一个 pi agent 时它就是默认。
    #[test]
    fn single_pi_agent_becomes_the_implicit_default() {
        let cfg = Config::parse("[acp.agents.pi]\ndriver = \"pi\"\npath = \"/bin/true\"\n")
            .expect("single-agent config parses");
        assert_eq!(cfg.acp.default_kind(), "pi");
    }

    /// 显式 default 永远优先于任何回退。
    #[test]
    fn explicit_default_wins_over_fallback() {
        let cfg = Config::parse(
            "[acp]\ndefault = \"claude\"\n\n[acp.agents.claude]\ndriver = \"claude\"\npath = \"/bin/true\"\n\n[acp.agents.pi]\ndriver = \"pi\"\npath = \"/bin/true\"\n",
        )
        .expect("two-agent config parses");
        assert_eq!(cfg.acp.default_kind(), "claude");
    }

    /// 零 agent 回退探测链：无任何 agent 且未设 default 时，`apply_implicit_default`
    /// 依 `pi` → `claude` 顺序探测并把命中者写进 `default`。用真实 PATH 上的
    /// `sh` 无法直接测（链是硬编码的 pi/claude），故直接单测探测函数本身：
    /// 它返回链中第一个可解析者，全不可解析时落到兜底常量。
    #[test]
    fn fallback_probe_prefers_pi_then_claude() {
        // 探测函数在无 pi/claude 的 PATH 下必须返回兜底常量（不 panic、不空串）。
        let probed = probe_fallback_kind();
        assert!(
            DEFAULT_FALLBACK_KINDS.contains(&probed),
            "probe must return a chain member or the fallback constant, got {probed}"
        );
        assert!(!probed.is_empty());
    }

    /// 零 agent 时 `apply_implicit_default` 一定写入 default（探测链结果），
    /// 使 `default_kind()` 有确定答案——缺省不再是空。
    #[test]
    fn zero_agent_config_resolves_a_fallback_default() {
        let mut acp = AcpConfig::default();
        acp.apply_implicit_default();
        assert!(
            acp.default.is_some(),
            "zero-agent fallback must set a default"
        );
        assert!(!acp.default_kind().is_empty());
    }

    /// 多 agent 且未设 default：优先链中的已配置者胜出（pi 未配则选 claude），
    /// 绝不留下未设 default 的多 agent 配置（否则启动会去探测未配置的 pi
    /// 二进制而失败——e2e 沙箱正是 claude+fakeacp 无 default 的形态）。
    #[test]
    fn multi_agent_without_default_prefers_a_configured_chain_member() {
        let cfg = Config::parse(
            "[acp.agents.claude]\ndriver = \"claude\"\npath = \"/bin/true\"\n\n[acp.agents.fakeacp]\ndriver = \"acp\"\ncommand = [\"/bin/true\"]\n",
        )
        .expect("multi-agent config without default parses");
        assert_eq!(
            cfg.acp.default_kind(),
            "claude",
            "pi 未配置时多 agent 缺省应落到已配置的 claude"
        );
    }

    /// 多 agent 且 pi 已配置：pi 优先于 claude（默认 agent = pi 的产品决策）。
    #[test]
    fn multi_agent_with_pi_configured_defaults_to_pi() {
        let cfg = Config::parse(
            "[acp.agents.pi]\ndriver = \"pi\"\npath = \"/bin/true\"\n\n[acp.agents.claude]\ndriver = \"claude\"\npath = \"/bin/true\"\n",
        )
        .expect("pi+claude config parses");
        assert_eq!(cfg.acp.default_kind(), "pi");
    }
}
