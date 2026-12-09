//! 协议族与端点形状：把「槽位 URL + 协议族 + 凭据」装配成出网客户端。
//!
//! 端点路径（`/v1/messages`、`/chat/completions`）只在这里拼；一次性调用
//! （[`CompletionClient`]）与流式调用（[`crate::LlmClient`]）共用同一套
//! 协议知识，调用方不再自拼 URL 或自选请求形状。

use crate::anthropic::{AnthropicCompletionClient, Auth};
use crate::openai::OpenAiChatCompletionClient;
use crate::{CompletionClient, LlmError, LlmErrorKind};
use std::sync::Arc;
use std::time::Duration;

/// 供应商协议族（决定端点路径、请求形状与鉴权头）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderProtocol {
    /// Anthropic Messages：`POST {base}/v1/messages`，`x-api-key` 头。
    Anthropic,
    /// OpenAI chat completions：`POST {base}/chat/completions`，bearer。
    OpenAiChat,
}

impl ProviderProtocol {
    /// 槽位 base_url → 完整端点（去掉末尾 `/`；与 probe 同规则）。
    pub fn endpoint(self, base_url: &str) -> String {
        let base = base_url.trim_end_matches('/');
        match self {
            ProviderProtocol::Anthropic => format!("{base}/v1/messages"),
            ProviderProtocol::OpenAiChat => format!("{base}/chat/completions"),
        }
    }

    /// 装配一次性调用的客户端：`timeout` 是整次请求（含响应体）的总上限。
    pub fn completion_client(
        self,
        endpoint: impl Into<String>,
        auth: Option<Auth>,
        timeout: Duration,
    ) -> Arc<dyn CompletionClient> {
        let endpoint = endpoint.into();
        match self {
            ProviderProtocol::Anthropic => {
                Arc::new(AnthropicCompletionClient::new(endpoint, auth, timeout))
            }
            ProviderProtocol::OpenAiChat => {
                Arc::new(OpenAiChatCompletionClient::new(endpoint, auth, timeout))
            }
        }
    }
}

/// 一次性调用共用的 HTTP 客户端（总超时）。
pub(crate) fn completion_http(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .unwrap_or_default()
}

/// 非 2xx 响应 → 具名类别（错误正文只截断带上游文案）。
///
/// `pub`：进程内 fake 上游（`sebas-provider`）注入错误时必须走**同一套**分类
/// 与文案，否则 HTTP 假上游与进程内假上游的失败呈现会漂移。
pub fn status_error(status: reqwest::StatusCode, body: String) -> LlmError {
    let kind = match status.as_u16() {
        401 | 403 => LlmErrorKind::Authentication,
        429 => LlmErrorKind::RateLimited,
        500..=599 => LlmErrorKind::UpstreamServer,
        _ => LlmErrorKind::RequestRejected,
    };
    LlmError::new(
        kind,
        format!(
            "HTTP {status}: {}",
            body.chars().take(500).collect::<String>()
        ),
    )
}

/// 传输层失败 → 网络类别（请求与凭据不进错误信息）。
pub(crate) fn network_error(endpoint: &str, error: &reqwest::Error) -> LlmError {
    LlmError::new(
        LlmErrorKind::Network,
        format!("request to {endpoint} failed: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_appends_protocol_path_and_trims_slashes() {
        assert_eq!(
            ProviderProtocol::Anthropic.endpoint("https://api.example/"),
            "https://api.example/v1/messages"
        );
        assert_eq!(
            ProviderProtocol::OpenAiChat.endpoint("https://chat.example/v1///"),
            "https://chat.example/v1/chat/completions"
        );
    }
}
