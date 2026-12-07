//! 权限策略（design N1）：三层判定 + 交互审批 + 四档控制面模式映射 + fail-closed。
//!
//! 判定顺序：静态 deny > 会话精确签名 allowlist > 静态 allow > 内置默认分类
//! （只读放行 / 破坏面 ask）。ask 无回答者 → 拒绝（fail-closed）；拒绝可经审批
//! 人一次性升级重试（带理由，仅放行一次）。
//!
//! **模式只决定问不问，不决定隔不隔离**（design D11）：策略分级与 bash 沙箱在
//! 四档模式下都仍在；`ask` 全问、`edit` 放行文件改写、`allow`/`auto` 不问。
//! 运行时切模式对后续门控咨询立即生效（[`Policy::mode`] 每次现读）。
//!
//! 一个文件一个主类型（design D8）：规则 / 配置 / 判定 / 请求 / 门 trait / 审批枢纽 /
//! 风险分类 / 引擎各居一文件，本 `mod.rs` 只做模块声明与再导出。

mod approver;
mod config;
mod decision;
mod engine;
mod gate;
mod request;
mod risk;
mod rule;

pub mod sandbox;

pub use approver::ApproverHub;
pub use config::PolicyConfig;
pub use decision::PolicyDecision;
pub use engine::PolicyEngine;
pub use gate::{Policy, gate_category, mode_asks};
pub use request::PermissionRequest;
pub use risk::bash_probably_readonly;
pub(crate) use risk::{DANGEROUS_HEADS, DANGEROUS_PATTERNS};
pub use rule::ToolRule;
pub use sandbox::{SandboxMode, SandboxProfile};
pub use sebas_domain::vocabulary::PermissionDecision;

#[cfg(test)]
mod tests;
