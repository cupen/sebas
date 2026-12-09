//! 进程内 fake provider 客户端（fake-provider-inprocess）。
//!
//! 「provider 声明自己是 fake」即可**零进程、零端口、零凭据**地跑通内核回合：
//! 请求不出网，应答由本模块按既有事实源构造——
//!
//! - 场景模型（`test` / `test/*` / `fake` / `fake/*`）走
//!   [`crate::test_provider`] 的确定性剧本；
//! - 其余模型 id 走 [`crate::fake_provider::builtin_message`] 的内置工具环规则
//!   （与 `sebas fake-provider` 逐字同规则、同文案）。
//!
//! 应答以 Anthropic SSE 帧喂给 [`sebas_llm::anthropic::consume_sse`]——线协议
//! 解析、事件词表、usage 归并、工具环全部走真实实现，本模块**只替换传输**。
//! 因此它没有 HTTP 客户端、没有凭据、也不需要任何监听端口；`test/long` 仍按
//! [`crate::test_provider::LONG_FRAME_INTERVAL`] 逐帧节流（流中取消 / 增量呈现
//! 的窗口与 HTTP 假上游一致）。
//!
//! 两种激活面：
//!
//! - provider 级：`base_url = "fake://"` 的 provider 行（根 crate 的解析层据此
//!   装配本客户端，并跳过端点与凭据要求）；
//! - model 级：[`FakeModelFallback`] 包在真实客户端外，模型名为 `fake` /
//!   `fake/<scenario>` 时改走本模块（`test/*` 不拦截——真实 provider 上的
//!   `test/*` 仍照常出网，避免误触）。

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::Stream;

use sebas_llm::anthropic::consume_sse;
use sebas_llm::{LlmClient, LlmError, LlmEvent, LlmRequest, LlmTurn};

use crate::anthropic_wire::AnthropicMessage;
use crate::test_provider::{self, Scenario};

/// provider 行上声明「进程内 fake」的 base_url 方案。
pub const FAKE_BASE_URL: &str = "fake://";

/// provider 行的 base_url 是否声明进程内 fake（方案大小写与首尾空白不敏感；
/// 必须整段匹配方案——`fakehost://` 是真端点）。
pub fn is_fake_base_url(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    trimmed.len() >= FAKE_BASE_URL.len()
        && trimmed.as_bytes()[..FAKE_BASE_URL.len()]
            .eq_ignore_ascii_case(FAKE_BASE_URL.as_bytes())
}

/// model 级激活：`fake` / `fake/<scenario>`。
pub fn is_fake_model(model: &str) -> bool {
    model == "fake" || model.starts_with("fake/")
}

/// 进程内 fake 客户端：无状态、无 HTTP、无凭据。
#[derive(Debug, Clone, Copy, Default)]
pub struct FakeLlmClient;

impl FakeLlmClient {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl LlmClient for FakeLlmClient {
    async fn stream_turn(
        &self,
        req: &LlmRequest,
        sink: &(dyn Fn(LlmEvent) + Send + Sync),
    ) -> Result<LlmTurn, LlmError> {
        // 请求体形状与出网客户端同源（`sebas-llm` 的唯一事实源），场景表与
        // 内置规则读到的 `tools` / `messages` / `model` 因此与 HTTP 假上游一致。
        let body = sebas_llm::anthropic::request_body(req);
        let bytes = Bytes::from(body.to_string());
        let scenario = test_provider::scenario_from_model(&req.model);
        if scenario == Scenario::Error {
            return Err(error_for_scenario());
        }
        let message = if test_provider::is_scenario_model(&req.model) {
            let echoed = test_provider::echo_text(Some(&bytes));
            test_provider::anthropic_message(scenario, Some(&bytes), &echoed)
        } else {
            crate::fake_provider::builtin_message(&req.model, Some(&body))
        };
        consume_sse(frame_stream(&message, scenario == Scenario::Long), sink).await
    }
}

/// model 级激活：模型名为 `fake` / `fake/<scenario>` 时改走进程内 fake，
/// 其余模型原样委派给真实客户端。
pub struct FakeModelFallback {
    inner: Arc<dyn LlmClient>,
}

impl FakeModelFallback {
    pub fn new(inner: Arc<dyn LlmClient>) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl LlmClient for FakeModelFallback {
    async fn stream_turn(
        &self,
        req: &LlmRequest,
        sink: &(dyn Fn(LlmEvent) + Send + Sync),
    ) -> Result<LlmTurn, LlmError> {
        if is_fake_model(&req.model) {
            return FakeLlmClient.stream_turn(req, sink).await;
        }
        self.inner.stream_turn(req, sink).await
    }
}

/// `test/error` 的失败注入：与 HTTP 假上游同一份 `api_error` 正文、同一套
/// 状态码分类（`sebas-llm` 的 [`sebas_llm::protocol::status_error`]）。
fn error_for_scenario() -> LlmError {
    let status = reqwest::StatusCode::from_u16(Scenario::Error.status().as_u16())
        .unwrap_or(reqwest::StatusCode::INTERNAL_SERVER_ERROR);
    sebas_llm::protocol::status_error(status, test_provider::anthropic_error_body().to_string())
}

type FrameStream = Pin<Box<dyn Stream<Item = Result<Bytes, Infallible>> + Send>>;

/// message → SSE 帧字节流。`drip` 为真时逐帧节流（`test/long` 的既有契约）。
fn frame_stream(message: &AnthropicMessage, drip: bool) -> FrameStream {
    let frames = message.sse_frames();
    if drip {
        return Box::pin(futures_util::stream::unfold(
            frames.into_iter(),
            |mut it| async move {
                let frame = it.next()?;
                tokio::time::sleep(test_provider::LONG_FRAME_INTERVAL).await;
                Some((Ok::<_, Infallible>(Bytes::from(frame)), it))
            },
        ));
    }
    Box::pin(futures_util::stream::iter(
        frames
            .into_iter()
            .map(|frame| Ok::<_, Infallible>(Bytes::from(frame))),
    ))
}

/// 供探测面展示的模型清单（fake provider 的「上游模型」= 场景表）。
pub fn scenario_model_ids() -> Vec<String> {
    test_provider::scenario_model_ids()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sebas_llm::{ContentBlock, FakeLlmClient as ScriptedClient, Message, StopReason, ToolSchema};
    use serde_json::Value;
    use std::sync::Mutex;

    fn tool(name: &str, required: &[&str]) -> ToolSchema {
        let properties: serde_json::Map<String, Value> = required
            .iter()
            .map(|k| ((*k).to_string(), serde_json::json!({"type": "string"})))
            .collect();
        ToolSchema {
            name: name.to_string(),
            description: "t".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": properties,
                "required": required,
            }),
        }
    }

    fn request(model: &str, tools: Vec<ToolSchema>, messages: Vec<Message>) -> LlmRequest {
        LlmRequest {
            model: model.to_string(),
            system: "sys".into(),
            messages,
            tools,
            max_tokens: 256,
        }
    }

    fn user(text: &str) -> Message {
        Message::user_text(text)
    }

    fn tool_result_message(id: &str) -> Message {
        Message {
            role: sebas_llm::Role::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: id.to_string(),
                content: "ok".into(),
                is_error: false,
            }],
        }
    }

    /// 跑一轮并收下全部事件。
    async fn run(req: &LlmRequest) -> (Result<LlmTurn, LlmError>, Vec<LlmEvent>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = events.clone();
        let sink = move |event: LlmEvent| sink_events.lock().unwrap().push(event);
        let turn = FakeLlmClient.stream_turn(req, &sink).await;
        let collected = events.lock().unwrap().clone();
        (turn, collected)
    }

    fn text_of(turn: &LlmTurn) -> String {
        turn.content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn text_scenario_answers_with_the_echo_contract() {
        let (turn, events) = run(&request("test/text", vec![], vec![user("hi")])).await;
        let turn = turn.expect("turn");
        assert_eq!(turn.stop_reason, StopReason::EndTurn);
        assert_eq!(text_of(&turn), "I'm test provider. I received your message \"hi\".");
        let streamed: String = events
            .iter()
            .filter_map(|e| match e {
                LlmEvent::TextDelta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            streamed,
            text_of(&turn),
            "增量拼接结果必须等于装配后的正文: {events:?}"
        );
        assert!(matches!(events.last(), Some(LlmEvent::Stop(StopReason::EndTurn))));
        // 确定性非零 usage 逐字来自场景表（11/7/3/2）。
        assert_eq!(turn.usage.input_tokens, Some(11));
        assert_eq!(turn.usage.output_tokens, Some(7));
    }

    #[tokio::test]
    async fn fake_prefix_is_the_same_scenario_table() {
        let (fake, _) = run(&request("fake/text", vec![], vec![user("hi")])).await;
        let (test, _) = run(&request("test/text", vec![], vec![user("hi")])).await;
        assert_eq!(
            text_of(&fake.expect("fake turn")),
            text_of(&test.expect("test turn")),
            "`fake/<scenario>` 与 `test/<scenario>` 必须逐字同形"
        );
        assert!(is_fake_model("fake"));
        assert!(is_fake_model("fake/tool-use"));
        assert!(!is_fake_model("test/text"));
        assert!(!is_fake_model("fake-provider"));
    }

    #[tokio::test]
    async fn thinking_scenario_orders_thinking_before_text() {
        let (turn, events) = run(&request("test/thinking", vec![], vec![user("why")])).await;
        let turn = turn.expect("turn");
        assert!(matches!(&turn.content[0], ContentBlock::Thinking { .. }));
        assert!(matches!(&turn.content[1], ContentBlock::Text { .. }));
        let think_at = events
            .iter()
            .position(|e| matches!(e, LlmEvent::ThinkingDelta(_)))
            .expect("thinking delta");
        let text_at = events
            .iter()
            .position(|e| matches!(e, LlmEvent::TextDelta(_)))
            .expect("text delta");
        assert!(think_at < text_at, "thinking precedes text: {events:?}");
    }

    #[tokio::test]
    async fn tool_use_scenario_drives_the_loop_and_converges_on_tool_result() {
        let tools = vec![tool("Bash", &["command"])];
        let (turn, events) = run(&request("test/tool-use", tools.clone(), vec![user("go")])).await;
        let turn = turn.expect("turn");
        assert_eq!(turn.stop_reason, StopReason::ToolUse);
        match &turn.content[0] {
            ContentBlock::ToolUse { name, input, .. } => {
                assert_eq!(name, "Bash", "test 场景取首个声明工具");
                assert_eq!(
                    input["command"],
                    crate::agent_loop::GATED_COMMAND_PREFIX,
                    "test 场景的 input 必须触发审批路径"
                );
            }
            other => panic!("expected tool_use, got {other:?}"),
        }
        assert!(
            events
                .iter()
                .any(|e| matches!(e, LlmEvent::ToolCallStart { name, .. } if name == "Bash"))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, LlmEvent::ToolCallEnd { .. })),
            "tool call must close with a parsed input: {events:?}"
        );

        // 历史已含 tool_result → 终文本。
        let (next, _) = run(&request(
            "test/tool-use",
            tools,
            vec![user("go"), tool_result_message("toolu_test_1")],
        ))
        .await;
        let next = next.expect("turn");
        assert_eq!(next.stop_reason, StopReason::EndTurn);
        assert_eq!(text_of(&next), "test provider: tool loop complete.");
    }

    #[tokio::test]
    async fn parallel_scenario_emits_one_tool_call_per_declared_tool() {
        let tools = vec![tool("Bash", &["command"]), tool("Read", &["path"])];
        let (turn, _) = run(&request("test/tools-parallel", tools, vec![user("go")])).await;
        let turn = turn.expect("turn");
        assert_eq!(turn.stop_reason, StopReason::ToolUse);
        assert_eq!(turn.content.len(), 2, "每个声明工具一个 tool_use");
    }

    #[tokio::test]
    async fn full_scenario_mixes_thinking_text_and_tool_use() {
        let tools = vec![tool("Bash", &["command"])];
        let (turn, _) = run(&request("test/full", tools, vec![user("go")])).await;
        let turn = turn.expect("turn");
        assert!(matches!(&turn.content[0], ContentBlock::Thinking { .. }));
        assert!(matches!(&turn.content[1], ContentBlock::Text { .. }));
        assert!(matches!(&turn.content[2], ContentBlock::ToolUse { .. }));
        assert_eq!(turn.stop_reason, StopReason::ToolUse);
    }

    #[tokio::test]
    async fn empty_scenario_completes_with_zero_blocks() {
        let (turn, events) = run(&request("test/empty", vec![], vec![user("say nothing")])).await;
        let turn = turn.expect("turn");
        assert!(turn.content.is_empty(), "零 content 块: {:?}", turn.content);
        assert_eq!(turn.stop_reason, StopReason::EndTurn);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, LlmEvent::TextDelta(_) | LlmEvent::ToolCallStart { .. })),
            "空应答不得伪造正文或工具: {events:?}"
        );
    }

    #[tokio::test]
    async fn long_scenario_streams_many_deltas_and_reassembles() {
        let (turn, events) = run(&request("test/long", vec![], vec![user("long")])).await;
        let turn = turn.expect("turn");
        let deltas = events
            .iter()
            .filter(|e| matches!(e, LlmEvent::TextDelta(_)))
            .count();
        assert!(deltas > 10, "长文必须分块滴流（{deltas} 帧）");
        assert!(
            text_of(&turn).starts_with(test_provider::LONG_TEXT_HEADER),
            "拼接结果以确定性长文开头"
        );
    }

    #[tokio::test]
    async fn error_scenario_fails_with_the_upstream_classification() {
        let (turn, _) = run(&request("test/error", vec![], vec![user("boom")])).await;
        let error = turn.expect_err("test/error 必须失败");
        assert_eq!(error.kind, sebas_llm::LlmErrorKind::UpstreamServer);
        assert!(error.message.contains("HTTP 500"), "{}", error.message);
        assert!(error.message.contains("api_error"), "{}", error.message);
        assert!(
            !error.is_terminal(),
            "5xx 沿用既有可重试语义（与 HTTP 假上游同分类）"
        );
    }

    #[tokio::test]
    async fn non_scenario_models_take_the_builtin_loop_rules() {
        let tools = vec![tool("Bash", &["command"]), tool("Read", &["path"])];

        // 带 tools 且历史无 tool_result → 只读优先的 tool_use（fake 上游规则）。
        let (turn, _) = run(&request("claude-sonnet-4-5", tools.clone(), vec![user("go")])).await;
        let turn = turn.expect("turn");
        assert_eq!(turn.stop_reason, StopReason::ToolUse);
        match &turn.content[0] {
            ContentBlock::ToolUse { id, name, input } => {
                assert_eq!(id, crate::fake_provider::TOOL_USE_ID);
                assert_eq!(name, "Read", "内置规则偏好只读工具");
                assert_eq!(input["path"], "ok");
            }
            other => panic!("expected tool_use, got {other:?}"),
        }

        // 历史已含 tool_result → 终文本。
        let (next, _) = run(&request(
            "claude-sonnet-4-5",
            tools,
            vec![user("go"), tool_result_message(crate::fake_provider::TOOL_USE_ID)],
        ))
        .await;
        assert_eq!(
            text_of(&next.expect("turn")),
            crate::fake_provider::FINAL_TEXT
        );

        // 无 tools → 纯文本。
        let (plain, _) = run(&request("claude-sonnet-4-5", vec![], vec![user("hi")])).await;
        assert_eq!(
            text_of(&plain.expect("turn")),
            crate::fake_provider::PLAIN_TEXT
        );
    }

    #[tokio::test]
    async fn model_level_fallback_only_intercepts_fake_models() {
        let inner: Arc<dyn LlmClient> =
            Arc::new(ScriptedClient::scripted(vec![ScriptedClient::say("from inner")]));
        let client = FakeModelFallback::new(inner);

        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = events.clone();
        let sink = move |event: LlmEvent| sink_events.lock().unwrap().push(event);

        let intercepted = client
            .stream_turn(&request("fake/text", vec![], vec![user("hi")]), &sink)
            .await
            .expect("fake turn");
        assert!(text_of(&intercepted).contains("I'm test provider"));

        let delegated = client
            .stream_turn(&request("real-model", vec![], vec![user("hi")]), &sink)
            .await
            .expect("delegated turn");
        assert_eq!(text_of(&delegated), "from inner");
    }

    #[test]
    fn base_url_detection_is_explicit() {
        assert!(is_fake_base_url("fake://"));
        assert!(is_fake_base_url(" FAKE:// "));
        assert!(is_fake_base_url("Fake://anything"));
        assert!(!is_fake_base_url("fakehost://x"));
        assert!(!is_fake_base_url("https://api.anthropic.com"));
        assert!(!is_fake_base_url("fake"));
        assert!(!is_fake_base_url(""));
    }

    #[test]
    fn scenario_catalogue_lists_every_scenario_once() {
        let ids = scenario_model_ids();
        assert_eq!(ids.len(), 9);
        assert!(ids.contains(&"test".to_string()));
        assert!(ids.contains(&"test/error".to_string()));
        assert!(!ids.iter().any(|id| id.starts_with("fake/")));
    }
}
