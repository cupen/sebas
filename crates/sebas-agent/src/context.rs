//! 上下文管理（spec「Context management」「Project memory injection」）：
//! 项目记忆（`AGENTS.md` 在前、`CLAUDE.md` 在后）注入系统提示词，以及请求
//! 组装边界的确定性预算（消息条数 / 估算 token / 工具声明上限）。

use crate::message::{BudgetConfig, ContentBlock, ImageSource, Message};
use std::path::PathBuf;

/// 模型 `tools` 数组的声明上限（API 硬约束）。请求组装边界据此确定性截断。
pub const MAX_TOOL_DECLARATIONS: usize = 128;

/// 上下文窗口逼近此比例即干净收尾（budget-exhausted 语义，不是错误）。
pub const CONTEXT_FINISH_RATIO: f64 = 0.9;

/// 项目记忆：会话工作目录里的 `AGENTS.md` / `CLAUDE.md`，存在才注入。
pub struct ProjectMemory {
    workdir: PathBuf,
}

impl ProjectMemory {
    pub fn new(workdir: impl Into<PathBuf>) -> Self {
        Self {
            workdir: workdir.into(),
        }
    }

    /// 身份段 + 工作目录 + 项目指令（`AGENTS.md` 在前、`CLAUDE.md` 在后）。
    pub fn system_prompt(&self) -> String {
        let mut s = format!(
            "你是 sebas，sebas 的进程内编码代理。当前工作目录：{}。\n\
             工作纪律：修改文件前先 read；工具失败时读取错误输出并自愈；不臆测文件内容；保持改动最小。",
            self.workdir.display()
        );
        for name in ["AGENTS.md", "CLAUDE.md"] {
            if let Ok(content) = std::fs::read_to_string(self.workdir.join(name))
                && !content.trim().is_empty()
            {
                s.push_str(&format!("\n\n=== {name}（项目指令） ===\n{content}"));
            }
        }
        s
    }
}

/// 粗粒度 token 估算：chars/4 + 每块常数开销（不追求精确，只求比真值略高以
/// 保守收尾）。多模态块按 base64 载荷字符计入——内容同样占据上下文。
pub fn estimate_tokens(system: &str, history: &[Message]) -> usize {
    let mut tokens = system.chars().count() / 4;
    for m in history {
        for b in &m.content {
            tokens += 8;
            let chars = match b {
                ContentBlock::Text { text } => text.chars().count(),
                ContentBlock::ToolUse { input, .. } => input.to_string().chars().count(),
                ContentBlock::ToolResult { content, .. } => content.chars().count(),
                ContentBlock::Image {
                    source: ImageSource::Base64 { data, .. },
                } => data.chars().count(),
                ContentBlock::Thinking { .. } => 0,
            };
            tokens += chars / 4;
        }
    }
    tokens
}

/// 按模型上下文窗口推导 Assembly 预算：`est_token_budget = 窗口 × 0.9`（向下
/// 取整，略保守），其余维度取默认。
pub fn budget_for_context_window(window_tokens: usize) -> BudgetConfig {
    BudgetConfig {
        est_token_budget: (window_tokens as f64 * CONTEXT_FINISH_RATIO) as usize,
        ..BudgetConfig::default()
    }
}

/// 请求组装边界：把工具声明确定性截断到 API 上限（保留响应序前缀）。
pub fn cap_tool_declarations<T>(mut declarations: Vec<T>) -> Vec<T> {
    if declarations.len() > MAX_TOOL_DECLARATIONS {
        declarations.truncate(MAX_TOOL_DECLARATIONS);
    }
    declarations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Role;

    #[test]
    fn memory_files_inject_in_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "AGENTS-MARKER-CONTENT").unwrap();
        std::fs::write(dir.path().join("CLAUDE.md"), "CLAUDE-MARKER-CONTENT").unwrap();
        let s = ProjectMemory::new(dir.path()).system_prompt();
        assert!(s.contains("AGENTS-MARKER-CONTENT"));
        assert!(s.contains("CLAUDE-MARKER-CONTENT"));
        assert!(
            s.find("AGENTS.md（项目指令）").unwrap() < s.find("CLAUDE.md（项目指令）").unwrap(),
            "AGENTS.md must come before CLAUDE.md"
        );
        assert!(s.contains(&dir.path().display().to_string()));
    }

    #[test]
    fn memory_without_files_is_base_only() {
        let dir = tempfile::tempdir().unwrap();
        let s = ProjectMemory::new(dir.path()).system_prompt();
        assert!(!s.contains("项目指令"));
        assert!(s.contains(&dir.path().display().to_string()));
    }

    #[test]
    fn blank_memory_file_is_not_injected() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "   \n\t\n").unwrap();
        let s = ProjectMemory::new(dir.path()).system_prompt();
        assert!(!s.contains("AGENTS.md（项目指令）"));
    }

    #[test]
    fn estimate_tokens_counts_image_payloads() {
        let history = vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "x".repeat(400),
                },
            }],
        }];
        assert!(estimate_tokens("", &history) >= 100);
        // thinking 块不计（回传前会被 strip）。
        let history = vec![Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Thinking {
                thinking: "x".repeat(400),
            }],
        }];
        assert_eq!(estimate_tokens("", &history), 8);
    }

    #[test]
    fn budget_for_context_window_derives_ratio_budget() {
        let b = budget_for_context_window(200_000);
        assert_eq!(b.est_token_budget, 180_000);
        let d = BudgetConfig::default();
        assert_eq!(b.max_messages, d.max_messages);
        assert_eq!(b.max_model_calls, d.max_model_calls);
        assert_eq!(CONTEXT_FINISH_RATIO, 0.9);
        assert_eq!(MAX_TOOL_DECLARATIONS, 128);
    }

    #[test]
    fn tool_declaration_cap_truncates_deterministically() {
        let capped = cap_tool_declarations((0..130).collect::<Vec<_>>());
        assert_eq!(capped.len(), MAX_TOOL_DECLARATIONS);
        assert_eq!(capped[0], 0);
        assert_eq!(*capped.last().unwrap(), MAX_TOOL_DECLARATIONS as u32 - 1);
    }
}
