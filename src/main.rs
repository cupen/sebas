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
        cmd,
    } = Cli::parse();

    match cmd {
        // ── 单进程入口（lean-workbench-phase1 D1/2.1）─────────────────────
        // 不带子命令 = 单进程工作台（原 `core --webui` 的进程内形态）。
        None => run_workbench(config, host, port).await,

        // ── 保留子命令 ───────────────────────────────────────────────────
        Some(Cmd::FakeProvider(args)) => {
            if let Err(e) = sebas::fake_provider_cmd::run(args.into()).await {
                // 生命周期子命令：ready 之前返回 Err（坏 scenario / bind 失败）
                // 即启动失败 → 75 + 摘要。
                startup_failure_exit(&e);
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
        Some(Cmd::AgentBench(args)) => {
            let record = args.record.as_deref().map(std::path::Path::new);
            let out =
                sebas_agent::bench::run(args.smoke, &args.tasks, record, args.debug, args.replay)
                    .await;
            print!("{}", out.dashboard());
            let failed = out.results.iter().any(|r| !r.passed);
            if failed {
                std::process::exit(1);
            }
            Ok(())
        }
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

        // ── 已移出二期的子命令：隐藏拒绝桩（D2/2.2）────────────────────
        // 保留子命令已在上面匹配；兜底只会拿到 16 个桩之一，打印一行指引后
        // 非零退出，不启动任何东西。
        Some(other) => removed_subcommand(other.cli_name()),
    }
}

/// 单进程工作台装配（lean-workbench-phase1 D1/2.1）：读配置 → 裁决 bind 地址
/// → 跑进程内的会话核心 + web UI（[`sebas::run::run`] 的 webui 恒开形态）。
///
/// 启动失败语义（single-process-workbench「Start-up failure is a plain
/// exit」/ cli-service 增量）：stderr 一行原因 + 普通非零退出——没有
/// EX_TEMPFAIL (75)、没有 `startup-failure:` 摘要行、不写任何 latch 文件。
async fn run_workbench(
    config: Option<String>,
    host: Option<String>,
    port: Option<u16>,
) -> anyhow::Result<()> {
    // unify-sebas-home D3：`-c` 缺席在消费点解析为 `<SEBAS_HOME>/config.toml`。
    let config_path = cli::resolve_config(&config);
    // 配置文件不可读/缺失 = env-only bootstrap（cli-service「Env-only
    // bootstrap for core」）：空 TOML 走默认值，凭据仍可经 env 覆盖。
    let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
    let cfg = match sebas::config::Config::parse(&raw) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("error: {e:?}");
            std::process::exit(1);
        }
    };

    // bind 地址：显式 `--host/--port` > `[service.webui] host/port` > 缺省。
    let (bind_host, bind_port) =
        cli::resolve_bind_address(host.as_deref(), port, &cfg.service.webui);

    // `[router]` 段解析一次供既有装配使用（router 提供商模式随 2.3 退役；
    // 本 leg 只做入口收敛，不改装配语义）。
    let router_cfg = sebas_router::config::RouterConfig::parse(&raw).ok();

    if let Err(e) = sebas::run::run(
        cfg,
        raw,
        router_cfg,
        true, // webui 恒开（单进程，无 webui 的 core 没有客户端）
        bind_port,
        bind_host,
        config_path,
    )
    .await
    {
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

/// 生命周期子命令（fake-provider）的启动失败出口
/// （fail-fast-on-startup-errors 任务 1.1/1.2）：保留既有错误诊断输出，
/// 再把 `startup-failure: <原因>` 打成 stderr 最后一行、按需写入
/// `SEBAS_STARTUP_ERROR_FILE`，最后以 EX_TEMPFAIL (75) 退出。
fn startup_failure_exit<E: std::fmt::Debug + std::fmt::Display>(err: &E) -> ! {
    eprintln!("error: {err:?}");
    sebas::startup_failure::exit_startup_failure(&err.to_string());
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
