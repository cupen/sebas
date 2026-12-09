//! 上游 provider 的 API 协议面（原 `sebas-router::proto` 的 `WireProtocol`）。
//!
//! 工作台内核只拨 Anthropic Messages；这里保留的 OpenAI 两档**只服务
//! `sebas fake-provider`**（按请求路径归约应答形状，让场景模型的错误面在
//! OpenAI 家族下也有对应形状），不再是 provider 行上的可配项。
//!
//! Renamed from `Protocol` to disambiguate from
//! `sebas_acp::AgentProtocol` (which carries the same meaning but at the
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
