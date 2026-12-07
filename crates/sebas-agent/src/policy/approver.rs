use super::request::PermissionRequest;
use sebas_domain::vocabulary::PermissionDecision;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

/// 标准审批枢纽：`prepare()` 在事件发出前登记 oneshot；`approve()` 停靠等待；
/// `answer()` 投递决定。宿主把事件里的 `request_id` 原样回传即可。
#[derive(Default)]
pub struct ApproverHub {
    senders: Mutex<HashMap<String, oneshot::Sender<PermissionDecision>>>,
    receivers: Mutex<HashMap<String, oneshot::Receiver<PermissionDecision>>>,
}

impl ApproverHub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// 在事件发出前登记待决请求。
    pub fn prepare(&self, request_id: &str) {
        let (tx, rx) = oneshot::channel();
        self.senders
            .lock()
            .expect("approver hub poisoned")
            .insert(request_id.to_string(), tx);
        self.receivers
            .lock()
            .expect("approver hub poisoned")
            .insert(request_id.to_string(), rx);
    }

    /// 停靠等待决定；发送端消失（会话结束 / 决定改道）→ `None`（fail closed）。
    pub async fn approve(&self, req: &PermissionRequest) -> Option<PermissionDecision> {
        let rx = self
            .receivers
            .lock()
            .expect("approver hub poisoned")
            .remove(&req.request_id)
            .unwrap_or_else(|| {
                let (tx, rx) = oneshot::channel();
                self.senders
                    .lock()
                    .expect("approver hub poisoned")
                    .insert(req.request_id.clone(), tx);
                rx
            });
        rx.await.ok()
    }

    /// 投递决定；返回 false = 没有该 `request_id` 的待决请求。
    pub fn answer(&self, request_id: &str, decision: PermissionDecision) -> bool {
        match self
            .senders
            .lock()
            .expect("approver hub poisoned")
            .remove(request_id)
        {
            Some(tx) => {
                let _ = tx.send(decision);
                true
            }
            None => false,
        }
    }
}
