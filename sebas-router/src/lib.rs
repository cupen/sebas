//! router crate：LLM provider router（Anthropic/OpenAI 双协议面纯透传路由）。
//!
//! - Task 1：crate 骨架与 `[router]` 配置模型（`config`/`proto`/`error`）。
//! - Task 2：axum server 启动骨架（`server`：`/healthz` + placeholder fallback）。
//!
//! 协议嗅探、路由、透传引擎、鉴权/用量统计见后续任务。
//!
//! 设计文档：openspec/specs/router-core/spec.md
//!
//! edition 2024：let-chains 可用（`if let A = b && cond`）。

pub mod access_log;
pub mod admin;
pub mod auth;
pub mod config;
pub mod core_channel;
pub mod debug;
pub mod error;
pub mod hot_reload;
pub mod key_resolver;
pub mod metrics;
pub mod proto;
pub mod proxy;
pub mod rate_limit;
pub mod routing;
pub mod server;
pub mod sse;
pub mod usage;
/// usage 时序聚合查询（add-usage-statistics）：纯查询面——参数解析、
/// 桶切分纯函数与参数化 SQL（零新表、零后台任务）。
pub mod usage_query;

// lean-workbench-phase1 D4：工作台/测试所需的 provider 与模型定义已迁往
// `sebas-provider`。此处原位再导出模块路径，router 内部与既有测试零改动；
// 该 crate 删除后这些路径随之消失。
pub use sebas_provider::{agent_loop, anthropic_wire, fake_provider, models, probe, test_provider};

#[cfg(test)]
pub(crate) mod test_util {
    //! 跨模块共享的测试串行锁。`RouterConfig::parse` 读进程 env
    //! （SEBAS_ROUTER_LISTEN），任何 set/remove 这些 env 的测试都必须持有
    //! 同一把锁——历史上 config.rs 与 debug.rs 各持一把 Mutex 产生跨模块
    //! 竞态（flake）。（`SEBAS_ROUTER_PROVIDER_OVERLAY` 已随
    //! retire-legacy-state-json 3.5 退休，不再是竞态源。）
    use std::sync::Mutex;

    pub static CONFIG_ENV_LOCK: Mutex<()> = Mutex::new(());

    pub fn lock_config_env() -> std::sync::MutexGuard<'static, ()> {
        CONFIG_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
}
