use super::approver::ApproverHub;
use super::config::PolicyConfig;
use super::decision::PolicyDecision;
use super::gate::Policy;
use super::request::PermissionRequest;
use super::risk::{RiskClass, bash_probably_readonly};
use super::rule::ToolRule;
use crate::tools::resolve_under;
use sebas_domain::vocabulary::{PermissionDecision, SessionMode};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 三层策略引擎。会话 allowlist 为 `(tool, args)` 精确签名集合
/// （serde_json Value 默认 BTreeMap → 序列化键序确定）。
pub struct PolicyEngine {
    config: PolicyConfig,
    mode: Mutex<SessionMode>,
    session_allow: Mutex<HashSet<String>>,
    approver: Option<Arc<ApproverHub>>,
}

impl PolicyEngine {
    pub fn new(config: PolicyConfig) -> Self {
        Self {
            config,
            mode: Mutex::new(SessionMode::Ask),
            session_allow: Mutex::new(HashSet::new()),
            approver: None,
        }
    }

    /// 挂审批回答者；不挂 = 无回答者（ask 一律 fail closed）。
    pub fn with_approver(mut self, approver: Arc<ApproverHub>) -> Self {
        self.approver = Some(approver);
        self
    }

    pub fn config(&self) -> &PolicyConfig {
        &self.config
    }

    fn signature(tool: &str, input: &Value) -> String {
        format!(
            "{tool}\u{1f}{}",
            serde_json::to_string(input).unwrap_or_default()
        )
    }

    fn session_contains(&self, tool: &str, input: &Value) -> bool {
        self.session_allow
            .lock()
            .expect("session allowlist poisoned")
            .contains(&Self::signature(tool, input))
    }

    fn rule_hit(rules: &[ToolRule], tool: &str, input: &Value) -> bool {
        rules.iter().any(|r| {
            r.tool == tool
                && r.args_subset.as_ref().is_none_or(|sub| match sub {
                    Value::Object(map) => map.iter().all(|(k, v)| input.get(k) == Some(v)),
                    _ => true,
                })
        })
    }

    fn classify(&self, tool: &str, input: &Value, workdir: &Path) -> RiskClass {
        match tool {
            "read" | "glob" | "grep" => RiskClass::ReadOnly,
            // 写工具：新文件静默（无从覆盖既有状态），覆盖既有文件 → 破坏面。
            "write" | "edit" => {
                let exists = input
                    .get("path")
                    .and_then(|p| p.as_str())
                    .map(|p| resolve_under(workdir, p).exists())
                    .unwrap_or(true); // 拿不准 → 按覆盖处理
                if exists {
                    RiskClass::Destructive
                } else {
                    RiskClass::ReadOnly
                }
            }
            // bash：疑似只读（探测类命令）静默；其余破坏面。真实边界由沙箱强制。
            "bash" => {
                let readonly = input
                    .get("command")
                    .and_then(|c| c.as_str())
                    .is_some_and(bash_probably_readonly);
                if readonly {
                    RiskClass::ReadOnly
                } else {
                    RiskClass::Destructive
                }
            }
            // 未知工具保守处理。
            _ => RiskClass::Destructive,
        }
    }
}

#[async_trait::async_trait]
impl Policy for PolicyEngine {
    fn evaluate(&self, tool: &str, input: &Value, workdir: &Path) -> PolicyDecision {
        // 1. 静态 deny 最高优先（幂等拒绝：deny 永远不进 ask）。
        if Self::rule_hit(&self.config.deny, tool, input) {
            return PolicyDecision::Deny {
                reason: format!("static deny rule matches `{tool}`"),
            };
        }
        // 2. 会话精确签名 allowlist。
        if self.session_contains(tool, input) {
            return PolicyDecision::Allow;
        }
        // 3. 静态 allow。
        if Self::rule_hit(&self.config.allow, tool, input) {
            return PolicyDecision::Allow;
        }
        // 4. 内置默认分类。
        match self.classify(tool, input, workdir) {
            RiskClass::ReadOnly => PolicyDecision::Allow,
            RiskClass::Destructive => PolicyDecision::Ask {
                reason: format!("`{tool}` may modify state outside read-only scope"),
            },
        }
    }

    fn allow_session(&self, tool: &str, input: &Value) {
        self.session_allow
            .lock()
            .expect("session allowlist poisoned")
            .insert(Self::signature(tool, input));
    }

    fn mode(&self) -> SessionMode {
        self.mode.lock().expect("policy mode poisoned").clone()
    }

    fn set_mode(&self, mode: SessionMode) {
        *self.mode.lock().expect("policy mode poisoned") = mode;
    }

    fn approval_timeout(&self) -> Duration {
        self.config.approval_timeout
    }

    fn prepare(&self, request_id: &str) {
        if let Some(approver) = &self.approver {
            approver.prepare(request_id);
        }
    }

    async fn approve(&self, request: &PermissionRequest) -> Option<PermissionDecision> {
        self.approver.as_ref()?.approve(request).await
    }
}
