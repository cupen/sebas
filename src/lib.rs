//! sebas library crate: runtime modules shared by the CLI binary.

/// SEBAS_HOME / SEBAS_STATE_DIR 两个 env 变量的**测试互斥锁**
/// （unify-sebas-home）：这两个变量被多个模块在测试里 set/remove（config
/// 缺省、upgrade 缺省、watchdog PinnedEnv……），而 env 是进程全局的——
/// 并行用例必须共用这一把锁，否则 A 用例 set、B 用例 restore 会互相踩。
/// 同 crate 的单元测试（lib 目标）用 [`crate::home_env_test_lock`]；
/// bin 目标（main.rs tests）是独立进程，自持锁即可。
#[cfg(test)]
pub fn home_env_test_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    &LOCK
}

pub mod agent_backend;
pub mod agent_kinds;
/// Agent 目录的 store 侧 glue（add-agent-settings-and-session-titles）：
/// config 种子导入、spawn 动态解析与注册表登记。
pub mod agent_store;
/// `sebas auth` 命令行面（restore-webui-auth 4.1）：WebUI 账户库的建户 /
/// 改密 / 只读列表，env-only 路径（`SEBAS_WEBUI_AUTH_DB`），不读 config.toml。
pub mod auth_cmd;
/// 会话自动标题的触发编排（add-agent-settings-and-session-titles 6.2）。
pub mod auto_title;
/// 编译期构建信息（add-about-build-info）：About 面的 version / build_time /
/// git 字段的唯一定义处。随 `[service.webui]` 一起保留，独立于已删的
/// 看门狗/升级模块。
pub mod build_info;
pub mod config;
mod dispatch;
pub mod error;
pub mod fake_provider_cmd;
pub mod native_dispatch_bridge;
pub mod provider;
/// 内置 `sebas` 内核的 provider 注册表解析（端点 / 凭据 / 模型面与可用性）。
pub mod provider_resolution;
/// 内置 `sebas` 内核装配面的**活** provider 槽位（注册表在进程启动后变化
/// 时整体替换，可用性与 spawn 同源）。
pub(crate) mod provider_slot;
pub mod run;
pub mod sebas_state;
mod session_boot;
/// `sebas shell` — 运行中工作台的 CLI 控制面板（add-shell-cli；纯 HTTP
/// 客户端：零进程生命周期、零状态库、零落盘）。
pub mod shell_cmd;
/// 操作者级 skill 仓 + 多 backend 方言投影（add-agent-skills）。
pub mod skills;
/// `sebas skills` 命令行面（add-agent-skills 4.1–4.4；core 逻辑在
/// [`skills`]，这里是薄壳）。
pub mod skills_cmd;
/// 本地回合用量账本（add-local-usage-statistics：usage_local.db 的行 struct、
/// 单写 sink、双算规避门控与 source 三口径查询编排）。
pub mod usage_local;
