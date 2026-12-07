//! 内置 `sebas` 内核装配面的**活** provider 槽位。
//!
//! 装配（[`crate::agent_backend::KernelAssembly`]）在进程启动时按 provider
//! 注册表解析一次；操作者随后经 `POST /api/providers` 注册 provider 时，槽位
//! 必须能被**整体替换**，否则 `/api/summary` 报告可达、`POST /api/sessions`
//! 却按启动时的空注册表拒绝（own-sebas-agent 5.4：可用性与 spawn 同源）。
//!
//! 槽位只承载「当前可服务内核的 provider」这一概念：`llm` 客户端、模型面、
//! 默认模型与不可达 cause 同时整体更新——绝无半新半旧的中间态。

use crate::provider_resolution::{ResolvedProvider, SEBAS_NO_PROVIDER_CAUSE};
use sebas_llm::{LlmClient, LlmError, LlmEvent, LlmRequest, LlmTurn};
use std::sync::Arc;

/// provider 槽位的来源：决定 [`crate::agent_backend::KernelAssembly::refresh`]
/// 是否重读注册表。注入装配（测试、宿主自读注册表）绝不能被空注册表覆盖。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderSource {
    /// 从 provider 注册表装配：`refresh()` 重读注册表并写槽。
    Registry,
    /// 注入装配：`refresh()` 是无操作，槽位只由构造方写。
    Injected,
}

/// 当前可服务内核的 provider 快照（活槽，可整体替换）。
pub(crate) struct ProviderSlot {
    llm: Arc<dyn LlmClient>,
    /// 内核可供选择的模型 id 列表（provider 注册表的模型面）。
    available_models: Vec<String>,
    /// 默认模型 id：会话未显式选择时对所有 turn 生效。
    default_model: String,
    /// 不可达原因（操作者语言）；`None` = provider 已解析、可服务新会话。
    cause: Option<String>,
}

impl ProviderSlot {
    /// 未解析出 provider 的死槽：占位客户端 + 操作者语言 cause。任何调用都
    /// 以 terminal 错误失败；生产路径调不到它——`spawn` 先按 cause 拒绝。
    pub(crate) fn unavailable() -> Self {
        Self {
            llm: Arc::new(DeadLlmClient),
            available_models: Vec::new(),
            default_model: String::new(),
            cause: Some(SEBAS_NO_PROVIDER_CAUSE.to_string()),
        }
    }

    /// 注入装配的槽：给定客户端与默认模型，模型面 = `[default_model]`。
    pub(crate) fn injected(llm: Arc<dyn LlmClient>, default_model: String) -> Self {
        Self {
            llm,
            available_models: vec![default_model.clone()],
            default_model,
            cause: None,
        }
    }

    /// 从注册表解析结果构造：`None` → 死槽；`Some` → 该 provider 的客户端与
    /// 模型面（未声明模型时回退 `[default_model]`，与 `from_env` 的历史口径
    /// 一致）。
    pub(crate) fn resolved(resolved: Option<ResolvedProvider>) -> Self {
        let Some(provider) = resolved else {
            return Self::unavailable();
        };
        let llm = provider.llm_client();
        let available_models = if provider.available_models.is_empty() {
            vec![provider.default_model.clone()]
        } else {
            provider.available_models
        };
        Self {
            llm,
            available_models,
            default_model: provider.default_model,
            cause: None,
        }
    }

    pub(crate) fn llm(&self) -> Arc<dyn LlmClient> {
        self.llm.clone()
    }

    pub(crate) fn available_models(&self) -> Vec<String> {
        self.available_models.clone()
    }

    pub(crate) fn default_model(&self) -> String {
        self.default_model.clone()
    }

    pub(crate) fn cause(&self) -> Option<String> {
        self.cause.clone()
    }
}

/// 无凭据时的占位 LLM 客户端：任何调用都以 terminal 错误失败。
/// 生产路径调不到它——`NativeAgentBackend::spawn` 先按
/// `unavailable_cause()` 拒绝；它的存在让"装配可建但不可用"的文档语义成立。
struct DeadLlmClient;

#[async_trait::async_trait]
impl LlmClient for DeadLlmClient {
    async fn stream_turn(
        &self,
        _req: &LlmRequest,
        _sink: &(dyn Fn(LlmEvent) + Send + Sync),
    ) -> Result<LlmTurn, LlmError> {
        Err(LlmError::terminal(SEBAS_NO_PROVIDER_CAUSE))
    }
}
