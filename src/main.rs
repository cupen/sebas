mod cli;

use clap::Parser;
use cli::{AgentKindsCmd, Cli, Cmd};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // reqwest 0.12 链路启用 rustls/aws-lc-rs，openlark(reqwest 0.13) 链路启用
    // rustls/ring；两个 feature 同时存在时 rustls 拒绝自动选择 provider，
    // TLS 初始化即 panic（im 连飞书 WS 必炸）。所有子进程都从本二进制派生，
    // 在入口统一显式选定即可全覆盖。
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let Cli {
        config,
        host,
        port,
        allow_non_loopback_bind,
        cmd,
    } = Cli::parse();

    let top = cli::WorkbenchArgs {
        config,
        host,
        port,
        allow_non_loopback_bind,
    };

    match cmd {
        // ── 单进程入口（lean-workbench-phase1 D1/2.1）─────────────────────
        // 不带子命令 = 单进程工作台（原 `core --webui` 的进程内形态）。
        None => run_workbench(top).await,

        // ── `run`：同一入口的子命令形态（历史入口名，脚本/进程管理器沿用）──
        Some(Cmd::Run(args)) => run_workbench(args.merged(top)).await,

        // ── 保留子命令 ───────────────────────────────────────────────────
        Some(Cmd::FakeProvider(args)) => {
            if let Err(e) = sebas::fake_provider_cmd::run(args.into()).await {
                // 启动失败语义（lean-workbench-phase1 D8）：stderr 一行原因 +
                // 普通非零退出——没有 EX_TEMPFAIL (75)、没有 latch 文件。
                eprintln!("error: {e:?}");
                std::process::exit(1);
            }
            Ok(())
        }
        Some(Cmd::AgentKinds(args)) => match args.cmd {
            AgentKindsCmd::List(list) => {
                if let Err(e) = sebas::agent_kinds::run(sebas::agent_kinds::ListArgs {
                    config: cli::resolve_config(&list.config),
                    json: list.json,
                })
                .await
                {
                    eprintln!("error: {e:?}");
                    std::process::exit(1);
                }
                Ok(())
            }
        },
        Some(Cmd::Skills(args)) => {
            // 一次性管理命令（非服务）：失败按普通错误退出 1。
            let args = sebas::skills_cmd::SkillsArgs {
                config: cli::resolve_config(&args.config),
                cmd: match args.cmd {
                    cli::SkillsCmd::List => sebas::skills_cmd::SkillsCmd::List,
                    cli::SkillsCmd::Add { source } => sebas::skills_cmd::SkillsCmd::Add { source },
                    cli::SkillsCmd::Remove { name } => {
                        sebas::skills_cmd::SkillsCmd::Remove { name }
                    }
                    cli::SkillsCmd::Sync => sebas::skills_cmd::SkillsCmd::Sync,
                },
            };
            if let Err(e) = sebas::skills_cmd::run(args) {
                eprintln!("error: {e:?}");
                std::process::exit(1);
            }
            Ok(())
        }
        Some(Cmd::Auth(args)) => {
            // 一次性管理命令（非服务）：失败按普通错误退出 1。**不读
            // config.toml**（用户库路径 env-only：`SEBAS_WEBUI_AUTH_DB`），
            // 不要求运行中实例，不碰任何 provider 凭据。
            let cmd = match args.cmd {
                cli::AuthCmd::Add {
                    username,
                    role,
                    password,
                    password_stdin,
                } => sebas::auth_cmd::AuthCmd::Add {
                    username,
                    role,
                    password,
                    password_stdin,
                },
                cli::AuthCmd::Passwd {
                    username,
                    password,
                    password_stdin,
                } => sebas::auth_cmd::AuthCmd::Passwd {
                    username,
                    password,
                    password_stdin,
                },
                cli::AuthCmd::List => sebas::auth_cmd::AuthCmd::List,
            };
            if let Err(e) = sebas::auth_cmd::run(sebas::auth_cmd::AuthArgs { cmd }) {
                eprintln!("error: {e:?}");
                std::process::exit(1);
            }
            Ok(())
        }

        Some(Cmd::Shell(args)) => {
            // 一次性客户端（非服务）：动词自持退出码语义（0/1/2/3/4/5/6），
            // 绝不启动工作台、绝不拉起任何子进程。
            let code = sebas::shell_cmd::run(args).await;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }

        // ── 已移出二期的子命令：隐藏拒绝桩（D2/2.2）────────────────────
        // 保留子命令已在上面匹配；兜底只会拿到 14 个桩之一（`run` 与 `auth`
        // 已回到真实子命令），打印一行指引后非零退出，不启动任何东西。
        Some(other) => removed_subcommand(other.cli_name()),
    }
}

/// 单进程工作台装配（lean-workbench-phase1 D1/2.1）：读配置 → 裁决 bind 地址
/// → 跑进程内的会话核心 + web UI（[`sebas::run::run`] 的 webui 恒开形态）。
///
/// 顶层旗标与 `run` 子命令级旗标已在调用点合并成 [`cli::WorkbenchArgs`]。
///
/// 启动失败语义（single-process-workbench「Start-up failure is a plain
/// exit」/ cli-service 增量）：stderr 一行原因 + 普通非零退出——没有
/// EX_TEMPFAIL (75)、没有 `startup-failure:` 摘要行、不写任何 latch 文件。
async fn run_workbench(args: cli::WorkbenchArgs) -> anyhow::Result<()> {
    // unify-sebas-home D3：`-c` 缺席在消费点解析为 `<SEBAS_HOME>/config.toml`。
    let config_path = cli::resolve_config(&args.config);
    // 配置文件不可读/缺失 = env-only bootstrap（cli-service「Env-only
    // bootstrap for core」）：空 TOML 走默认值，凭据仍可经 env 覆盖。
    let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
    let mut cfg = match sebas::config::Config::parse(&raw) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("error: {e:?}");
            std::process::exit(1);
        }
    };

    // `--allow-non-loopback-bind`（restore-webui-auth D6）：旗标等价于配置键
    // `[service.webui] allow_non_loopback_bind = true`——解析完配置后落到
    // 配置上，绑定闸（`sebas::run`）按同一个键执法。
    if args.allow_non_loopback_bind {
        cfg.service.webui.allow_non_loopback_bind = true;
    }

    // bind 地址：显式 `--host/--port` > `[service.webui] host/port` > 缺省。
    let (bind_host, bind_port) =
        cli::resolve_bind_address(args.host.as_deref(), args.port, &cfg.service.webui);

    if let Err(e) = sebas::run::run(cfg, raw, bind_port, bind_host).await {
        // 单进程：start-up failure 是普通非零退出。
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
    Ok(())
}

/// 已移出二期的子命令统一出口（D2/2.2）：一行指引，非零退出，不启动任何
/// 服务。名字逐字回显，从旧版本升级的操作者据此改到无参数的 `sebas`。
fn removed_subcommand(name: &str) -> ! {
    eprintln!(
        "error: `sebas {name}` is unavailable in this phase; run `sebas` with no arguments to start the workbench"
    );
    std::process::exit(1);
}

impl From<cli::FakeProviderArgs> for sebas::fake_provider_cmd::FakeProviderArgs {
    fn from(a: cli::FakeProviderArgs) -> Self {
        Self {
            listen: a.listen,
            scenario: a.scenario,
            journal: a.journal,
        }
    }
}
