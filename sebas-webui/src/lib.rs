//! WebUI for the sebas daemon: JSON HTTP API, WebSocket realtime channel,
//! and the embedded single-page-application console.

pub mod admin;
pub mod admin_auth;
pub mod agent_install;
pub mod agent_kinds;
pub mod api;
pub mod archive;
pub mod assets;
pub mod auth;
pub mod beads_client;
pub mod events;
pub mod fs;
pub mod models;
pub mod projects;
pub mod rbac;
pub mod routes;
pub mod server;
pub mod session_backend;
pub mod skills;
pub mod task_events;
pub mod task_hook;
pub mod task_routes;
pub mod user_store;
pub mod web_adapter;
pub mod ws_rpc;

#[doc(hidden)]
pub use server::WebUiState;
pub use server::{
    BuildInfo, build_router, build_router_with_admin_adapter,
    build_router_with_agent_kind_provider, build_router_with_auth, build_router_with_skills, run,
    run_with_admin_adapter, run_with_admin_adapter_and_auth,
};
pub use session_backend::{Reachability, SessionBackend, SessionRejection};

/// 进程级 env 的**全库唯一**测试串行锁（lib 目标）。
///
/// `SEBAS_HOME` / `SEBAS_STATE_DIR` / `SEBAS_ARCHIVE_PATH` 等变量是进程
/// 全局的：各测试模块若各持私有锁，仍会跨模块并发踩踏（r2-fix4 的真实
/// flake：archive 用例钉 `SEBAS_STATE_DIR`，api 用例同时在变同一变量）。
/// 所有写 env 的用例（archive / server / api / user_store）统一走这把锁。
/// 获取处容忍毒锁——一个用例断言失败不应连坐邻居。
#[cfg(test)]
pub(crate) mod test_env {
    use std::ffi::OsString;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(crate) fn lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 进程 env 的一次性写入守卫：Drop 还原进入前的值（panic 展开也还原，
    /// 不把半截 env 留给后续用例）。
    pub(crate) struct EnvVar {
        name: &'static str,
        prev: Option<OsString>,
    }

    impl EnvVar {
        pub(crate) fn set(name: &'static str, value: Option<&str>) -> Self {
            let prev = std::env::var_os(name);
            // SAFETY: 调用方持有 test_env::lock()。
            unsafe {
                match value {
                    Some(v) => std::env::set_var(name, v),
                    None => std::env::remove_var(name),
                }
            }
            Self { name, prev }
        }
    }

    impl Drop for EnvVar {
        fn drop(&mut self) {
            // SAFETY: 调用方持有 test_env::lock()。
            unsafe {
                match &self.prev {
                    Some(v) => std::env::set_var(self.name, v),
                    None => std::env::remove_var(self.name),
                }
            }
        }
    }
}
