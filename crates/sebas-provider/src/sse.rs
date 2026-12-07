//! SSE 增量计量类型（原 `sebas-router::sse::UsageInfo`）。
//!
//! `test_provider` 的流式场景应答需要与 router 的旁路 SSE 解析器共用同一
//! usage 计数形状，故该纯类型随场景代码下沉到本 crate。

/// 提取出的 usage 计数。全字段 `Option`：未观测到的字段保持 `None`，由
/// `SseUsageParser::feed` 增量 merge（`Some` 覆盖 `None`）。cache_* 仅 Anthropic
/// 协议会填；OpenAI 协议恒为 `None`。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UsageInfo {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_creation_tokens: Option<u64>,
}

impl UsageInfo {
    /// 合并：`other` 中 `Some` 的字段覆盖 `self`。用于增量解析时累加最新观测
    /// （如 Anthropic：message_start 给 input+cache_*，message_delta 后给 output）。
    pub fn merge(&mut self, other: UsageInfo) {
        if other.input_tokens.is_some() {
            self.input_tokens = other.input_tokens;
        }
        if other.output_tokens.is_some() {
            self.output_tokens = other.output_tokens;
        }
        if other.cache_read_tokens.is_some() {
            self.cache_read_tokens = other.cache_read_tokens;
        }
        if other.cache_creation_tokens.is_some() {
            self.cache_creation_tokens = other.cache_creation_tokens;
        }
    }
}
