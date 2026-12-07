//! 第三方 agent 驱动的事件词表与命令词表（own-sebas-agent D6）。
//!
//! 名字保持**中立**：不以任何具体协议命名（`DriverEvent` / `DriverCommand`）。
//! 任一驱动 crate 只依赖本层即可实现该词表，不必依赖既有驱动 crate；驱动
//! 模块边界之外只出现这里的变体，不出现具体协议的类型或驱动私有字段。
//!
//! 内置 agent **不使用**该词表：它发自己的 agent 事件，由会话后端直接翻译
//! 成产品事件（两条路在 `SessionBackend` 汇合）。
//!
//! # 线格式
//!
//! 事件是 `{"type": …}` 标签信封、命令是同样的标签形态（`snake_case`）；
//! 与搬迁前逐字节一致（`type-session-vocabularies` 起就是这条形状）。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session::AvailableCommand;
use crate::vocabulary::PermissionDecision;

/// 驱动接受的命令。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DriverCommand {
    CreateSession {
        session_id: String,
        prompt: String,
    },
    ContinueSession {
        session_id: String,
        prompt: String,
    },
    PermissionReply {
        session_id: String,
        request_id: String,
        decision: PermissionDecision,
    },
    Cancel {
        session_id: String,
    },
    /// 把会话的模型切到 `model_id`：驱动发标准
    /// `session/set_config_option {configId:"model", value:<model_id>}`。
    /// 失败（无效模型 / agent 无此能力）会显式报错——`SessionManager::send`
    /// 返回错误时调用方应把错误呈现给用户，且会话当前模型不变。
    SetModel {
        session_id: String,
        model_id: String,
    },
    /// 把会话切到控制面 mode（`ask`/`edit`/`allow`/`auto`）。接受后发
    /// [`DriverEvent::ModeChanged`]，拒绝/失败发非终态 `Error`（mode 不变、
    /// 会话存活）。不支持 mode 的执行体如实报错，不假装生效。
    SetMode {
        session_id: String,
        mode: String,
    },
}

/// 回合级 token 用量的中立形状（字段名与领域层 `TurnTokenUsage` 逐字一致）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TurnUsage {
    pub model: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
}

/// 驱动发出的事件词表（供应商/协议无关）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DriverEvent {
    TextDelta {
        session_id: String,
        delta: String,
    },
    ThinkingDelta {
        session_id: String,
        delta: String,
    },
    ToolStart {
        session_id: String,
        tool_name: String,
        args: Value,
        /// 上游 tool-use call id：前端按它把调用条目与结果条目精确配对成一块
        /// （并行同名工具不再靠位置猜）。`#[serde(default)]` 兼容旧报文/旧
        /// fixture（缺键 → None）；`skip_serializing_if` 让 None 不上 wire。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
    },
    ToolProgress {
        session_id: String,
        tool_name: String,
        progress: String,
    },
    ToolEnd {
        session_id: String,
        tool_name: String,
        result: String,
        /// 上游 tool-use call id；serde 姿态与 [`DriverEvent::ToolStart`] 同族。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
    },
    PermissionRequest {
        session_id: String,
        request_id: String,
        tool_name: String,
        args: Value,
    },
    Finished {
        session_id: String,
    },
    Error {
        session_id: String,
        message: String,
        /// True when the session is unrecoverably dead (process exit,
        /// transport failure). `#[serde(default)]` keeps legacy fixtures
        /// deserializing.
        #[serde(default)]
        terminal: bool,
    },
    /// 驱动上报模型信息或 token 用量（部分数据，逐字段 `Option`）。
    UsageUpdate {
        session_id: String,
        #[serde(flatten)]
        usage: TurnUsage,
    },
    /// 驱动接受 `SetModel` 后发出（本地 current model 已更新）。
    ModelChanged {
        session_id: String,
        model_id: String,
    },
    /// 运行时权限模式切换被 agent 接受后由驱动发出：`mode` 是**控制面词汇**
    /// （`ask`/`edit`/`allow`/`auto`），webui 据此更新快照的 effective mode。
    ModeChanged {
        session_id: String,
        mode: String,
    },
    /// agent 广告的会话命令表；二次通知（重新广告）覆盖旧表。
    AvailableCommands {
        session_id: String,
        /// `#[serde(default)]` 兼容旧 fixture/旧报文反序列化。
        #[serde(default)]
        commands: Vec<AvailableCommand>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 事件词表的线拼写逐字钉住（搬迁前后零变化）。
    #[test]
    fn driver_event_tags_are_pinned() {
        let events = [
            (
                DriverEvent::TextDelta {
                    session_id: "s".into(),
                    delta: "d".into(),
                },
                "text_delta",
            ),
            (
                DriverEvent::ThinkingDelta {
                    session_id: "s".into(),
                    delta: "d".into(),
                },
                "thinking_delta",
            ),
            (
                DriverEvent::ToolStart {
                    session_id: "s".into(),
                    tool_name: "bash".into(),
                    args: json!({}),
                    tool_use_id: None,
                },
                "tool_start",
            ),
            (
                DriverEvent::ToolProgress {
                    session_id: "s".into(),
                    tool_name: "bash".into(),
                    progress: "p".into(),
                },
                "tool_progress",
            ),
            (
                DriverEvent::ToolEnd {
                    session_id: "s".into(),
                    tool_name: "bash".into(),
                    result: "ok".into(),
                    tool_use_id: None,
                },
                "tool_end",
            ),
            (
                DriverEvent::PermissionRequest {
                    session_id: "s".into(),
                    request_id: "r".into(),
                    tool_name: "bash".into(),
                    args: json!({}),
                },
                "permission_request",
            ),
            (
                DriverEvent::Finished {
                    session_id: "s".into(),
                },
                "finished",
            ),
            (
                DriverEvent::Error {
                    session_id: "s".into(),
                    message: "m".into(),
                    terminal: false,
                },
                "error",
            ),
            (
                DriverEvent::UsageUpdate {
                    session_id: "s".into(),
                    usage: TurnUsage::default(),
                },
                "usage_update",
            ),
            (
                DriverEvent::ModelChanged {
                    session_id: "s".into(),
                    model_id: "m".into(),
                },
                "model_changed",
            ),
            (
                DriverEvent::ModeChanged {
                    session_id: "s".into(),
                    mode: "ask".into(),
                },
                "mode_changed",
            ),
            (
                DriverEvent::AvailableCommands {
                    session_id: "s".into(),
                    commands: vec![],
                },
                "available_commands",
            ),
        ];
        for (event, tag) in events {
            assert_eq!(
                serde_json::to_value(&event).unwrap()["type"],
                tag,
                "event tag changed: {event:?}"
            );
        }
    }

    /// 命令词表的线拼写逐字钉住；决定走**唯一共享定义**（`PermissionDecision`）。
    #[test]
    fn driver_command_tags_are_pinned() {
        let commands = [
            (
                DriverCommand::CreateSession {
                    session_id: "s".into(),
                    prompt: "p".into(),
                },
                "create_session",
            ),
            (
                DriverCommand::ContinueSession {
                    session_id: "s".into(),
                    prompt: "p".into(),
                },
                "continue_session",
            ),
            (
                DriverCommand::PermissionReply {
                    session_id: "s".into(),
                    request_id: "r".into(),
                    decision: PermissionDecision::AllowOnce,
                },
                "permission_reply",
            ),
            (
                DriverCommand::Cancel {
                    session_id: "s".into(),
                },
                "cancel",
            ),
            (
                DriverCommand::SetModel {
                    session_id: "s".into(),
                    model_id: "m".into(),
                },
                "set_model",
            ),
            (
                DriverCommand::SetMode {
                    session_id: "s".into(),
                    mode: "ask".into(),
                },
                "set_mode",
            ),
        ];
        for (command, tag) in commands {
            assert_eq!(
                serde_json::to_value(&command).unwrap()["type"],
                tag,
                "command tag changed: {command:?}"
            );
        }
        // 决定的序列化拼写来自共享定义（不是本模块的第二份枚举）。
        assert_eq!(
            serde_json::to_value(PermissionDecision::AllowOnce).unwrap(),
            json!({"decision": "allow_once"})
        );
    }

    /// spec「协议类型不外泄」：驱动词表源文件不得出现具体协议的类型名——
    /// 变体字段只承载中立标量与 JSON。
    #[test]
    fn driver_vocabulary_names_no_protocol_types() {
        let src = include_str!("driver.rs");
        // 拼接构造禁止串，避免断言文本自身命中扫描。
        let forbidden = [
            concat!("agent_client", "_protocol"),
            concat!("agent-client", "-protocol"),
            concat!("Acp", "Event"),
            concat!("Acp", "Command"),
        ];
        for forbidden in forbidden {
            assert!(
                !src.contains(forbidden),
                "驱动词表的定义不得引用具体协议概念 `{forbidden}`"
            );
        }
    }
}
