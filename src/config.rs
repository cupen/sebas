use crate::error::{Result, SebasError};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub acp: AcpConfig,
    #[serde(default)]
    pub dispatch: DispatchConfig,
    #[serde(default)]
    pub card: sebas_dispatch::CardConfig,
    #[serde(default)]
    pub media: MediaConfig,
    #[serde(default)]
    pub log: LogConfig,
    /// 受管服务的配置载体：单进程阶段只保留 `[service.webui]` 的保留键。
    /// 旧拓扑的 `[service.core]` / `[service.router]` / `[watchdog.*]` 由
    /// [`retired_config_keys`] 点名后忽略。
    #[serde(default)]
    pub service: ServiceConfig,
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
/// 概念——webui 只是执法者之一，放顶层使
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

/// 受管服务的配置载体：单进程阶段只有 `[service.webui]` 的保留键。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServiceConfig {
    #[serde(default)]
    pub webui: ServiceWebUiConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ServiceWebUiConfig {
    /// 保留键（历史兼容）：单进程阶段 webui 恒随进程启动，本键不再控制
    /// 生命周期；保留解析以免旧配置报错。
    #[serde(default = "default_webui_enabled")]
    pub enabled: bool,
    /// Bind address. Phase 2.3 tightens non-loopback security.
    #[serde(default = "default_webui_host")]
    pub host: String,
    /// Bind port for the workbench Web UI.
    #[serde(default = "default_webui_port")]
    pub port: u16,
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

fn default_webui_host() -> String {
    "127.0.0.1".into()
}

fn default_webui_port() -> u16 {
    9797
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
    // parse 可能早于 tracing 初始化，stderr 兜底，
    // 确保「配置写了但没人读」当场可见。
    let msg = format!(
        "config 含已移出二期的配置段/键（本阶段忽略；删除后不再告警）：{}",
        hits.join(", ")
    );
    tracing::warn!("{msg}");
    eprintln!("warning: {msg}");
}

impl Config {
    /// Parse TOML, apply env overrides, validate required fields, expand
    /// `~` paths. Priority per openspec/specs/cli-service/spec.md: CLI flags > env vars > TOML >
    /// defaults (CLI flags are applied by the caller before/after this).
    pub fn parse(s: &str) -> Result<Self> {
        warn_retired_config_keys(s);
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
        if let Ok(v) = std::env::var("SEBAS_LOG_LEVEL")
            && !v.is_empty()
        {
            self.log.level = v;
        }
    }

    fn validate(&self) -> Result<()> {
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
    fn webui_retained_keys_parse_with_defaults() {
        // 单进程阶段只保留 `[service.webui]` 的键：默认开、回环、9797。
        let cfg = Config::parse("").expect("空配置应可解析（退休段全部可容忍）");
        assert!(cfg.service.webui.enabled, "webui 应默认启用");
        assert_eq!(cfg.service.webui.host, "127.0.0.1");
        assert_eq!(cfg.service.webui.port, 9797);
        assert!(
            cfg.workspace.root.is_none(),
            "workspace root 缺省 = None（装配点回退 cwd 并告警）"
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
    fn watchdog_webui_explicit_disabled_wins() {
        let raw = r#"
[service.webui]
enabled = false
"#;
        let cfg = Config::parse(raw).expect("显式关闭应可解析");
        assert!(!cfg.service.webui.enabled, "显式 false 应优先于默认值");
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
