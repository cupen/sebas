//! 卡片流累积状态（openspec/drafts/specs/feishu-cards/spec.md）。纯状态，并行于
//! `MsgIdMap`：`session_id -> CardState`。渲染与 FSM 在 router.rs，累积用的
//! 是**中立**元素词汇（sebas-channels），feishu 适配器把累积结果渲染成
//! 飞书卡片 JSON（decouple-feishu-channel task 3：router 只产中立呈现）。

use sebas_channels::card::{AppUsage, ChannelElement};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

/// Phase token: string IS the Feishu `emoji_type` (e.g. `"Typing"`, `"OnIt"`,
/// `"DONE"`, `"CrossMark"`) — required because Feishu's reaction API rejects
/// arbitrary Unicode emoji like 👀/🚧/✅/❌ with error 231001. These values
/// surface as reactions on the root card to reflect session state; the card
/// header title is the topic from the first prompt line
/// (topic derivation is a feishu adapter responsibility).
pub mod phase {
    // SEED reaction 表达"已收到"语义（Feishu `emoji_type` "Get" = 👌），不再是
    // "Typing" —— 后者暗示"正在打字"。bot 首条回复卡 reaction 用 SEED，
    // 用户入站消息的 ack reaction 也复用 SEED。
    pub const SEED: &str = "Get"; // 已收到 — 首条回复卡 reaction + 用户入站 ack
    pub const WORKING: &str = "OnIt"; // streaming response in progress
    // DONE / FAILED 仍作为内部 FSM 终态（用于 in-flight 检查、queue drain），
    // 但不再触发 Out::React —— 终态视觉由 card body 自身表达（父面板标题
    // "🤔 折腾中" → "✅ 已完成"；terminal Error 的 ❌ 行），reaction 维持已收
    // 到 / 折腾中视觉即可。
    pub const DONE: &str = "DONE"; // Finished event (state only, no reaction emit)
    pub const FAILED: &str = "CrossMark"; // terminal Error event (state only, no reaction emit)
}

/// 中立累计 token / usage 视图（feishu `CardFooter` 的 neutral 等价；footer
/// 渲染在适配器侧）。Reset 在每轮开始（round），footer 只读 total 累计。
pub type CardUsage = AppUsage;

#[derive(Debug, Clone)]
pub struct CardState {
    pub user_prompt: String,
    pub status_emoji: String,
    /// Session start timestamp — used to compute elapsed time for the
    /// parent panel title ("🤔 折腾中 · 3项 · 45s").
    pub started_at: Instant,
    pub body: Vec<ChannelElement>,
    /// Model name and token usage tracking (neutral).
    pub usage: CardUsage,
    /// （add-webui-round7-gaps 3c 修订）会话累计 token：UsageUpdate 落账时
    /// 同步累加，不随回合 Finished 清零——`usage` 是「本回合」缓冲（feishu
    /// footer 语义保留），webui 会话级用量芯片吃这里。
    pub usage_total: CardUsage,
    /// 该会话是否上报过任何 token 计数。门控快照投影：从未上报的 agent
    /// （通用 ACP 报的是 context/cost 非 token）投影 None（webui 显「未上报
    /// token」），不以全零冒充「已上报 0」。
    pub usage_reported: bool,
}

impl CardState {
    /// seed_card 用：记录真实 user_prompt（重渲染引用块用），emoji SEED，空 body。
    pub fn new(user_prompt: &str) -> Self {
        Self {
            user_prompt: user_prompt.into(),
            status_emoji: phase::SEED.into(),
            started_at: Instant::now(),
            body: Vec::new(),
            usage: CardUsage::default(),
            usage_total: CardUsage::default(),
            usage_reported: false,
        }
    }

    /// 早到事件兜底：prompt=""，emoji SEED，空 body（openspec/drafts/specs/feishu-cards/spec.md lazy seed）。
    pub fn lazy() -> Self {
        Self {
            user_prompt: String::new(),
            status_emoji: phase::SEED.into(),
            started_at: Instant::now(),
            body: Vec::new(),
            usage: CardUsage::default(),
            usage_total: CardUsage::default(),
            usage_reported: false,
        }
    }
}

#[derive(Default, Clone)]
pub struct CardStateMap {
    inner: Arc<RwLock<HashMap<String, CardState>>>,
}

impl CardStateMap {
    /// 幂等 seed：entry 已存在则保留（防 SpawnAcp 重入冲掉已累积状态）。
    pub async fn seed(&self, session_id: String, user_prompt: String) {
        let mut g = self.inner.write().await;
        g.entry(session_id)
            .or_insert_with(|| CardState::new(&user_prompt));
    }

    /// 幂等 seed 的报告变体：真正新建返回 `true`，entry 已存在（重入保留）
    /// 返回 `false`。供 seed_card 决定是否记 transcript prompt / 发事件。
    pub async fn seed_and_report(&self, session_id: &str, user_prompt: &str) -> bool {
        let mut g = self.inner.write().await;
        match g.entry(session_id.to_string()) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(CardState::new(user_prompt));
                true
            }
            std::collections::hash_map::Entry::Occupied(_) => false,
        }
    }

    /// 无 entry 时 `lazy()` 兜底插入，再对 `&mut CardState` 跑 `f`，返回其结果。
    pub async fn apply<F, R>(&self, session_id: &str, f: F) -> R
    where
        F: FnOnce(&mut CardState) -> R,
    {
        let mut g = self.inner.write().await;
        let st = g
            .entry(session_id.to_string())
            .or_insert_with(CardState::lazy);
        f(st)
    }

    /// 克隆一份给 flush 渲染。
    pub async fn snapshot(&self, session_id: &str) -> Option<CardState> {
        self.inner.read().await.get(session_id).cloned()
    }

    /// session 死亡/通道关时移除（防无界增长）。
    pub async fn drop(&self, session_id: &str) {
        self.inner.write().await.remove(session_id);
    }

    /// Returns the current status emoji for the given session, or None if
    /// the session has no CardState entry.
    pub async fn status_emoji(&self, session_id: &str) -> Option<String> {
        self.inner
            .read()
            .await
            .get(session_id)
            .map(|st| st.status_emoji.clone())
    }

    /// Return a snapshot of all card states. Used by the WebUI.
    pub async fn snapshot_all(&self) -> HashMap<String, CardState> {
        self.inner.read().await.clone()
    }

    /// 替换 session 的 body，重置 started_at。用于卡片换卡（rotate_card）后清空 body。
    pub async fn reset_body(&self, session_id: &str, elements: Vec<ChannelElement>) {
        let mut g = self.inner.write().await;
        if let Some(st) = g.get_mut(session_id) {
            st.body = elements;
            st.started_at = Instant::now();
        }
    }
}
