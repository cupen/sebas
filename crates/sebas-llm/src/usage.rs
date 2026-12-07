//! 上游响应的中立 usage 形状。
//!
//! 逐字段 `Option`：`None` = 该计数未观测（绝不全零冒充）。与领域层的
//! `TurnTokenUsage` 字段同名同义，但本 crate 是叶子——跨层换算由消费方在
//! 自己的边界做（`sebas-agent` 的 `llm` 适配模块提供 `From`）。

use serde_json::Value;

/// 一次上游响应/流的 token 用量。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
}

impl Usage {
    /// 是否携带**任何** token 计数（从未上报的回合不冒充已上报）。
    pub fn reports_any_tokens(&self) -> bool {
        self.input_tokens.is_some()
            || self.output_tokens.is_some()
            || self.cache_read_input_tokens.is_some()
            || self.cache_creation_input_tokens.is_some()
    }

    /// 同一消息的**累积帧**合并：`other` 的 `Some` 字段覆盖 `self` 同名字段，
    /// `None` 保留原值（SSE 的 `message_start`/`message_delta` 是累计读数）。
    pub fn merge_latest(&mut self, other: &Usage) {
        if other.input_tokens.is_some() {
            self.input_tokens = other.input_tokens;
        }
        if other.output_tokens.is_some() {
            self.output_tokens = other.output_tokens;
        }
        if other.cache_read_input_tokens.is_some() {
            self.cache_read_input_tokens = other.cache_read_input_tokens;
        }
        if other.cache_creation_input_tokens.is_some() {
            self.cache_creation_input_tokens = other.cache_creation_input_tokens;
        }
    }

    /// 从一份响应体/流帧 JSON 解析 usage（Anthropic 与 OpenAI 两形状）。
    ///
    /// - Anthropic：`input_tokens` / `output_tokens` /
    ///   `cache_read_input_tokens` / `cache_creation_input_tokens`；
    /// - OpenAI：`prompt_tokens` / `completion_tokens`
    ///   （缓存命中在 `prompt_tokens_details.cached_tokens`）。
    ///
    /// 无 usage 字段 / 非 JSON 对象 → 全 `None`（按「未观测」处理）。
    pub fn from_response_json(v: &Value) -> Self {
        let Some(obj) = v.as_object() else {
            return Usage::default();
        };
        let get = |key: &str| obj.get(key).and_then(|x| x.as_u64());
        if get("input_tokens").is_some()
            || get("output_tokens").is_some()
            || get("cache_read_input_tokens").is_some()
            || get("cache_creation_input_tokens").is_some()
        {
            Usage {
                input_tokens: get("input_tokens"),
                output_tokens: get("output_tokens"),
                cache_read_input_tokens: get("cache_read_input_tokens"),
                cache_creation_input_tokens: get("cache_creation_input_tokens"),
            }
        } else {
            Usage {
                input_tokens: get("prompt_tokens"),
                output_tokens: get("completion_tokens"),
                cache_read_input_tokens: obj
                    .get("prompt_tokens_details")
                    .and_then(|d| d.get("cached_tokens"))
                    .and_then(|x| x.as_u64()),
                cache_creation_input_tokens: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn anthropic_shape_is_parsed() {
        let u = Usage::from_response_json(&json!({
            "input_tokens": 5,
            "output_tokens": 8,
            "cache_read_input_tokens": 2,
            "cache_creation_input_tokens": 1,
        }));
        assert_eq!(u.input_tokens, Some(5));
        assert_eq!(u.output_tokens, Some(8));
        assert_eq!(u.cache_read_input_tokens, Some(2));
        assert_eq!(u.cache_creation_input_tokens, Some(1));
    }

    #[test]
    fn openai_shape_is_parsed() {
        let u = Usage::from_response_json(&json!({
            "prompt_tokens": 12,
            "completion_tokens": 34,
            "prompt_tokens_details": {"cached_tokens": 6},
        }));
        assert_eq!(u.input_tokens, Some(12));
        assert_eq!(u.output_tokens, Some(34));
        assert_eq!(u.cache_read_input_tokens, Some(6));
        assert_eq!(u.cache_creation_input_tokens, None);
    }

    #[test]
    fn absent_usage_stays_all_none() {
        assert_eq!(Usage::from_response_json(&json!(null)), Usage::default());
        assert!(!Usage::default().reports_any_tokens());
    }

    #[test]
    fn merge_latest_overlays_only_present_fields() {
        let mut acc = Usage {
            input_tokens: Some(5),
            ..Default::default()
        };
        acc.merge_latest(&Usage {
            output_tokens: Some(8),
            ..Default::default()
        });
        assert_eq!(acc.input_tokens, Some(5));
        assert_eq!(acc.output_tokens, Some(8));
        acc.merge_latest(&Usage {
            input_tokens: Some(9),
            ..Default::default()
        });
        assert_eq!(acc.input_tokens, Some(9), "latest cumulative value wins");
        assert!(acc.reports_any_tokens());
    }
}
