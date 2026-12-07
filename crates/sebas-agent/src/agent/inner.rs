use super::config::AgentConfig;
use crate::event::EventStream;
use crate::hooks::AgentHooks;
use crate::message::Message;
use crate::policy::Policy;
use crate::tools::Tool;
use sebas_llm::LlmClient;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;

/// 会话共享状态（`Clone` 的多端持有同一实例）。
pub(crate) struct Inner {
    pub(crate) llm: Arc<dyn LlmClient>,
    pub(crate) tools: Vec<Arc<dyn Tool>>,
    pub(crate) hooks: Arc<dyn AgentHooks>,
    pub(crate) policy: Arc<dyn Policy>,
    pub(crate) config: AgentConfig,
    pub(crate) history: Mutex<Vec<Message>>,
    pub(crate) read_files: Arc<Mutex<HashSet<PathBuf>>>,
    pub(crate) events: EventStream,
    pub(crate) cancel: Mutex<CancellationToken>,
    pub(crate) turn_lock: AsyncMutex<()>,
    pub(crate) idle: Notify,
    pub(crate) busy: Mutex<bool>,
}
