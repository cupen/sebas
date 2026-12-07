//! `pi::sdk::AgentEvent` → `sebas_acp::DriverEvent` 翻译（embed-pi-agent-runtime D5）。
//!
//! 蓝本是 `sebas-acp/src/pi/codec.rs::translate_event`（RPC 帧 → DriverEvent），
//! 这里删去 JSON 帧解析层、直接对 SDK 枚举匹配。语义纪律与旧驱动一致：
//!
//! - `Finished` **不在**本模块产出：回合边界锚在 `prompt()` future settle 之后，
//!   由驱动层统一发出（重试/compaction/排队消息都在同一回合内）。
//! - 累计 usage 逐条去重（`MessageUpdate` 每条都带整条 assistant 消息的累计
//!   usage），只在计数变化时上报；每回合开轮经 [`Translator::begin_turn`] 复位。
//! - 工具结果的展示形态与旧驱动一致：拼 `content` 里的 text 块，没有 text 块
//!   时序列化整个对象（保真兜底）。

use pi::sdk::{AgentEvent, AssistantMessageEvent, Message, ModelEntry, ModelRegistry, ToolOutput};
use sebas_acp::{DriverEvent, AcpModelInfo, TurnUsage};
use std::collections::HashSet;

/// 翻译器状态：usage 去重（每回合复位）。
#[derive(Debug, Default)]
pub(crate) struct Translator {
    last_usage: Option<(u64, u64, u64, u64)>,
}

impl Translator {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 新回合：usage 从头累计（pi 的 usage 是当前 assistant 响应的累计值，
    /// 跨回合不复位会让第二回合的零头被去重吞掉）。
    pub(crate) fn begin_turn(&mut self) {
        self.last_usage = None;
    }
}

/// 一条 SDK 事件 → 零到多条 `DriverEvent`。回合 settle / 终态错误由驱动层处理。
pub(crate) fn translate_agent_event(
    session_id: &str,
    event: &AgentEvent,
    translator: &mut Translator,
) -> Vec<DriverEvent> {
    let sid = || session_id.to_string();
    match event {
        AgentEvent::MessageUpdate {
            message,
            assistant_message_event,
        } => {
            let mut out = Vec::new();
            if let Message::Assistant(assistant) = message {
                let u = &assistant.usage;
                let key = (u.input, u.output, u.cache_read, u.cache_write);
                let non_empty = key != (0, 0, 0, 0);
                if non_empty && translator.last_usage != Some(key) {
                    translator.last_usage = Some(key);
                    out.push(DriverEvent::UsageUpdate {
                        session_id: sid(),
                        usage: TurnUsage {
                            model: Some(format!("{}/{}", assistant.provider, assistant.model)),
                            input_tokens: Some(u.input),
                            output_tokens: Some(u.output),
                            cache_read_input_tokens: Some(u.cache_read),
                            cache_creation_input_tokens: Some(u.cache_write),
                        },
                    });
                }
            }
            match assistant_message_event {
                AssistantMessageEvent::TextDelta { delta, .. } if !delta.is_empty() => {
                    out.push(DriverEvent::TextDelta {
                        session_id: sid(),
                        delta: delta.clone(),
                    });
                }
                AssistantMessageEvent::ThinkingDelta { delta, .. } if !delta.is_empty() => {
                    out.push(DriverEvent::ThinkingDelta {
                        session_id: sid(),
                        delta: delta.clone(),
                    });
                }
                // toolcall_* 流式形态不产出独立事件：完整参数由紧随其后的
                // `ToolExecutionStart` 一次性携带（旧驱动同口径）。
                _ => {}
            }
            out
        }
        AgentEvent::ToolExecutionStart {
            tool_call_id,
            tool_name,
            args,
        } => vec![DriverEvent::ToolStart {
            session_id: sid(),
            tool_name: tool_name.clone(),
            args: args.clone(),
            tool_use_id: non_empty_call_id(tool_call_id),
        }],
        AgentEvent::ToolExecutionUpdate {
            tool_call_id: _,
            tool_name,
            partial_result,
            ..
        } => vec![DriverEvent::ToolProgress {
            session_id: sid(),
            tool_name: tool_name.clone(),
            progress: render_tool_output(partial_result),
        }],
        AgentEvent::ToolExecutionEnd {
            tool_call_id,
            tool_name,
            result,
            ..
        } => vec![DriverEvent::ToolEnd {
            session_id: sid(),
            tool_name: tool_name.clone(),
            result: render_tool_output(result),
            tool_use_id: non_empty_call_id(tool_call_id),
        }],
        // 其余事件（AgentStart/AgentEnd/Turn*/Message*/compaction/retry/
        // failover/provider-error…）不发明新 DriverEvent：回合边界与错误由驱动层
        // 用 prompt future 的 settle 结果统一收口。
        _ => Vec::new(),
    }
}

/// 工具输出 → 展示字符串：拼接 `content` 里的 text 块；没有 text 块时序列化
/// 整个对象（保真兜底）。
fn render_tool_output(output: &ToolOutput) -> String {
    let texts: Vec<&str> = output
        .content
        .iter()
        .filter_map(|block| match block {
            pi::sdk::ContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    if !texts.is_empty() {
        return texts.join("\n");
    }
    serde_json::to_value(output)
        .ok()
        .filter(|value| !value.is_null())
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn non_empty_call_id(id: &str) -> Option<String> {
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

/// 模型选择面：`handle.model()` 的当前值 + registry 的全部 `provider/id`。
///
/// 与旧驱动握手的 `get_state` + `get_available_models` 同形：wire 词汇是
/// `provider/id`；空目录且无当前模型 → `None`（webui 不显示下拉）。
pub(crate) fn build_model_info(
    registry: &ModelRegistry,
    current: (String, String),
) -> Option<AcpModelInfo> {
    let current = format!("{}/{}", current.0, current.1);
    let mut seen = HashSet::new();
    let mut options: Vec<String> = Vec::new();
    for entry in registry.models() {
        if let Some(wire) = model_wire_id(entry)
            && seen.insert(wire.clone())
        {
            options.push(wire);
        }
    }
    if current.is_empty() || current == "/" {
        if options.is_empty() {
            return None;
        }
        return Some(AcpModelInfo {
            current: String::new(),
            options,
        });
    }
    if seen.insert(current.clone()) {
        options.insert(0, current.clone());
    }
    Some(AcpModelInfo { current, options })
}

fn model_wire_id(entry: &ModelEntry) -> Option<String> {
    let provider = entry.model.provider.trim();
    let id = entry.model.id.trim();
    if provider.is_empty() || id.is_empty() {
        return None;
    }
    Some(format!("{provider}/{id}"))
}

/// 裸模型 id → provider 的表（旧驱动 `model_index` 同义）：`set_model` 允许
/// 提交裸 id，需要反查 provider 才能落到 pi 的 `(provider, model)` 二元组。
pub(crate) fn model_provider_index(
    registry: &ModelRegistry,
) -> std::collections::HashMap<String, String> {
    let mut index = std::collections::HashMap::new();
    for entry in registry.models() {
        let provider = entry.model.provider.trim();
        let id = entry.model.id.trim();
        if !provider.is_empty() && !id.is_empty() {
            index
                .entry(id.to_string())
                .or_insert_with(|| provider.to_string());
        }
    }
    index
}

/// 模型 id 提交形态 → `(provider, bare_id)`。`provider/id` 直接拆；裸 id 查
/// 握手期索引；无 `/` 且未知 → `None`（调用方如实报错，不猜 provider）。
pub(crate) fn resolve_model_ref(
    model_id: &str,
    index: &std::collections::HashMap<String, String>,
) -> Option<(String, String)> {
    if let Some((provider, bare)) = model_id.split_once('/') {
        if !provider.is_empty() && !bare.is_empty() {
            return Some((provider.to_string(), bare.to_string()));
        }
        return None;
    }
    index
        .get(model_id)
        .map(|provider| (provider.clone(), model_id.to_string()))
}

/// `set_model` 失败回执：非终态 `Error` + 稳定标记（会话仍可用，模型未变）。
pub(crate) fn set_model_failure(session_id: &str, model_id: &str, error: &str) -> DriverEvent {
    DriverEvent::Error {
        session_id: session_id.to_string(),
        message: format!(
            "set model {model_id:?} 被拒绝（{error}），{}",
            sebas_acp::MODEL_UNCHANGED_MARKER
        ),
        terminal: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pi::sdk::{AssistantMessage, Cost, StopReason, Usage, UserMessage};
    use std::sync::Arc;

    fn assistant(usage: Usage) -> AssistantMessage {
        AssistantMessage {
            content: Vec::new(),
            api: "anthropic".into(),
            provider: "anthropic".into(),
            model: "m-1".into(),
            usage,
            stop_reason: StopReason::Stop,
            stop_details: None,
            error_message: None,
            timestamp: 0,
        }
    }

    fn update(event: AssistantMessageEvent) -> AgentEvent {
        AgentEvent::MessageUpdate {
            message: Message::Assistant(Arc::new(assistant(Usage {
                input: 10,
                output: 2,
                cache_read: 0,
                cache_write: 0,
                total_tokens: 12,
                cost: Cost::default(),
                billing: None,
            }))),
            assistant_message_event: event,
        }
    }

    #[test]
    fn text_and_thinking_deltas_translate() {
        let mut tr = Translator::new();
        let evts = translate_agent_event(
            "s",
            &update(AssistantMessageEvent::TextDelta {
                content_index: 0,
                delta: "hello".into(),
                partial: Arc::new(assistant(Usage::default())),
            }),
            &mut tr,
        );
        assert!(evts.iter().any(|e| matches!(
            e,
            DriverEvent::TextDelta { delta, .. } if delta == "hello"
        )));
        assert!(
            evts.iter()
                .any(|e| matches!(e, DriverEvent::UsageUpdate { .. }))
        );

        let evts = translate_agent_event(
            "s",
            &update(AssistantMessageEvent::ThinkingDelta {
                content_index: 0,
                delta: "hmm".into(),
                partial: Arc::new(assistant(Usage::default())),
            }),
            &mut tr,
        );
        assert!(evts.iter().any(|e| matches!(
            e,
            DriverEvent::ThinkingDelta { delta, .. } if delta == "hmm"
        )));
    }

    #[test]
    fn toolcall_delta_produces_no_content_event() {
        let mut tr = Translator::new();
        let evts = translate_agent_event(
            "s",
            &update(AssistantMessageEvent::ToolCallDelta {
                content_index: 1,
                delta: "{\"a\":".into(),
                partial: Arc::new(assistant(Usage::default())),
            }),
            &mut tr,
        );
        assert!(
            evts.iter()
                .all(|event| matches!(event, DriverEvent::UsageUpdate { .. })),
            "toolcall deltas carry no content events: {evts:?}"
        );
    }

    #[test]
    fn usage_is_deduplicated_and_reset_per_turn() {
        let mut tr = Translator::new();
        let count_usage = |tr: &mut Translator| {
            translate_agent_event(
                "s",
                &update(AssistantMessageEvent::Start {
                    partial: Arc::new(assistant(Usage::default())),
                }),
                tr,
            )
            .into_iter()
            .filter(|e| matches!(e, DriverEvent::UsageUpdate { .. }))
            .count()
        };
        assert_eq!(count_usage(&mut tr), 1);
        assert_eq!(count_usage(&mut tr), 0, "same usage is deduped");
        tr.begin_turn();
        assert_eq!(count_usage(&mut tr), 1, "new turn re-reports");
    }

    #[test]
    fn tool_events_translate_with_call_ids() {
        let mut tr = Translator::new();
        let start = AgentEvent::ToolExecutionStart {
            tool_call_id: "c1".into(),
            tool_name: "bash".into(),
            args: serde_json::json!({"command": "ls"}),
        };
        let evts = translate_agent_event("s", &start, &mut tr);
        assert!(matches!(
            evts.as_slice(),
            [DriverEvent::ToolStart { tool_name, tool_use_id: Some(id), .. }]
                if tool_name == "bash" && id == "c1"
        ));

        let end = AgentEvent::ToolExecutionEnd {
            tool_call_id: "c1".into(),
            tool_name: "bash".into(),
            result: ToolOutput {
                content: vec![pi::sdk::ContentBlock::Text(pi::sdk::TextContent {
                    text: "done".into(),
                    text_signature: None,
                })],
                details: None,
                is_error: false,
            },
            is_error: false,
        };
        let evts = translate_agent_event("s", &end, &mut tr);
        assert!(matches!(
            evts.as_slice(),
            [DriverEvent::ToolEnd { result, tool_use_id: Some(id), .. }]
                if result == "done" && id == "c1"
        ));
    }

    #[test]
    fn agent_end_and_user_messages_are_not_new_events() {
        let mut tr = Translator::new();
        let evts = translate_agent_event(
            "s",
            &AgentEvent::MessageStart {
                message: Message::User(UserMessage {
                    content: pi::sdk::UserContent::Text("hi".into()),
                    timestamp: 0,
                }),
            },
            &mut tr,
        );
        assert!(evts.is_empty());
        let evts = translate_agent_event(
            "s",
            &AgentEvent::AgentEnd {
                session_id: "pi-1".into(),
                messages: Vec::new(),
                error: None,
            },
            &mut tr,
        );
        assert!(
            evts.is_empty(),
            "Finished is anchored by the driver, not here"
        );
    }

    #[test]
    fn model_ref_resolution() {
        let mut index = std::collections::HashMap::new();
        index.insert("claude-sonnet".to_string(), "anthropic".to_string());
        assert_eq!(
            resolve_model_ref("anthropic/claude-sonnet", &index),
            Some(("anthropic".into(), "claude-sonnet".into()))
        );
        assert_eq!(
            resolve_model_ref("claude-sonnet", &index),
            Some(("anthropic".into(), "claude-sonnet".into()))
        );
        assert_eq!(resolve_model_ref("unknown", &index), None);
        assert_eq!(resolve_model_ref("bad/", &index), None);
    }
}
