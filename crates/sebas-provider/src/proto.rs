//! 上游 provider 的 API 协议面（原 `sebas-router::proto` 的 `WireProtocol`）。
//!
//! 纯透传模式下决定请求/响应的格式归约（Anthropic 客户端走 Anthropic
//! provider，OpenAI 同理），不做协议转换。OpenAI 家族拆两档：`OpenAiChat`
//! （chat completions 及其余 OpenAI 端点）与 `OpenAiResponses`（Responses
//! API）——两者可指向 provider 的不同 base_url 槽位（见
//! `crate::config::ProviderConfig::url_for`），wire 格式仍同族。
//!
//! Renamed from `Protocol` to disambiguate from
//! `sebas_acp::claude::AgentProtocol` (which carries the same meaning but at the
//! agent→upstream seam, not the router→upstream seam).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireProtocol {
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
}

impl WireProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            WireProtocol::Anthropic => "anthropic",
            WireProtocol::OpenAiChat => "openai_chat",
            WireProtocol::OpenAiResponses => "openai_responses",
        }
    }

    /// OpenAI 家族（chat / responses）共用的判定：鉴权、错误形状、usage
    /// 提取在同族两档间一致。
    pub fn is_openai_family(self) -> bool {
        matches!(
            self,
            WireProtocol::OpenAiChat | WireProtocol::OpenAiResponses
        )
    }
}
