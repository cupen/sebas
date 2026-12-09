//! ACP 事件 → `Out` 指令的翻译（权限请求、terminal 错误、流式事件落地）。
//!
//! `DispatchHandle` 的 impl 延续块（子模块可访问私有字段），从 router.rs 拆出。

use super::{DispatchHandle, Out, SessionEvent, extract_session_id};
use crate::cards_ui;
use sebas_acp::session::DriverEvent;

impl DispatchHandle {
    /// Dispatch an inbound `DriverEvent`, extracting the session_id from the
    /// event payload and forwarding to `apply_event_to_out`.
    pub async fn dispatch_acp_event(&self, event: DriverEvent) {
        let session_id = extract_session_id(&event).to_owned();
        self.apply_event_to_out(session_id, &event).await;
    }

    /// apply_event_to_out：同步薄封装（apply_event + flush_card 即时出卡）。
    ///
    /// **与原设计的偏差**（原卡片流设计文档的验收要求见
    /// docs/design-history.md ADR-2）：原设计说「dispatch_acp_event 改为调 apply_event 不发
    /// Out」，但同一设计的验收标准要求 router_test/e2e_test/terminal_error_test 零改动通过
    /// —— 这些测试调 dispatch_acp_event 并断言立即收到 UpdateCard。故保留
    /// dispatch_acp_event → apply_event_to_out（同步 flush），仅把 **pump** 从
    /// dispatch_acp_event 改为 apply_event + debounce + flush_card。
    pub async fn apply_event_to_out(&self, session_id: String, event: &DriverEvent) {
        // fix-pending-queue-liveness 2.1：事件时钟单点写入（即时漏斗臂——
        // Finished / terminal Error / PermissionRequest 与 dispatch_acp_event
        // 直达路径都经这里）。流式事件由 apply_event 的对称钩子覆盖。
        self.stall.touch(&session_id).await;
        match event {
            DriverEvent::PermissionRequest {
                session_id,
                request_id,
                tool_name,
                args,
            } => {
                // fix-pending-queue-liveness 2.1（design D2）：权限请求泊车
                // 登记——该回合在等人批复，看门狗豁免计时；批复经 emit 的
                // PermissionReply 钩子解除后重新计时。（1.1）登记带工具/参数：
                // 读模型 `pending_permission_requests` 的数据源，审批面刷新后
                // 从这里重建，不再依赖一次性 WS 推送。
                self.stall
                    .note_permission_parked(session_id, request_id, tool_name, args.clone())
                    .await;
                // fix-webui-qa-round9 1.2（session-transcript-durability）：泊车
                // 进入是事件驱动的即时 checkpoint 触发点——待批审批丢失代价高、
                // 频度低，不等周期兜底。写经后台任务，绝不阻塞事件流。
                self.checkpoint_spawn(session_id.clone());
                // 独立权限广播（design D6）：与飞书卡片路径并行，任何订阅者
                // （如 webui InProcessBackend）都能拿到这条 PermissionRequest。
                // 即使通道侧因无 ChannelKey 而丢弃卡片，广播也照发不误。
                let _ = self.perm_events.send(event.clone());

                // Resolve the ChannelKey that owns this session so Feishu has a
                // real `receive_id`. Without this the card would carry an empty
                // chat_id and Feishu rejects it.
                let Some(key) = self.map.lookup_key_by_session(session_id).await else {
                    tracing::warn!(%session_id, "no ChannelKey for permission request; dropping card");
                    return;
                };
                // （review 3c 补口，session-unread-badge delta「parked-approval
                // entry emits a frame」）泊车登记改变 (phase, parked) 投影——
                // 状态从 working/queued 翻 waiting——这是一个生命周期 flip，
                // 必须即刻广播，rail 圆点与徽标才不用等轮询。
                self.publish_updated(&key).await;
                // permission-mode-auto-gate：不再有 dispatch 侧自动放行（聊天级
                // allowlist 已退役）。「不再询问」由会话 mode 门控在 driver 的
                // hook 层执法——bypass 档根本不产生 PermissionRequest；走到这里
                // 的请求一律出卡交给人批。
                let card = cards_ui::permission_card(session_id, request_id, tool_name, args);
                self.emit(Out::SendCard {
                    key,
                    card,
                    msg_id: None,
                    // Mark this card for in-place update on click. The dispatcher
                    // records the Feishu message_id keyed by request_id so a
                    // later button click can flip the card to "已允许/已拒绝"
                    // or "请求已过期" instead of leaving the user staring at
                    // a stale prompt they keep re-clicking.
                    perm_request_id: Some(request_id.clone()),
                    // Stash the call metadata for the click handler.
                    perm_meta: Some((tool_name.clone(), args.clone())),
                    // 话题回复目标由 dispatch 层 `topic_reply_target` 统一兜底
                    // （话题内回复到话题根消息，主线保持 None）。这里不再预填
                    // root_id，避免两处填充同一职责漂移（F3）。
                    root_id: None,
                })
                .await;
            }
            DriverEvent::ModelChanged { .. } => {
                // 模型切换成功：映射 current model + `model_change` 条目 +
                // Updated 发布——单点在 apply_event 的 ModelChanged 分支
                // （fix-webui-qa-round8 5.2 收敛后它内部即调
                // apply_model_changed）。此处不再显式调用：收敛前的「先
                // apply_model_changed 再 apply_event」在即时线上会把同一
                // 次切换的条目落两遍（泵线只过 apply_event，单条）。
                let react = self.apply_event(session_id.as_str(), event).await;
                self.flush_card(session_id.as_str()).await;
                if let Some(emoji) = react {
                    self.emit_reaction(session_id.as_str(), emoji).await;
                }
            }
            DriverEvent::Error { terminal: true, .. } => {
                // terminal Error 并入累积模型（openspec/drafts/specs/feishu-cards/spec.md）：apply_event（置 ❌ + append
                // 错误正文，保留死前 transcript）→ flush_card → retire_to_record
                // → drop_card。**不** emit_reaction —— 终态视觉由 card body 表达
                // （card_events::apply_event_to_card 把 ❌ 错误行 push 到 body），
                // reaction 维持"已收到 / 折腾中"语义。drop_card 无条件执行（无论
                // ChannelKey 是否还在都该清 CardState 防无界增长）。
                self.apply_event(session_id.as_str(), event).await;
                self.flush_card(session_id.as_str()).await;
                let sid = session_id.as_str();
                // （fix-webui-qa-round12 2.1，design D2）退役**之前**登记会话
                // 累计 usage 幸存者：retire 抹掉 session_id 绑定后 drop_card
                // 的自动登记反查不到 key——crash→resume（同 key，可能换
                // routing id）后的 usage 合并以它为锚，累计不回退。
                self.stash_usage_survivor(sid).await;
                if let Some(key) = self.map.lookup_key_by_session(sid).await {
                    self.reply_targets.clear(&key).await;
                    // workbench-turn-queue 5.2（design D5）：退役**之前**发出
                    // PendingDropped——随会话死掉的待生效提交被逐条标注为未
                    // 执行，绝不静默丢弃（round4 1.3）。
                    let dropped = self.map.pending_submissions(&key).await;
                    if !dropped.is_empty() {
                        self.publish(SessionEvent::PendingDropped {
                            channel: key.channel_str().to_string(),
                            key: key.reference.clone(),
                            dropped,
                        });
                    }
                    // （fix-webui-qa-defects-round4 1.2，design 附录）teardown
                    // 只清活跃绑定，**不抹记录**：remove_by_session +
                    // publish_removed 曾把整个会话从列表/详情里抹掉（升级击杀
                    // 后历史全部不可回看、无任何告知）。改为 Active→Dormant
                    // 退役：行保留（dormant 态）、转录经同一 transcript_id 照常
                    // 可读；命名来源（卡面 user_prompt）在卡态丢弃前迁进映射，
                    // 行名不退化为短 id；turn 队列随退役清空（上一条
                    // PendingDropped 已如实上报）。
                    let preview = self
                        .card_states
                        .snapshot(sid)
                        .await
                        .map(|st| st.user_prompt)
                        .filter(|p| !p.is_empty());
                    let retired = self.map.retire_to_record(sid, preview).await.is_some();
                    // Teardown is observable: detached frontends refresh the
                    // row（退役后是 Updated——记录仍在列表；Removed 只属于
                    // 操作者显式 close）。
                    if retired {
                        self.publish_updated(&key).await;
                    }
                }
                self.drop_card(sid).await;
                // 会话消亡 = 不会再有 ModeChanged/Error 来消费在飞的自动
                // 模式切换记录，取走即弃（permission-mode-auto-gate）。
                let _ = self.auto_mode_switches.take(sid).await;
                // 同理：操作者在途切换（sebas-da14）也不会再有回执事件。
                let _ = self.pending_mode_switches.write().await.remove(sid);
                // 终态会话同时清 root msg_id（与 web_close_session 对称），防止
                // session_id→msg_id 条目长期积累内存泄漏 / 复用 id 继承 stale msg_id。
                self.msgid.drop(sid).await;
                // fix-pending-queue-liveness：停滞看门狗的时钟与泊车登记随
                // 会话消亡清空（复用 id 不继承 stale 事实）。
                self.stall.drop_session(sid).await;
            }
            DriverEvent::Error {
                terminal: false, ..
            } => {
                // workbench-turn-queue：非终端错误 = 回合异常结束（子进程存
                // 活、会话不拆除）。卡面 FSM 对非终端错误不转移（next_emoji
                // 契约），但回合确实结束了——把相位收尾到 DONE，否则
                // back-pressure 队列（drain 只认终态）会永远饿死排队回合，
                // 「下一条消息仍可用」的合同被破坏。
                //
                // 收尾锚定（防误收尾）：仅当「本回合仍开启」（SEED = 开轮未
                // 出内容 / WORKING = 流式中）才收尾到 DONE；终态（DONE/
                // FAILED）一律不动——回合之外的游离 Error（如 SetModel 被
                // 拒）到达时回合早已收尾，不得伪造转移。SEED 必须参与：拒
                // 绝回合（refusal result 帧）通常没有任何内容帧，本事件到达
                // 时回合卡刚被 emit_turn_card 重置回 SEED。
                //
                // 生产 pump 路径的收尾由 claude 驱动的回合边界锚定（refusal
                // result 帧映射为 Error + Finished 配对，Finished 走本函数
                // 的 Finished 臂收尾）；本臂服务 dispatch_acp_event 直达路
                // 径，与该配对语义一致。
                //
                // （fix-webui-qa-round7 2.2，acp-model-selection D2）模型切换
                // 拒绝（非终态 Error 带 MODEL_UNCHANGED_MARKER）现在也到达本
                // 臂：core pump 把带标记的该类 Error 归类为即时事件（不是回
                // 合内容）——拒绝即终态收尾（SEED/WORKING → DONE + drain），
                // 占位/SEED 窗口不再被推成 WORKING 滞留到 watchdog。
                use crate::card_state::phase::{DONE, SEED, WORKING};
                self.card_states
                    .apply(session_id.as_str(), |st| {
                        if matches!(st.status_emoji.as_str(), SEED | WORKING) {
                            st.status_emoji = DONE.into();
                            true
                        } else {
                            false
                        }
                    })
                    .await;
                let react = self.apply_event(session_id.as_str(), event).await;
                self.flush_card(session_id.as_str()).await;
                if let Some(emoji) = react {
                    self.emit_reaction(session_id.as_str(), emoji).await;
                }
                if let Some(key) = self.map.lookup_key_by_session(session_id.as_str()).await {
                    self.drain_queue_if_terminal(&key, session_id.as_str())
                        .await;
                }
            }
            _ => {
                // 流式事件 + Finished：apply_event（状态）+ flush_card（同步出卡）。
                // FSM emoji 转移时紧跟一个 React（先出卡，后换 reaction）—— 但
                // 终态转移（DONE）不触发 emit_reaction（同上分支原因）。
                let react = self.apply_event(session_id.as_str(), event).await;
                self.flush_card(session_id.as_str()).await;
                // SEED→WORKING 仍发 reaction（🚧 表示进行中）；WORKING→DONE
                // 也发 ✅。emit_reaction 在 drain_queue_if_terminal 之前执行，
                // 且 reaction 目标始终是用户输入消息（input_msg_id）而非卡片，
                // 不会被 drain 的 SendCard 翻转 MsgIdMap 影响。
                if let Some(emoji) = react {
                    self.emit_reaction(session_id.as_str(), emoji).await;
                }
                if let Some(key) = self.map.lookup_key_by_session(session_id.as_str()).await {
                    self.drain_queue_if_terminal(&key, session_id.as_str())
                        .await;
                }
            }
        }
    }
}
