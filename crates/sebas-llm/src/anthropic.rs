//! Anthropic Messages 流式客户端（工作区内唯一的供应商协议实现）。
//!
//! 端点可配置：直连 provider（[`AnthropicMessagesClient::direct_provider`]）或
//! 本地兼容端点（[`AnthropicMessagesClient::router`]）——两者都是
//! "Anthropic Messages 流式 HTTP 端点"，对调用方只是端点与凭据不同。不内嵌
//! 任何 provider SDK。

use crate::protocol::{completion_http, network_error, status_error};
use crate::{CompletionClient, CompletionRequest};
use crate::{
    ContentBlock, LlmClient, LlmError, LlmErrorKind, LlmEvent, LlmRequest, LlmTurn, Message,
    StopReason, Usage, strip_thinking,
};
use async_trait::async_trait;
use bytes::Bytes;
use eventsource_stream::Eventsource;
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

/// 鉴权风格。凭据只经构造注入内存；`Debug` 输出对原文脱敏。
#[derive(Clone)]
pub enum Auth {
    /// Anthropic 风格 `x-api-key` 头。
    ApiKey(String),
    /// `Authorization: Bearer` 头。
    Bearer(String),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Auth::ApiKey(_) => f.write_str("Auth::ApiKey(<redacted>)"),
            Auth::Bearer(_) => f.write_str("Auth::Bearer(<redacted>)"),
        }
    }
}

impl Auth {
    pub(crate) fn header(self) -> (String, String) {
        match self {
            Auth::ApiKey(k) => ("x-api-key".to_string(), k),
            Auth::Bearer(t) => ("authorization".to_string(), format!("Bearer {t}")),
        }
    }
}

pub struct AnthropicMessagesClient {
    http: reqwest::Client,
    endpoint: String,
    auth: Auth,
    anthropic_version: String,
}

impl AnthropicMessagesClient {
    /// 直连 provider（默认路径）：base_url 如 `https://api.anthropic.com` 或任意
    /// Anthropic 兼容上游；不需要运行 router。
    pub fn direct_provider(base_url: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self::with_auth(base_url, Auth::ApiKey(api_key.into()))
    }

    /// 经本地兼容端点（如 `http://127.0.0.1:8787`）。
    pub fn router(url: impl Into<String>, auth_token: impl Into<String>) -> Self {
        Self::with_auth(url, Auth::ApiKey(auth_token.into()))
    }

    /// 构造期以内存中的凭据装配（凭据不落盘、不进 argv / 子进程 env）。
    pub fn with_auth(endpoint: impl Into<String>, auth: Auth) -> Self {
        Self {
            http: reqwest::Client::new(),
            endpoint: endpoint.into(),
            auth,
            anthropic_version: "2023-06-01".to_string(),
        }
    }

    pub(crate) fn request_body(&self, req: &LlmRequest) -> serde_json::Value {
        request_body(req)
    }
}

/// Anthropic Messages 流式请求体：形状的**唯一**事实源（`stream: true`）。
/// 进程内 fake 上游据同一形状判定工具环规则与回显文本，避免两处各写一份。
pub fn request_body(req: &LlmRequest) -> serde_json::Value {
    serde_json::json!({
        "model": req.model,
        "max_tokens": req.max_tokens,
        "stream": true,
        "system": req.system,
        "messages": req.messages.iter().map(|m: &Message| serde_json::json!({
            "role": m.role,
            "content": strip_thinking(&m.content),
        })).collect::<Vec<_>>(),
        "tools": req.tools.iter().map(|t| serde_json::json!({
            "name": t.name,
            "description": t.description,
            "input_schema": t.parameters,
        })).collect::<Vec<_>>(),
    })
}

#[async_trait]
impl LlmClient for AnthropicMessagesClient {
    async fn stream_turn(
        &self,
        req: &LlmRequest,
        sink: &(dyn Fn(LlmEvent) + Send + Sync),
    ) -> Result<LlmTurn, LlmError> {
        let url = format!("{}/v1/messages", self.endpoint.trim_end_matches('/'));
        let (hname, hval) = self.auth.clone().header();
        let resp = self
            .http
            .post(&url)
            .header(&hname, hval)
            .header("anthropic-version", &self.anthropic_version)
            .header("accept", "text/event-stream")
            .json(&self.request_body(req))
            .send()
            .await
            .map_err(|e| network_error(&url, &e))?;
        if !resp.status().is_success() {
            let status = resp.status();
            return Err(status_error(status, resp.text().await.unwrap_or_default()));
        }
        consume_sse(resp.bytes_stream(), sink).await
    }
}

/// 一次性（非流式）Anthropic Messages 客户端：自动标题等旁路调用。
pub struct AnthropicCompletionClient {
    http: reqwest::Client,
    endpoint: String,
    auth: Option<Auth>,
}

impl AnthropicCompletionClient {
    /// 构造期以内存中的凭据装配；`None` 表示匿名（仍带空的 `x-api-key`，
    /// 与既有标题调用逐字节一致）。
    pub fn new(endpoint: impl Into<String>, auth: Option<Auth>, timeout: Duration) -> Self {
        Self {
            http: completion_http(timeout),
            endpoint: endpoint.into(),
            auth,
        }
    }
}

#[async_trait]
impl CompletionClient for AnthropicCompletionClient {
    async fn complete(&self, req: &CompletionRequest) -> Result<String, LlmError> {
        let (hname, hval) = self
            .auth
            .clone()
            .map(Auth::header)
            .unwrap_or_else(|| ("x-api-key".to_string(), String::new()));
        let body = serde_json::json!({
            "model": req.model,
            "max_tokens": req.max_tokens,
            "messages": [{"role": "user", "content": req.prompt}],
        });
        let resp = self
            .http
            .post(&self.endpoint)
            .header(&hname, hval)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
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
            .get("content")
            .and_then(Value::as_array)
            .and_then(|blocks| {
                blocks
                    .iter()
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .next()
            })
            .map(str::to_string)
            .ok_or_else(|| {
                LlmError::new(
                    LlmErrorKind::ProtocolViolation,
                    "completion response has no text block",
                )
            })
    }
}

fn map_stop(s: &str) -> StopReason {
    match s {
        "end_turn" => StopReason::EndTurn,
        "tool_use" => StopReason::ToolUse,
        "max_tokens" => StopReason::MaxTokens,
        other => StopReason::Other(other.to_string()),
    }
}

/// SSE 字节流 →（增量事件回调，装配完成的 [`LlmTurn`]）。
/// 独立函数以便帧 fixture 直测，不经过 HTTP 层。
pub async fn consume_sse<S, F, E>(bytes: S, sink: &F) -> Result<LlmTurn, LlmError>
where
    S: Stream<Item = Result<Bytes, E>>,
    E: std::error::Error + Send + Sync + 'static,
    F: Fn(LlmEvent) + Sync + ?Sized,
{
    // bytes_stream() 未固定：eventsource 内部 pin 投影要求 Unpin——先 Box::pin。
    let mut es = std::pin::pin!(bytes.eventsource());
    let mut content: Vec<ContentBlock> = Vec::new();
    struct ToolBuf {
        id: String,
        name: String,
        json: String,
    }
    let mut tool_bufs: HashMap<u64, ToolBuf> = HashMap::new();
    let mut cur_text: Option<String> = None;
    let mut cur_think: Option<String> = None;
    let mut stop_reason: Option<StopReason> = None;
    let mut usage = Usage::default();

    while let Some(ev) = es.next().await {
        // 网络中断：保留既有终态语义（流被截断 = 会话不可恢复）。
        let ev = ev.map_err(|e| {
            LlmError::new(LlmErrorKind::Network, format!("sse stream error: {e}"))
                .with_terminal(true)
        })?;
        if ev.data.is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(&ev.data).map_err(|e| {
            LlmError::new(
                LlmErrorKind::ProtocolViolation,
                format!("malformed sse json: {e}"),
            )
        })?;
        match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "message_start" => {
                // usage 解析面吃的是 **usage 对象本身**（`message.usage`）。
                if let Some(u) = v.pointer("/message/usage") {
                    usage.merge_latest(&Usage::from_response_json(u));
                    sink(LlmEvent::Usage(usage.clone()));
                }
            }
            "content_block_start" => {
                let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0);
                let block = v.get("content_block").cloned().unwrap_or_default();
                match block.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "tool_use" => {
                        let id = block
                            .get("id")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string();
                        let name = block
                            .get("name")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string();
                        // input_json_delta 分片是完整参数的增量；start 里的 input
                        // 仅在流未分片（一次性完整）时非空——空对象不预置，否则
                        // 会拼成 `{}{...}` 非法 JSON。
                        let json = block
                            .get("input")
                            .filter(|i| i.as_object().map(|o| !o.is_empty()).unwrap_or(false))
                            .map(|i| i.to_string())
                            .unwrap_or_default();
                        sink(LlmEvent::ToolCallStart {
                            id: id.clone(),
                            name: name.clone(),
                        });
                        tool_bufs.insert(idx, ToolBuf { id, name, json });
                    }
                    "text" => cur_text = Some(String::new()),
                    "thinking" => cur_think = Some(String::new()),
                    // 未知块类型：以类型化协议错误收尾，不静默丢弃。
                    other => {
                        return Err(LlmError::new(
                            LlmErrorKind::ProtocolViolation,
                            format!("unknown content block type: {other:?}"),
                        ));
                    }
                }
            }
            "content_block_delta" => {
                let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0);
                let delta = v.get("delta").cloned().unwrap_or_default();
                match delta.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "text_delta" => {
                        let t = delta.get("text").and_then(|x| x.as_str()).unwrap_or("");
                        if let Some(b) = cur_text.as_mut() {
                            b.push_str(t);
                        }
                        sink(LlmEvent::TextDelta(t.to_string()));
                    }
                    "thinking_delta" => {
                        let t = delta.get("thinking").and_then(|x| x.as_str()).unwrap_or("");
                        if let Some(b) = cur_think.as_mut() {
                            b.push_str(t);
                        }
                        sink(LlmEvent::ThinkingDelta(t.to_string()));
                    }
                    "input_json_delta" => {
                        let piece = delta
                            .get("partial_json")
                            .and_then(|x| x.as_str())
                            .unwrap_or("");
                        if let Some(b) = tool_bufs.get_mut(&idx) {
                            b.json.push_str(piece);
                            sink(LlmEvent::ToolCallArgs {
                                id: b.id.clone(),
                                delta: piece.to_string(),
                            });
                        }
                    }
                    // 思考块的签名是合法但本实现不消费的增量。
                    "signature_delta" => {}
                    other => {
                        return Err(LlmError::new(
                            LlmErrorKind::ProtocolViolation,
                            format!("unknown delta type: {other:?}"),
                        ));
                    }
                }
            }
            "content_block_stop" => {
                let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0);
                if let Some(b) = tool_bufs.remove(&idx) {
                    let input: serde_json::Value = if b.json.trim().is_empty() {
                        serde_json::Value::Object(serde_json::Map::new())
                    } else {
                        serde_json::from_str(&b.json).map_err(|e| {
                            LlmError::new(
                                LlmErrorKind::ProtocolViolation,
                                format!("tool args invalid json: {e}"),
                            )
                        })?
                    };
                    sink(LlmEvent::ToolCallEnd {
                        id: b.id.clone(),
                        input: input.clone(),
                    });
                    content.push(ContentBlock::ToolUse {
                        id: b.id,
                        name: b.name,
                        input,
                    });
                } else if let Some(t) = cur_text.take() {
                    content.push(ContentBlock::Text { text: t });
                } else if let Some(t) = cur_think.take() {
                    content.push(ContentBlock::Thinking { thinking: t });
                }
            }
            "message_delta" => {
                if let Some(sr) = v
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(|s| s.as_str())
                {
                    stop_reason = Some(map_stop(sr));
                }
                if let Some(u) = v.get("usage") {
                    usage.merge_latest(&Usage::from_response_json(u));
                    sink(LlmEvent::Usage(usage.clone()));
                }
            }
            "message_stop" => break,
            "error" => {
                // provider 在流内上报的错误：可重试（与既有语义一致）。
                let m = v
                    .pointer("/error/message")
                    .and_then(|x| x.as_str())
                    .unwrap_or("provider reported stream error");
                return Err(LlmError::new(LlmErrorKind::UpstreamServer, m.to_string()));
            }
            // ping 等未知**事件**类型按上游扩展处理（不是未知块类型）。
            _ => {}
        }
    }

    let stop_reason = stop_reason.unwrap_or(StopReason::EndTurn);
    sink(LlmEvent::Stop(stop_reason.clone()));
    Ok(LlmTurn {
        content,
        stop_reason,
        usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Role;
    use futures_util::stream;
    use std::sync::{Arc, Mutex};

    fn frame(event: &str, data: serde_json::Value) -> String {
        format!("event: {event}\ndata: {data}\n\n")
    }

    /// 录制的帧序列 fixture：文本两段 delta + 工具调用参数分片（input_json_delta）。
    fn fixture_frames() -> Vec<String> {
        vec![
            frame(
                "message_start",
                serde_json::json!({"type":"message_start","message":{"id":"msg_1"}}),
            ),
            frame(
                "content_block_start",
                serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"text"}}),
            ),
            frame(
                "content_block_delta",
                serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello "}}),
            ),
            frame(
                "content_block_delta",
                serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"world"}}),
            ),
            frame(
                "content_block_stop",
                serde_json::json!({"type":"content_block_stop","index":0}),
            ),
            frame(
                "content_block_start",
                serde_json::json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"bash","input":{}}}),
            ),
            frame(
                "content_block_delta",
                serde_json::json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"comm"}}),
            ),
            frame(
                "content_block_delta",
                serde_json::json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"and\":\"ls -la\"}"}}),
            ),
            frame(
                "content_block_stop",
                serde_json::json!({"type":"content_block_stop","index":1}),
            ),
            frame(
                "message_delta",
                serde_json::json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
            ),
            frame("message_stop", serde_json::json!({"type":"message_stop"})),
        ]
    }

    #[tokio::test]
    async fn fragments_assemble_and_deltas_arrive_in_order() {
        // 跨 chunk 边界：把字节流从中间切开，帧被劈成两半。
        let all = fixture_frames().join("");
        let cut = all.len() / 2;
        let s = stream::iter(vec![
            Ok::<Bytes, std::convert::Infallible>(Bytes::copy_from_slice(
                all.as_bytes()[..cut].as_ref(),
            )),
            Ok(Bytes::copy_from_slice(all.as_bytes()[cut..].as_ref())),
        ]);

        let seen: Arc<Mutex<Vec<LlmEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        let sink = move |e: LlmEvent| {
            seen2.lock().unwrap().push(e);
        };
        let turn = consume_sse(s, &sink).await.unwrap();

        let events = seen.lock().unwrap();
        assert!(
            matches!(&events[0], LlmEvent::TextDelta(t) if t == "Hello ")
                && matches!(&events[1], LlmEvent::TextDelta(t) if t == "world"),
            "text deltas stream in order: {events:?}"
        );
        assert!(
            matches!(&events[2], LlmEvent::ToolCallStart { id, name } if id == "toolu_1" && name == "bash")
        );
        assert!(matches!(&events[3], LlmEvent::ToolCallArgs { id, .. } if id == "toolu_1"));
        assert!(matches!(
            events.last(),
            Some(LlmEvent::Stop(StopReason::ToolUse))
        ));

        assert_eq!(turn.stop_reason, StopReason::ToolUse);
        assert_eq!(turn.content.len(), 2);
        assert!(
            matches!(&turn.content[0], ContentBlock::Text { text } if text == "Hello world"),
            "text block must be assembled from deltas"
        );
        match &turn.content[1] {
            ContentBlock::ToolUse { id, name, input } => {
                assert_eq!(id, "toolu_1");
                assert_eq!(name, "bash");
                assert_eq!(*input, serde_json::json!({"command": "ls -la"}));
            }
            other => panic!("expected tool_use, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn direct_provider_endpoint_receives_the_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (hit_tx, hit_rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                use std::io::{Read, Write};
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = hit_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let body = concat!(
                    "event: message_start\ndata: {\"type\":\"message_start\"}\n\n",
                    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
                    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
                );
                let _ = s.write_all(
                    format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{body}").as_bytes(),
                );
            }
        });
        let client =
            AnthropicMessagesClient::direct_provider(format!("http://{addr}"), "sk-direct");
        let req = LlmRequest {
            model: "m".into(),
            system: "sys".into(),
            messages: vec![Message::user_text("hi")],
            tools: vec![],
            max_tokens: 64,
        };
        let turn = client.stream_turn(&req, &|_: LlmEvent| {}).await.unwrap();
        assert_eq!(turn.stop_reason, StopReason::EndTurn);
        let http = hit_rx.recv().unwrap();
        assert!(http.starts_with("POST /v1/messages"), "{http}");
        assert!(http.contains("x-api-key: sk-direct"), "{http}");
    }

    #[tokio::test]
    async fn thinking_deltas_stream_immediately() {
        let frames = [
            frame("message_start", serde_json::json!({"type":"message_start"})),
            frame(
                "content_block_start",
                serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking"}}),
            ),
            frame(
                "content_block_delta",
                serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm "}}),
            ),
            frame(
                "content_block_delta",
                serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"ok"}}),
            ),
            frame(
                "content_block_delta",
                serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}),
            ),
            frame(
                "content_block_stop",
                serde_json::json!({"type":"content_block_stop","index":0}),
            ),
            frame(
                "message_delta",
                serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
            ),
            frame("message_stop", serde_json::json!({"type":"message_stop"})),
        ];
        let all = frames.join("");
        let s = stream::iter(vec![Ok::<Bytes, std::convert::Infallible>(Bytes::from(
            all,
        ))]);
        let got: Arc<Mutex<Vec<LlmEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let g2 = got.clone();
        let sink = move |e: LlmEvent| g2.lock().unwrap().push(e);
        let turn = consume_sse(s, &sink).await.unwrap();

        let evs = got.lock().unwrap();
        let thinking: Vec<&LlmEvent> = evs
            .iter()
            .filter(|e| matches!(e, LlmEvent::ThinkingDelta(_)))
            .collect();
        assert_eq!(thinking.len(), 2);
        assert!(matches!(thinking[0], LlmEvent::ThinkingDelta(t) if t == "hmm "));
        assert!(matches!(
            &turn.content[0],
            ContentBlock::Thinking { thinking } if thinking == "hmm ok"
        ));
    }

    #[tokio::test]
    async fn stream_error_event_is_retryable_and_named() {
        let s: stream::Iter<std::vec::IntoIter<Result<Bytes, std::io::Error>>> = stream::iter(
            vec![Ok(Bytes::from(frame(
                "error",
                serde_json::json!({"type":"error","error":{"type":"overloaded_error","message":"overloaded"}}),
            )))],
        );
        let err = consume_sse(s, &|_| {}).await.unwrap_err();
        assert!(!err.is_terminal(), "provider stream errors are retryable");
        assert_eq!(err.kind, LlmErrorKind::UpstreamServer);
        assert!(err.message.contains("overloaded"));
    }

    /// spec「未知块类型不静默丢弃」：上游送出本实现不认识的块类型 → 回合以
    /// 类型化协议错误收尾。
    #[tokio::test]
    async fn unknown_block_type_is_a_protocol_violation() {
        let s = stream::iter(vec![Ok::<Bytes, std::convert::Infallible>(Bytes::from(
            frame(
                "content_block_start",
                serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"mystery","blob":1}}),
            ),
        ))]);
        let err = consume_sse(s, &|_| {}).await.unwrap_err();
        assert_eq!(err.kind, LlmErrorKind::ProtocolViolation);
        assert!(err.is_terminal());
        assert!(err.message.contains("mystery"), "{}", err.message);
    }

    // ---- 上游 usage 解析 ----

    #[tokio::test]
    async fn anthropic_usage_frames_are_parsed_into_the_neutral_type() {
        let frames = [
            frame(
                "message_start",
                serde_json::json!({"type":"message_start","message":{"id":"msg_1","usage":{
                    "input_tokens": 5, "cache_read_input_tokens": 2, "cache_creation_input_tokens": 1
                }}}),
            ),
            frame(
                "content_block_delta",
                serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}),
            ),
            frame(
                "message_delta",
                serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens": 8}}),
            ),
            frame("message_stop", serde_json::json!({"type":"message_stop"})),
        ];
        let s = stream::iter(vec![Ok::<Bytes, std::convert::Infallible>(Bytes::from(
            frames.join(""),
        ))]);
        let turn = consume_sse(s, &|_| {}).await.unwrap();
        assert_eq!(turn.usage.input_tokens, Some(5));
        assert_eq!(turn.usage.output_tokens, Some(8));
        assert_eq!(turn.usage.cache_read_input_tokens, Some(2));
        assert_eq!(turn.usage.cache_creation_input_tokens, Some(1));
    }

    #[tokio::test]
    async fn responses_without_usage_stay_all_none() {
        let frames = [
            frame("message_start", serde_json::json!({"type":"message_start"})),
            frame(
                "message_delta",
                serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
            ),
            frame("message_stop", serde_json::json!({"type":"message_stop"})),
        ];
        let s = stream::iter(vec![Ok::<Bytes, std::convert::Infallible>(Bytes::from(
            frames.join(""),
        ))]);
        let turn = consume_sse(s, &|_| {}).await.unwrap();
        assert_eq!(turn.usage, Usage::default());
        assert!(!turn.usage.reports_any_tokens());
    }

    #[tokio::test]
    async fn request_body_strips_thinking_and_maps_tools() {
        let client = AnthropicMessagesClient::direct_provider("http://x", "k");
        let req = LlmRequest {
            model: "m".into(),
            system: "sys".into(),
            messages: vec![Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        thinking: "secret".into(),
                    },
                    ContentBlock::Text {
                        text: "visible".into(),
                    },
                ],
            }],
            tools: vec![crate::ToolSchema {
                name: "bash".into(),
                description: "run".into(),
                parameters: serde_json::json!({"type":"object","properties":{}}),
            }],
            max_tokens: 1234,
        };
        let body = client.request_body(&req);
        assert_eq!(body["stream"], true);
        assert_eq!(body["model"], "m");
        assert_eq!(body["max_tokens"], 1234);
        let content = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 1, "thinking blocks stripped from history");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(body["tools"][0]["name"], "bash");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    }

    #[test]
    fn request_body_carries_image_blocks_for_multimodal() {
        let client = AnthropicMessagesClient::direct_provider("http://x", "k");
        let req = LlmRequest {
            model: "m".into(),
            system: "sys".into(),
            messages: vec![Message {
                role: Role::User,
                content: vec![
                    ContentBlock::Text {
                        text: "describe this".into(),
                    },
                    ContentBlock::Image {
                        source: crate::ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "aGVsbG8=".into(),
                        },
                    },
                ],
            }],
            tools: vec![],
            max_tokens: 64,
        };
        let body = client.request_body(&req);
        let content = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["type"], "base64");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "aGVsbG8=");
    }

    /// spec「凭据不外泄」：`Debug` 层对凭据原文脱敏。
    #[test]
    fn auth_debug_redacts_credentials() {
        let debug = format!("{:?}", Auth::ApiKey("sk-super-secret".into()));
        assert!(!debug.contains("sk-super-secret"), "{debug}");
        let debug = format!(
            "{:?}",
            AnthropicMessagesClient::with_auth("http://x", Auth::Bearer("tok-secret".into())).auth
        );
        assert!(!debug.contains("tok-secret"), "{debug}");
    }
}
