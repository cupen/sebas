//! 编译期构建信息（add-about-build-info）。
//!
//! `build.rs` 以 chrono 格式化 UTC 编译时刻注入 `BUILD_TIME`（分钟精度），
//! git 分支与短 hash 由构建脚本在仓库内注入。这里只做 `option_env!` 兜底：
//! 脱离仓库/无 git 的构建如实显示 `unknown`，绝不阻塞启动。
//!
//! 本模块替代已随二期移出的 `src/upgrade.rs` 中的同名助手——About 面的
//! 数据来源不变，只是宿主模块随升级能力一起收敛。

/// 编译时刻（UTC，分钟精度；`build.rs` 注入）。
pub fn build_time() -> &'static str {
    option_env!("BUILD_TIME").unwrap_or("unknown")
}

/// Git 分支名（`--abbrev-ref`，`GIT_BRANCH` 编译期注入）。
pub fn git_branch() -> &'static str {
    option_env!("GIT_BRANCH").unwrap_or("unknown")
}

/// Git 短 hash（`--short`，`GIT_HASH` 编译期注入）。
pub fn git_hash() -> &'static str {
    option_env!("GIT_HASH").unwrap_or("unknown")
}
