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
/// one; `agents` maps an open kind slug to its launch definition.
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

/// One configured third-party agent. Only the generic ACP driver remains: the
/// former `claude` / `pi` driver tags are retired and rejected at parse time
/// with an error naming the tag (own-sebas-agent 5.3).
#[derive(Debug, Clone)]
pub enum AgentConfig {
    Acp {
        command: Vec<String>,
        startup_timeout_secs: u64,
        idle_kill_secs: u64,
        /// 产品展示名（可选，仅用于 UI 呈现；缺省 = agent 键名本身）。
        display: Option<String>,
    },
}

impl<'de> Deserialize<'de> for AgentConfig {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error as _;
        let raw = toml::Value::deserialize(deserializer)?;
        let driver = raw
            .get("driver")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                D::Error::custom(
                    "agent 定义缺少 `driver` 键：仅支持 driver = \"acp\"（第三方 ACP agent）",
                )
            })?;
        match driver {
            "acp" => {
                /// 字段面（`driver` 由外层先取；其余逐项反序列化）。
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct AcpAgentFields {
                    #[allow(dead_code)]
                    driver: String,
                    command: Vec<String>,
                    #[serde(default = "default_startup_timeout")]
                    startup_timeout_secs: u64,
                    #[serde(default = "default_idle_kill")]
                    idle_kill_secs: u64,
                    #[serde(default)]
                    display: Option<String>,
                }
                let fields = AcpAgentFields::deserialize(raw).map_err(D::Error::custom)?;
                Ok(AgentConfig::Acp {
                    command: fields.command,
                    startup_timeout_secs: fields.startup_timeout_secs,
                    idle_kill_secs: fields.idle_kill_secs,
                    display: fields.display,
                })
            }
            "claude" | "pi" => Err(D::Error::custom(format!(
                "driver = \"{driver}\" 已退休：claude / pi 驱动已从产品移除，\
                 请改用 driver = \"acp\" 并给出 command"
            ))),
            other => Err(D::Error::custom(format!(
                "driver = \"{other}\" 不受支持：仅支持 driver = \"acp\""
            ))),
        }
    }
}

impl AgentConfig {
    /// 本定义的完整 launch argv（acp → command）。
    pub fn command(&self) -> Vec<String> {
        let AgentConfig::Acp { command, .. } = self;
        command.clone()
    }

    /// 静态 launch 策略标签：恒为 `"acp"`（驱动形态已收敛）。
    pub fn driver_tag(&self) -> &'static str {
        "acp"
    }

    /// 产品展示名（可选 display 字段；缺省 None 由 catalog 层按 id 推导）。
    pub fn display(&self) -> Option<String> {
        let AgentConfig::Acp { display, .. } = self;
        display.clone()
    }

    /// The configured work directory (ACP agents self-manage their cwd).
    pub fn work_dir(&self) -> Option<String> {
        None
    }

    /// The startup timeout for this agent definition.
    pub fn startup_timeout(&self) -> std::time::Duration {
        let AgentConfig::Acp {
            startup_timeout_secs,
            ..
        } = self;
        std::time::Duration::from_secs((*startup_timeout_secs).max(1))
    }

    /// The idle-kill timeout for this agent definition (0 = never expire).
    pub fn idle_kill_secs(&self) -> u64 {
        let AgentConfig::Acp { idle_kill_secs, .. } = self;
        *idle_kill_secs
    }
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
    /// An explicit `default` always wins; with no explicit default the built-in
    /// `sebas` kernel slot is the product default. There is no implicit
    /// single-agent inference and no binary probing (own-sebas-agent 5.3).
    pub fn default_kind(&self) -> &str {
        self.default.as_deref().unwrap_or(DEFAULT_FALLBACK_KIND)
    }

    /// The executable (argv[0]) of the default agent, for reachability checks.
    /// Only meaningful for external drivers; the built-in `sebas` slot has no
    /// binary to probe.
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

    /// 静态 launch 策略标签（配置层概念，不上 wire）：恒为 `"acp"`。
    /// 未知 kind 返回空串。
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

    /// The configured work directory for an agent kind (ACP agents self-manage cwd).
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

}

/// 未设显式 `default` 时的产品默认 kind：内置 `sebas` 内核槽位（进程内，
/// 恒在、不需配置条目、不探测任何第三方二进制）。
pub const DEFAULT_FALLBACK_KIND: &str = "sebas";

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
    /// 默认 600（10 分钟）：通用 ACP 驱动没有 hang 升级链，静默子进程只能
    /// 靠本看门狗兜底收尾。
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
    /// auth 模式串（restore-webui-auth D2）：缺省 / `""` = 不开 auth（行为与
    /// 关闭登录完全一致）；`"rbac"` = 多账户多角色 + 密码；`"token"` = 单
    /// token、视为 root。布尔值与未知词由 [`rejected_config_keys`] 在
    /// `Config::parse` 里解析即拒（错误文案点名本键与合法取值）。
    #[serde(default)]
    pub auth: Option<String>,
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
    /// 非 loopback 绑定的显式放行（restore-webui-auth D6）：未配置 auth 时，
    /// 非 loopback host 需要本键（或 `--allow-non-loopback-bind`）才允许绑定；
    /// auth 已配置时本键不需要。默认 false。
    #[serde(default)]
    pub allow_non_loopback_bind: bool,
    // 兼容性（add-workspace-root）：未标 `deny_unknown_fields`，旧键
    // `allowed_roots` 出现在配置里被静默忽略、解析不报错——白名单机制已由
    // 单一 workspace root 接管（顶层 `[workspace] root` / `SEBAS_WORKSPACE_ROOT`）。
}

impl Default for ServiceWebUiConfig {
    fn default() -> Self {
        Self {
            auth: None,
            host: default_webui_host(),
            port: default_webui_port(),
            archive_retention_days: default_archive_retention_days(),
            task_center_enabled: default_task_center_enabled(),
            allow_non_loopback_bind: false,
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
/// 握手密钥）——这些能力整体搬到二期，配置里残留的段/键不再被产品消费。
/// 本 change 的收尾阶段会把这些字段从 typed 结构里删除；在那之前，本扫描是
/// 「写了但没人读」的唯一可见性来源：命中即由 [`warn_retired_config_keys`]
/// 打**一条**警告点名全部被忽略的键。
///
/// 解析本身不受影响（旧配置必须照常启动是规格要求）。保留段照旧走
/// `deny_unknown_fields`——本扫描只处理**退休键**，不替保留段兜底打错的键。
/// `[service.webui] auth` 已随 restore-webui-auth 回到现行键（模式串），
/// 不再是退休键；`[service.webui] enabled` 则转为解析即拒
/// （见 [`rejected_config_keys`]）。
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
    }

    hits.sort();
    hits.dedup();
    hits
}

/// `[service.webui] auth` 的合法模式串（restore-webui-auth D2）：`""` 与缺省
/// 同义（不开 auth），其余两态各自是一种认人方式。
const WEBUI_AUTH_MODES: [&str; 3] = ["", "rbac", "token"];

/// 解析即拒的键（restore-webui-auth D3）：`[service.webui] enabled`（已删除）
/// 与非模式串的 `[service.webui] auth`（布尔开关或未知词）。
///
/// 为什么按名字定点拒绝而不是 `deny_unknown_fields`：`[service.webui]`
/// `allowed_roots` 等历史键的静默容忍必须原样保留（见
/// [`ServiceWebUiConfig`]），未知键一律报错会把它们一起打碎。
///
/// 与 [`retired_config_keys`] 同源扫描：TOML 语法错误不在这里抢戏（主
/// parse 报错），只判定在场键的取值形状。返回的每一项是一条完整拒绝文案
/// （点名键 + 合法取值），[`Config::parse`] 命中即 `SebasError::Config`，
/// 进程在绑定任何端口之前非零退出。
fn rejected_config_keys(raw: &str) -> Vec<String> {
    let Ok(value) = raw.parse::<toml::Table>() else {
        return Vec::new(); // 语法错误由主 parse 报错，这里不抢戏
    };
    let Some(webui) = value
        .get("service")
        .and_then(|v| v.as_table())
        .and_then(|service| service.get("webui"))
        .and_then(|v| v.as_table())
    else {
        return Vec::new();
    };

    let mut rejects: Vec<String> = Vec::new();

    // `enabled` 已删除（WebUI 恒随进程启动），任何取值都拒。
    if webui.contains_key("enabled") {
        rejects.push(
            "[service.webui] enabled 已删除且没有合法取值：WebUI 恒随进程启动、不受配置开关控制——请整行删掉该键"
                .to_string(),
        );
    }

    // `auth` 只认模式串：布尔开关（`auth = true/false`）与未知词解析即拒。
    if let Some(auth) = webui.get("auth") {
        let legal = WEBUI_AUTH_MODES
            .iter()
            .map(|m| format!("\"{m}\""))
            .collect::<Vec<_>>()
            .join(" / ");
        match auth.as_str() {
            Some(mode) if WEBUI_AUTH_MODES.contains(&mode) => {}
            Some(other) => rejects.push(format!(
                "[service.webui] auth = \"{other}\" 不是合法模式：合法取值是 {legal}\
                 （\"\" 与缺省同义 = 不开 auth；\"rbac\" = 多账户多角色 + 密码；\
                 \"token\" = 单 token、视为 root）"
            )),
            None => rejects.push(format!(
                "[service.webui] auth 必须是模式串（合法取值 {legal}），收到 {} 取值 {auth}：\
                 布尔 auth 开关已删除，请改写成模式串或整行删掉（缺省 = 不开 auth）",
                auth.type_str()
            )),
        }
    }

    rejects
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
        // 解析即拒（restore-webui-auth D3）：删除的 `enabled` 与非模式串
        // `auth` 在 typed 反序列化之前就报错，进程在绑定任何端口之前退出。
        let rejected = rejected_config_keys(s);
        if !rejected.is_empty() {
            return Err(SebasError::Config(format!(
                "config 含解析即拒的键：{}",
                rejected.join("；")
            )));
        }
        let mut cfg: Config =
            toml::from_str(s).map_err(|e| SebasError::Config(format!("toml parse: {e}")))?;
        cfg.apply_env_overrides();
        cfg.validate()?;
        Ok(cfg.with_expanded_paths())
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
        // 驱动形态已收敛为 ACP：command 本就是 argv 数组，无 flag-map 失效面。
        Ok(())
    }

    /// Environmental startup checks (openspec/specs/cli-service/spec.md) that need a real
    /// filesystem and PATH — kept OUT of `parse` so unit tests can
    /// validate pure config on hosts without any agent binary. `run::run`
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
        // 内置 `sebas` 槽位是进程内内核：不依赖任何外部二进制，
        // 「主机没有任何三方 agent 二进制也能起 core」是 spec 的硬要求。
        let default_kind = self.acp.default_kind();
        if default_kind != DEFAULT_FALLBACK_KIND {
            check_binary_reachable(&self.acp.default_kind_binary())?;
        }
        Ok(())
    }

    fn with_expanded_paths(mut self) -> Self {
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
            "找不到 ACP agent 二进制 '{path}'。请安装该 CLI（需支持 ACP 模式），\
             或在 [acp.agents.<name>] command 配置可执行文件的绝对路径。"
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

    // ── own-sebas-agent 5.3：退休 driver 标签在解析期 typed 拒绝 ───────────

    #[test]
    fn retired_claude_driver_tag_is_rejected_naming_the_tag() {
        let err = Config::parse(
            "[acp.agents.x]\ndriver = \"claude\"\npath = \"/bin/true\"\n",
        )
        .expect_err("driver = claude 必须解析失败");
        let msg = format!("{err}");
        assert!(msg.contains("claude"), "错误必须点名标签: {msg}");
        assert!(msg.contains("已退休"), "错误必须说明已退休: {msg}");
    }

    #[test]
    fn retired_pi_driver_tag_is_rejected_naming_the_tag() {
        let err = Config::parse("[acp.agents.x]\ndriver = \"pi\"\n")
            .expect_err("driver = pi 必须解析失败");
        let msg = format!("{err}");
        assert!(msg.contains("pi"), "错误必须点名标签: {msg}");
    }

    #[test]
    fn acp_driver_agent_parses_with_arbitrary_argv() {
        let cfg = Config::parse(
            "[acp.agents.open]\ndriver = \"acp\"\ncommand = [\"opencode\", \"acp\", \"positional-ok\"]\n",
        )
        .expect("acp agent 必须通过解析");
        let AgentConfig::Acp { command, .. } = cfg.acp.agents.get("open").expect("agent present");
        assert_eq!(command.last().map(String::as_str), Some("positional-ok"));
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
        // 单进程阶段只保留 `[service.webui]` 的键：回环、9797；auth 缺省 =
        // 不开 auth（restore-webui-auth D2：`None` / `""` 同义）。
        let cfg = Config::parse("").expect("空配置应可解析（退休段全部可容忍）");
        assert_eq!(cfg.service.webui.host, "127.0.0.1");
        assert_eq!(cfg.service.webui.port, 9797);
        assert!(
            cfg.service.webui.auth.is_none(),
            "auth 缺省 = 不开 auth（None）"
        );
        assert!(
            cfg.workspace.root.is_none(),
            "workspace root 缺省 = None（装配点回退 cwd 并告警）"
        );
        assert!(rejected_config_keys("").is_empty(), "空配置零拒绝");
    }

    #[test]
    fn retired_config_keys_are_named_and_parse_succeeds() {
        // lean-workbench-phase1 2.5 / single-process-workbench「Retired
        // configuration is tolerated」：带**全部**退休段/键的配置必须照常
        // 解析（旧配置可加载），且退休扫描把每个被忽略的键点名（一条警告
        // 的键集合）；保留键仍按原语义生效。
        // `[service.webui] auth` 已随 restore-webui-auth 回到现行键（模式
        // 串），因此不在退休清单里，也不出现在本配置的拒绝清单里。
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
auth = "rbac"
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
        ] {
            assert!(
                hits.iter().any(|h| h == expected),
                "warning must name {expected}: {hits:?}"
            );
        }
        assert!(
            !hits.iter().any(|h| h == "service.webui.auth"),
            "auth 是现行模式串键，不得再被点名退休: {hits:?}"
        );
        assert!(
            rejected_config_keys(raw).is_empty(),
            "合法模式串 auth 不得被拒: {:?}",
            rejected_config_keys(raw)
        );

        // 保留键照常生效。
        assert_eq!(cfg.service.webui.host, "127.0.0.1");
        assert_eq!(cfg.service.webui.port, 9877);
        assert_eq!(cfg.service.webui.auth.as_deref(), Some("rbac"));
        assert_eq!(cfg.media.download_dir, "/tmp/downloads");
        assert_eq!(cfg.workspace.root.as_deref(), Some("/tmp/work"));
        assert_eq!(cfg.skills.dir.as_deref(), Some("/tmp/skills"));
        assert_eq!(cfg.log.level, "debug");
        assert_eq!(cfg.usage_local.retention_days, 7);
    }

    #[test]
    fn clean_config_has_no_retired_keys() {
        // 保留段/键零误报：退休扫描只点名退休能力，不把现行键当退休；拒绝
        // 扫描同理不误伤现行 auth 模式串。
        let raw = r#"
[service.webui]
host = "127.0.0.1"
port = 9797
auth = "token"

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
        assert!(
            rejected_config_keys(raw).is_empty(),
            "retained keys must not be rejected: {:?}",
            rejected_config_keys(raw)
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
        // restore-webui-auth D3：本键的容忍是「按名字定点拒绝」而非
        // `deny_unknown_fields` 的理由——拒绝扫描不得误伤它。
        let raw = r#"
[service.webui]
allowed_roots = ["~/work", "/srv/projects"]
"#;
        let cfg = Config::parse(raw).expect("含 allowed_roots 旧键的配置必须照常解析");
        assert!(
            cfg.workspace.root.is_none(),
            "旧键不得被解读为 workspace root"
        );
        assert!(
            rejected_config_keys(raw).is_empty(),
            "历史容忍键不得被拒绝扫描误伤: {:?}",
            rejected_config_keys(raw)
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
    fn service_webui_enabled_key_is_rejected() {
        // restore-webui-auth D3：`[service.webui] enabled` 已删除，任何取值
        // 都解析即拒（`SebasError::Config`），错误点名键与「没有合法取值」。
        for value in ["false", "true", "\"yes\"", "1"] {
            let raw = format!("[service.webui]\nenabled = {value}\n");
            let err = Config::parse(&raw).expect_err("enabled 必须解析即拒");
            assert!(
                matches!(err, SebasError::Config(_)),
                "拒绝必须是 SebasError::Config: {err:?}"
            );
            let msg = err.to_string();
            assert!(msg.contains("service.webui"), "错误必须点名段: {msg}");
            assert!(msg.contains("enabled"), "错误必须点名键: {msg}");
            assert!(
                msg.contains("没有合法取值"),
                "错误必须说明合法取值集合为空: {msg}"
            );
        }
        assert_eq!(
            rejected_config_keys("[service.webui]\nenabled = true\n").len(),
            1,
            "拒绝扫描恰好一条"
        );
    }

    #[test]
    fn webui_auth_boolean_is_rejected() {
        // restore-webui-auth D2：布尔 `auth` 开关已删除，解析即拒，错误点名
        // `auth` 与三个合法模式串。
        for value in ["false", "true"] {
            let raw = format!("[service.webui]\nauth = {value}\n");
            let err = Config::parse(&raw).expect_err("布尔 auth 必须解析即拒");
            assert!(
                matches!(err, SebasError::Config(_)),
                "拒绝必须是 SebasError::Config: {err:?}"
            );
            let msg = err.to_string();
            assert!(msg.contains("auth"), "错误必须点名键: {msg}");
            assert!(msg.contains("boolean"), "错误必须点名收到的类型: {msg}");
            for mode in ["\"\"", "\"rbac\"", "\"token\""] {
                assert!(msg.contains(mode), "错误必须点名合法取值 {mode}: {msg}");
            }
        }
    }

    #[test]
    fn webui_auth_unknown_mode_is_rejected() {
        // 未知词同样解析即拒（`"off"` 不是合法词：与缺省/`""` 语义重复）。
        let err = Config::parse("[service.webui]\nauth = \"basic\"\n")
            .expect_err("未知 auth 模式必须解析即拒");
        assert!(
            matches!(err, SebasError::Config(_)),
            "拒绝必须是 SebasError::Config: {err:?}"
        );
        let msg = err.to_string();
        assert!(msg.contains("auth"), "错误必须点名键: {msg}");
        assert!(msg.contains("basic"), "错误必须点名收到的值: {msg}");
        for mode in ["\"\"", "\"rbac\"", "\"token\""] {
            assert!(msg.contains(mode), "错误必须点名合法取值 {mode}: {msg}");
        }
    }

    #[test]
    fn webui_auth_modes_parse() {
        // 缺省 / `""` / `"rbac"` / `"token"` 四态都能解析；保留键（port）照常
        // 生效，auth 按字面量保存（判定由装配点按模式串分支）。
        let cfg = Config::parse("").expect("缺省 auth 应可解析");
        assert_eq!(cfg.service.webui.auth, None);

        for mode in ["", "rbac", "token"] {
            let raw = format!("[service.webui]\nauth = \"{mode}\"\nport = 9798\n");
            let cfg = Config::parse(&raw).expect("合法 auth 模式应可解析");
            assert_eq!(
                cfg.service.webui.auth.as_deref(),
                Some(mode),
                "auth 按字面量保存"
            );
            assert_eq!(cfg.service.webui.port, 9798, "保留键照常生效");
            assert!(
                rejected_config_keys(&raw).is_empty(),
                "合法模式不得进拒绝清单: {mode}"
            );
        }
    }

    #[test]
    fn webui_allow_non_loopback_bind_parses() {
        // 非 loopback 放行键：缺省 false，显式 true 可解析，且不进拒绝清单。
        let cfg = Config::parse("").expect("缺省应可解析");
        assert!(!cfg.service.webui.allow_non_loopback_bind);

        let raw = "[service.webui]\nallow_non_loopback_bind = true\n";
        let cfg = Config::parse(raw).expect("allow_non_loopback_bind 应可解析");
        assert!(cfg.service.webui.allow_non_loopback_bind);
        assert!(rejected_config_keys(raw).is_empty());
    }

    /// 未知 driver 标签仍在解析期被拒（driver 是封闭集）。
    #[test]
    fn unknown_driver_tag_is_still_rejected() {
        let err = Config::parse("[acp.agents.x]\ndriver = \"foobar\"\n")
            .expect_err("unknown driver must fail parse");
        let msg = format!("{err:?}");
        assert!(msg.contains("foobar") || msg.contains("driver"), "{msg}");
    }

    /// 未设 default：即使配置了单个 ACP agent 也不做隐式推断——产品默认
    /// 恒为内置 `sebas`（own-sebas-agent「Product default agent is sebas」）。
    #[test]
    fn no_explicit_default_resolves_to_builtin_sebas() {
        let cfg = Config::parse(
            "[acp.agents.fakeacp]\ndriver = \"acp\"\ncommand = [\"/bin/true\"]\n",
        )
        .expect("single-agent config parses");
        assert_eq!(cfg.acp.default_kind(), DEFAULT_FALLBACK_KIND);
        assert_eq!(cfg.acp.default_kind(), "sebas");
    }

    /// 显式 default 永远优先于回退。
    #[test]
    fn explicit_default_wins_over_fallback() {
        let cfg = Config::parse(
            "[acp]\ndefault = \"fakeacp\"\n\n[acp.agents.fakeacp]\ndriver = \"acp\"\ncommand = [\"/bin/true\"]\n",
        )
        .expect("explicit-default config parses");
        assert_eq!(cfg.acp.default_kind(), "fakeacp");
    }

    /// 零 agent：默认解析为内置 `sebas` 槽位，不探测任何二进制。
    #[test]
    fn zero_agent_config_resolves_to_builtin_sebas() {
        let cfg = Config::parse("").expect("empty config parses");
        assert_eq!(cfg.acp.default_kind(), DEFAULT_FALLBACK_KIND);
        assert_eq!(cfg.acp.default_kind(), "sebas");
    }
}
