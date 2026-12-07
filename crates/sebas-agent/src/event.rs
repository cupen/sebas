//! 内核自己的 agent 事件词表与回合结局。
//!
//! 内置 agent **不**经驱动词表（design D6）：它发自己的 `AgentEvent`，由根 crate
//! 的 `SebasBackend` 直接翻译成产品事件。事件不带 session id——内核是单会话的，
//! 会话身份由宿主持有。

use crate::message::ToolOutput;
use sebas_domain::usage::TurnTokenUsage;
use sebas_llm::Usage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

/// 正常收尾原因。预算耗尽也走 `Finished`（spec：不是 error）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinishReason {
    EndTurn,
    MaxTokens,
    /// `which`: "model_calls" | "tool_calls" | "turn_deadline" | "messages" | "tokens"
    Budget {
        which: &'static str,
    },
}

/// 一轮 turn 的结局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Finished { reason: FinishReason },
    Cancelled,
    Failed { terminal: bool, message: String },
}

/// 一轮 turn 的汇总数据（宿主据此落账）。
#[derive(Debug, Clone)]
pub struct TurnSummary {
    pub outcome: TurnOutcome,
    pub model_calls: u32,
    pub tool_calls: u32,
    pub turn_ms: u64,
    /// 本回合全部模型调用的 usage 累计（逐字段求和；无上报保持 `None`）。
    pub usage: TurnTokenUsage,
}

/// 内核 agent 事件（单会话；serde 形状：`type` tag + snake_case）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    TextDelta {
        delta: String,
    },
    ThinkingDelta {
        delta: String,
    },
    ToolStart {
        tool_name: String,
        args: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
    },
    ToolProgress {
        tool_name: String,
        progress: String,
    },
    ToolEnd {
        tool_name: String,
        result: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
    },
    /// 策略审批请求（`request_id == tool_use_id`，permission-flow 关联契约）。
    PermissionRequest {
        request_id: String,
        tool_name: String,
        args: Value,
        reason: String,
    },
    /// 策略流结果：`allowed_once | allowed_session | escalated | denied | unavailable`。
    ToolPolicy {
        request_id: String,
        tool_name: String,
        outcome: String,
    },
    /// 工具结构化收尾（`ToolEnd` 的孪生事件）。
    ToolFinish {
        tool_name: String,
        ok: bool,
        truncated: bool,
        exit_code: Option<i32>,
    },
    /// 回合汇总（终态之后发射）。
    SessionSummary {
        model_calls: u32,
        tool_calls: u32,
        turn_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TurnTokenUsage>,
    },
    Finished,
    Error {
        message: String,
        #[serde(default)]
        terminal: bool,
    },
}

/// 事件总线：持有 broadcast 发送端，提供具名发射方法。
#[derive(Debug, Clone)]
pub struct EventStream {
    tx: broadcast::Sender<AgentEvent>,
}

impl Default for EventStream {
    fn default() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { tx }
    }
}

impl EventStream {
    pub fn new() -> Self {
        Self::default()
    }

    /// 每订阅者独立游标。
    pub fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.tx.subscribe()
    }

    fn send(&self, ev: AgentEvent) {
        // 无订阅者（headless）时 broadcast 返回 Err——正常，忽略。
        let _ = self.tx.send(ev);
    }

    pub fn text_delta(&self, delta: impl Into<String>) {
        self.send(AgentEvent::TextDelta {
            delta: delta.into(),
        });
    }

    pub fn thinking_delta(&self, delta: impl Into<String>) {
        self.send(AgentEvent::ThinkingDelta {
            delta: delta.into(),
        });
    }

    /// `tool_use_id` 与同一次调用的 `permission_request.request_id` 同源。
    pub fn tool_start(&self, tool_use_id: &str, tool_name: &str, args: Value) {
        self.send(AgentEvent::ToolStart {
            tool_name: tool_name.into(),
            args,
            tool_use_id: non_empty_id(tool_use_id),
        });
    }

    pub fn tool_progress(&self, tool_name: &str, progress: &str) {
        self.send(AgentEvent::ToolProgress {
            tool_name: tool_name.into(),
            progress: progress.into(),
        });
    }

    pub fn tool_end(&self, tool_use_id: &str, tool_name: &str, result: &str) {
        self.send(AgentEvent::ToolEnd {
            tool_name: tool_name.into(),
            result: result.into(),
            tool_use_id: non_empty_id(tool_use_id),
        });
    }

    pub fn tool_finish(&self, tool_name: &str, out: &ToolOutput) {
        self.send(AgentEvent::ToolFinish {
            tool_name: tool_name.into(),
            ok: out.ok,
            truncated: out.truncated,
            exit_code: out.exit_code,
        });
    }

    pub fn permission_request(
        &self,
        request_id: &str,
        tool_name: &str,
        args: &Value,
        reason: &str,
    ) {
        self.send(AgentEvent::PermissionRequest {
            request_id: request_id.into(),
            tool_name: tool_name.into(),
            args: args.clone(),
            reason: reason.into(),
        });
    }

    pub fn tool_policy(&self, request_id: &str, tool_name: &str, outcome: &str) {
        self.send(AgentEvent::ToolPolicy {
            request_id: request_id.into(),
            tool_name: tool_name.into(),
            outcome: outcome.into(),
        });
    }

    pub fn summary(&self, summary: &TurnSummary) {
        self.send(AgentEvent::SessionSummary {
            model_calls: summary.model_calls,
            tool_calls: summary.tool_calls,
            turn_ms: summary.turn_ms,
            usage: Some(summary.usage.clone()).filter(|u| u.reports_any_tokens()),
        });
    }

    /// 正常收尾（含预算耗尽）；`Cancelled` 走 [`EventStream::error`]（`terminal=false`）。
    pub fn finished(&self) {
        self.send(AgentEvent::Finished);
    }

    pub fn error(&self, message: String, terminal: bool) {
        self.send(AgentEvent::Error { message, terminal });
    }
}

/// 非空 id → `Some`，空串 → `None`（空 id 上 wire 会让无 id 调用错误配对）。
fn non_empty_id(id: &str) -> Option<String> {
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

/// 叶子类型换算：`sebas_llm::Usage` → 域层 [`TurnTokenUsage`]（字段同名同义）。
///
/// 叶子纪律使 `sebas-llm` 不能依赖域层，换算落在消费方边界（本函数）。
pub fn turn_usage(usage: &Usage) -> TurnTokenUsage {
    TurnTokenUsage {
        model: None,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_input_tokens: usage.cache_read_input_tokens,
        cache_creation_input_tokens: usage.cache_creation_input_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_events_round_trip_with_type_tag() {
        let evs = vec![
            AgentEvent::TextDelta { delta: "hi".into() },
            AgentEvent::ToolStart {
                tool_name: "bash".into(),
                args: serde_json::json!({"command": "ls"}),
                tool_use_id: Some("t1".into()),
            },
            AgentEvent::PermissionRequest {
                request_id: "t1".into(),
                tool_name: "bash".into(),
                args: serde_json::json!({"command": "rm"}),
                reason: "destructive".into(),
            },
            AgentEvent::Finished,
            AgentEvent::Error {
                message: "boom".into(),
                terminal: false,
            },
        ];
        for ev in &evs {
            let j = serde_json::to_string(ev).unwrap();
            let back: AgentEvent = serde_json::from_str(&j).unwrap();
            assert_eq!(&back, ev);
        }
        assert_eq!(
            serde_json::to_value(AgentEvent::Finished).unwrap()["type"],
            "finished"
        );
    }

    #[test]
    fn tool_use_id_is_additive_on_the_wire() {
        let ev = AgentEvent::ToolStart {
            tool_name: "bash".into(),
            args: serde_json::json!({}),
            tool_use_id: None,
        };
        assert!(
            serde_json::to_value(&ev)
                .unwrap()
                .get("tool_use_id")
                .is_none()
        );
    }

    #[test]
    fn turn_usage_converts_field_for_field() {
        let usage = Usage {
            input_tokens: Some(5),
            output_tokens: Some(8),
            cache_read_input_tokens: Some(2),
            cache_creation_input_tokens: None,
        };
        let turn = turn_usage(&usage);
        assert_eq!(turn.input_tokens, Some(5));
        assert_eq!(turn.output_tokens, Some(8));
        assert!(turn.reports_any_tokens());
        assert_eq!(turn_usage(&Usage::default()), TurnTokenUsage::default());
    }
}
