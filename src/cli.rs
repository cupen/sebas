use clap::{Args, Parser, Subcommand};

/// `sebas` 顶层入口（lean-workbench-phase1 D1/2.1）。
///
/// 不带子命令 = 单进程工作台（原 `core --webui` 的进程内形态），`sebas run`
/// 是同一入口的子命令形态；`--webui` / `--no-webui` 随 `core` 子命令一起消失
/// （webui 恒开）。`-c/--config` 在二进制名之后、子命令之前接受；保留子命令
/// 各自也接受 `-c`。
#[derive(Parser)]
#[command(version)]
pub struct Cli {
    /// Path to the sebas config.toml（缺省 `<SEBAS_HOME>/config.toml`）。
    #[arg(short = 'c', long)]
    pub config: Option<String>,

    /// 工作台 WebUI 的绑定地址。缺省回退 `[service.webui] host`，再回退
    /// `127.0.0.1`（D1：与旧 `--webui-host` 同值）。
    #[arg(long)]
    pub host: Option<String>,

    /// 工作台 WebUI 的端口。缺省回退 `[service.webui] port`，再回退 `9797`。
    #[arg(long)]
    pub port: Option<u16>,

    /// 显式放行非 loopback 绑定（restore-webui-auth D6）。等价于配置键
    /// `[service.webui] allow_non_loopback_bind = true`：未配置 auth 时，非
    /// loopback host 需要本旗标（或该键）才允许绑定。绑定闸本身在
    /// `sebas::run` 里执法，这里只是把旗标落到解析后的配置上。
    #[arg(long)]
    pub allow_non_loopback_bind: bool,

    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

/// `-c` 缺省解析（unify-sebas-home D3）：显式值优先（原样保留，含相对路径
/// ——相对值由消费点按既有语义解析）；缺席/空白 → `<SEBAS_HOME>/config.toml`
/// （[`sebas_domain::state_paths::default_config_path`]，全部子命令共用同一
/// 解析器）。
///
/// 为什么不经 clap `default_value`/`default_value_t`：前者是静态字符串解析
/// 不了 env；后者被 clap_derive 包进 `OnceLock`——**进程内首次 parse 即冻结**
/// （测试与多阶段 parse 全部踩坑），所以缺省收敛到本函数、消费点解析。
pub fn resolve_config(config: &Option<String>) -> String {
    match config.as_deref() {
        Some(v) if !v.trim().is_empty() => v.to_string(),
        _ => sebas_domain::state_paths::default_config_path()
            .display()
            .to_string(),
    }
}

/// 单进程入口的 bind 地址裁决（lean-workbench-phase1 D1 / single-process-workbench
/// 「Retained keys keep their effect」）：显式 `--host`/`--port` 优先，缺省
/// 回退配置 `[service.webui] host/port`，再回退内置 `127.0.0.1:9797`。
///
/// 为什么是 `Option` 而不是 clap `default_value`：配置里的
/// `[service.webui] host/port` 是保留键，必须仍能生效（spec 场景「Retained
/// keys keep their effect」）；一旦给旗标塞静态缺省，就无法再区分「没给」
/// 与「显式给成缺省值」。
pub fn resolve_bind_address(
    cli_host: Option<&str>,
    cli_port: Option<u16>,
    webui: &sebas::config::ServiceWebUiConfig,
) -> (String, u16) {
    let host = cli_host
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| webui.host.clone());
    let port = cli_port.unwrap_or(webui.port);
    (host, port)
}

#[derive(Subcommand)]
pub enum Cmd {
    /// 启动单进程工作台——与不带子命令的 `sebas` 逐字等价（历史入口名，保留
    /// 给既有脚本 / appkeeper 之类的进程管理器）。旗标与顶层同名同义：子命令
    /// 级显式值优先，缺席回退顶层。
    Run(RunArgs),
    /// 本地 Anthropic 线协议假上游（测试与演示用，零 token、确定性应答）。
    /// 只实现 `/v1/messages`；auth header 不校验；`--journal` 落请求留痕。
    /// 仅供 dummy key 的测试上游使用，绝不可指向生产。
    /// See openspec/specs/fake-provider-upstream/spec.md.
    #[command(name = "fake-provider")]
    FakeProvider(FakeProviderArgs),
    /// Report reachability of the configured third-party agents.
    #[command(name = "agent-kinds")]
    AgentKinds(AgentKindsArgs),
    /// 操作者级 skill 仓（agentskills 格式，add-agent-skills 4.1–4.4）：
    /// list / add / remove / sync。add 是社区流程的薄封装（本地目录 /
    /// git URL / npx skills add 三形态分派）；sync 把仓投影到 configured
    /// backends（claude/codex），无落点的 backend 如实报告 no placement。
    Skills(SkillsArgs),
    /// WebUI 账户管理组命令（add / passwd / list；语义按动词拆分，见
    /// openspec/specs/auth-cli/spec.md）。用户库路径取 `SEBAS_WEBUI_AUTH_DB`
    /// env（缺省 ~/.sebas/auth.db），与运行中 webui 同源；不读 config.toml。
    Auth(AuthArgs),
    /// 运行中工作台的 CLI 控制面板（add-shell-cli，shell-cli spec）：纯
    /// HTTP 客户端动词组，零进程生命周期、零状态库、零落盘。参数类型定义
    /// 在 lib 的 `sebas::shell_cmd`，这里只做枚举接线。
    #[command(name = "shell")]
    Shell(sebas::shell_cmd::ShellArgs),

    // ── 已移出二期的子命令（隐藏拒绝桩，lean-workbench-phase1 D2/2.2）──────
    //
    // 不补全、不解析参数（`RemovedArgs` 尾随全收），处理函数只打印一行指引
    // 后 `exit(1)`。名字与规格逐字对应：supervisor/control（ctl, control,
    // status, services, update, service）、独立进程（core, webui, router,
    // im）、远程节点（node-link）、聊天通道工具（feishu, record, replay）。
    // `run` 已恢复为真实子命令（启动单进程工作台），账户管理 `auth` 已随
    // restore-webui-auth 4.2 回到真实子命令——两者都不在本清单里。
    #[command(name = "ctl", hide = true, disable_help_flag = true)]
    Ctl(RemovedArgs),
    #[command(name = "control", hide = true, disable_help_flag = true)]
    Control(RemovedArgs),
    #[command(name = "status", hide = true, disable_help_flag = true)]
    Status(RemovedArgs),
    #[command(name = "services", hide = true, disable_help_flag = true)]
    Services(RemovedArgs),
    #[command(name = "update", hide = true, disable_help_flag = true)]
    Update(RemovedArgs),
    #[command(name = "service", hide = true, disable_help_flag = true)]
    Service(RemovedArgs),
    #[command(name = "core", hide = true, disable_help_flag = true)]
    Core(RemovedArgs),
    #[command(name = "webui", hide = true, disable_help_flag = true)]
    WebUi(RemovedArgs),
    #[command(name = "router", hide = true, disable_help_flag = true)]
    Router(RemovedArgs),
    #[command(name = "im", hide = true, disable_help_flag = true)]
    Im(RemovedArgs),
    #[command(name = "node-link", hide = true, disable_help_flag = true)]
    NodeLink(RemovedArgs),
    #[command(name = "feishu", hide = true, disable_help_flag = true)]
    Feishu(RemovedArgs),
    #[command(name = "record", hide = true, disable_help_flag = true)]
    Record(RemovedArgs),
    #[command(name = "replay", hide = true, disable_help_flag = true)]
    Replay(RemovedArgs),
}

impl Cmd {
    /// 本变体的 CLI 名（逐字回显到拒绝桩的指引行，也让测试能按名断言）。
    /// 保留子命令与已移出二期的桩共用本方法——main 先匹配保留子命令，
    /// 兜底分支只会拿到桩。
    pub fn cli_name(&self) -> &'static str {
        match self {
            Cmd::FakeProvider(_) => "fake-provider",
            Cmd::AgentKinds(_) => "agent-kinds",
            Cmd::Skills(_) => "skills",
            Cmd::Auth(_) => "auth",
            Cmd::Shell(_) => "shell",
            Cmd::Run(_) => "run",
            Cmd::Ctl(_) => "ctl",
            Cmd::Control(_) => "control",
            Cmd::Status(_) => "status",
            Cmd::Services(_) => "services",
            Cmd::Update(_) => "update",
            Cmd::Service(_) => "service",
            Cmd::Core(_) => "core",
            Cmd::WebUi(_) => "webui",
            Cmd::Router(_) => "router",
            Cmd::Im(_) => "im",
            Cmd::NodeLink(_) => "node-link",
            Cmd::Feishu(_) => "feishu",
            Cmd::Record(_) => "record",
            Cmd::Replay(_) => "replay",
        }
    }
}

/// `sebas run` 的参数：与顶层旗标同名同义（子命令级显式值优先，缺席回退
/// 顶层，布尔旗标取或）。旧 watchdog 形态的旗标（`--router` / `--debug` 等）
/// 已随二期移出——clap 按未知参数拒绝，不再静默吞掉。
#[derive(Args, Debug, Clone, Default)]
pub struct RunArgs {
    /// Path to the sebas config.toml（缺省 `<SEBAS_HOME>/config.toml`）。
    #[arg(short = 'c', long)]
    pub config: Option<String>,

    /// 工作台 WebUI 的绑定地址。缺省回退 `[service.webui] host`，再回退
    /// `127.0.0.1`。
    #[arg(long)]
    pub host: Option<String>,

    /// 工作台 WebUI 的端口。缺省回退 `[service.webui] port`，再回退 `9797`。
    #[arg(long)]
    pub port: Option<u16>,

    /// 显式放行非 loopback 绑定（等价于 `[service.webui] allow_non_loopback_bind`）。
    #[arg(long)]
    pub allow_non_loopback_bind: bool,
}

/// 工作台启动参数（顶层旗标与 `run` 子命令级旗标合并后的形状）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkbenchArgs {
    pub config: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub allow_non_loopback_bind: bool,
}

impl RunArgs {
    /// 子命令级显式值优先，缺席回退顶层；布尔旗标取或。
    pub fn merged(self, top: WorkbenchArgs) -> WorkbenchArgs {
        WorkbenchArgs {
            config: self.config.or(top.config),
            host: self.host.or(top.host),
            port: self.port.or(top.port),
            allow_non_loopback_bind: self.allow_non_loopback_bind || top.allow_non_loopback_bind,
        }
    }
}

/// 已移出二期的子命令参数（隐藏拒绝桩）：不解释任何参数，`trailing_var_arg`
/// + `allow_hyphen_values` 保证 `sebas ctl --foo` 也落到指引行，而不是 clap
///   的 unknown-argument 报错（D2 备选方案否决的理由）。
#[derive(Args, Debug, Clone, Default)]
pub struct RemovedArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
    pub rest: Vec<String>,
}

/// `sebas skills` 的参数（src/skills_cmd.rs；core 逻辑全在 sebas::skills，
/// 这里只是薄壳的薄壳）。
#[derive(Parser)]
pub struct SkillsArgs {
    /// Path to the sebas config.toml（缺省 `<SEBAS_HOME>/config.toml`；
    /// 仓目录 = `[skills] dir`，缺省 `~/.agents/skills`；sync 的投影对象 =
    /// `[acp.agents.*]`）。global：
    /// `sebas skills -c <path> list` 与 `sebas skills list -c <path>` 皆可。
    #[arg(short = 'c', long, global = true)]
    pub config: Option<String>,

    #[command(subcommand)]
    pub cmd: SkillsCmd,
}

/// `sebas skills` 子命令（与 src/skills_cmd.rs 的 SkillsCmd 一一对应）。
#[derive(Subcommand)]
pub enum SkillsCmd {
    /// 列出仓内条目：name / description / invalid 标记（附原因）。仓目录
    /// 缺失按空仓处理，不报错。
    List,
    /// 落仓一个来源：本地目录（校验 SKILL.md 后整目录拷贝）/ git URL
    /// （http(s)、git@ 前缀或 .git 后缀）/ 其余交 `npx skills add`。
    Add {
        /// 来源：本地目录路径、git URL 或 npx 包描述（如 `owner/repo`）。
        source: String,
    },
    /// 只删仓内条目；绝不动任何 backend（backend 里的副本在下一次
    /// `sebas skills sync` 时清理）。不存在即报错。
    Remove {
        /// 仓内条目名（目录名，不是 frontmatter 的 name）。
        name: String,
    },
    /// 把仓投影到 configured backends 的 skill 目录（镜像语义：仓 wins；
    /// 上次投影过、这次仓里已无的条目随删；名外条目是私产，不碰）。
    /// 无落点约定的 backend 如实报告 no placement。
    Sync,
}

/// `sebas auth` 的参数（restore-webui-auth 4.1；子命令语义见 auth-cli spec，
/// 核心在 src/auth_cmd.rs）。无 `-c`：用户库路径 env-only。
#[derive(Parser)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub cmd: AuthCmd,
}

/// `sebas auth` 子命令：add / passwd / list，语义按动词拆分——`add` 只建户、
/// `passwd` 只改密，无 create-or-update 一体形态（auth-cli spec「auth 组命令
/// 形态」）。
#[derive(Subcommand)]
pub enum AuthCmd {
    /// 建户：同名（大小写不敏感）已存在则报错并提示用 `auth passwd`。
    /// 缺省角色：库零用户 → root，否则 member（`--role` 显式覆盖）。
    Add {
        /// 账户用户名（位置参数）。
        username: String,
        /// 角色（root/admin/member/viewer），显式给出时覆盖缺省规则。
        #[arg(long)]
        role: Option<String>,
        /// 新密码（明文；<8 字符仅告警不拦截——测试环境统一 admin/admin）。
        /// 优先用 --password-stdin，避免密码进入 shell history。
        #[arg(long)]
        password: Option<String>,
        /// 从 stdin 读一行作为密码
        /// （`printf '%s' 'pw' | sebas auth add <name> --password-stdin`）。
        #[arg(long, conflicts_with = "password")]
        password_stdin: bool,
    },
    /// 改密（新盐新哈希）：用户不存在则报错并提示用 `auth add`。不携带
    /// `--role`——角色调整归 WebUI root 管理面。
    Passwd {
        /// 账户用户名（位置参数）。
        username: String,
        /// 新密码（明文；<8 字符仅告警不拦截）。优先用 --password-stdin。
        #[arg(long)]
        password: Option<String>,
        /// 从 stdin 读一行作为密码
        /// （`printf '%s' 'pw' | sebas auth passwd <name> --password-stdin`）。
        #[arg(long, conflicts_with = "password")]
        password_stdin: bool,
    },
    /// 只读列出用户库账户：id / 用户名 / 角色 / 启用 / 时间戳（不含哈希）。
    List,
}

/// `sebas fake-provider` — 本地 Anthropic 线协议假上游（fake-provider-upstream）。
#[derive(Parser)]
pub struct FakeProviderArgs {
    /// 监听地址。缺省 `127.0.0.1:0`（系统分配随机端口；实际绑定地址以
    /// stdout 单行 `fake-provider listening addr=…` 为准）。
    #[arg(long, default_value = "127.0.0.1:0")]
    pub listen: String,

    /// 可选 JSON 剧本文件：条目按序消费（文本 / tool_use / 错误注入），
    /// 耗尽后回落内置确定性规则。文件缺失或非法 JSON = 启动失败（退出码 75）。
    #[arg(long)]
    pub scenario: Option<String>,

    /// 可选 NDJSON 请求留痕文件（method / path / headers / body 逐行追加）。
    /// 套件离线断言透传行为（上游 key 注入、下游 key 不泄漏）的数据源。
    /// 明文含 header——只应指向 dummy key 的测试上游。
    #[arg(long)]
    pub journal: Option<String>,
}

/// `sebas agent-kinds` — reachability reporting for configured third-party
/// agents (openspec/changes/multi-third-party-acp-agents, agent-driver spec).
#[derive(Parser)]
pub struct AgentKindsArgs {
    #[command(subcommand)]
    pub cmd: AgentKindsCmd,
}

#[derive(Subcommand)]
pub enum AgentKindsCmd {
    /// List each configured agent kind with reachability + version.
    List(AgentKindsListArgs),
}

#[derive(Parser)]
pub struct AgentKindsListArgs {
    /// Path to the sebas config.toml. Default: `<SEBAS_HOME>/config.toml`.
    #[arg(short = 'c', long)]
    pub config: Option<String>,

    /// Output the raw `AgentKindInfo` list as JSON instead of the table.
    #[arg(long)]
    pub json: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 单进程入口（lean-workbench-phase1 2.1）：不带子命令 = 工作台，`cmd`
    /// 为 `None`（main 走 `run_workbench`）。
    #[test]
    fn bare_invocation_has_no_subcommand() {
        let cli = Cli::try_parse_from(["sebas"]).expect("bare `sebas` must parse");
        assert!(cli.cmd.is_none(), "无子命令必须落到工作台");
        assert!(cli.config.is_none());
        assert!(cli.host.is_none());
        assert!(cli.port.is_none());
    }

    /// 顶层 `-c/--config` 在二进制名之后、无子命令时接受（D1）。
    #[test]
    fn top_level_config_flag_parses_before_no_subcommand() {
        let cli = Cli::try_parse_from(["sebas", "-c", "x.toml"]).expect("-c must parse");
        assert!(cli.cmd.is_none());
        assert_eq!(cli.config.as_deref(), Some("x.toml"));

        let cli =
            Cli::try_parse_from(["sebas", "--config", "y.toml"]).expect("--config must parse");
        assert_eq!(cli.config.as_deref(), Some("y.toml"));
    }

    /// 顶层 `--host` / `--port` 解析（缺省由 `resolve_bind_address` 回退）。
    #[test]
    fn top_level_host_port_flags_parse() {
        let cli = Cli::try_parse_from([
            "sebas", "-c", "x.toml", "--host", "0.0.0.0", "--port", "9877",
        ])
        .expect("--host/--port must parse");
        assert_eq!(cli.host.as_deref(), Some("0.0.0.0"));
        assert_eq!(cli.port, Some(9877));
    }

    /// 缺省 bind 地址 = `127.0.0.1:9797`（D1；与旧 `--webui-host/--webui-port` 同值）。
    #[test]
    fn default_bind_address_is_loopback_9797() {
        let webui = sebas::config::ServiceWebUiConfig::default();
        assert_eq!(
            resolve_bind_address(None, None, &webui),
            ("127.0.0.1".to_string(), 9797)
        );
    }

    /// 显式旗标赢过配置；配置赢过内置缺省（spec「retained keys keep their
    /// effect」——`[service.webui] host/port` 仍是保留键）。
    #[test]
    fn bind_address_precedence_flag_over_config_over_default() {
        let webui = sebas::config::ServiceWebUiConfig {
            host: "10.0.0.5".into(),
            port: 8123,
            ..Default::default()
        };

        assert_eq!(
            resolve_bind_address(None, None, &webui),
            ("10.0.0.5".to_string(), 8123),
            "缺省旗标回退配置"
        );
        assert_eq!(
            resolve_bind_address(Some("0.0.0.0"), Some(9877), &webui),
            ("0.0.0.0".to_string(), 9877),
            "显式旗标赢过配置"
        );
        // 空白 host 视同未配置（与全仓空值语义一致）。
        assert_eq!(
            resolve_bind_address(Some("   "), None, &webui).0,
            "10.0.0.5".to_string()
        );
    }

    /// 显式 `-c` 原样保留（spec「explicit flag wins」；home 缺省由
    /// `resolve_config` 的 env 分支承担，不在单测里改进程 env）。
    #[test]
    fn explicit_config_flag_is_preserved_verbatim() {
        let cli = Cli::try_parse_from(["sebas", "-c", "./config.toml"]).expect("must parse");
        assert!(cli.cmd.is_none());
        assert_eq!(resolve_config(&cli.config), "./config.toml");
    }

    /// 保留子命令照常解析（run / fake-provider / agent-kinds / skills / auth）。
    #[test]
    fn retained_subcommands_still_parse() {
        let cli = Cli::try_parse_from(["sebas", "run", "-c", "x.toml"])
            .expect("`sebas run -c x.toml` must parse");
        let Some(Cmd::Run(args)) = cli.cmd else {
            panic!("expected Run subcommand");
        };
        assert_eq!(args.config.as_deref(), Some("x.toml"));
        assert!(args.host.is_none());
        assert!(args.port.is_none());
        assert!(!args.allow_non_loopback_bind);

        let cli = Cli::try_parse_from([
            "sebas",
            "fake-provider",
            "--listen",
            "127.0.0.1:9999",
            "--scenario",
            "/tmp/s.json",
            "--journal",
            "/tmp/j.jsonl",
        ])
        .expect("`sebas fake-provider …` must parse");
        let Some(Cmd::FakeProvider(args)) = cli.cmd else {
            panic!("expected FakeProvider subcommand");
        };
        assert_eq!(args.listen, "127.0.0.1:9999");
        assert_eq!(args.scenario.as_deref(), Some("/tmp/s.json"));
        assert_eq!(args.journal.as_deref(), Some("/tmp/j.jsonl"));

        let cli = Cli::try_parse_from(["sebas", "agent-kinds", "list", "-c", "x.toml"])
            .expect("`sebas agent-kinds list` must parse");
        let Some(Cmd::AgentKinds(args)) = cli.cmd else {
            panic!("expected AgentKinds subcommand");
        };
        let AgentKindsCmd::List(list) = args.cmd;
        assert_eq!(list.config.as_deref(), Some("x.toml"));
        assert!(!list.json);

        let cli = Cli::try_parse_from(["sebas", "skills", "list"]).expect("must parse");
        let Some(Cmd::Skills(args)) = cli.cmd else {
            panic!("expected Skills subcommand");
        };
        assert!(matches!(args.cmd, SkillsCmd::List));
    }

    /// `--allow-non-loopback-bind` 解析（restore-webui-auth 4.2/D6）：缺省
    /// false；给出后为 true，且不吞掉子命令。
    #[test]
    fn allow_non_loopback_bind_flag_parses() {
        let cli = Cli::try_parse_from(["sebas"]).expect("bare `sebas` must parse");
        assert!(!cli.allow_non_loopback_bind, "缺省不得放行非 loopback 绑定");

        let cli = Cli::try_parse_from(["sebas", "--allow-non-loopback-bind"])
            .expect("`sebas --allow-non-loopback-bind` must parse");
        assert!(cli.allow_non_loopback_bind);
        assert!(cli.cmd.is_none(), "旗标不得带出子命令");

        let cli = Cli::try_parse_from([
            "sebas",
            "--allow-non-loopback-bind",
            "--host",
            "0.0.0.0",
            "auth",
            "list",
        ])
        .expect("旗标必须能与子命令共存");
        assert!(cli.allow_non_loopback_bind);
        assert!(matches!(cli.cmd, Some(Cmd::Auth(_))));
    }

    /// `auth` 组三动词各自可出（restore-webui-auth 4.1；auth-cli spec
    /// 「auth 组命令形态」），用户名是位置参数。
    #[test]
    fn auth_group_parses_all_three_verbs() {
        let cli = Cli::try_parse_from([
            "sebas",
            "auth",
            "add",
            "alice",
            "--role",
            "viewer",
            "--password",
            "pw",
        ])
        .expect("`sebas auth add` must parse");
        let Some(Cmd::Auth(args)) = cli.cmd else {
            panic!("expected Auth subcommand");
        };
        let AuthCmd::Add {
            username,
            role,
            password,
            password_stdin,
        } = args.cmd
        else {
            panic!("expected Add subcommand");
        };
        assert_eq!(username, "alice");
        assert_eq!(role.as_deref(), Some("viewer"));
        assert_eq!(password.as_deref(), Some("pw"));
        assert!(!password_stdin);

        let cli = Cli::try_parse_from(["sebas", "auth", "passwd", "alice", "--password-stdin"])
            .expect("`sebas auth passwd` must parse");
        let Some(Cmd::Auth(args)) = cli.cmd else {
            panic!("expected Auth subcommand");
        };
        let AuthCmd::Passwd {
            username,
            password,
            password_stdin,
        } = args.cmd
        else {
            panic!("expected Passwd subcommand");
        };
        assert_eq!(username, "alice");
        assert!(password.is_none());
        assert!(password_stdin);

        let cli =
            Cli::try_parse_from(["sebas", "auth", "list"]).expect("`sebas auth list` must parse");
        assert!(matches!(cli.cmd, Some(Cmd::Auth(a)) if matches!(a.cmd, AuthCmd::List)));

        // 用户名位置参数必填：缺了就是 clap 解析错误。
        assert!(Cli::try_parse_from(["sebas", "auth", "add"]).is_err());
        assert!(Cli::try_parse_from(["sebas", "auth", "passwd"]).is_err());
        // `auth` 已是真实子命令：不再吞尾随参数（隐藏桩退役）。
        assert!(Cli::try_parse_from(["sebas", "auth", "bogus"]).is_err());
    }

    /// auth-cli spec「来源互斥报错」：clap 层即拒绝（参数错误非零退出）。
    #[test]
    fn auth_password_sources_conflict_at_parse_level() {
        assert!(
            Cli::try_parse_from([
                "sebas",
                "auth",
                "add",
                "alice",
                "--password",
                "pw",
                "--password-stdin"
            ])
            .is_err(),
            "--password 与 --password-stdin 必须互斥"
        );
        assert!(
            Cli::try_parse_from([
                "sebas",
                "auth",
                "passwd",
                "alice",
                "--password",
                "pw",
                "--password-stdin"
            ])
            .is_err(),
            "passwd 上同样互斥"
        );
    }

    /// auth-cli spec「passwd 拒绝 --role」：参数层即拒（角色调整归 WebUI
    /// root 管理面）。
    #[test]
    fn auth_passwd_rejects_role_at_parse_level() {
        assert!(
            Cli::try_parse_from(["sebas", "auth", "passwd", "alice", "--role", "admin"]).is_err(),
            "passwd 不得接受 --role"
        );
    }

    /// 14 个已删子命令全部解析为隐藏桩（`cli_name` 逐字点名），且尾随参数
    /// （含 `--flag`）被 `RemovedArgs` 全收——不会落到 clap 的 unknown-argument。
    /// `auth` 已随 restore-webui-auth 4.2 回到真实子命令，`run` 已恢复为启动
    /// 工作台的真实子命令——两者都不再是桩。
    #[test]
    fn removed_subcommands_parse_as_hidden_stubs() {
        const REMOVED: [&str; 14] = [
            "ctl",
            "control",
            "status",
            "services",
            "update",
            "service",
            "core",
            "webui",
            "router",
            "im",
            "node-link",
            "feishu",
            "record",
            "replay",
        ];
        for name in REMOVED {
            let cli = Cli::try_parse_from(["sebas", name])
                .unwrap_or_else(|e| panic!("`sebas {name}` must parse as a stub: {e}"));
            let cmd = cli.cmd.expect("stub subcommand present");
            assert_eq!(cmd.cli_name(), name, "stub must name `{name}`");
        }

        // 尾随参数（含形似 flag 的）全收：`sebas ctl --foo bar`。
        let cli = Cli::try_parse_from(["sebas", "ctl", "--foo", "bar"])
            .expect("`sebas ctl --foo bar` must parse");
        let Some(Cmd::Ctl(args)) = cli.cmd else {
            panic!("expected Ctl stub");
        };
        assert_eq!(args.rest, vec!["--foo".to_string(), "bar".to_string()]);

        // 旧形态的参数也全收：`sebas core --config x.toml`。
        let cli = Cli::try_parse_from(["sebas", "core", "--config", "x.toml"])
            .expect("`sebas core --config` must parse as a stub");
        let Some(Cmd::Core(args)) = cli.cmd else {
            panic!("expected Core stub");
        };
        assert_eq!(
            args.rest,
            vec!["--config".to_string(), "x.toml".to_string()]
        );
    }

    /// `run` 是真实子命令：未知旗标按 clap 参数错误拒绝（旧 watchdog 形态的
    /// `--router` / `--debug` 已随二期移出，不再被静默吞掉）。
    #[test]
    fn run_rejects_unknown_flags() {
        for argv in [
            &["sebas", "run", "--foo", "bar"][..],
            &["sebas", "run", "--router"][..],
            &["sebas", "run", "--debug"][..],
        ] {
            assert!(
                Cli::try_parse_from(argv).is_err(),
                "`{}` must be a clap error",
                argv.join(" ")
            );
        }
    }

    /// `run` 子命令级旗标与顶层合并：子命令级显式值优先，缺席回退顶层，
    /// 布尔旗标取或。
    #[test]
    fn run_flags_merge_over_top_level() {
        let cli = Cli::try_parse_from([
            "sebas",
            "-c",
            "top.toml",
            "--host",
            "10.0.0.1",
            "--port",
            "1111",
            "run",
            "-c",
            "sub.toml",
            "--allow-non-loopback-bind",
        ])
        .expect("`sebas -c top.toml … run -c sub.toml …` must parse");
        let top = WorkbenchArgs {
            config: cli.config.clone(),
            host: cli.host.clone(),
            port: cli.port,
            allow_non_loopback_bind: cli.allow_non_loopback_bind,
        };
        let Some(Cmd::Run(args)) = cli.cmd else {
            panic!("expected Run subcommand");
        };
        assert_eq!(
            args.merged(top),
            WorkbenchArgs {
                config: Some("sub.toml".to_string()),
                host: Some("10.0.0.1".to_string()),
                port: Some(1111),
                allow_non_loopback_bind: true,
            },
            "子命令级 -c 赢；缺席的 --host/--port 回退顶层；布尔取或"
        );

        // 两处都不给 = 全缺席（缺省由消费点解析）。
        let cli = Cli::try_parse_from(["sebas", "run"]).expect("`sebas run` must parse");
        let Some(Cmd::Run(args)) = cli.cmd else {
            panic!("expected Run subcommand");
        };
        assert_eq!(
            args.merged(WorkbenchArgs::default()),
            WorkbenchArgs::default()
        );
    }
}
