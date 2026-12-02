//! 独立 webui 进程形态已随单进程化退役（lean-workbench-phase1 D1/D8）：
//! `sebas webui` 成为隐藏拒绝桩，工作台由无子命令的 `sebas` 进程内承载。
//!
//! 这里只保留 IM 子进程复用的 tracing 初始化入口——`sebas im` 同样是已移出
//! 二期的桩，但 `src/im_cmd.rs` 仍在编译单元里引用它。独立 webui 的服务
//! 装配（鉴权引导、控制面 admin 适配、core 会话通道客户端）整体删除。

/// 供 IM 子进程装配复用的 tracing 初始化（`RUST_LOG` / `--log-level`）。
///
/// 名字保留以防 `src/im_cmd.rs` 的调用点漂移；实现与工作台一致。
pub fn init_tracing_for_im(log_filter: Option<&str>) {
    init_tracing(log_filter);
}

fn init_tracing(log_filter: Option<&str>) {
    use tracing_subscriber::{EnvFilter, fmt};
    // `--log-level` 显式给出时优先于 RUST_LOG；两者皆缺省退默认 info。
    let filter = match log_filter {
        Some(f) => EnvFilter::try_new(format!("{f}{}", crate::config::LOG_FILTER_QUIET))
            .unwrap_or_else(|_| EnvFilter::new(crate::config::DEFAULT_LOG_FILTER)),
        None => EnvFilter::try_from_env("RUST_LOG")
            .unwrap_or_else(|_| EnvFilter::new(crate::config::DEFAULT_LOG_FILTER)),
    };
    let _ = fmt().with_env_filter(filter).try_init();
}
