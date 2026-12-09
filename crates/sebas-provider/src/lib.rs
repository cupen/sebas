//! `sebas-provider` — 工作台使用的模型目录与 provider 定义（lean-workbench-phase1 D4）。
//!
//! 本 crate 承接原 `sebas-router` 中与**网关运行**无关、但工作台与测试基础设施
//! 需要的那部分：
//!
//! - [`models`]：静态模型能力表与 provider 模型条目（`ModelEntry` / 能力标记）；
//! - [`config`]：内置 provider preset 表与顶层 `[provider.*]` 定义类型
//!   （`ProviderConfig` / `ProviderPreset` / `parse_provider_seeds`）；
//! - [`proto`]：上游协议面 `WireProtocol`（provider base_url 槽位选择共用）；
//! - [`probe`]：`/v1/models` 一次性抓取；
//! - [`anthropic_wire`] / [`agent_loop`] / [`test_provider`] / [`fake_provider`]：
//!   `sebas fake-provider` 假上游与 `test/<scenario>` 场景模型；
//! - [`sse`]：场景响应流式计量所需的 `UsageInfo`。
//!
//! router 运行配置（listen / 地址 / 鉴权 / 限流 / 用量库）**不在这里**——它留在
//! `sebas-router` 直到该 crate 删除。本 crate 不依赖任何角色 crate（根二进制、
//! webui、dispatch），也不依赖持久层 runtime。

#![forbid(unsafe_code)]

pub mod agent_loop;
/// Anthropic `/v1/messages` 响应形状构造（test_provider 与 fake_provider 共用）。
///
/// 实现住在叶子 crate `sebas-llm`（own-sebas-agent 2.1/D3：供应商协议只此
/// 一份）；此处原位再导出，既有 `sebas_provider::anthropic_wire` 路径不变。
pub use sebas_llm::wire as anthropic_wire;
pub mod config;
/// `sebas fake-provider`：本地 Anthropic 线协议假上游（fake-provider-upstream）。
pub mod fake_provider;
/// 进程内 fake provider 客户端：零进程、零端口、零凭据（fake-provider-inprocess）。
pub mod inprocess;
pub mod models;
pub mod probe;
/// 上游 provider 的 API 协议面（原 `sebas-router::proto` 的 `WireProtocol`）。
pub mod proto;
/// SSE 增量计量类型（原 `sebas-router::sse::UsageInfo`）。
pub mod sse;
pub mod test_provider;
