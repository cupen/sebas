//! `sebas shell` — 运行中工作台的 CLI 控制面板（openspec change
//! `add-shell-cli`，capability `shell-cli`）。
//!
//! 纯 HTTP 客户端：只打运行中工作台的 JSON API，**不**启动/停止/监督任何
//! 进程，**不**打开任何状态库，**不**在 sebas home 或工作区写任何文件。
//! 所有动词都是非交互的：没有确认框、没有 prompt；组缺子命令是 clap 的
//! 用法错误（退出 2）。
//!
//! ## 输出与退出码
//!
//! 数据走 stdout、诊断走 stderr；`--json` 逐字透传服务端 JSON 文本。
//! 退出码常量见 [`EXIT_OK`] … [`EXIT_TIMEOUT`]：0 成功 / 1 失败或被拒 /
//! 2 用法 / 3 待审批 / 4 不可达 / 5 鉴权 / 6 超时。服务端类型化拒绝
//! （400/404/409/503 等）逐字打印服务端消息，不翻译、不包装成空结果。
//!
//! ## 地址与鉴权
//!
//! 地址优先级：`--url` > `SEBAS_SHELL_URL` > `-c` 配置的
//! `[service.webui] host/port` > `127.0.0.1:9797`。Host 必须是 IP 字面量
//! 或 `localhost`（与 `crates/sebas-webui/src/server.rs::host_allowed` 同一
//! 判定）；否则本地退出 2，不发请求。连接失败退出 4，**绝不**自动拉起
//! 工作台。
//!
//! 鉴权跟随工作台模式：无 auth 不带凭据；token 模式发
//! `Authorization: Bearer`（`SEBAS_WEBUI_TOKEN`）；rbac 模式每进程登录一次
//! （`SEBAS_SHELL_USER` / `SEBAS_SHELL_PASSWORD`，或 `--user` +
//! `--password-stdin`），cookie 只留内存。401/403 退出 5，并查
//! `GET /api/auth/me` 在 stderr 点名模式与所需 env。口令不进 argv、不落盘。

use std::collections::BTreeSet;
use std::io::Read as _;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Args, Subcommand, ValueEnum};
use reqwest::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::config::{Config, ServiceWebUiConfig};

// ── 退出码（shell-cli spec「Exit codes」）───────────────────────────────
/// 成功。
pub const EXIT_OK: i32 = 0;
/// 工作台拒绝请求或动词失败。
pub const EXIT_FAILED: i32 = 1;
/// 用法错误。
pub const EXIT_USAGE: i32 = 2;
/// 等待中的回合泊在审批上（`message --wait`）。
pub const EXIT_PENDING_APPROVAL: i32 = 3;
/// 工作台不可达。
pub const EXIT_UNREACHABLE: i32 = 4;
/// 鉴权或授权失败。
pub const EXIT_AUTH: i32 = 5;
/// 等待超时（`--wait` / `watch`）。
pub const EXIT_TIMEOUT: i32 = 6;

/// 缺省工作台端口（与 `[service.webui] port` 的内置缺省一致）。
const DEFAULT_PORT: u16 = 9797;
/// 单次 HTTP 请求的上限（轮询/等待类动词在循环里各自带总超时）。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// `--wait` / `watch` 的轮询间隔（与产品自身的 300ms 轮询同频，design D4）。
const POLL_INTERVAL: Duration = Duration::from_millis(300);
/// 会话创建/切换的权限模式词表（与 `crates/sebas-webui/src/api.rs::SESSION_MODES`
/// 逐字一致）。
const MODE_WORDS: [&str; 4] = ["ask", "edit", "allow", "auto"];
/// 创建会话的缺省权限模式（design D13：产品缺省是 `ask`，本组缺省 `auto`
/// 必须显式上 wire，不能靠服务端缺省）。
const DEFAULT_MODE: &str = "auto";
/// `--wait` / `watch` 的缺省总超时（秒）。
const DEFAULT_WAIT_SECS: u64 = 600;

// ── CLI 形状（cli.rs 的 Cmd::Shell 直接复用本类型）───────────────────────

/// `sebas shell` 的参数：全局（组内任意位置可写）的 `-c/--config`、
/// `--url`、`--user`、`--password-stdin`、`--json`，加一个子命令。
#[derive(Args, Debug, Clone)]
pub struct ShellArgs {
    /// Path to the sebas config.toml（缺省 `<SEBAS_HOME>/config.toml`）。只有
    /// `--url` 与 `SEBAS_SHELL_URL` 都缺席时才读取它的 `[service.webui]`。
    #[arg(short = 'c', long, global = true)]
    pub config: Option<String>,

    /// 工作台地址（`host:port` 或 `http://host:port`）。优先级高于
    /// `SEBAS_SHELL_URL` 与配置。
    #[arg(long, global = true)]
    pub url: Option<String>,

    /// rbac 模式的用户名（口令只能来自 `SEBAS_SHELL_PASSWORD` 或
    /// `--password-stdin`，绝不进 argv）。
    #[arg(long, global = true)]
    pub user: Option<String>,

    /// 从 stdin 读一行作为 rbac 口令（需配合 `--user`）。
    #[arg(long, global = true)]
    pub password_stdin: bool,

    /// 逐字输出服务端 JSON（数据面），抑制人类可读渲染。
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub cmd: ShellCmd,
}

/// `sebas shell` 的动词组。
#[derive(Subcommand, Debug, Clone)]
pub enum ShellCmd {
    /// 进程面只读：`GET /health` + `GET /api/summary`。
    Status,
    /// 版本与系统状态：`GET /api/about`。
    About,
    /// 环境变量清单（敏感项只报已设置/未设置）：`GET /api/env`。
    Env,
    /// 当前鉴权身份：`GET /api/auth/me`。
    Whoami,
    /// 创建会话并发送首条消息（`sessions create` 的简写）。
    ///
    /// 缺省权限模式是 `auto`（显式写进请求体）；只有内置 `sebas` 内核实现
    /// `ask|edit|allow|auto` 四档，通用 ACP agent 可能忽略它——`--mode ask`
    /// 拿回闸门，`--wait` 仍可能退出 3（bd `sebas-san`）。
    New {
        #[command(flatten)]
        args: CreateArgs,
    },
    /// 向会话发一条消息：不带 `--wait` 时受理即退，不报回合结果。
    Message {
        #[command(flatten)]
        target: SessionTarget,
        /// 消息正文。
        text: Option<String>,
        /// 等待回合落定（轮询详情与审批）：done→0 / failed→1 /
        /// 泊车审批→3 / 超时→6。
        #[arg(long)]
        wait: bool,
        /// `--wait` 的总超时（秒）。
        #[arg(long, default_value_t = DEFAULT_WAIT_SECS)]
        timeout: u64,
    },
    /// 流式观察会话：stdout 每行一个 JSON 帧（新增 entry / phase 变化 /
    /// 审批出现与消失）。`--until <phase>` 阻塞到该 phase。
    Watch {
        #[command(flatten)]
        target: SessionTarget,
        /// 阻塞到该 phase（如 `done`）；会话进入终态或消失时也会停。
        #[arg(long)]
        until: Option<String>,
        /// 总超时（秒）。
        #[arg(long, default_value_t = DEFAULT_WAIT_SECS)]
        timeout: u64,
    },
    /// 待审批请求（list / answer）：读模型在会话详情旁，答题是显式动作。
    Approvals {
        #[command(subcommand)]
        cmd: ApprovalsCmd,
    },
    /// 项目注册表（list/add/remove/rename/reorder/branch）。
    Projects {
        #[command(subcommand)]
        cmd: ProjectsCmd,
    },
    /// 目录选择器（browse / mkdir，workspace root 边界内）。
    Fs {
        #[command(subcommand)]
        cmd: FsCmd,
    },
    /// 会话（list / show / create 与写动词；详情读恒带 `focus=0`）。
    Sessions {
        #[command(subcommand)]
        cmd: SessionsCmd,
    },
    /// 归档会话只读回看（list / show）。
    Archive {
        #[command(subcommand)]
        cmd: ArchiveCmd,
    },
    /// 用量时序聚合：`GET /api/usage/timeseries`。
    Usage,
    /// Provider 只读视图（list/presets/defaults/probe）。
    Providers {
        #[command(subcommand)]
        cmd: ProvidersCmd,
    },
    /// Agent 目录（只读）：`GET /api/agents`。
    Agents {
        #[command(subcommand)]
        cmd: AgentsCmd,
    },
    /// Skill 仓（只读）：list / show。
    Skills {
        #[command(subcommand)]
        cmd: ShellSkillsCmd,
    },
    /// 任务中心（list/show/create/claim/release/assign/review/close/comment/
    /// refresh）：按项目寻址，不自动注册项目。
    Tasks {
        #[command(flatten)]
        addr: TaskAddr,
        #[command(subcommand)]
        cmd: TasksCmd,
    },
}

/// 会话寻址（design D7）：encoded key / bare reference / ACP session_id（全名
/// 或唯一前缀），或 `--focused` 取工作台的聚焦指针。
#[derive(Args, Debug, Clone)]
pub struct SessionTarget {
    /// 会话寻址：encoded key / bare reference / ACP session_id（全名或唯一
    /// 前缀）。
    #[arg(conflicts_with = "focused")]
    pub session: Option<String>,
    /// 寻址当前聚焦会话。
    #[arg(long)]
    pub focused: bool,
}

/// 创建会话的共享参数（`shell new` 与 `sessions create` 同一套默认）。
#[derive(Args, Debug, Clone)]
pub struct CreateArgs {
    /// 首条消息；`-` 从 stdin 读。`shell new` 必填，`sessions create` 可省
    /// （省略 = 零轮占位，不带 `--wait`）。
    pub prompt: Option<String>,
    /// 项目：稳定 id（`proj-…`）或目录路径。缺省时用当前目录的最近已注册
    /// 祖先，其次自动注册当前目录本身。
    #[arg(long)]
    pub project: Option<String>,
    /// 关闭自动注册：当前目录解析不到已注册项目时退出 2。
    #[arg(long)]
    pub no_register: bool,
    /// 目标 agent id（配置键名或内置 `sebas`）。缺省链：项目行的
    /// `default_agent` → 工作台的 `default_agent_kind`。
    #[arg(long)]
    pub agent: Option<String>,
    /// 权限模式：`ask` / `edit` / `allow` / `auto`（缺省 `auto`）。只有内置
    /// `sebas` 内核实现四档；通用 ACP agent 可能忽略它。
    #[arg(long, value_name = "ask|edit|allow|auto")]
    pub mode: Option<String>,
    /// 会话模型 id（只对有 model 选项的 agent 生效）。
    #[arg(long)]
    pub model: Option<String>,
    /// 关联的 beads 任务 id（如 `bd-42`）。
    #[arg(long)]
    pub task: Option<String>,
    /// 等首回合落定（规则同 `message --wait`）。
    #[arg(long)]
    pub wait: bool,
    /// `--wait` 的总超时（秒）。
    #[arg(long, default_value_t = DEFAULT_WAIT_SECS)]
    pub timeout: u64,
}

/// `sebas shell approvals` 动词。
#[derive(Subcommand, Debug, Clone)]
pub enum ApprovalsCmd {
    /// 列出会话的待审批请求（id / tool_name / args）。
    List {
        #[command(flatten)]
        target: SessionTarget,
    },
    /// 交付一条审批决定。成功只报 delivered——不声称工具已执行。
    Answer {
        /// 权限请求 id（`GET …/approvals` 报出的那个）。
        request_id: String,
        /// 决定。
        #[arg(value_enum)]
        decision: PermissionChoice,
    },
}

/// `approvals answer` 的决定（wire 词与 `PermissionDecision::as_str` 一致）。
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "snake_case")]
pub enum PermissionChoice {
    AllowOnce,
    AllowSession,
    Deny,
}

impl PermissionChoice {
    fn wire(self) -> &'static str {
        match self {
            PermissionChoice::AllowOnce => "allow_once",
            PermissionChoice::AllowSession => "allow_session",
            PermissionChoice::Deny => "deny",
        }
    }
}

/// `sebas shell projects` 动词。
#[derive(Subcommand, Debug, Clone)]
pub enum ProjectsCmd {
    /// 列出已注册项目。
    List,
    /// 注册一个项目目录：`POST /api/projects`。
    Add {
        /// 目录路径（服务端按 workspace root 与系统目录名单裁决）。
        path: String,
    },
    /// 移除项目注册：`POST /api/projects/{id}/remove`。
    Remove {
        /// 稳定项目 id（`proj-…`）。
        id: String,
    },
    /// 项目重命名：`POST /api/projects/{id}/rename`。
    Rename {
        /// 稳定项目 id。
        id: String,
        /// 新名字。
        name: String,
    },
    /// 持久化 rail 排序：`POST /api/projects/reorder`（未列出的追加尾部）。
    Reorder {
        /// 有序项目 id 列表。
        #[arg(required = true, num_args = 1..)]
        ids: Vec<String>,
    },
    /// 当前 git 分支：`GET /api/projects/{id}/branch`。
    Branch {
        /// 稳定项目 id。
        id: String,
    },
}

/// `sebas shell fs` 动词。
#[derive(Subcommand, Debug, Clone)]
pub enum FsCmd {
    /// 列目录：`GET /api/fs/browse-dirs`。
    Browse {
        /// 相对 workspace root 的路径（缺省 = root 本身）。
        path: Option<String>,
        /// 显式浏览起点（必须落在 workspace root 内）。
        #[arg(long)]
        root: Option<String>,
    },
    /// 新建单层子目录：`POST /api/fs/mkdir`。
    Mkdir {
        /// 父目录（相对 workspace root；空串 = root）。
        path: String,
        /// 新目录名（单段，非路径）。
        name: String,
    },
}

/// `sebas shell sessions` 动词。
#[derive(Subcommand, Debug, Clone)]
pub enum SessionsCmd {
    /// 列出会话（focused-first）。
    List,
    /// 创建会话（与 `shell new` 共享参数与默认；省略 prompt = 零轮占位）。
    ///
    /// 缺省权限模式是 `auto`（显式写进请求体）；只有内置 `sebas` 内核实现
    /// `ask|edit|allow|auto` 四档，通用 ACP agent 可能忽略它。
    Create {
        #[command(flatten)]
        args: CreateArgs,
    },
    /// 读会话详情（恒带 `focus=0`，只读不聚焦）。
    Show {
        /// 会话寻址：encoded key / bare reference / ACP session_id（全名或
        /// 唯一前缀）。
        #[arg(conflicts_with = "focused")]
        session: Option<String>,
        /// 寻址当前聚焦会话。
        #[arg(long)]
        focused: bool,
        /// 增量游标：只回 position 严格大于该值的条目。
        #[arg(long)]
        after: Option<u64>,
    },
    /// 中断在飞回合：`POST /api/sessions/{key}/cancel`。
    Cancel {
        #[command(flatten)]
        target: SessionTarget,
    },
    /// 关闭并移除会话：`POST /api/sessions/{key}/close`。
    Close {
        #[command(flatten)]
        target: SessionTarget,
    },
    /// 归档会话：`POST /api/sessions/{key}/archive`。
    Archive {
        #[command(flatten)]
        target: SessionTarget,
    },
    /// 从归档恢复：`POST /api/sessions/{key}/restore`。
    Restore {
        #[command(flatten)]
        target: SessionTarget,
    },
    /// 拉起会话子进程（0-turn 占位 / Dormant resume）：
    /// `POST /api/sessions/{key}/activate`。
    Activate {
        #[command(flatten)]
        target: SessionTarget,
    },
    /// 搬动聚焦指针：`POST /api/sessions/{key}/switch`。
    Focus {
        #[command(flatten)]
        target: SessionTarget,
    },
    /// 设置/清空会话 label：`POST /api/sessions/{key}/label`。
    Label {
        #[command(flatten)]
        target: SessionTarget,
        /// 新名字；省略 = 清空（回退首条 prompt 预览 / 短 id）。
        label: Option<String>,
    },
    /// 切换权限模式：只报 accepted（执行体可能拒绝，不报 effective）。
    Mode {
        #[command(flatten)]
        target: SessionTarget,
        /// `ask` / `edit` / `allow` / `auto`。
        #[arg(value_name = "ask|edit|allow|auto")]
        mode: Option<String>,
    },
    /// 切换模型：只报 accepted（不报 effective）。
    Model {
        #[command(flatten)]
        target: SessionTarget,
        /// 模型 id。
        model: Option<String>,
    },
    /// 待生效提交（pending）的队列操作。
    Pending {
        #[command(subcommand)]
        cmd: PendingCmd,
    },
}

/// `sebas shell sessions pending` 动词。
#[derive(Subcommand, Debug, Clone)]
pub enum PendingCmd {
    /// 移除一个未开始的待生效提交：
    /// `POST /api/sessions/{key}/pending/{id}/remove`。
    Remove {
        #[command(flatten)]
        target: SessionTarget,
        /// 待生效提交 id。
        id: Option<u64>,
    },
    /// 重排待生效提交：`POST /api/sessions/{key}/pending/{id}/move`。
    Move {
        #[command(flatten)]
        target: SessionTarget,
        /// 待生效提交 id。
        id: Option<u64>,
        /// 目标下标（其处置组内）。
        to_index: Option<usize>,
    },
}

/// `sebas shell archive` 动词。
#[derive(Subcommand, Debug, Clone)]
pub enum ArchiveCmd {
    /// 列出归档会话。
    List,
    /// 读一个归档会话（条目 + 对话快照）。
    Show {
        /// 归档条目的 encoded session key。
        key: String,
    },
}

/// `sebas shell providers` 动词（只读）。
#[derive(Subcommand, Debug, Clone)]
pub enum ProvidersCmd {
    /// provider 列表（不含任何密钥值）。
    List,
    /// 内置 preset 表。
    Presets,
    /// 默认 provider / model 预选。
    Defaults,
    /// 抓取一个 provider 的上游 model 列表（只读，不落库）。
    Probe {
        /// provider 名。
        name: String,
    },
}

/// `sebas shell agents` 动词（只读）。
#[derive(Subcommand, Debug, Clone)]
pub enum AgentsCmd {
    /// agent 目录（含可达性）。
    List,
}

/// `sebas shell skills` 动词（只读）。
#[derive(Subcommand, Debug, Clone)]
pub enum ShellSkillsCmd {
    /// 扫仓列表。
    List,
    /// 一个条目的 SKILL.md 原文 + attachments。
    Show {
        /// 仓内条目名。
        name: String,
    },
}

/// 任务动词的项目寻址（design D11：`--project` 或最近已注册祖先，
/// **不做**自动注册）。
#[derive(Args, Debug, Clone)]
pub struct TaskAddr {
    /// 项目：已注册 id（`proj-…`）或已注册目录路径。缺省 = 当前目录的最近
    /// 已注册祖先（仅 loopback 目标）；都不中退出 2。
    #[arg(long, global = true)]
    pub project: Option<String>,
}

/// `sebas shell tasks` 动词（7.1）：`/api/projects/{id}/tasks…`。
#[derive(Subcommand, Debug, Clone)]
pub enum TasksCmd {
    /// 任务列表：`GET /api/projects/{id}/tasks`。
    List {
        /// 只列该 status（`open` / `in_progress` / `closed` …）。
        #[arg(long)]
        status: Option<String>,
        /// 只列该 assignee。
        #[arg(long)]
        assignee: Option<String>,
    },
    /// 一个任务（含评论）：`GET /api/projects/{id}/tasks/{task_id}`。
    Show {
        /// 任务 id（如 `tsk-42`）。
        task_id: String,
    },
    /// 建任务：`POST /api/projects/{id}/tasks`（title 必填）。
    Create {
        /// 任务标题。
        #[arg(long)]
        title: String,
        #[arg(long)]
        description: Option<String>,
        /// 认领者（词表校验在服务端）。
        #[arg(long)]
        assignee: Option<String>,
        /// 评审者（落 issue 的 `reviewer` 元数据）。
        #[arg(long)]
        reviewer: Option<String>,
    },
    /// 原子认领：`POST …/{task_id}/claim`（活冲突 409 点名持有者）。
    Claim { task_id: String },
    /// 放弃认领：`POST …/{task_id}/release`。
    Release { task_id: String },
    /// 指派：`POST …/{task_id}/assign`（`{"assignee": …}`）。
    Assign {
        task_id: String,
        /// 新认领者。
        assignee: String,
    },
    /// 进入评审：`POST …/{task_id}/review`（加 `in-review` label）。
    Review { task_id: String },
    /// 关闭：`POST …/{task_id}/close`（服务端评审闸门照常执法）。
    Close {
        task_id: String,
        /// 关闭原因（如 `reviewed` / `cancelled`）。
        #[arg(long)]
        reason: Option<String>,
    },
    /// 加评论：`POST …/{task_id}/comment`（`{"text": …}`）。
    Comment {
        task_id: String,
        /// 评论正文。
        text: String,
    },
    /// 全量重载看板：`POST /api/projects/{id}/tasks/refresh`。
    Refresh,
}

// ── 失败面 ──────────────────────────────────────────────────────────────

/// 动词失败：退出码 + 已成型的一条 stderr 消息。
#[derive(Debug)]
enum Failure {
    Usage(String),
    Failed(String),
    Unreachable(String),
    Auth(String),
    Pending(String),
    Timeout(String),
}

impl Failure {
    fn code(&self) -> i32 {
        match self {
            Failure::Usage(_) => EXIT_USAGE,
            Failure::Failed(_) => EXIT_FAILED,
            Failure::Unreachable(_) => EXIT_UNREACHABLE,
            Failure::Auth(_) => EXIT_AUTH,
            Failure::Pending(_) => EXIT_PENDING_APPROVAL,
            Failure::Timeout(_) => EXIT_TIMEOUT,
        }
    }

    fn message(&self) -> &str {
        match self {
            Failure::Usage(m)
            | Failure::Failed(m)
            | Failure::Unreachable(m)
            | Failure::Auth(m)
            | Failure::Pending(m)
            | Failure::Timeout(m) => m,
        }
    }
}

// ── 入口 ────────────────────────────────────────────────────────────────

/// `sebas shell` 的进程入口：返回进程退出码（调用方 `std::process::exit`）。
pub async fn run(args: ShellArgs) -> i32 {
    match execute(args).await {
        Ok(()) => EXIT_OK,
        Err(failure) => {
            eprintln!("error: {}", failure.message());
            failure.code()
        }
    }
}

async fn execute(args: ShellArgs) -> Result<(), Failure> {
    let target = resolve_target(&args)?;
    let auth = collect_auth(&args)?;
    let json = args.json;
    let cmd = args.cmd;
    let mut client = Client::new(target, auth, json)?;
    client.login_if_needed().await?;
    dispatch(&mut client, cmd).await
}

// ── 地址发现（shell-cli spec「Address discovery」）───────────────────────

/// 解析后的目标地址。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
}

impl Target {
    fn base_url(&self) -> String {
        // IPv6 字面量在 URL authority 里必须加方括号。
        if self.host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("http://[{}]:{}", self.host, self.port)
        } else {
            format!("http://{}:{}", self.host, self.port)
        }
    }

    fn display(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// 目标是否 loopback（`localhost` 或 `127.0.0.0/8` / `::1`）。项目解析
    /// 只在 loopback 目标上推断本机当前目录（design D11）。
    fn is_loopback(&self) -> bool {
        if self.host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V4(v4)) => v4.is_loopback(),
            Ok(IpAddr::V6(v6)) => v6.is_loopback(),
            Err(_) => false,
        }
    }
}

/// 地址四级发现：`--url` > `SEBAS_SHELL_URL` > 配置 `[service.webui]` >
/// 内置缺省。只有前两级都缺席时才读配置文件。
fn resolve_target(args: &ShellArgs) -> Result<Target, Failure> {
    let url_flag = args.url.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let env_url = env_nonempty("SEBAS_SHELL_URL");
    if url_flag.is_some() || env_url.is_some() {
        return choose_target(url_flag, env_url.as_deref(), None);
    }
    // 前两级都缺席时才读配置（目录/文件错误只走这里的 bootstrap 语义）。
    let webui = load_webui_config(args.config.as_deref())?;
    choose_target(None, None, Some(&webui))
}

/// 四级优先的纯函数形态（单测直接钉优先级，不碰进程 env）。
fn choose_target(
    url_flag: Option<&str>,
    env_url: Option<&str>,
    config: Option<&ServiceWebUiConfig>,
) -> Result<Target, Failure> {
    if let Some(raw) = url_flag {
        return parse_endpoint(raw).map_err(Failure::Usage);
    }
    if let Some(raw) = env_url {
        return parse_endpoint(raw).map_err(Failure::Usage);
    }
    if let Some(webui) = config {
        let target = Target {
            host: strip_brackets(&webui.host),
            port: webui.port,
        };
        check_host(&target.host).map_err(Failure::Usage)?;
        return Ok(target);
    }
    // 内置缺省（配置不可读/空 TOML 的同一落点）。
    Ok(Target {
        host: "127.0.0.1".into(),
        port: DEFAULT_PORT,
    })
}

/// 解析 `host:port` / `http://host:port`。只接受明文 HTTP（工作台不提供
/// TLS），拒绝路径、凭据与 DNS 主机名。
fn parse_endpoint(raw: &str) -> Result<Target, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("empty workbench address".into());
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let url = reqwest::Url::parse(&with_scheme)
        .map_err(|e| format!("invalid workbench address {raw:?}: {e}"))?;
    if url.scheme() != "http" {
        return Err(format!(
            "unsupported scheme {:?} in {raw:?}: the workbench serves plain HTTP",
            url.scheme()
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!(
            "address {raw:?} must not carry credentials; use SEBAS_WEBUI_TOKEN / SEBAS_SHELL_USER instead"
        ));
    }
    if !matches!(url.path(), "" | "/") {
        return Err(format!("address {raw:?} must not carry a path"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(format!(
            "address {raw:?} must not carry a query or fragment"
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| format!("address {raw:?} has no host"))?;
    // `Url` 对 IPv6 字面量可能返回带方括号的形态；`Target` 内部统一存裸地址。
    let host = strip_brackets(host);
    check_host(&host)?;
    Ok(Target {
        host,
        port: url.port().unwrap_or(DEFAULT_PORT),
    })
}

/// IPv6 字面量的方括号归一（`[::1]` → `::1`）。
fn strip_brackets(host: &str) -> String {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
        .to_string()
}

/// Host 护栏（镜像 `host_allowed`）：IP 字面量或 `localhost`。DNS 名在本地
/// 先拒，不给服务端的 403 留谜面。
fn check_host(host: &str) -> Result<(), String> {
    let host = host.trim();
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if bare.eq_ignore_ascii_case("localhost") || bare.parse::<std::net::IpAddr>().is_ok() {
        Ok(())
    } else {
        Err(format!(
            "refusing host {host:?}: the workbench Host guard accepts only an IP literal or `localhost`"
        ))
    }
}

/// 读 `-c` 选择的配置里的 `[service.webui]`。文件不可读 = env-only
/// bootstrap（空 TOML → 内置缺省），与 `main.rs::run_workbench` 同一姿态；
/// 文件存在但解析失败则如实失败（退出 1），不静默拿缺省掩盖坏配置。
fn load_webui_config(config: Option<&str>) -> Result<ServiceWebUiConfig, Failure> {
    let path = match config.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => PathBuf::from(raw),
        None => sebas_domain::state_paths::default_config_path(),
    };
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    let cfg = Config::parse(&raw)
        .map_err(|e| Failure::Failed(format!("failed to parse config {}: {e}", path.display())))?;
    Ok(cfg.service.webui)
}

// ── 鉴权（shell-cli spec「Authentication follows the workbench mode」）──

/// 本进程的鉴权姿态。
enum AuthConfig {
    None,
    Token(String),
    Rbac { username: String, password: String },
}

/// 收集凭据。token 模式只认 `SEBAS_WEBUI_TOKEN`；rbac 模式要求成对的
/// 用户/口令（env 成对，或 `--user` + `--password-stdin`）。口令只从
/// 环境或 stdin 来，绝不进 argv。
fn collect_auth(args: &ShellArgs) -> Result<AuthConfig, Failure> {
    if let Some(token) = env_nonempty("SEBAS_WEBUI_TOKEN") {
        return Ok(AuthConfig::Token(token));
    }
    let env_user = env_nonempty("SEBAS_SHELL_USER");
    let env_password = env_nonempty("SEBAS_SHELL_PASSWORD");

    if args.password_stdin {
        let username = args
            .user
            .clone()
            .or(env_user)
            .ok_or_else(|| Failure::Usage("--password-stdin requires --user <name>".into()))?;
        let password = read_password_stdin()?;
        return Ok(AuthConfig::Rbac { username, password });
    }
    if let Some(username) = args.user.clone() {
        let password = env_password.ok_or_else(|| {
            Failure::Usage(
                "--user requires a password: set SEBAS_SHELL_PASSWORD or pass --password-stdin"
                    .into(),
            )
        })?;
        return Ok(AuthConfig::Rbac { username, password });
    }
    match (env_user, env_password) {
        (Some(username), Some(password)) => Ok(AuthConfig::Rbac { username, password }),
        _ => Ok(AuthConfig::None),
    }
}

/// 从 stdin 读一行口令（去尾部 CR/LF）；空口令拒绝。
fn read_password_stdin() -> Result<String, Failure> {
    let mut raw = String::new();
    std::io::stdin()
        .lock()
        .read_to_string(&mut raw)
        .map_err(|e| Failure::Failed(format!("read password from stdin: {e}")))?;
    let password = raw
        .split('\n')
        .next()
        .unwrap_or("")
        .trim_end_matches('\r')
        .to_string();
    if password.is_empty() {
        return Err(Failure::Usage("password from stdin is empty".into()));
    }
    Ok(password)
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

// ── HTTP 客户端 ─────────────────────────────────────────────────────────

/// 服务端响应（已读完文本，数据面/错误面共用）。
struct Reply {
    text: String,
}

impl Reply {
    fn value(&self) -> Result<Value, Failure> {
        serde_json::from_str(&self.text)
            .map_err(|e| Failure::Failed(format!("server returned malformed JSON: {e}")))
    }
}

/// 一次性 HTTP 客户端：地址、鉴权、内存里的 rbac cookie。
struct Client {
    http: reqwest::Client,
    target: Target,
    auth: AuthConfig,
    /// rbac 登录后的 `sebas_webui_session` cookie 值（只留内存）。
    cookie: Option<String>,
    json: bool,
}

impl Client {
    fn new(target: Target, auth: AuthConfig, json: bool) -> Result<Self, Failure> {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| Failure::Failed(format!("build HTTP client: {e}")))?;
        Ok(Self {
            http,
            target,
            auth,
            cookie: None,
            json,
        })
    }

    fn base(&self) -> String {
        self.target.base_url()
    }

    fn unreachable(&self, cause: reqwest::Error) -> Failure {
        Failure::Unreachable(format!(
            "workbench unreachable at {}: {cause}",
            self.target.display()
        ))
    }

    /// rbac 模式：每进程登录一次。登录成功只取 cookie 值；其他模式直通。
    async fn login_if_needed(&mut self) -> Result<(), Failure> {
        let (username, password) = match &self.auth {
            AuthConfig::Rbac { username, password } => (username.clone(), password.clone()),
            _ => return Ok(()),
        };
        let url = format!("{}/api/auth/login", self.base());
        let resp = self
            .http
            .post(&url)
            .json(&json!({ "username": username, "password": password }))
            .send()
            .await
            .map_err(|e| self.unreachable(e))?;
        let status = resp.status();
        if status.is_success() {
            let cookie = resp
                .headers()
                .get_all(reqwest::header::SET_COOKIE)
                .iter()
                .find_map(parse_session_cookie);
            return match cookie {
                Some(cookie) => {
                    self.cookie = Some(cookie);
                    Ok(())
                }
                None => Err(Failure::Auth(
                    "login succeeded but the workbench returned no session cookie".into(),
                )),
            };
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(self.auth_failure(status).await);
        }
        let text = resp.text().await.unwrap_or_default();
        Err(rejection(status, &text))
    }

    /// 发一个请求并读回文本。401/403 转成鉴权失败（附带模式提示），其余
    /// 非 2xx 逐字透出服务端消息并退出 1。
    async fn send(
        &mut self,
        method: Method,
        path_and_query: &str,
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let (status, text) = self.send_any(method, path_and_query, body).await?;
        if !status.is_success() {
            return Err(rejection(status, &text));
        }
        Ok(Reply { text })
    }

    /// 发一个请求并读回（状态码, 文本）：只有鉴权失败与网络失败会变成
    /// `Err`，其余状态码原样返回——注册的 409 分支与 `watch` 的 404 消失
    /// 需要看到状态码本身。
    async fn send_any(
        &mut self,
        method: Method,
        path_and_query: &str,
        body: Option<Value>,
    ) -> Result<(StatusCode, String), Failure> {
        let url = format!("{}{}", self.base(), path_and_query);
        let mut req = self.http.request(method, &url);
        if let AuthConfig::Token(token) = &self.auth {
            req = req.bearer_auth(token);
        }
        if let Some(cookie) = &self.cookie {
            req = req.header(
                reqwest::header::COOKIE,
                format!("sebas_webui_session={cookie}"),
            );
        }
        if let Some(body) = &body {
            req = req.json(body);
        }
        let resp = req.send().await.map_err(|e| self.unreachable(e))?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(self.auth_failure(status).await);
        }
        let text = resp.text().await.unwrap_or_default();
        Ok((status, text))
    }

    /// 401/403 的诊断：查一次 `GET /api/auth/me`（恒 200）点名模式与所需 env。
    async fn auth_failure(&self, status: StatusCode) -> Failure {
        let mode = self.probe_mode().await;
        let hint = match mode.as_deref() {
            Some("token") => "set SEBAS_WEBUI_TOKEN to the workbench's bearer token",
            Some("rbac") => {
                "set SEBAS_SHELL_USER and SEBAS_SHELL_PASSWORD (or pass --user with --password-stdin)"
            }
            Some("off") => "the workbench reports auth mode `off`; check the resolved address",
            Some(_) | None => "check the resolved address and the workbench's auth configuration",
        };
        let mode = mode.unwrap_or_else(|| "unknown".to_string());
        Failure::Auth(format!(
            "workbench rejected the request (HTTP {status}, auth mode {mode}): {hint}"
        ))
    }

    /// 读鉴权模式；失败只返回 None（诊断本身不再制造第二层错误）。
    async fn probe_mode(&self) -> Option<String> {
        let mut req = self.http.get(format!("{}/api/auth/me", self.base()));
        if let AuthConfig::Token(token) = &self.auth {
            req = req.bearer_auth(token);
        }
        if let Some(cookie) = &self.cookie {
            req = req.header(
                reqwest::header::COOKIE,
                format!("sebas_webui_session={cookie}"),
            );
        }
        let resp = req.send().await.ok()?;
        let text = resp.text().await.ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        value["mode"].as_str().map(str::to_string)
    }
}

/// 从 `Set-Cookie` 头里取 `sebas_webui_session` 的值（不含属性）。
fn parse_session_cookie(header: &reqwest::header::HeaderValue) -> Option<String> {
    let header = header.to_str().ok()?;
    let first = header.split(';').next()?;
    let value = first
        .strip_prefix("sebas_webui_session=")?
        .trim()
        .to_string();
    (!value.is_empty()).then_some(value)
}

/// 服务端拒绝：逐字取出 `{"error": …}` 消息（不是 JSON 则原样文本）。
fn server_message(text: &str) -> String {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text)
        && let Some(error) = map.get("error").and_then(Value::as_str)
    {
        return error.to_string();
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        "(empty body)".to_string()
    } else {
        trimmed.to_string()
    }
}

fn rejection(status: StatusCode, text: &str) -> Failure {
    Failure::Failed(format!(
        "workbench rejected the request (HTTP {}): {}",
        status.as_u16(),
        server_message(text)
    ))
}

// ── 输出 ────────────────────────────────────────────────────────────────

/// 逐字写 stdout：不补换行、不改空白——`--json` 必须与服务端字节一致。
fn print_raw(text: &str) {
    print!("{text}");
}

/// `--json` 逐字透传；否则用 `render` 产出人类可读文本。
fn emit(reply: Reply, json: bool, render: impl FnOnce(&Value) -> String) -> Result<(), Failure> {
    if json {
        print_raw(&reply.text);
        return Ok(());
    }
    let value = reply.value()?;
    let text = render(&value);
    if !text.is_empty() {
        println!("{text}");
    }
    Ok(())
}

fn compact(value: &Value) -> String {
    value.to_string()
}

fn text_or(value: &Value, key: &str, missing: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| missing.to_string())
}

fn kv_lines(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|key| {
            value.get(*key).map(|v| {
                let rendered = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => "-".to_string(),
                    other => compact(other),
                };
                format!("{key}: {rendered}")
            })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ── 项目解析（4.1 / design D11）─────────────────────────────────────────

/// 项目注册表里的一行（`GET /api/projects` 的条目）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectEntry {
    id: String,
    name: String,
    path: String,
    default_agent: Option<String>,
}

impl ProjectEntry {
    fn from_value(value: &Value, fallback_path: Option<&str>) -> Option<Self> {
        let id = value["id"].as_str()?.trim().to_string();
        if id.is_empty() {
            return None;
        }
        let path = value["path"]
            .as_str()
            .or(fallback_path)
            .unwrap_or("")
            .to_string();
        let name = value["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| id.clone())
            });
        let default_agent = value["default_agent"]
            .as_str()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_string);
        Some(ProjectEntry {
            id,
            name,
            path,
            default_agent,
        })
    }
}

fn parse_projects(value: &Value) -> Vec<ProjectEntry> {
    value["projects"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| ProjectEntry::from_value(row, None))
                .collect()
        })
        .unwrap_or_default()
}

async fn fetch_projects(client: &mut Client) -> Result<Vec<ProjectEntry>, Failure> {
    let reply = client.send(Method::GET, "/api/projects", None).await?;
    Ok(parse_projects(&reply.value()?))
}

/// 项目解析的纯逻辑产物：复用已注册条目，或注册一个新路径。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProjectPlan {
    Use(ProjectEntry),
    Register(String),
}

/// 三级解析（design D11）：
///
/// 1. 显式 `--project <id>` 命中注册表 → 复用；`<path>` 命中已注册路径 →
///    复用；未注册的路径在 loopback 目标上走注册（`--no-register` 下退出 2）。
/// 2. 缺省：当前目录的**最近已注册祖先**（按路径分量比较）。
/// 3. 否则自动注册当前目录**本身**（不是 git root）；`--no-register` 下退出 2。
///
/// 非 loopback 目标只接受已注册的 id——远端工作台上的本机 cwd 无意义，
/// 路径也不该在主控上 stat（design D11）。
fn plan_project(
    explicit: Option<&str>,
    projects: &[ProjectEntry],
    cwd: &Path,
    loopback: bool,
    no_register: bool,
) -> Result<ProjectPlan, Failure> {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(entry) = projects.iter().find(|p| p.id == raw) {
            return Ok(ProjectPlan::Use(entry.clone()));
        }
        if !loopback {
            return Err(Failure::Usage(format!(
                "the resolved workbench is not loopback; --project must be a registered project id ({raw:?} is not one)"
            )));
        }
        let canonical = canonical_or_raw(raw);
        if let Some(entry) = projects.iter().find(|p| same_path(&p.path, &canonical)) {
            return Ok(ProjectPlan::Use(entry.clone()));
        }
        if no_register {
            return Err(Failure::Usage(format!(
                "no registered project for {raw:?} and --no-register is set"
            )));
        }
        return Ok(ProjectPlan::Register(canonical.display().to_string()));
    }

    if !loopback {
        return Err(Failure::Usage(
            "the resolved workbench is not loopback; pass --project <id>".into(),
        ));
    }
    if let Some(entry) = nearest_registered_ancestor(cwd, projects) {
        return Ok(ProjectPlan::Use(entry.clone()));
    }
    if no_register {
        return Err(Failure::Usage(format!(
            "current directory {} is not inside a registered project and --no-register is set",
            cwd.display()
        )));
    }
    Ok(ProjectPlan::Register(cwd.display().to_string()))
}

/// 当前目录的最近已注册祖先：项目路径是 cwd 的分量前缀，取最长者。
fn nearest_registered_ancestor<'a>(
    cwd: &Path,
    projects: &'a [ProjectEntry],
) -> Option<&'a ProjectEntry> {
    projects
        .iter()
        .filter(|p| !p.path.is_empty() && cwd.starts_with(canonical_or_raw(&p.path)))
        .max_by_key(|p| canonical_or_raw(&p.path).components().count())
}

/// 路径规范化；解析不了就按字面（远端项目的路径在本机可能不存在）。
fn canonical_or_raw(raw: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    std::fs::canonicalize(&path).unwrap_or(path)
}

fn same_path(a: &str, b: &Path) -> bool {
    let a = canonical_or_raw(a);
    let b = canonical_or_raw(&b.to_string_lossy());
    a == b
}

fn current_dir() -> Result<PathBuf, Failure> {
    let raw = std::env::current_dir()
        .map_err(|e| Failure::Failed(format!("resolve current directory: {e}")))?;
    Ok(std::fs::canonicalize(&raw).unwrap_or(raw))
}

/// 执行项目解析计划：复用打一行 stderr；注册走 `POST /api/projects`。
async fn resolve_project(client: &mut Client, args: &CreateArgs) -> Result<ProjectEntry, Failure> {
    let explicit = args
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // 非 loopback + 无 --project：用法错误先于任何网络往返（远端工作台上
    // 本机 cwd 无意义）。
    if explicit.is_none() && !client.target.is_loopback() {
        return Err(Failure::Usage(
            "the resolved workbench is not loopback; pass --project <id>".into(),
        ));
    }
    let projects = fetch_projects(client).await?;
    let cwd = current_dir()?;
    let plan = plan_project(
        explicit,
        &projects,
        &cwd,
        client.target.is_loopback(),
        args.no_register,
    )?;
    match plan {
        ProjectPlan::Use(entry) => {
            eprintln!("project {} ({}) reused", entry.name, entry.path);
            Ok(entry)
        }
        ProjectPlan::Register(path) => register_project(client, &path).await,
    }
}

/// 注册一个目录：201 取条目；409「已注册」重新拉列表按 canonical path 命中；
/// 其余服务端闸（workspace root / 系统目录 / 不存在 / 不是目录）的 400 逐字
/// 透出并退出 1。
async fn register_project(client: &mut Client, path: &str) -> Result<ProjectEntry, Failure> {
    let (status, text) = client
        .send_any(Method::POST, "/api/projects", Some(json!({ "path": path })))
        .await?;
    if status.is_success() {
        let value: Value = serde_json::from_str(&text)
            .map_err(|e| Failure::Failed(format!("server returned malformed JSON: {e}")))?;
        let entry = ProjectEntry::from_value(&value, Some(path)).ok_or_else(|| {
            Failure::Failed("project registration response has no project id".into())
        })?;
        eprintln!("project {} ({}) newly registered", entry.name, entry.path);
        return Ok(entry);
    }
    if status == StatusCode::CONFLICT {
        let projects = fetch_projects(client).await?;
        if let Some(entry) = projects
            .iter()
            .find(|p| same_path(&p.path, Path::new(path)))
        {
            eprintln!("project {} ({}) reused", entry.name, entry.path);
            return Ok(entry.clone());
        }
        return Err(Failure::Failed(format!(
            "the workbench reports {path:?} as registered but it is not in the project list"
        )));
    }
    Err(rejection(status, &text))
}

// ── agent 默认链（4.2 / design D12）────────────────────────────────────

/// `--agent` > 项目行 `default_agent` > `GET /api/about.default_agent_kind`；
/// 对 `GET /api/agents` 校验：未知 id 退出 2 并点名目录里的 id，目录请求
/// 失败只 warn（design D12）。
async fn resolve_agent(
    client: &mut Client,
    explicit: Option<&str>,
    project: &ProjectEntry,
) -> Result<String, Failure> {
    let candidate = match explicit.map(str::trim).filter(|a| !a.is_empty()) {
        Some(agent) => agent.to_string(),
        None => match &project.default_agent {
            Some(agent) => agent.clone(),
            None => about_default_agent(client).await?,
        },
    };
    match fetch_agent_ids(client).await {
        Ok(ids) => {
            if !ids.iter().any(|id| id == &candidate) {
                let catalogue = if ids.is_empty() {
                    "(none)".to_string()
                } else {
                    ids.join(", ")
                };
                return Err(Failure::Usage(format!(
                    "unknown agent {candidate:?}; the workbench catalogue has: {catalogue}"
                )));
            }
        }
        Err(err) => {
            eprintln!(
                "warning: could not read the agent catalogue ({}); creating with {candidate:?} anyway",
                err.message()
            );
        }
    }
    Ok(candidate)
}

async fn about_default_agent(client: &mut Client) -> Result<String, Failure> {
    let reply = client.send(Method::GET, "/api/about", None).await?;
    let value = reply.value()?;
    value["default_agent_kind"]
        .as_str()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            Failure::Usage(
                "no --agent given and the workbench reports no default agent; pass --agent <id>"
                    .into(),
            )
        })
}

async fn fetch_agent_ids(client: &mut Client) -> Result<Vec<String>, Failure> {
    let reply = client.send(Method::GET, "/api/agents", None).await?;
    let value = reply.value()?;
    Ok(value["agents"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["id"].as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default())
}

// ── 权限模式（4.3 / design D13）───────────────────────────────────────

/// 校验并归一权限模式词：缺省 `auto`；词表外退出 2 并点名四档。
fn resolve_mode(raw: Option<&str>) -> Result<String, Failure> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_MODE.to_string());
    };
    let normalized = raw.trim().to_ascii_lowercase();
    if MODE_WORDS.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(Failure::Usage(format!(
            "unknown permission mode {raw:?}; expected one of {}",
            MODE_WORDS.join(", ")
        )))
    }
}

// ── 会话创建（4.3 / design D14）───────────────────────────────────────

fn read_stdin_text() -> Result<String, Failure> {
    let mut raw = String::new();
    std::io::stdin()
        .lock()
        .read_to_string(&mut raw)
        .map_err(|e| Failure::Failed(format!("read prompt from stdin: {e}")))?;
    Ok(raw)
}

/// 取 prompt：`-` 从 stdin 读；空白归 None（`sessions create` 的零轮占位）。
/// `shell new` 强制非空。
fn collect_prompt(raw: Option<String>, required: bool) -> Result<Option<String>, Failure> {
    let Some(raw) = raw else {
        if required {
            return Err(Failure::Usage(
                "shell new needs a <prompt> positional (or `-` to read stdin)".into(),
            ));
        }
        return Ok(None);
    };
    let text = if raw == "-" { read_stdin_text()? } else { raw };
    let trimmed = text.trim_end_matches(['\n', '\r']).to_string();
    if trimmed.trim().is_empty() {
        if required {
            return Err(Failure::Usage("prompt must not be empty".into()));
        }
        return Ok(None);
    }
    Ok(Some(trimmed))
}

/// `shell new` / `sessions create` 的实现。`required_prompt` 区分两者：
/// `new` 必填 prompt，`sessions create` 可省（零轮占位）。
async fn create_session(
    client: &mut Client,
    args: CreateArgs,
    required_prompt: bool,
) -> Result<(), Failure> {
    // 本地校验先于任何网络往返：非法 mode / 缺 prompt 不该先拨服务端。
    let mode = resolve_mode(args.mode.as_deref())?;
    let prompt = collect_prompt(args.prompt.clone(), required_prompt)?;
    if args.wait && prompt.is_none() {
        return Err(Failure::Usage(
            "sessions create --wait needs a prompt: a zero-turn placeholder has no first turn to wait for"
                .into(),
        ));
    }

    let project = resolve_project(client, &args).await?;
    let agent = resolve_agent(client, args.agent.as_deref(), &project).await?;

    let mut body = Map::new();
    body.insert("project_id".into(), json!(project.id));
    body.insert("agent".into(), json!(agent));
    // design D13：缺省 `auto` 显式上 wire（产品缺省是 `ask`）。
    body.insert("mode".into(), json!(mode));
    if let Some(prompt) = &prompt {
        body.insert("prompt".into(), json!(prompt));
    }
    if let Some(model) = args
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        body.insert("model".into(), json!(model));
    }
    if let Some(task) = args
        .task
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        body.insert("task_id".into(), json!(task));
    }

    let reply = client
        .send(Method::POST, "/api/sessions", Some(Value::Object(body)))
        .await?;
    let value = reply.value()?;
    let key = value["key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .map(str::to_string)
        .ok_or_else(|| Failure::Failed("session create response has no session key".into()))?;

    if !args.wait {
        if client.json {
            print_raw(&reply.text);
        } else {
            println!("{}", bare_reference(&key));
        }
        return Ok(());
    }

    if client.json {
        // NDJSON：先 create 响应，再每条新增 entry 一行。
        print_raw(&reply.text);
        if !reply.text.ends_with('\n') {
            println!();
        }
    } else {
        // 会话引用是诊断（stdout 留给增量 entries）。
        eprintln!("session {}", bare_reference(&key));
    }
    let json = client.json;
    wait_for_turn(client, &key, None, None, args.timeout, json).await
}

/// bare reference：encoded key（`channel\0reference` percent-encoded）里的
/// reference 段。
fn bare_reference(encoded: &str) -> String {
    let decoded = urlencoding::decode(encoded)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| encoded.to_string());
    match decoded.split_once('\0') {
        Some((_, reference)) if !reference.is_empty() => reference.to_string(),
        _ => decoded,
    }
}

// ── 回合等待（5.1 / design D4 D6）──────────────────────────────────────

fn detail_path(encoded: &str, after: Option<u64>) -> String {
    let mut path = format!(
        "/api/sessions/{}?focus=0",
        encode_segment_keep_encoding(encoded)
    );
    if let Some(after) = after {
        path.push_str(&format!("&entries_after={after}"));
    }
    path
}

/// transcript 里最大的 position；空 transcript 返回 `None`（而不是 0）。
///
/// 服务端的 `entries_after=N` 是开区间（`from = N + 1`，position 从 0 起），
/// 空基线若发 `entries_after=0` 会把 position 0 那条自己的 prompt 吞掉。
fn max_position(detail: &Value) -> Option<u64> {
    detail["entries"]
        .as_array()?
        .iter()
        .filter_map(|entry| entry["position"].as_u64())
        .max()
}

fn render_entry(entry: &Value) -> String {
    let title = entry["title"]
        .as_str()
        .map(|t| format!(" {t}"))
        .unwrap_or_default();
    format!(
        "[{}] {}/{}{}: {}",
        entry["position"],
        text_or(entry, "kind", "-"),
        text_or(entry, "element_type", "-"),
        title,
        text_or(entry, "content", "")
    )
}

/// 打一条新增 entry：人类可读一行；`--json` 时 entry 的 JSON 一行。
fn print_entry(entry: &Value, json: bool) {
    if json {
        println!("{entry}");
    } else {
        println!("{}", render_entry(entry));
    }
}

/// 一次审批读模型；会话消失（404）返回 `None`。
async fn fetch_approvals(
    client: &mut Client,
    encoded: &str,
) -> Result<Option<Vec<Value>>, Failure> {
    let path = format!(
        "/api/sessions/{}/approvals",
        encode_segment_keep_encoding(encoded)
    );
    let (status, text) = client.send_any(Method::GET, &path, None).await?;
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(rejection(status, &text));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| Failure::Failed(format!("server returned malformed JSON: {e}")))?;
    Ok(Some(
        value["approvals"].as_array().cloned().unwrap_or_default(),
    ))
}

fn render_approval_requests(approvals: &[Value]) -> String {
    approvals
        .iter()
        .map(|approval| {
            format!(
                "{} · {} · {}",
                text_or(approval, "request_id", "-"),
                text_or(approval, "tool_name", "-"),
                compact(&approval["args"])
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 等回合落定（design D6 / spec「Sending a message is fire-and-forget unless
/// waiting」）：轮详情（`entries_after` 增量）与审批，把游标之后新增的
/// entries 打出来，按 status_slug 收口。
///
/// - `turn_engaged` 为真 → 继续等；
/// - 泊车审批出现 → 退出 3（stderr 打 request_id · tool_name · args，不替
///   操作者答题）；
/// - `done`→0 / `failed`→1（含 `spawn_failure_reason`）/ `dormant`→1；
/// - 超时 → 6。
async fn wait_for_turn(
    client: &mut Client,
    encoded: &str,
    cursor_start: Option<u64>,
    baseline_slug: Option<&str>,
    timeout_secs: u64,
    json: bool,
) -> Result<(), Failure> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut cursor = cursor_start;
    loop {
        let (status, text) = client
            .send_any(Method::GET, &detail_path(encoded, cursor), None)
            .await?;
        if status == StatusCode::NOT_FOUND {
            return Err(Failure::Failed(
                "the session disappeared while waiting for the turn".into(),
            ));
        }
        if !status.is_success() {
            return Err(rejection(status, &text));
        }
        let detail: Value = serde_json::from_str(&text)
            .map_err(|e| Failure::Failed(format!("server returned malformed JSON: {e}")))?;

        let mut progressed = false;
        for entry in detail["entries"].as_array().cloned().unwrap_or_default() {
            // 首次轮询（`None`）不设游标：新建会话的 position 0 也是「新增」。
            if let Some(position) = entry["position"].as_u64() {
                if cursor.is_some_and(|cursor| position <= cursor) {
                    continue;
                }
                cursor = Some(cursor.map_or(position, |cursor| cursor.max(position)));
            }
            progressed = true;
            print_entry(&entry, json);
        }

        // 泊车审批先于终态裁决（spec：无泊车审批时才按 status_slug 收口）。
        let approvals = fetch_approvals(client, encoded).await?;
        if let Some(approvals) = &approvals
            && !approvals.is_empty()
        {
            return Err(Failure::Pending(format!(
                "turn parked on an approval request; answer it with `sebas shell approvals answer <request-id> <decision>`:\n{}",
                render_approval_requests(approvals)
            )));
        }

        let engaged = detail["turn_engaged"].as_bool().unwrap_or(false);
        // 本条提交还在 pending 队列里：上一回合的 done 不是它的终态。
        let queued = detail["pending"]
            .as_array()
            .is_some_and(|pending| !pending.is_empty());
        let slug = detail["status_slug"].as_str().unwrap_or("").to_string();
        if !engaged && !queued && matches!(slug.as_str(), "done" | "failed" | "dormant") {
            let changed = baseline_slug != Some(slug.as_str());
            // 未观察到任何进展 = 回合还没开始，不能把上一回合的终态当成本回合。
            if progressed || changed {
                return terminal_outcome(&slug, &detail)
                    .expect("the match arm above guarantees a terminal slug");
            }
        }

        if Instant::now() >= deadline {
            return Err(Failure::Timeout(format!(
                "the turn did not settle within {timeout_secs}s"
            )));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

// ── watch（5.2 / design D4）───────────────────────────────────────────

/// 会话终态的收口（spec「Watching a session streams NDJSON frames」）：
/// `done`→0，`failed` / `dormant`→1；其余 phase 返回 `None`（继续观察）。
fn terminal_outcome(slug: &str, detail: &Value) -> Option<Result<(), Failure>> {
    match slug {
        "done" => Some(Ok(())),
        "failed" => Some(Err(Failure::Failed(failed_phase_message(detail)))),
        "dormant" => Some(Err(Failure::Failed(DORMANT_MESSAGE.into()))),
        _ => None,
    }
}

/// 失败终态的一条诊断（`--wait` 与 `watch` 同一文案）。
fn failed_phase_message(detail: &Value) -> String {
    let label = text_or(detail, "status_label", "-");
    match detail["spawn_failure_reason"]
        .as_str()
        .filter(|r| !r.is_empty())
    {
        Some(reason) => format!("the turn failed (status {label}): {reason}"),
        None => format!("the turn failed (status {label})"),
    }
}

/// 执行体消失的终态文案（`--wait` 与 `watch` 同一文案）。
const DORMANT_MESSAGE: &str =
    "the session is dormant: the execution body is gone and the turn cannot complete";

fn approval_ids(approvals: &[Value]) -> BTreeSet<String> {
    approvals
        .iter()
        .filter_map(|approval| approval["request_id"].as_str())
        .map(str::to_string)
        .collect()
}

fn entry_frame(entry: &Value) -> Value {
    json!({
        "type": "entry",
        "position": entry["position"],
        "kind": entry["kind"],
        "element_type": entry["element_type"],
        "content": entry["content"],
        "created_at_unix": entry["created_at_unix"],
    })
}

fn phase_frame(slug: &str, detail: &Value) -> Value {
    json!({
        "type": "phase",
        "slug": slug,
        "label": detail["status_label"],
    })
}

fn approval_frame(event: &str, approval: &Value) -> Value {
    json!({
        "type": "approval",
        "event": event,
        "request_id": approval["request_id"],
        "tool_name": approval["tool_name"],
        "args": approval["args"],
    })
}

/// `watch <session>`：轮同一组端点，stdout 每行一个 JSON 对象（客户端合成，
/// 不接 `/ws`）。首轮只建立基线（不重放历史 transcript）；之后每条新增
/// entry、每次 phase 变化、每条出现/消失的审批各一帧。
///
/// `--until <phase>` 阻塞到该 phase；会话进入终态即停：`done` 退出 0，
/// `failed` / `dormant` 退出 1；404 消失也退出 0。超时退出 6。
async fn watch(
    client: &mut Client,
    target: SessionTarget,
    until: Option<String>,
    timeout_secs: u64,
) -> Result<(), Failure> {
    let encoded = resolve_target_session(client, &target).await?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);

    // 基线：当前 transcript 末尾、当前 phase、当前泊车审批（都不发帧）。
    let (status, text) = client
        .send_any(Method::GET, &detail_path(&encoded, None), None)
        .await?;
    if status == StatusCode::NOT_FOUND {
        return Ok(());
    }
    if !status.is_success() {
        return Err(rejection(status, &text));
    }
    let detail: Value = serde_json::from_str(&text)
        .map_err(|e| Failure::Failed(format!("server returned malformed JSON: {e}")))?;
    let mut cursor = max_position(&detail);
    let mut last_slug = detail["status_slug"].as_str().unwrap_or("").to_string();
    let mut known = match fetch_approvals(client, &encoded).await? {
        Some(approvals) => approval_ids(&approvals),
        None => return Ok(()),
    };
    if let Some(outcome) = terminal_outcome(&last_slug, &detail) {
        return outcome;
    }
    if until.as_deref() == Some(last_slug.as_str()) {
        return Ok(());
    }

    loop {
        let (status, text) = client
            .send_any(Method::GET, &detail_path(&encoded, cursor), None)
            .await?;
        if status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        if !status.is_success() {
            return Err(rejection(status, &text));
        }
        let detail: Value = serde_json::from_str(&text)
            .map_err(|e| Failure::Failed(format!("server returned malformed JSON: {e}")))?;

        for entry in detail["entries"].as_array().cloned().unwrap_or_default() {
            if let Some(position) = entry["position"].as_u64() {
                if cursor.is_some_and(|cursor| position <= cursor) {
                    continue;
                }
                cursor = Some(cursor.map_or(position, |cursor| cursor.max(position)));
            }
            println!("{}", entry_frame(&entry));
        }

        let slug = detail["status_slug"].as_str().unwrap_or("").to_string();
        if slug != last_slug {
            println!("{}", phase_frame(&slug, &detail));
            last_slug = slug.clone();
        }

        let approvals = fetch_approvals(client, &encoded).await?;
        let Some(approvals) = approvals else {
            return Ok(());
        };
        let current = approval_ids(&approvals);
        for approval in &approvals {
            let id = approval["request_id"].as_str().unwrap_or("");
            if !known.contains(id) {
                println!("{}", approval_frame("appeared", approval));
            }
        }
        for id in &known {
            if !current.contains(id) {
                println!(
                    "{}",
                    json!({
                        "type": "approval",
                        "event": "disappeared",
                        "request_id": id,
                        "tool_name": Value::Null,
                        "args": Value::Null,
                    })
                );
            }
        }
        known = current;

        if let Some(outcome) = terminal_outcome(&slug, &detail) {
            return outcome;
        }
        if until.as_deref() == Some(slug.as_str()) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(Failure::Timeout(format!(
                "watch did not settle within {timeout_secs}s"
            )));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

// ── 会话寻址（design D7 的公共入口）───────────────────────────────────

async fn resolve_target_session(
    client: &mut Client,
    target: &SessionTarget,
) -> Result<String, Failure> {
    match (&target.session, target.focused) {
        (Some(wanted), _) => {
            let list = fetch_session_list(client).await?;
            resolve_session(&list, wanted)
        }
        (None, true) => {
            let list = fetch_session_list(client).await?;
            focused_session_key(&list)
        }
        (None, false) => Err(Failure::Usage(
            "this verb needs a <session> positional or --focused".into(),
        )),
    }
}

// ── 分派 ────────────────────────────────────────────────────────────────

async fn dispatch(client: &mut Client, cmd: ShellCmd) -> Result<(), Failure> {
    let json = client.json;
    match cmd {
        ShellCmd::Status => status(client, json).await,
        ShellCmd::About => about(client, json).await,
        ShellCmd::Env => env_vars(client, json).await,
        ShellCmd::Whoami => whoami(client, json).await,
        ShellCmd::New { args } => create_session(client, args, true).await,
        ShellCmd::Message {
            target,
            text,
            wait,
            timeout,
        } => message(client, target, text, wait, timeout).await,
        ShellCmd::Watch {
            target,
            until,
            timeout,
        } => watch(client, target, until, timeout).await,
        ShellCmd::Approvals { cmd } => approvals(client, cmd, json).await,
        ShellCmd::Projects { cmd } => projects(client, cmd, json).await,
        ShellCmd::Fs { cmd } => fs(client, cmd, json).await,
        ShellCmd::Sessions { cmd } => sessions(client, cmd, json).await,
        ShellCmd::Archive { cmd } => archive(client, cmd, json).await,
        ShellCmd::Usage => usage(client, json).await,
        ShellCmd::Providers { cmd } => providers(client, cmd, json).await,
        ShellCmd::Agents { cmd } => agents(client, cmd, json).await,
        ShellCmd::Skills { cmd } => skills(client, cmd, json).await,
        ShellCmd::Tasks { addr, cmd } => tasks(client, addr, cmd, json).await,
    }
}

// ── 进程面只读（3.1）───────────────────────────────────────────────────

async fn status(client: &mut Client, json: bool) -> Result<(), Failure> {
    let health = client.send(Method::GET, "/health", None).await?;
    let summary = client.send(Method::GET, "/api/summary", None).await?;
    if json {
        // 数据面是 `/api/summary`（health 只是可达性闸）：逐字透传 summary
        // 的服务端字节，不合成新文档。
        print_raw(&summary.text);
        return Ok(());
    }
    let value = summary.value()?;
    println!("address: {}", client.target.display());
    println!("health: {}", health.text.trim());
    println!(
        "sessions: total={} active={} dormant={} spawning={}",
        value["total_sessions"],
        value["active_count"],
        value["dormant_count"],
        value["spawning_count"]
    );
    match value["active_session_key"].as_str() {
        Some(key) => println!("focused: {key}"),
        None => println!("focused: none"),
    }
    println!("uptime: {}", text_or(&value, "uptime", "-"));
    Ok(())
}

async fn about(client: &mut Client, json: bool) -> Result<(), Failure> {
    let reply = client.send(Method::GET, "/api/about", None).await?;
    emit(reply, json, |value| {
        kv_lines(
            value,
            &[
                "version",
                "build_time",
                "git_branch",
                "git_hash",
                "uptime",
                "router_listen",
                "provider_count",
                "default_agent_kind",
                "rustc_required",
            ],
        )
    })
}

async fn env_vars(client: &mut Client, json: bool) -> Result<(), Failure> {
    let reply = client.send(Method::GET, "/api/env", None).await?;
    emit(reply, json, |value| {
        value["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        let name = text_or(item, "name", "-");
                        let kind = text_or(item, "kind", "");
                        let set = item["set"].as_bool().unwrap_or(false);
                        let rendered = if kind == "set_unset" {
                            if set { "<set>" } else { "<unset>" }.to_string()
                        } else {
                            match item["value"].as_str() {
                                Some(v) => v.to_string(),
                                None => "<unset>".to_string(),
                            }
                        };
                        format!("{name}={rendered}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    })
}

async fn whoami(client: &mut Client, json: bool) -> Result<(), Failure> {
    let reply = client.send(Method::GET, "/api/auth/me", None).await?;
    emit(reply, json, |value| {
        format!(
            "mode={} authenticated={} username={} role={}",
            text_or(value, "mode", "-"),
            value["authenticated"].as_bool().unwrap_or(false),
            text_or(value, "username", "-"),
            text_or(value, "role", "-")
        )
    })
}

// ── 项目与目录（3.2）───────────────────────────────────────────────────

async fn projects(client: &mut Client, cmd: ProjectsCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        ProjectsCmd::List => {
            let reply = client.send(Method::GET, "/api/projects", None).await?;
            emit(reply, json, |value| {
                value["projects"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .map(|row| {
                                format!(
                                    "{}\t{}\t{}\t{}",
                                    text_or(row, "id", "-"),
                                    text_or(row, "name", "-"),
                                    text_or(row, "path", "-"),
                                    text_or(row, "node_id", "local")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            })
        }
        ProjectsCmd::Add { path } => {
            let reply = client
                .send(Method::POST, "/api/projects", Some(json!({ "path": path })))
                .await?;
            emit(reply, json, |value| {
                format!(
                    "project {} {} {}",
                    text_or(value, "id", "-"),
                    text_or(value, "name", "-"),
                    text_or(value, "path", "-")
                )
            })
        }
        ProjectsCmd::Remove { id } => {
            let path = format!("/api/projects/{}/remove", encode_segment(&id));
            let reply = client.send(Method::POST, &path, None).await?;
            emit(reply, json, |value| {
                format!("removed: {}", text_or(value, "status", "-"))
            })
        }
        ProjectsCmd::Rename { id, name } => {
            let path = format!("/api/projects/{}/rename", encode_segment(&id));
            let reply = client
                .send(Method::POST, &path, Some(json!({ "name": name })))
                .await?;
            emit(reply, json, |value| {
                format!(
                    "renamed: {} -> {}",
                    text_or(value, "id", "-"),
                    text_or(value, "name", "-")
                )
            })
        }
        ProjectsCmd::Reorder { ids } => {
            let reply = client
                .send(
                    Method::POST,
                    "/api/projects/reorder",
                    Some(json!({ "ids": ids })),
                )
                .await?;
            emit(reply, json, |value| {
                let count = value["projects"].as_array().map(Vec::len).unwrap_or(0);
                format!("reordered: {count} projects")
            })
        }
        ProjectsCmd::Branch { id } => {
            let path = format!("/api/projects/{}/branch", encode_segment(&id));
            let reply = client.send(Method::GET, &path, None).await?;
            emit(reply, json, |value| {
                format!(
                    "project={} branch={} accessible={}",
                    text_or(value, "project_id", "-"),
                    text_or(value, "branch", "-"),
                    value["accessible"].as_bool().unwrap_or(false)
                )
            })
        }
    }
}

async fn fs(client: &mut Client, cmd: FsCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        FsCmd::Browse { path, root } => {
            let mut query = Vec::new();
            if let Some(path) = path {
                query.push(format!("path={}", encode_segment(&path)));
            }
            if let Some(root) = root {
                query.push(format!("root={}", encode_segment(&root)));
            }
            let path = if query.is_empty() {
                "/api/fs/browse-dirs".to_string()
            } else {
                format!("/api/fs/browse-dirs?{}", query.join("&"))
            };
            let reply = client.send(Method::GET, &path, None).await?;
            emit(reply, json, |value| {
                let mut lines = vec![format!("path={}", text_or(value, "path", "-"))];
                if let Some(entries) = value["entries"].as_array() {
                    for entry in entries {
                        let marker = if entry["is_dir"].as_bool().unwrap_or(false) {
                            "d"
                        } else {
                            "f"
                        };
                        lines.push(format!("{marker}\t{}", text_or(entry, "name", "-")));
                    }
                }
                lines.join("\n")
            })
        }
        FsCmd::Mkdir { path, name } => {
            let reply = client
                .send(
                    Method::POST,
                    "/api/fs/mkdir",
                    Some(json!({ "path": path, "name": name })),
                )
                .await?;
            emit(reply, json, |value| {
                format!(
                    "created: {}/{}",
                    text_or(value, "path", "-"),
                    text_or(value, "name", "-")
                )
            })
        }
    }
}

// ── 会话只读（3.3）─────────────────────────────────────────────────────

async fn sessions(client: &mut Client, cmd: SessionsCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        SessionsCmd::List => {
            let reply = client.send(Method::GET, "/api/sessions", None).await?;
            emit(reply, json, |value| {
                value["recent_sessions"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .map(|row| {
                                let label = row["label"]
                                    .as_str()
                                    .or_else(|| row["prompt_preview"].as_str())
                                    .unwrap_or("-");
                                format!(
                                    "{}\t{}\tactive={}\tsession_id={}\t{}",
                                    text_or(row, "encoded_key", "-"),
                                    text_or(row, "status_slug", "-"),
                                    row["is_active"].as_bool().unwrap_or(false),
                                    text_or(row, "session_id", "-"),
                                    label
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            })
        }
        SessionsCmd::Create { args } => create_session(client, args, false).await,
        SessionsCmd::Show {
            session,
            focused,
            after,
        } => {
            // 用法错误先于任何网络往返（不拿一次列表请求当参数校验）。
            if session.is_none() && !focused {
                return Err(Failure::Usage(
                    "sessions show needs a <session> positional or --focused".into(),
                ));
            }
            let list = fetch_session_list(client).await?;
            let encoded = match session {
                Some(wanted) => resolve_session(&list, &wanted)?,
                // 上面的闸保证走到这里时 `--focused` 为真。
                None => focused_session_key(&list)?,
            };
            let reply = client
                .send(Method::GET, &detail_path(&encoded, after), None)
                .await?;
            emit(reply, json, render_session_detail)
        }
        SessionsCmd::Cancel { target } => {
            session_action(client, &target, "/cancel", None, json, |value| {
                format!("cancelled: {}", text_or(value, "status", "-"))
            })
            .await
        }
        SessionsCmd::Close { target } => {
            session_action(client, &target, "/close", None, json, |value| {
                let focused = value["active_session_key"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| "none".to_string());
                format!(
                    "closed: {} discarded_pending={} focused={}",
                    text_or(value, "status", "-"),
                    value["discarded_pending"],
                    focused
                )
            })
            .await
        }
        SessionsCmd::Archive { target } => {
            session_action(client, &target, "/archive", None, json, |value| {
                let entry = &value["entry"];
                format!(
                    "archived: {} label={}",
                    text_or(entry, "session_key", "-"),
                    text_or(entry, "label", "-")
                )
            })
            .await
        }
        SessionsCmd::Restore { target } => {
            session_action(client, &target, "/restore", None, json, |value| {
                let entry = &value["entry"];
                format!(
                    "restored: {} label={}",
                    text_or(entry, "session_key", "-"),
                    text_or(entry, "label", "-")
                )
            })
            .await
        }
        SessionsCmd::Activate { target } => {
            session_action(client, &target, "/activate", None, json, |value| {
                format!("activated: {}", text_or(value, "status", "-"))
            })
            .await
        }
        SessionsCmd::Focus { target } => {
            session_action(client, &target, "/switch", None, json, |value| {
                format!("focused: {}", text_or(value, "active_session_key", "-"))
            })
            .await
        }
        SessionsCmd::Label { target, label } => {
            let label = label
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty());
            let body = json!({ "label": label });
            session_action(
                client,
                &target,
                "/label",
                Some(body),
                json,
                |_| match &label {
                    Some(label) => format!("label set: {label}"),
                    None => "label cleared".to_string(),
                },
            )
            .await
        }
        SessionsCmd::Mode { target, mode } => {
            let Some(mode) = mode else {
                return Err(Failure::Usage(
                    "sessions mode needs a <session> and a <mode> (ask|edit|allow|auto)".into(),
                ));
            };
            // 本地先校验词表（与服务端同一四档），但不报 effective——
            // 执行体（尤其通用 ACP agent）可能拒绝 SetMode（bd sebas-san）。
            let mode = resolve_mode(Some(&mode))?;
            let body = json!({ "mode": mode });
            session_action(client, &target, "/mode", Some(body), json, |_| {
                format!("mode request accepted: {mode} (the execution body may ignore it)")
            })
            .await
        }
        SessionsCmd::Model { target, model } => {
            let Some(model) = model else {
                return Err(Failure::Usage(
                    "sessions model needs a <session> and a <model-id>".into(),
                ));
            };
            let model = model.trim().to_string();
            if model.is_empty() {
                return Err(Failure::Usage("model id must not be empty".into()));
            }
            let body = json!({ "model_id": model });
            session_action(client, &target, "/model", Some(body), json, |_| {
                format!("model request accepted: {model} (the execution body may ignore it)")
            })
            .await
        }
        SessionsCmd::Pending { cmd } => pending(client, cmd, json).await,
    }
}

async fn pending(client: &mut Client, cmd: PendingCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        PendingCmd::Remove { target, id } => {
            let Some(id) = id else {
                return Err(Failure::Usage(
                    "sessions pending remove needs a <session> and a pending id".into(),
                ));
            };
            let suffix = format!("/pending/{id}/remove");
            session_action(client, &target, &suffix, None, json, |value| {
                format!(
                    "pending removed: id={id} remaining={}",
                    pending_count(value)
                )
            })
            .await
        }
        PendingCmd::Move {
            target,
            id,
            to_index,
        } => {
            let (Some(id), Some(to_index)) = (id, to_index) else {
                return Err(Failure::Usage(
                    "sessions pending move needs a <session>, a pending id and a to_index".into(),
                ));
            };
            let body = json!({ "to_index": to_index });
            let suffix = format!("/pending/{id}/move");
            session_action(client, &target, &suffix, Some(body), json, |value| {
                format!(
                    "pending moved: id={id} to_index={to_index} remaining={}",
                    pending_count(value)
                )
            })
            .await
        }
    }
}

fn pending_count(value: &Value) -> usize {
    value["pending"].as_array().map(Vec::len).unwrap_or(0)
}

/// 会话写动词的公共路径：解析寻址 → POST → 渲染（`--json` 逐字透传）。
async fn session_action<F>(
    client: &mut Client,
    target: &SessionTarget,
    suffix: &str,
    body: Option<Value>,
    json: bool,
    render: F,
) -> Result<(), Failure>
where
    F: FnOnce(&Value) -> String,
{
    let encoded = resolve_target_session(client, target).await?;
    let path = format!(
        "/api/sessions/{}{suffix}",
        encode_segment_keep_encoding(&encoded)
    );
    let reply = client.send(Method::POST, &path, body).await?;
    emit(reply, json, render)
}

// ── 消息与审批（5.1 / 6.2）─────────────────────────────────────────────

/// `message <session> <text>`：fire-and-forget——受理即退，不报回合结果。
/// `--wait` 时按 5.1 的规则等首回合。
async fn message(
    client: &mut Client,
    target: SessionTarget,
    text: Option<String>,
    wait: bool,
    timeout_secs: u64,
) -> Result<(), Failure> {
    let Some(text) = text else {
        return Err(Failure::Usage(
            "message needs a <session> and a <text>".into(),
        ));
    };
    if text.trim().is_empty() {
        return Err(Failure::Usage("message text must not be empty".into()));
    }
    let encoded = resolve_target_session(client, &target).await?;
    let path = format!(
        "/api/sessions/{}/message",
        encode_segment_keep_encoding(&encoded)
    );
    if !wait {
        client
            .send(Method::POST, &path, Some(json!({ "message": text })))
            .await?;
        return Ok(());
    }
    // 基线必须在发消息之前取：否则上一回合的 done 会被误当成本回合的终态。
    let detail = client
        .send(Method::GET, &detail_path(&encoded, None), None)
        .await?
        .value()?;
    let cursor = max_position(&detail);
    let baseline_slug = detail["status_slug"].as_str().map(str::to_string);
    client
        .send(Method::POST, &path, Some(json!({ "message": text })))
        .await?;
    let json = client.json;
    wait_for_turn(
        client,
        &encoded,
        cursor,
        baseline_slug.as_deref(),
        timeout_secs,
        json,
    )
    .await
}

/// `approvals list` / `approvals answer`。
async fn approvals(client: &mut Client, cmd: ApprovalsCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        ApprovalsCmd::List { target } => {
            let encoded = resolve_target_session(client, &target).await?;
            let path = format!(
                "/api/sessions/{}/approvals",
                encode_segment_keep_encoding(&encoded)
            );
            let reply = client.send(Method::GET, &path, None).await?;
            emit(reply, json, |value| {
                let approvals = value["approvals"].as_array().cloned().unwrap_or_default();
                render_approval_requests(&approvals)
            })
        }
        ApprovalsCmd::Answer {
            request_id,
            decision,
        } => {
            let decision = decision.wire();
            let path = format!("/api/permissions/{}/answer", encode_segment(&request_id));
            // wire 形状是内部标签信封（`sebas-domain::PermissionDecision` 的
            // Serialize）：`{"decision":{"decision":"allow_once"}}`——外层键属于
            // `AnswerPermissionRequest`，内层是决定本身。
            let reply = client
                .send(
                    Method::POST,
                    &path,
                    Some(json!({ "decision": { "decision": decision } })),
                )
                .await?;
            emit(reply, json, |_| {
                format!(
                    "delivered: {decision} for request {request_id} (delivery is not proof the tool ran)"
                )
            })
        }
    }
}

async fn fetch_session_list(client: &mut Client) -> Result<Value, Failure> {
    let reply = client.send(Method::GET, "/api/sessions", None).await?;
    reply.value()
}

/// 会话寻址：encoded key / bare reference / ACP session_id（全名或唯一前缀）。
/// 歧义退出 2 并列候选；未知退出 1。
fn resolve_session(list: &Value, wanted: &str) -> Result<String, Failure> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Err(Failure::Usage("empty session selector".into()));
    }
    let rows = list["recent_sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let exact: Vec<&Value> = rows
        .iter()
        .filter(|row| {
            row["encoded_key"].as_str() == Some(wanted)
                || row["reference"].as_str() == Some(wanted)
                || row["session_id"].as_str() == Some(wanted)
        })
        .collect();
    match exact.len() {
        1 => Ok(text_or(exact[0], "encoded_key", "")),
        0 => {
            let prefixed: Vec<&Value> = rows
                .iter()
                .filter(|row| {
                    row["session_id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with(wanted))
                })
                .collect();
            match prefixed.len() {
                1 => Ok(text_or(prefixed[0], "encoded_key", "")),
                0 => Err(Failure::Failed(format!("unknown session {wanted:?}"))),
                _ => Err(Failure::Usage(format!(
                    "ambiguous session {wanted:?}; candidates:\n{}",
                    candidate_lines(&prefixed)
                ))),
            }
        }
        _ => Err(Failure::Usage(format!(
            "ambiguous session {wanted:?}; candidates:\n{}",
            candidate_lines(&exact)
        ))),
    }
}

/// `--focused`：取工作台当前聚焦会话键；没有聚焦会话退出 1。
fn focused_session_key(list: &Value) -> Result<String, Failure> {
    list["active_session_key"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| Failure::Failed("no session is focused on the workbench".into()))
}

fn candidate_lines(rows: &[&Value]) -> String {
    rows.iter()
        .map(|row| {
            format!(
                "  {}  reference={}  session_id={}",
                text_or(row, "encoded_key", "-"),
                text_or(row, "reference", "-"),
                text_or(row, "session_id", "-")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_session_detail(value: &Value) -> String {
    let mut lines = vec![
        format!("encoded_key={}", text_or(value, "encoded_key", "-")),
        format!(
            "channel={} reference={} session_id={} status={}",
            text_or(value, "channel", "-"),
            text_or(value, "reference", "-"),
            text_or(value, "session_id", "-"),
            text_or(value, "status_slug", "-")
        ),
        format!(
            "agent={} model={} mode={}",
            text_or(value, "agent_kind", "-"),
            text_or(value, "current_model", "-"),
            text_or(value, "desired_mode", "-")
        ),
    ];
    let entries = value["entries"].as_array().cloned().unwrap_or_default();
    lines.push(format!("entries={}", entries.len()));
    for entry in &entries {
        let title = entry["title"]
            .as_str()
            .map(|t| format!(" {t}"))
            .unwrap_or_default();
        lines.push(format!(
            "[{}] {}/{}{}: {}",
            entry["position"],
            text_or(entry, "kind", "-"),
            text_or(entry, "element_type", "-"),
            title,
            text_or(entry, "content", "")
        ));
    }
    lines.join("\n")
}

// ── 归档只读（3.4）─────────────────────────────────────────────────────

async fn archive(client: &mut Client, cmd: ArchiveCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        ArchiveCmd::List => {
            let reply = client.send(Method::GET, "/api/archive", None).await?;
            emit(reply, json, |value| {
                value["archived_sessions"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .map(|row| {
                                format!(
                                    "{}\t{}\tarchived_at={}\t{}",
                                    text_or(row, "session_key", "-"),
                                    text_or(row, "label", "-"),
                                    row["archived_at"],
                                    text_or(row, "project_path", "-")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            })
        }
        ArchiveCmd::Show { key } => {
            let path = format!("/api/archive/{}", encode_segment_keep_encoding(&key));
            let reply = client.send(Method::GET, &path, None).await?;
            emit(reply, json, |value| {
                let entry = &value["entry"];
                let mut lines = vec![
                    format!("session_key={}", text_or(entry, "session_key", "-")),
                    format!("label={}", text_or(entry, "label", "-")),
                    format!("project={}", text_or(entry, "project_path", "-")),
                    format!("archived_at={}", entry["archived_at"]),
                ];
                if let Some(entries) = value["entries"].as_array() {
                    lines.push(format!("entries={}", entries.len()));
                    for item in entries {
                        lines.push(format!(
                            "[{}] {}/{}: {}",
                            item["position"],
                            text_or(item, "kind", "-"),
                            text_or(item, "element_type", "-"),
                            text_or(item, "content", "")
                        ));
                    }
                }
                lines.join("\n")
            })
        }
    }
}

// ── 运维只读（3.4）─────────────────────────────────────────────────────

async fn usage(client: &mut Client, json: bool) -> Result<(), Failure> {
    let reply = client
        .send(Method::GET, "/api/usage/timeseries", None)
        .await?;
    if json {
        print_raw(&reply.text);
        return Ok(());
    }
    let value = reply.value()?;
    let totals = &value["totals"];
    println!(
        "usage granularity={} days={} source=all",
        text_or(&value, "granularity", "-"),
        value["days"]
    );
    println!(
        "totals requests={} input={} output={} cache_read={} cache_creation={}",
        totals["requests"],
        totals["input_tokens"],
        totals["output_tokens"],
        totals["cache_read_tokens"],
        totals["cache_creation_tokens"]
    );
    if let Some(cause) = value["router_cause"].as_str() {
        eprintln!("warning: router source unavailable: {cause}");
    }
    Ok(())
}

async fn providers(client: &mut Client, cmd: ProvidersCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        ProvidersCmd::List => {
            let reply = client.send(Method::GET, "/api/providers", None).await?;
            emit(reply, json, |value| {
                let mut lines = Vec::new();
                if let Some(rows) = value["providers"].as_array() {
                    for row in rows {
                        lines.push(format!(
                            "{}\tprotocol={}\tdefault_model={}\tmodels={}",
                            text_or(row, "name", "-"),
                            text_or(row, "protocol", "-"),
                            text_or(row, "default_model", "-"),
                            row["models"].as_array().map(Vec::len).unwrap_or(0)
                        ));
                    }
                }
                if let Some(rows) = value["config_providers"].as_array() {
                    for row in rows {
                        lines.push(format!(
                            "{}\tsource=config\tdefault_model={}",
                            text_or(row, "name", "-"),
                            text_or(row, "default_model", "-")
                        ));
                    }
                }
                lines.join("\n")
            })
        }
        ProvidersCmd::Presets => {
            let reply = client
                .send(Method::GET, "/api/provider-presets", None)
                .await?;
            emit(reply, json, |value| {
                value["presets"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .map(|row| {
                                format!(
                                    "{}\tprotocol={}\tapi_key_env={}",
                                    text_or(row, "name", "-"),
                                    text_or(row, "protocol", "-"),
                                    text_or(row, "api_key_env", "-")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            })
        }
        ProvidersCmd::Defaults => {
            let reply = client
                .send(Method::GET, "/api/provider-defaults", None)
                .await?;
            emit(reply, json, |value| {
                format!(
                    "default_provider={} default_model={}",
                    text_or(value, "default_provider", "-"),
                    text_or(value, "default_model", "-")
                )
            })
        }
        ProvidersCmd::Probe { name } => {
            let path = format!("/api/providers/{}/probe", encode_segment(&name));
            let reply = client.send(Method::POST, &path, None).await?;
            emit(reply, json, |value| {
                value["models"]
                    .as_array()
                    .map(|models| {
                        models
                            .iter()
                            .map(|m| m.as_str().map(str::to_string).unwrap_or_else(|| compact(m)))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            })
        }
    }
}

async fn agents(client: &mut Client, cmd: AgentsCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        AgentsCmd::List => {
            let reply = client.send(Method::GET, "/api/agents", None).await?;
            emit(reply, json, |value| {
                value["agents"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .map(|row| {
                                format!(
                                    "{}\t{}\treachable={}\tversion={}",
                                    text_or(row, "id", "-"),
                                    text_or(row, "display", "-"),
                                    row["reachable"].as_bool().unwrap_or(false),
                                    text_or(row, "version", "-")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            })
        }
    }
}

async fn skills(client: &mut Client, cmd: ShellSkillsCmd, json: bool) -> Result<(), Failure> {
    match cmd {
        ShellSkillsCmd::List => {
            let reply = client.send(Method::GET, "/api/skills", None).await?;
            emit(reply, json, |value| {
                value["skills"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .map(|row| {
                                format!(
                                    "{}\tvalid={}\t{}",
                                    text_or(row, "name", "-"),
                                    row["valid"].as_bool().unwrap_or(false),
                                    text_or(row, "description", "-")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            })
        }
        ShellSkillsCmd::Show { name } => {
            let path = format!("/api/skills/{}", encode_segment(&name));
            let reply = client.send(Method::GET, &path, None).await?;
            if json {
                print_raw(&reply.text);
                return Ok(());
            }
            let value = reply.value()?;
            match value["text"].as_str() {
                Some(text) => print_raw(text),
                None => println!("{}", text_or(&value, "name", "-")),
            }
            Ok(())
        }
    }
}

// ── 任务中心（7.1 / design D11：按项目寻址，不自动注册）─────────────────

/// 任务动词的项目解析：`--project`（已注册 id 或路径）> 当前目录的最近
/// 已注册祖先（仅 loopback）。**不做**自动注册——一次任务查询不该写项目
/// 注册表；都不中退出 2。
fn plan_task_project(
    explicit: Option<&str>,
    projects: &[ProjectEntry],
    cwd: &Path,
    loopback: bool,
) -> Result<ProjectEntry, Failure> {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(entry) = projects.iter().find(|p| p.id == raw) {
            return Ok(entry.clone());
        }
        if loopback
            && let Some(entry) = projects
                .iter()
                .find(|p| same_path(&p.path, &canonical_or_raw(raw)))
        {
            return Ok(entry.clone());
        }
        return Err(Failure::Usage(format!(
            "no registered project matches {raw:?}; the tasks verbs do not auto-register (pass a registered project id or path)"
        )));
    }
    if !loopback {
        return Err(Failure::Usage(
            "the resolved workbench is not loopback; pass --project <id>".into(),
        ));
    }
    nearest_registered_ancestor(cwd, projects)
        .cloned()
        .ok_or_else(|| {
            Failure::Usage(format!(
                "current directory {} is not inside a registered project; pass --project <id>",
                cwd.display()
            ))
        })
}

async fn resolve_task_project(
    client: &mut Client,
    addr: &TaskAddr,
) -> Result<ProjectEntry, Failure> {
    let explicit = addr
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if explicit.is_none() && !client.target.is_loopback() {
        return Err(Failure::Usage(
            "the resolved workbench is not loopback; pass --project <id>".into(),
        ));
    }
    let projects = fetch_projects(client).await?;
    let cwd = current_dir()?;
    let entry = plan_task_project(explicit, &projects, &cwd, client.target.is_loopback())?;
    if explicit.is_none() {
        // 隐式解析在 stderr 打一行（数据面 stdout 只放任务本身）。
        eprintln!("project {} ({}) reused", entry.name, entry.path);
    }
    Ok(entry)
}

fn task_base_path(project_id: &str) -> String {
    format!("/api/projects/{}/tasks", encode_segment(project_id))
}

fn task_path(project_id: &str, task_id: &str) -> String {
    format!("{}/{}", task_base_path(project_id), encode_segment(task_id))
}

/// 一行任务摘要（`id · status · assignee · title`）。
fn task_row(task: &Value) -> String {
    format!(
        "{}\t{}\t{}\t{}",
        text_or(task, "id", "-"),
        text_or(task, "status", "-"),
        text_or(task, "assignee", "-"),
        text_or(task, "title", "-")
    )
}

fn render_task_list(value: &Value) -> String {
    value["tasks"]
        .as_array()
        .map(|rows| rows.iter().map(task_row).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

/// 任务详情：字段 + 评论正文（`bd show --include-comments` 的回显）。
fn render_task_detail(value: &Value) -> String {
    let mut lines = vec![kv_lines(
        value,
        &[
            "id",
            "title",
            "status",
            "assignee",
            "priority",
            "issue_type",
            "created_by",
            "created_at",
            "started_at",
            "lease_expires_at",
            "closed_at",
            "close_reason",
            "labels",
            "description",
        ],
    )];
    if let Some(comments) = value["comments"].as_array() {
        for comment in comments {
            lines.push(format!(
                "comment {} {}: {}",
                text_or(comment, "author", "-"),
                text_or(comment, "created_at", "-"),
                text_or(comment, "text", "")
            ));
        }
    }
    lines
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 变更类任务的响应渲染：摘要行，close 额外带关闭原因。
fn render_task_issue(value: &Value) -> String {
    let mut line = task_row(value);
    if let Some(reason) = value["close_reason"].as_str().filter(|r| !r.is_empty()) {
        line.push_str(&format!("\treason={reason}"));
    }
    line
}

async fn tasks(
    client: &mut Client,
    addr: TaskAddr,
    cmd: TasksCmd,
    json: bool,
) -> Result<(), Failure> {
    match cmd {
        TasksCmd::List { status, assignee } => {
            let entry = resolve_task_project(client, &addr).await?;
            let mut query = Vec::new();
            for (key, value) in [("status", status), ("assignee", assignee)] {
                if let Some(value) = value
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                {
                    query.push(format!("{key}={}", encode_segment(&value)));
                }
            }
            let mut path = task_base_path(&entry.id);
            if !query.is_empty() {
                path.push('?');
                path.push_str(&query.join("&"));
            }
            let reply = client.send(Method::GET, &path, None).await?;
            emit(reply, json, render_task_list)
        }
        TasksCmd::Show { task_id } => {
            let entry = resolve_task_project(client, &addr).await?;
            let reply = client
                .send(Method::GET, &task_path(&entry.id, &task_id), None)
                .await?;
            emit(reply, json, render_task_detail)
        }
        TasksCmd::Create {
            title,
            description,
            assignee,
            reviewer,
        } => {
            let entry = resolve_task_project(client, &addr).await?;
            let mut body = json!({ "title": title });
            for (key, value) in [
                ("description", description),
                ("assignee", assignee),
                ("reviewer", reviewer),
            ] {
                if let Some(value) = value {
                    body[key] = Value::String(value);
                }
            }
            let reply = client
                .send(Method::POST, &task_base_path(&entry.id), Some(body))
                .await?;
            emit(reply, json, render_task_issue)
        }
        TasksCmd::Claim { task_id } => {
            let entry = resolve_task_project(client, &addr).await?;
            let path = format!("{}/claim", task_path(&entry.id, &task_id));
            let reply = client.send(Method::POST, &path, None).await?;
            emit(reply, json, render_task_issue)
        }
        TasksCmd::Release { task_id } => {
            let entry = resolve_task_project(client, &addr).await?;
            let path = format!("{}/release", task_path(&entry.id, &task_id));
            let reply = client.send(Method::POST, &path, None).await?;
            emit(reply, json, render_task_issue)
        }
        TasksCmd::Assign { task_id, assignee } => {
            let entry = resolve_task_project(client, &addr).await?;
            let path = format!("{}/assign", task_path(&entry.id, &task_id));
            let reply = client
                .send(Method::POST, &path, Some(json!({ "assignee": assignee })))
                .await?;
            emit(reply, json, render_task_issue)
        }
        TasksCmd::Review { task_id } => {
            let entry = resolve_task_project(client, &addr).await?;
            let path = format!("{}/review", task_path(&entry.id, &task_id));
            let reply = client.send(Method::POST, &path, None).await?;
            emit(reply, json, render_task_issue)
        }
        TasksCmd::Close { task_id, reason } => {
            let entry = resolve_task_project(client, &addr).await?;
            let path = format!("{}/close", task_path(&entry.id, &task_id));
            let body = match reason {
                Some(reason) => json!({ "reason": reason }),
                None => json!({}),
            };
            let reply = client.send(Method::POST, &path, Some(body)).await?;
            emit(reply, json, render_task_issue)
        }
        TasksCmd::Comment { task_id, text } => {
            let entry = resolve_task_project(client, &addr).await?;
            let path = format!("{}/comment", task_path(&entry.id, &task_id));
            let reply = client
                .send(Method::POST, &path, Some(json!({ "text": text })))
                .await?;
            emit(reply, json, |value| {
                kv_lines(value, &["id", "issue_id", "author", "created_at", "text"])
            })
        }
        TasksCmd::Refresh => {
            let entry = resolve_task_project(client, &addr).await?;
            let path = format!("{}/refresh", task_base_path(&entry.id));
            let reply = client.send(Method::POST, &path, None).await?;
            emit(reply, json, |value| {
                let count = value["tasks"].as_array().map(Vec::len).unwrap_or(0);
                let rows = render_task_list(value);
                if rows.is_empty() {
                    format!("refreshed: {count} tasks (last_seq {})", value["last_seq"])
                } else {
                    format!(
                        "refreshed: {count} tasks (last_seq {})\n{rows}",
                        value["last_seq"]
                    )
                }
            })
        }
    }
}

// ── URL 段编码 ──────────────────────────────────────────────────────────

/// 普通路径段编码（项目 id / provider 名 / skill 名）。
fn encode_segment(raw: &str) -> String {
    urlencoding::encode(raw).into_owned()
}

/// 会话键编码：输入可能是已编码的 key（`%00` 形态），也可能是裸 key。
/// 先解码（失败则按原文），再统一编码一次——避免把 `%00` 编成 `%2500`。
fn encode_segment_keep_encoding(raw: &str) -> String {
    // 只有「看起来像编码后的会话键」（含 `%` 且解码后带 NUL）才先解码，
    // 其余按字面量编码——避免把裸 reference 里的 `+` 误解成空格。
    if raw.contains('%')
        && let Ok(decoded) = urlencoding::decode(raw)
        && decoded.contains('\0')
    {
        return urlencoding::encode(&decoded).into_owned();
    }
    urlencoding::encode(raw).into_owned()
}

// ── 单测（不触网、不读进程 env）─────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        cmd: ShellCmd,
    }

    fn parse(args: &[&str]) -> ShellCmd {
        Cli::try_parse_from(args).expect("must parse").cmd
    }

    fn webui(host: &str, port: u16) -> ServiceWebUiConfig {
        ServiceWebUiConfig {
            host: host.to_string(),
            port,
            ..ServiceWebUiConfig::default()
        }
    }

    fn target(
        url: Option<&str>,
        env_url: Option<&str>,
        config: Option<&ServiceWebUiConfig>,
    ) -> Target {
        choose_target(url, env_url, config).expect("address must resolve")
    }

    // ── 地址优先级与解析（2.2）───────────────────────────────────────

    #[test]
    fn address_priority_flag_beats_env_beats_config_beats_default() {
        let cfg = webui("10.0.0.5", 9999);
        assert_eq!(
            target(Some("127.0.0.1:1111"), Some("127.0.0.1:2222"), Some(&cfg)),
            Target {
                host: "127.0.0.1".into(),
                port: 1111
            }
        );
        assert_eq!(
            target(None, Some("127.0.0.1:2222"), Some(&cfg)),
            Target {
                host: "127.0.0.1".into(),
                port: 2222
            }
        );
        assert_eq!(
            target(None, None, Some(&cfg)),
            Target {
                host: "10.0.0.5".into(),
                port: 9999
            }
        );
        assert_eq!(
            target(None, None, None),
            Target {
                host: "127.0.0.1".into(),
                port: DEFAULT_PORT
            }
        );
    }

    #[test]
    fn endpoint_accepts_host_port_and_http_url() {
        assert_eq!(
            parse_endpoint("127.0.0.1:9876").unwrap(),
            Target {
                host: "127.0.0.1".into(),
                port: 9876
            }
        );
        assert_eq!(
            parse_endpoint("http://localhost:9876").unwrap(),
            Target {
                host: "localhost".into(),
                port: 9876
            }
        );
        // IPv6 字面量。
        assert_eq!(
            parse_endpoint("[::1]:9876").unwrap(),
            Target {
                host: "::1".into(),
                port: 9876
            }
        );
        // 缺端口 → 内置缺省。
        assert_eq!(
            parse_endpoint("127.0.0.1").unwrap(),
            Target {
                host: "127.0.0.1".into(),
                port: DEFAULT_PORT
            }
        );
        assert_eq!(
            parse_endpoint("http://127.0.0.1:9876").unwrap().base_url(),
            "http://127.0.0.1:9876"
        );
        assert_eq!(
            parse_endpoint("[::1]:9876").unwrap().base_url(),
            "http://[::1]:9876"
        );
    }

    #[test]
    fn dns_hosts_are_refused_locally() {
        let err = parse_endpoint("workbench.example.com:9797").expect_err("DNS 名必须本地拒绝");
        assert!(
            err.contains("IP literal") && err.contains("localhost"),
            "{err}"
        );
        assert!(check_host("example.com").is_err());
        assert!(check_host("localhost").is_ok());
        assert!(check_host("127.0.0.1").is_ok());
        assert!(check_host("::1").is_ok());
    }

    #[test]
    fn non_http_schemes_and_paths_are_refused() {
        assert!(parse_endpoint("https://127.0.0.1:9797").is_err());
        assert!(parse_endpoint("http://127.0.0.1:9797/api").is_err());
        assert!(parse_endpoint("http://user:pw@127.0.0.1:9797").is_err());
    }

    // ── 输出与拒绝消息（2.4）────────────────────────────────────────

    #[test]
    fn typed_rejection_keeps_the_server_wording() {
        let failure = rejection(StatusCode::BAD_REQUEST, r#"{"error":"agent 字段必填"}"#);
        assert_eq!(failure.code(), EXIT_FAILED);
        assert!(failure.message().contains("agent 字段必填"), "{failure:?}");
        assert!(failure.message().contains("400"), "{failure:?}");
        // 非 JSON 体原样保留。
        let failure = rejection(StatusCode::SERVICE_UNAVAILABLE, "core 不可达");
        assert!(failure.message().contains("core 不可达"), "{failure:?}");
    }

    #[test]
    fn exit_codes_match_the_spec_table() {
        assert_eq!(Failure::Usage(String::new()).code(), EXIT_USAGE);
        assert_eq!(Failure::Failed(String::new()).code(), EXIT_FAILED);
        assert_eq!(Failure::Unreachable(String::new()).code(), EXIT_UNREACHABLE);
        assert_eq!(Failure::Auth(String::new()).code(), EXIT_AUTH);
    }

    // ── 会话寻址（3.3）──────────────────────────────────────────────

    fn session_list() -> Value {
        json!({
            "active_session_key": "web%00web-a",
            "recent_sessions": [
                {
                    "encoded_key": "web%00web-a",
                    "reference": "web-a",
                    "session_id": "sess-alpha-001",
                    "status_slug": "working",
                    "is_active": true,
                    "label": null,
                    "prompt_preview": "hello"
                },
                {
                    "encoded_key": "web%00web-b",
                    "reference": "web-b",
                    "session_id": "sess-beta-002",
                    "status_slug": "dormant",
                    "is_active": false,
                    "label": "named",
                    "prompt_preview": null
                },
                {
                    "encoded_key": "web%00web-c",
                    "reference": "web-c",
                    "session_id": "sess-beta-003",
                    "status_slug": "dormant",
                    "is_active": false,
                    "label": null,
                    "prompt_preview": null
                }
            ]
        })
    }

    #[test]
    fn session_addressing_accepts_encoded_key_reference_and_session_id() {
        let list = session_list();
        assert_eq!(
            resolve_session(&list, "web%00web-a").unwrap(),
            "web%00web-a"
        );
        assert_eq!(resolve_session(&list, "web-b").unwrap(), "web%00web-b");
        assert_eq!(
            resolve_session(&list, "sess-alpha-001").unwrap(),
            "web%00web-a"
        );
        // 唯一前缀。
        assert_eq!(resolve_session(&list, "sess-alpha").unwrap(), "web%00web-a");
    }

    #[test]
    fn ambiguous_prefix_is_a_usage_error_listing_candidates() {
        let list = session_list();
        let failure = resolve_session(&list, "sess-beta").expect_err("前缀歧义必须拒绝");
        assert_eq!(failure.code(), EXIT_USAGE);
        let message = failure.message();
        assert!(message.contains("web%00web-b"), "{message}");
        assert!(message.contains("web%00web-c"), "{message}");
    }

    #[test]
    fn unknown_session_exits_one() {
        let list = session_list();
        let failure = resolve_session(&list, "nope").expect_err("未知会话必须失败");
        assert_eq!(failure.code(), EXIT_FAILED);
    }

    #[test]
    fn focused_addressing_uses_the_workbench_pointer() {
        let list = session_list();
        assert_eq!(focused_session_key(&list).unwrap(), "web%00web-a");
        let none = json!({ "recent_sessions": [] });
        assert_eq!(focused_session_key(&none).unwrap_err().code(), EXIT_FAILED);
    }

    #[test]
    fn session_key_segment_encoding_is_idempotent() {
        assert_eq!(encode_segment_keep_encoding("web%00web-a"), "web%00web-a");
        assert_eq!(
            encode_segment_keep_encoding("web\u{0}web a"),
            "web%00web%20a"
        );
    }

    // ── CLI 形状（2.1）──────────────────────────────────────────────

    #[test]
    fn sessions_show_parses_after_and_focused() {
        assert!(matches!(
            parse(&["shell", "sessions", "show", "web-a", "--after", "5"]),
            ShellCmd::Sessions {
                cmd: SessionsCmd::Show {
                    after: Some(5),
                    focused: false,
                    ..
                }
            }
        ));
        assert!(matches!(
            parse(&["shell", "sessions", "show", "--focused"]),
            ShellCmd::Sessions {
                cmd: SessionsCmd::Show {
                    focused: true,
                    after: None,
                    ..
                }
            }
        ));
        // 位置参数与 --focused 互斥。
        assert!(Cli::try_parse_from(["shell", "sessions", "show", "x", "--focused"]).is_err());
    }

    #[test]
    fn group_without_subcommand_is_a_usage_error() {
        assert!(Cli::try_parse_from(["shell", "sessions"]).is_err());
        assert!(Cli::try_parse_from(["shell", "projects"]).is_err());
        assert!(Cli::try_parse_from(["shell", "providers"]).is_err());
    }

    #[test]
    fn uncovered_surfaces_are_unknown_subcommands() {
        assert!(Cli::try_parse_from(["shell", "start"]).is_err());
        assert!(Cli::try_parse_from(["shell", "users", "list"]).is_err());
        assert!(Cli::try_parse_from(["shell", "providers", "create"]).is_err());
    }

    // ── 项目解析三级（4.1）──────────────────────────────────────────

    fn project(id: &str, name: &str, path: &str, default_agent: Option<&str>) -> ProjectEntry {
        ProjectEntry {
            id: id.into(),
            name: name.into(),
            path: path.into(),
            default_agent: default_agent.map(str::to_string),
        }
    }

    fn cwd(path: &str) -> PathBuf {
        PathBuf::from(path)
    }

    #[test]
    fn explicit_project_id_wins_and_works_on_remote_targets() {
        let projects = vec![project("proj-1", "demo", "/nonexistent-sebas/demo", None)];
        let plan = plan_project(
            Some("proj-1"),
            &projects,
            &cwd("/nonexistent-sebas/elsewhere"),
            false,
            false,
        )
        .unwrap();
        assert_eq!(plan, ProjectPlan::Use(projects[0].clone()));
    }

    #[test]
    fn explicit_registered_path_is_reused() {
        let projects = vec![project("proj-1", "demo", "/nonexistent-sebas/demo", None)];
        let plan = plan_project(
            Some("/nonexistent-sebas/demo"),
            &projects,
            &cwd("/nonexistent-sebas/elsewhere"),
            true,
            false,
        )
        .unwrap();
        assert_eq!(plan, ProjectPlan::Use(projects[0].clone()));
    }

    #[test]
    fn explicit_unregistered_path_registers_the_path_itself() {
        let plan = plan_project(
            Some("/nonexistent-sebas/new"),
            &[],
            &cwd("/nonexistent-sebas/elsewhere"),
            true,
            false,
        )
        .unwrap();
        assert_eq!(
            plan,
            ProjectPlan::Register("/nonexistent-sebas/new".to_string())
        );
    }

    #[test]
    fn no_register_turns_the_fallbacks_into_usage_errors() {
        // 显式路径未注册 + --no-register。
        let err = plan_project(
            Some("/nonexistent-sebas/new"),
            &[],
            &cwd("/nonexistent-sebas/elsewhere"),
            true,
            true,
        )
        .unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);

        // 缺省 cwd 无注册祖先 + --no-register。
        let err =
            plan_project(None, &[], &cwd("/nonexistent-sebas/elsewhere"), true, true).unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);
        assert!(err.message().contains("--no-register"), "{err:?}");
    }

    #[test]
    fn nearest_registered_ancestor_wins_and_is_component_wise() {
        let projects = vec![
            project("proj-root", "root", "/nonexistent-sebas", None),
            project("proj-demo", "demo", "/nonexistent-sebas/demo", None),
            // 前缀相同但不是祖先（`demo2` 不是 `demo` 的分量前缀）。
            project("proj-demo2", "demo2", "/nonexistent-sebas/demo2", None),
        ];
        let plan = plan_project(
            None,
            &projects,
            &cwd("/nonexistent-sebas/demo/src"),
            true,
            false,
        )
        .unwrap();
        assert_eq!(plan, ProjectPlan::Use(projects[1].clone()));

        // 无祖先 → 注册 cwd 本身（不是 git root）。
        let plan = plan_project(None, &projects, &cwd("/elsewhere/sub"), true, false).unwrap();
        assert_eq!(plan, ProjectPlan::Register("/elsewhere/sub".to_string()));
    }

    #[test]
    fn remote_target_requires_a_registered_project_id() {
        let projects = vec![project("proj-1", "demo", "/nonexistent-sebas/demo", None)];
        // 缺 --project：本地退出 2（不发请求）。
        let err = plan_project(
            None,
            &projects,
            &cwd("/nonexistent-sebas/demo"),
            false,
            false,
        )
        .unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);
        assert!(err.message().contains("--project"), "{err:?}");

        // 给路径：退出 2（远端只接受已注册 id）。
        let err = plan_project(
            Some("/nonexistent-sebas/demo"),
            &projects,
            &cwd("/nonexistent-sebas/demo"),
            false,
            false,
        )
        .unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);
        assert!(err.message().contains("project id"), "{err:?}");
    }

    // ── 任务动词的项目解析（7.1）────────────────────────────────────

    #[test]
    fn task_project_reuses_ids_paths_and_ancestors_but_never_registers() {
        let projects = vec![
            project("proj-root", "root", "/nonexistent-sebas", None),
            project("proj-demo", "demo", "/nonexistent-sebas/demo", None),
        ];
        // 显式 id。
        let entry =
            plan_task_project(Some("proj-root"), &projects, &cwd("/elsewhere"), true).unwrap();
        assert_eq!(entry.id, "proj-root");
        // 显式已注册路径（loopback）。
        let entry = plan_task_project(
            Some("/nonexistent-sebas/demo"),
            &projects,
            &cwd("/elsewhere"),
            true,
        )
        .unwrap();
        assert_eq!(entry.id, "proj-demo");
        // 缺省：最近已注册祖先。
        let entry =
            plan_task_project(None, &projects, &cwd("/nonexistent-sebas/demo/src"), true).unwrap();
        assert_eq!(entry.id, "proj-demo");
    }

    #[test]
    fn task_project_never_auto_registers_and_remote_needs_an_id() {
        let projects = vec![project("proj-1", "demo", "/nonexistent-sebas/demo", None)];
        // 未注册路径（loopback）：不注册，退出 2。
        let err = plan_task_project(
            Some("/nonexistent-sebas/new"),
            &projects,
            &cwd("/nonexistent-sebas/new"),
            true,
        )
        .unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);
        assert!(err.message().contains("auto-register"), "{err:?}");
        // cwd 无注册祖先：退出 2。
        let err = plan_task_project(None, &projects, &cwd("/elsewhere"), true).unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);
        // 远端：缺 --project 退出 2；给路径也退出 2（只认已注册 id）。
        let err =
            plan_task_project(None, &projects, &cwd("/nonexistent-sebas/demo"), false).unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);
        let err = plan_task_project(
            Some("/nonexistent-sebas/demo"),
            &projects,
            &cwd("/nonexistent-sebas/demo"),
            false,
        )
        .unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);
    }

    #[test]
    fn tasks_group_parses_project_before_the_subcommand() {
        assert!(matches!(
            parse(&[
                "shell", "tasks", "--project", "proj-1", "list", "--status", "open",
                "--assignee", "alice"
            ]),
            ShellCmd::Tasks {
                addr: TaskAddr { project: Some(project) },
                cmd: TasksCmd::List {
                    status: Some(status),
                    assignee: Some(assignee),
                },
            } if project == "proj-1" && status == "open" && assignee == "alice"
        ));
        assert!(matches!(
            parse(&["shell", "tasks", "claim", "tsk-1"]),
            ShellCmd::Tasks {
                addr: TaskAddr { project: None },
                cmd: TasksCmd::Claim { .. },
            }
        ));
        // 组缺子命令是 clap 用法错误（不打开 prompt）。
        assert!(Cli::try_parse_from(["shell", "tasks"]).is_err());
        // 未知子命令同样是用法错误。
        assert!(Cli::try_parse_from(["shell", "tasks", "sync"]).is_err());
    }

    #[test]
    fn loopback_detection_matches_the_host_guard() {
        let target = |host: &str| Target {
            host: host.into(),
            port: DEFAULT_PORT,
        };
        assert!(target("127.0.0.1").is_loopback());
        assert!(target("localhost").is_loopback());
        assert!(target("::1").is_loopback());
        assert!(!target("10.0.0.5").is_loopback());
        assert!(!target("192.168.1.2").is_loopback());
    }

    #[test]
    fn project_rows_carry_default_agent() {
        let value = json!({"projects": [
            {"id":"proj-1","name":"demo","path":"/p","default_agent":"claude"},
            {"id":"proj-2","path":"/q"}
        ]});
        let projects = parse_projects(&value);
        assert_eq!(projects[0].default_agent.as_deref(), Some("claude"));
        assert_eq!(projects[1].default_agent, None);
        // 名字缺省回退路径末段。
        assert_eq!(projects[1].name, "q");
    }

    // ── agent 默认链与 mode（4.2 / 4.3）──────────────────────────────

    #[test]
    fn default_mode_is_auto_and_bad_words_are_usage_errors() {
        assert_eq!(resolve_mode(None).unwrap(), "auto");
        assert_eq!(resolve_mode(Some("ask")).unwrap(), "ask");
        assert_eq!(resolve_mode(Some(" ALLOW ")).unwrap(), "allow");
        let err = resolve_mode(Some("yolo")).unwrap_err();
        assert_eq!(err.code(), EXIT_USAGE);
        for word in MODE_WORDS {
            assert!(err.message().contains(word), "{err:?}");
        }
    }

    #[test]
    fn bare_reference_decodes_the_channel_key() {
        assert_eq!(bare_reference("web%00web-123-7"), "web-123-7");
        // 非 NUL 形态原样保留。
        assert_eq!(bare_reference("web-abc"), "web-abc");
        assert_eq!(bare_reference("web\u{0}web-9"), "web-9");
    }

    // ── CLI 形状（4.3 / 5.1 / 5.2 / 6.x）────────────────────────────

    #[test]
    fn new_and_create_parse_shared_flags() {
        assert!(matches!(
            parse(&["shell", "new", "hello", "--mode", "ask", "--wait"]),
            ShellCmd::New {
                args: CreateArgs {
                    prompt: Some(_),
                    mode: Some(_),
                    wait: true,
                    ..
                }
            }
        ));
        // `sessions create` 可省 prompt（零轮占位）。
        assert!(matches!(
            parse(&["shell", "sessions", "create", "--project", "proj-1"]),
            ShellCmd::Sessions {
                cmd: SessionsCmd::Create {
                    args: CreateArgs { prompt: None, .. }
                }
            }
        ));
        // `-` 从 stdin 读（字面量保留）。
        let ShellCmd::New { args } = parse(&["shell", "new", "-"]) else {
            panic!("must parse new -");
        };
        assert_eq!(args.prompt.as_deref(), Some("-"));
    }

    #[test]
    fn message_takes_session_then_text() {
        let ShellCmd::Message {
            target, text, wait, ..
        } = parse(&["shell", "message", "web-b", "hi there", "--wait"])
        else {
            panic!("must parse message");
        };
        assert_eq!(target.session.as_deref(), Some("web-b"));
        assert_eq!(text.as_deref(), Some("hi there"));
        assert!(wait);
        assert!(Cli::try_parse_from(["shell", "message", "web-b", "x", "--focused"]).is_err());
    }

    #[test]
    fn approvals_answer_takes_the_three_decisions_only() {
        for decision in ["allow_once", "allow_session", "deny"] {
            assert!(matches!(
                parse(&["shell", "approvals", "answer", "req-1", decision]),
                ShellCmd::Approvals {
                    cmd: ApprovalsCmd::Answer { .. }
                }
            ));
        }
        assert!(
            Cli::try_parse_from(["shell", "approvals", "answer", "req-1", "maybe"]).is_err(),
            "词表外决定必须是 clap 用法错误"
        );
    }

    #[test]
    fn session_write_verbs_parse() {
        assert!(matches!(
            parse(&["shell", "sessions", "close", "web-b"]),
            ShellCmd::Sessions {
                cmd: SessionsCmd::Close { .. }
            }
        ));
        assert!(matches!(
            parse(&["shell", "sessions", "label", "web-b", "New name"]),
            ShellCmd::Sessions {
                cmd: SessionsCmd::Label { label: Some(_), .. }
            }
        ));
        assert!(matches!(
            parse(&["shell", "sessions", "label", "web-b"]),
            ShellCmd::Sessions {
                cmd: SessionsCmd::Label { label: None, .. }
            }
        ));
        assert!(matches!(
            parse(&["shell", "sessions", "pending", "move", "web-b", "7", "2"]),
            ShellCmd::Sessions {
                cmd: SessionsCmd::Pending {
                    cmd: PendingCmd::Move {
                        id: Some(7),
                        to_index: Some(2),
                        ..
                    }
                }
            }
        ));
        assert!(matches!(
            parse(&["shell", "sessions", "focus", "--focused"]),
            ShellCmd::Sessions {
                cmd: SessionsCmd::Focus { .. }
            }
        ));
        // 组缺子命令仍是用法错误。
        assert!(Cli::try_parse_from(["shell", "sessions", "pending"]).is_err());
    }

    #[test]
    fn watch_parses_until() {
        let ShellCmd::Watch { target, until, .. } =
            parse(&["shell", "watch", "web-b", "--until", "done"])
        else {
            panic!("must parse watch");
        };
        assert_eq!(target.session.as_deref(), Some("web-b"));
        assert_eq!(until.as_deref(), Some("done"));
    }

    // ── watch 帧形状（5.2）──────────────────────────────────────────

    #[test]
    fn watch_frames_are_flat_json_objects() {
        let entry = json!({
            "position": 3,
            "kind": "prompt",
            "element_type": "markdown",
            "content": "hi",
            "created_at_unix": 1700000000
        });
        let frame = entry_frame(&entry);
        assert_eq!(frame["type"], "entry");
        assert_eq!(frame["position"], 3);
        assert_eq!(frame["content"], "hi");

        let detail = json!({"status_slug": "done", "status_label": "Done"});
        let frame = phase_frame("done", &detail);
        assert_eq!(frame["type"], "phase");
        assert_eq!(frame["slug"], "done");
        assert_eq!(frame["label"], "Done");

        let approval = json!({
            "request_id": "req-1",
            "tool_name": "bash",
            "args": {"cmd": "ls"}
        });
        let frame = approval_frame("appeared", &approval);
        assert_eq!(frame["type"], "approval");
        assert_eq!(frame["event"], "appeared");
        assert_eq!(frame["request_id"], "req-1");
        assert_eq!(frame["args"]["cmd"], "ls");
    }
}
