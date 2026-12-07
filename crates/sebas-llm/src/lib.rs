//! `sebas-llm` — 供应商无关的模型调用面（design D3）。
//!
//! 工作区内**唯一**的供应商协议实现与**唯一**的客户端契约：请求体形状、
//! 应答解析、增量流分帧都只在这里；内置 agent、provider 探测与 `fake`
//! 上游都经它出网或复用它的类型。新增供应商只需在本 crate 内加一个实现。
//!
//! # 契约
//!
//! - [`LlmClient`]：流式回合的唯一入口；流式增量经 [`LlmEvent`] 回调，future
//!   resolve 时整轮内容已装配完成（[`LlmTurn`]）。
//! - [`CompletionClient`]：一次性（非流式）回合的唯一入口——自动标题等旁路
//!   调用经它出网，不再自拼请求体/自解析应答。
//! - [`LlmEvent`]：供应商无关的事件词表（文本/思考增量、工具调用开始/
//!   参数增量/结束、usage、终止原因）。上游未知块类型以
//!   [`LlmErrorKind::ProtocolViolation`] 收尾，不静默丢弃。
//! - [`LlmError`]：具名分类（鉴权/限流/上游 5xx/网络/协议违例/请求被拒），
//!   下游按类别决定重试或终止，不解析文案。
//! - 凭据只经内存注入构造（[`Auth`]）；不落盘、不进 argv、不进子进程 env，
//!   `Debug` 输出对凭据原文脱敏。
//!
//! # 叶子纪律
//!
//! 本 crate 不依赖任何 `sebas-*` crate；`cargo tree -p sebas-llm` 的机械
//! 断言钉在 `tests/leaf_discipline.rs`。

#![forbid(unsafe_code)]

pub mod anthropic;
pub mod fake;
pub mod message;
pub mod openai;
pub mod protocol;
pub mod usage;
pub mod wire;

use async_trait::async_trait;
use serde_json::Value;

pub use anthropic::{AnthropicCompletionClient, AnthropicMessagesClient, Auth};
pub use fake::FakeLlmClient;
pub use message::{ContentBlock, ImageSource, Message, Role, strip_thinking};
pub use openai::OpenAiChatCompletionClient;
pub use protocol::ProviderProtocol;
pub use usage::Usage;

/// 暴露给模型的工具声明（映射 Anthropic `tools` 数组条目）。
#[derive(Debug, Clone)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// 一次 LLM 请求。
#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub model: String,
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSchema>,
    pub max_tokens: u32,
}

/// 停止原因（上游 stop_reason 的中立映射）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Other(String),
}

/// 流式增量事件词表：供应商无关。`sink` 在解析过程中同步回调（delta 尽快
/// 到达界面）；工具参数只有到块结束才完整（[`LlmEvent::ToolCallEnd`]）。
#[derive(Debug, Clone, PartialEq)]
pub enum LlmEvent {
    TextDelta(String),
    ThinkingDelta(String),
    ToolCallStart { id: String, name: String },
    ToolCallArgs { id: String, delta: String },
    ToolCallEnd { id: String, input: Value },
    Usage(Usage),
    Stop(StopReason),
}

/// 一轮装配完成的模型响应。
#[derive(Debug, Clone)]
pub struct LlmTurn {
    pub content: Vec<ContentBlock>,
    pub stop_reason: StopReason,
    /// 上游响应的 usage；全 `None` = 上游未带（调用方按「只计请求数」处理）。
    pub usage: Usage,
}

impl LlmTurn {
    /// 无 usage 的响应（fake 桩 / 未携带 usage 的上游）。
    pub fn without_usage(content: Vec<ContentBlock>, stop_reason: StopReason) -> Self {
        LlmTurn {
            content,
            stop_reason,
            usage: Usage::default(),
        }
    }
}

/// 上游失败的具名类别（spec「Upstream failures are classified, not stringly」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LlmErrorKind {
    /// 鉴权失败（401/403）：换配置也没用。
    Authentication,
    /// 限流（429）。
    RateLimited,
    /// 上游 5xx。
    UpstreamServer,
    /// 网络中断（连接失败、流被截断）。
    Network,
    /// 协议违例（未知块类型、无法装配的分帧）。
    ProtocolViolation,
    /// 请求被拒（其它 4xx / 客户端拒绝发送的请求）。
    RequestRejected,
}

impl LlmErrorKind {
    /// 该类别是否值得重试（限流、5xx、网络）。
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            LlmErrorKind::RateLimited | LlmErrorKind::UpstreamServer | LlmErrorKind::Network
        )
    }
}

/// LLM 错误：具名类别 + 可读原因。`terminal` 是既有行为位（会话是否不可恢复），
/// 由构造点显式给出——分类与它解耦，下游两者都可用。
#[derive(Debug, Clone)]
pub struct LlmError {
    pub kind: LlmErrorKind,
    pub message: String,
    terminal: bool,
}

impl LlmError {
    /// 按类别的默认终态位构造（仅重试类为 `terminal=false`）。
    pub fn new(kind: LlmErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            terminal: !kind.is_retryable(),
        }
    }

    /// 覆盖终态位（保留既有行为：同一类别在不同阶段的终态语义可能不同）。
    pub fn with_terminal(mut self, terminal: bool) -> Self {
        self.terminal = terminal;
        self
    }

    /// 既有便捷构造：可重试（非终态）。
    pub fn retryable(message: impl Into<String>) -> Self {
        Self::new(LlmErrorKind::Network, message).with_terminal(false)
    }

    /// 既有便捷构造：终态。
    pub fn terminal(message: impl Into<String>) -> Self {
        Self::new(LlmErrorKind::RequestRejected, message).with_terminal(true)
    }

    /// 会话是否不可恢复。
    pub fn is_terminal(&self) -> bool {
        self.terminal
    }
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}llm error ({:?}): {}",
            if self.terminal { "[terminal] " } else { "" },
            self.kind,
            self.message
        )
    }
}

impl std::error::Error for LlmError {}

/// LLM 客户端：所有模型调用的唯一契约。
#[async_trait]
pub trait LlmClient: Send + Sync {
    async fn stream_turn(
        &self,
        req: &LlmRequest,
        sink: &(dyn Fn(LlmEvent) + Send + Sync),
    ) -> Result<LlmTurn, LlmError>;
}

/// 一次性（非流式）请求：自动标题等旁路调用。
#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub model: String,
    pub prompt: String,
    pub max_tokens: u32,
}

/// 一次性模型调用的唯一契约：调用方只给请求，形状与解析由实现承担。
#[async_trait]
pub trait CompletionClient: Send + Sync {
    /// 返回模型回复的纯文本；上游形状不符 → [`LlmErrorKind::ProtocolViolation`]。
    async fn complete(&self, req: &CompletionRequest) -> Result<String, LlmError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_kinds_carry_retry_semantics() {
        let auth = LlmError::new(LlmErrorKind::Authentication, "401");
        let limited = LlmError::new(LlmErrorKind::RateLimited, "429");
        let upstream = LlmError::new(LlmErrorKind::UpstreamServer, "503");
        let network = LlmError::new(LlmErrorKind::Network, "reset");
        let protocol = LlmError::new(LlmErrorKind::ProtocolViolation, "unknown block");
        let rejected = LlmError::new(LlmErrorKind::RequestRejected, "400");

        assert!(auth.is_terminal(), "auth failure is terminal");
        assert!(protocol.is_terminal());
        assert!(rejected.is_terminal());
        assert!(!limited.is_terminal(), "429 is retryable");
        assert!(!upstream.is_terminal(), "5xx is retryable");
        assert!(!network.is_terminal(), "network reset is retryable");
        // 分类即判据：下游不需要读文案。
        assert_eq!(limited.kind, LlmErrorKind::RateLimited);
        assert_ne!(limited.kind, auth.kind);
    }

    #[test]
    fn terminal_override_preserves_phase_semantics() {
        let e = LlmError::new(LlmErrorKind::Network, "mid-stream cut").with_terminal(true);
        assert!(
            e.is_terminal(),
            "mid-stream transport failure stays terminal"
        );
    }
}
