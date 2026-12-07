//! 供应商无关的消息形状（自 `sebas-agent::message` 上移）。
//!
//! serde 形状与 Anthropic Messages wire format 对齐（`type` tag + snake_case），
//! 请求体装配与应答解析都以它为准；调用方不再各持一份。

use serde::{Deserialize, Serialize};

/// 会话消息角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

/// 消息内容块。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        tool_use_id: String,
        content: String,
        #[serde(default)]
        is_error: bool,
    },
    /// 多模态内容块：与 Anthropic wire 对齐
    /// `{"type":"image","source":{"type":"base64","media_type":…,"data":…}}`。
    Image {
        source: ImageSource,
    },
}

/// 图片数据源（base64）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImageSource {
    Base64 { media_type: String, data: String },
}

/// 一条消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

impl Message {
    pub fn user_text(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }
}

/// 构造请求消息时剔除 thinking 块（多轮回传需要 signature，本实现不启用扩展思考）。
pub fn strip_thinking(content: &[ContentBlock]) -> Vec<ContentBlock> {
    content
        .iter()
        .filter(|b| !matches!(b, ContentBlock::Thinking { .. }))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// wire tag 形状与 Anthropic 对齐（搬迁前后逐字一致）。
    #[test]
    fn blocks_round_trip_on_the_anthropic_wire() {
        let blocks = vec![
            ContentBlock::Text { text: "hi".into() },
            ContentBlock::Thinking {
                thinking: "why".into(),
            },
            ContentBlock::ToolUse {
                id: "toolu_1".into(),
                name: "glob".into(),
                input: serde_json::json!({"pattern": "**/*.rs"}),
            },
            ContentBlock::ToolResult {
                tool_use_id: "toolu_1".into(),
                content: "a.rs".into(),
                is_error: false,
            },
            ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "aGVsbG8=".into(),
                },
            },
        ];
        for block in &blocks {
            let json = serde_json::to_string(block).unwrap();
            let back: ContentBlock = serde_json::from_str(&json).unwrap();
            assert_eq!(&back, block);
        }
        let j = serde_json::to_value(&blocks[2]).unwrap();
        assert_eq!(j["type"], "tool_use");
        let j = serde_json::to_value(&blocks[4]).unwrap();
        assert_eq!(j["type"], "image");
        assert_eq!(j["source"]["type"], "base64");
    }

    #[test]
    fn strip_thinking_keeps_everything_else() {
        let blocks = vec![
            ContentBlock::Thinking {
                thinking: "x".into(),
            },
            ContentBlock::Text { text: "y".into() },
            ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "aGVsbG8=".into(),
                },
            },
        ];
        let stripped = strip_thinking(&blocks);
        assert_eq!(stripped.len(), 2);
        assert!(matches!(&stripped[0], ContentBlock::Text { .. }));
        assert!(matches!(&stripped[1], ContentBlock::Image { .. }));
    }
}
