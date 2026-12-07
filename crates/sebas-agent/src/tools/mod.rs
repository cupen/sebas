//! 工具抽象与六件套装配。工具只做执行——策略门与审批在 [`crate::Agent`] 的
//! 回合循环里，不在工具内部。

pub mod bash;
pub mod fs_ops;
pub mod search;

use crate::message::ToolOutput;
use crate::policy::SandboxMode;
use sebas_llm::ToolSchema;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// 工具执行上下文：随会话创建、随 turn 换发新的取消令牌。
pub struct ToolCtx {
    /// 会话工作目录。
    pub workdir: PathBuf,
    /// 本 turn 的取消令牌；bash 等长任务据此自我终止。
    pub cancel: CancellationToken,
    /// 会话级已读文件集合（write / edit 的 read-before-write 门控）。
    pub read_files: Arc<Mutex<HashSet<PathBuf>>>,
}

impl ToolCtx {
    pub fn new(workdir: PathBuf, cancel: CancellationToken) -> Self {
        Self {
            workdir,
            cancel,
            read_files: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn mark_read(&self, p: &Path) {
        self.read_files
            .lock()
            .expect("read_files poisoned")
            .insert(p.to_path_buf());
    }

    pub fn was_read(&self, p: &Path) -> bool {
        self.read_files
            .lock()
            .expect("read_files poisoned")
            .contains(p)
    }
}

/// 统一工具接口：name / description / parameters 三元组直接映射为模型
/// `tools` 数组条目；错误是数据，绝不 panic。
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;

    /// 何时用 / 何时不用——写给模型看的契约。
    fn description(&self) -> String;

    /// JSON Schema（映射工具声明的 `input_schema`）。
    fn parameters(&self) -> serde_json::Value;

    async fn execute(&self, input: serde_json::Value, ctx: &ToolCtx) -> ToolOutput;
}

/// 六件套装配器（唯一的默认工具面；网络 / 多模态 / LSP 已移除）。
pub struct Toolset {
    tools: Vec<Arc<dyn Tool>>,
}

impl Toolset {
    /// 按 spec 顺序装配六件套；`bash_timeout` 为 bash 缺省时限。
    pub fn six(bash_timeout: Duration, sandbox: SandboxMode) -> Self {
        Self {
            tools: vec![
                Arc::new(bash::BashTool::new(bash_timeout, sandbox)),
                Arc::new(fs_ops::ReadTool),
                Arc::new(fs_ops::WriteTool),
                Arc::new(fs_ops::EditTool),
                Arc::new(search::GlobTool),
                Arc::new(search::GrepTool),
            ],
        }
    }

    pub fn into_tools(self) -> Vec<Arc<dyn Tool>> {
        self.tools
    }

    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.tools
            .iter()
            .map(|t| ToolSchema {
                name: t.name().to_string(),
                description: format!("{}{}", t.description(), RESULT_REWRITE_NOTE),
                parameters: t.parameters(),
            })
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.iter().find(|t| t.name() == name).cloned()
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.tools.iter().map(|t| t.name()).collect()
    }
}

/// 工具契约中的结果改写说明（模型须知道截断并知道如何取细节）。
pub const RESULT_REWRITE_NOTE: &str = "\n\nResults may be truncated to the first ~8k characters with an explicit     `[truncated: …]` marker; request more detail with narrower queries or paged reads.";

/// 把路径解析到会话工作目录下（绝对路径按原样使用）。
pub(crate) fn resolve_under(workdir: &Path, p: &str) -> PathBuf {
    let path = Path::new(p);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        workdir.join(path)
    }
}

/// walk 时跳过的目录名（.git / target / node_modules）。
pub(crate) fn is_ignored_dir_name(name: &str) -> bool {
    name == ".git" || name == "target" || name == "node_modules"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 工具面只剩六件套；每个 schema 都是合法 JSON Schema object。
    #[test]
    fn only_six_tools_are_registered_with_valid_schemas() {
        let registry = Toolset::six(Duration::from_secs(60), SandboxMode::Auto);
        assert_eq!(
            registry.names(),
            vec!["bash", "read", "write", "edit", "glob", "grep"]
        );
        let schemas = registry.schemas();
        assert_eq!(schemas.len(), 6);
        for s in &schemas {
            assert!(!s.name.is_empty());
            assert!(
                s.description.len() > 20,
                "description is model-facing contract"
            );
            assert_eq!(s.parameters["type"], "object");
            assert!(s.parameters["properties"].is_object());
            assert!(
                s.description.contains("[truncated"),
                "{} mentions rewriting",
                s.name
            );
        }
        // 已移除的能力不在工具面里。
        for removed in ["web_fetch", "web_search", "read_image", "lsp"] {
            assert!(registry.get(removed).is_none(), "{removed} must be gone");
        }
    }

    #[test]
    fn resolve_under_keeps_absolute_paths() {
        let workdir = Path::new("/base");
        assert_eq!(resolve_under(workdir, "a/b"), PathBuf::from("/base/a/b"));
        assert_eq!(resolve_under(workdir, "/abs/x"), PathBuf::from("/abs/x"));
    }
}
