//! OpenAI chat completions 一次性客户端（非流式）。
//!
//! 请求形状 `{model, max_tokens, messages}`、应答解析 `choices[0].message.
//! content` 都只在这里；鉴权 `Authorization: Bearer`（无凭据则匿名）。
//! 自动标题等旁路调用经 [`crate::CompletionClient`] 出网，不再自拼请求体。

use crate::protocol::{completion_http, network_error, status_error};
use crate::{Auth, CompletionClient, CompletionRequest, LlmError, LlmErrorKind};
use async_trait::async_trait;
use serde_json::Value;
use std::time::Duration;

pub struct OpenAiChatCompletionClient {
    http: reqwest::Client,
    endpoint: String,
    auth: Option<Auth>,
}

impl OpenAiChatCompletionClient {
    /// 构造期以内存中的凭据装配（凭据不落盘、不进 argv / 子进程 env）。
    pub fn new(endpoint: impl Into<String>, auth: Option<Auth>, timeout: Duration) -> Self {
        Self {
            http: completion_http(timeout),
            endpoint: endpoint.into(),
            auth,
        }
    }
}

#[async_trait]
impl CompletionClient for OpenAiChatCompletionClient {
    async fn complete(&self, req: &CompletionRequest) -> Result<String, LlmError> {
        let body = serde_json::json!({
            "model": req.model,
            "max_tokens": req.max_tokens,
            "messages": [{"role": "user", "content": req.prompt}],
        });
        let mut builder = self.http.post(&self.endpoint).json(&body);
        if let Some(auth) = self.auth.clone() {
            let (name, value) = auth.header();
            builder = builder.header(name, value);
        }
        let resp = builder
            .send()
            .await
            .map_err(|e| network_error(&self.endpoint, &e))?;
        if !resp.status().is_success() {
            let status = resp.status();
            return Err(status_error(status, resp.text().await.unwrap_or_default()));
        }
        let parsed: Value = resp.json().await.map_err(|e| {
            LlmError::new(
                LlmErrorKind::ProtocolViolation,
                format!("malformed completion response: {e}"),
            )
        })?;
        parsed
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                LlmError::new(
                    LlmErrorKind::ProtocolViolation,
                    "completion response has no choices[0].message.content",
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// mock 上游：记录请求行/头/体，回固定应答。
    fn serve_once(response_body: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response_body.len(),
                    response_body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        (format!("http://{addr}/chat/completions"), rx)
    }

    #[tokio::test]
    async fn parses_openai_shape_and_sends_bearer() {
        let (endpoint, http) = serve_once(r#"{"choices":[{"message":{"content":" 标题 "}}]}"#);
        let client = OpenAiChatCompletionClient::new(
            endpoint,
            Some(Auth::Bearer("tok-secret".into())),
            Duration::from_secs(5),
        );
        let text = client
            .complete(&CompletionRequest {
                model: "m".into(),
                prompt: "hi".into(),
                max_tokens: 64,
            })
            .await
            .unwrap();
        assert_eq!(text, " 标题 ");
        let request = http.recv().unwrap();
        assert!(request.starts_with("POST /chat/completions"), "{request}");
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer tok-secret"),
            "{request}"
        );
    }

    #[tokio::test]
    async fn anonymous_request_sends_no_authorization() {
        let (endpoint, http) = serve_once(r#"{"choices":[{"message":{"content":"x"}}]}"#);
        let client = OpenAiChatCompletionClient::new(endpoint, None, Duration::from_secs(5));
        client
            .complete(&CompletionRequest {
                model: "m".into(),
                prompt: "hi".into(),
                max_tokens: 64,
            })
            .await
            .unwrap();
        let request = http.recv().unwrap().to_ascii_lowercase();
        assert!(!request.contains("authorization:"), "{request}");
    }

    #[tokio::test]
    async fn missing_content_is_a_protocol_violation() {
        let (endpoint, _http) = serve_once(r#"{"unexpected":true}"#);
        let client = OpenAiChatCompletionClient::new(endpoint, None, Duration::from_secs(5));
        let err = client
            .complete(&CompletionRequest {
                model: "m".into(),
                prompt: "hi".into(),
                max_tokens: 64,
            })
            .await
            .unwrap_err();
        assert_eq!(err.kind, LlmErrorKind::ProtocolViolation);
    }

    #[tokio::test]
    async fn http_error_is_named() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 4\r\nConnection: close\r\n\r\nslow",
                );
            }
        });
        let client = OpenAiChatCompletionClient::new(
            format!("http://{addr}/chat/completions"),
            None,
            Duration::from_secs(5),
        );
        let err = client
            .complete(&CompletionRequest {
                model: "m".into(),
                prompt: "hi".into(),
                max_tokens: 64,
            })
            .await
            .unwrap_err();
        assert_eq!(err.kind, LlmErrorKind::RateLimited);
        assert!(err.message.contains("slow"), "{}", err.message);
    }
}
