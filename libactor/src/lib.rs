//! 单线程 actor 执行模型：一个 actor 一条命名线程、一个有界 mailbox、
//! 一种命令类型、类型化回复（formalize-actor-interface）。
//!
//! # 模式
//!
//! ```text
//! ActorRef<C, R> (Clone, Send)
//!     │  mpsc::Sender<Envelope<C, R>>   (容量 A::MAILBOX_CAPACITY)
//!     ▼
//! ActorCell<A> 的专用线程（线程名 A::NAME）
//!     │  while let Some(env) = rx.blocking_recv()
//!     ▼
//! A::handle(&mut self, C) -> R
//! ```
//!
//! 三条硬约束，与既有单写库写者一致：
//!
//! - **单线程所有者**：actor 状态只存在于 `handle` 所在的线程，命令一次一条
//!   串行执行；
//! - **有界 mailbox**：`send` 在容量满时等待（背压起点），`try_send` 不等待；
//! - **不捕获 panic**：handler panic 会让 actor 线程退出、mailbox 关闭，
//!   在飞回复以 [`ActorError::ReplyDropped`] 结束，后续 `send` 得到
//!   [`ActorError::MailboxClosed`]——监督/重启不在本 crate 职责内。
//!
//! 本 crate 不依赖任何 `sebas-*` crate、不内置运行时（只用
//! `tokio::sync` 的 mpsc/oneshot），因此任何组件都可以直接复用；持久层的
//! 单写库写者（`sebas-db`）是首个实现。

#![forbid(unsafe_code)]

use std::fmt;
use std::thread::JoinHandle;
use tokio::sync::{mpsc, oneshot};

/// 一个 actor：独占状态 + 串行处理唯一命令类型。
pub trait Actor: Sized + Send + 'static {
    /// actor 接受的命令类型。
    type Command: Send + 'static;
    /// 每条命令的类型化回复。
    type Reply: Send + 'static;

    /// 承载 actor 的线程名（`std::thread::Builder::name`）。
    const NAME: &'static str;

    /// 有界 mailbox 容量；`send` 在满时等待（背压起点）。
    const MAILBOX_CAPACITY: usize = 128;

    /// 在 actor 线程上串行执行；同一时刻只有一条命令在跑。
    fn handle(&mut self, command: Self::Command) -> Self::Reply;
}

/// [`ActorRef::send`] 的失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ActorError {
    /// mailbox 已关闭：actor 线程已退出（初始化失败后、或 handler panic 后）。
    #[error("actor mailbox closed")]
    MailboxClosed,
    /// 命令已投递，但 actor 在回复前退出了（handler panic）。
    #[error("actor reply channel closed")]
    ReplyDropped,
}

/// [`ActorRef::try_send`] 的失败：容量满时不等待，直接返回。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TrySendError {
    /// mailbox 已满。
    #[error("actor mailbox full")]
    Full,
    /// mailbox 已关闭。
    #[error("actor mailbox closed")]
    Closed,
}

struct Envelope<C, R> {
    command: C,
    /// `None` = fire-and-forget（`try_send`），actor 的回复被丢弃。
    reply: Option<oneshot::Sender<R>>,
}

/// actor 的克隆句柄：多消费者共享同一个 mailbox。
pub struct ActorRef<C, R> {
    tx: mpsc::Sender<Envelope<C, R>>,
}

impl<C, R> Clone for ActorRef<C, R> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
        }
    }
}

impl<C: Send + 'static, R: Send + 'static> ActorRef<C, R> {
    /// 投递命令并等待类型化回复；mailbox 满时等待容量。
    pub async fn send(&self, command: C) -> Result<R, ActorError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Envelope {
                command,
                reply: Some(reply_tx),
            })
            .await
            .map_err(|_| ActorError::MailboxClosed)?;
        reply_rx.await.map_err(|_| ActorError::ReplyDropped)
    }

    /// 投递命令但不等待回复（fire-and-forget）；actor 的回复被丢弃。
    ///
    /// 适合 `Reply = ()` 的旁路 actor；响应型调用请用 [`send`](Self::send)。
    pub fn try_send(&self, command: C) -> Result<(), TrySendError> {
        self.tx
            .try_send(Envelope {
                command,
                reply: None,
            })
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => TrySendError::Full,
                mpsc::error::TrySendError::Closed(_) => TrySendError::Closed,
            })
    }

    /// mailbox 是否已关闭（actor 线程已退出）。
    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

/// actor 线程的所有者：启动、就绪握手、join。
pub struct ActorCell<A: Actor> {
    handle: ActorRef<A::Command, A::Reply>,
    join: Option<JoinHandle<()>>,
}

impl<A: Actor> ActorCell<A> {
    /// 在新线程上启动 actor，阻塞到 `init` 成功（就绪握手）后返回。
    ///
    /// `init` 在 actor 线程上执行；它返回的错误原样上抛（文案由调用方决定），
    /// 线程创建失败或就绪通道断开时返回带 actor 名的诊断。
    pub fn start(
        init: impl FnOnce() -> Result<A, String> + Send + 'static,
    ) -> Result<Self, String> {
        let name = A::NAME;
        let (tx, mut rx) = mpsc::channel::<Envelope<A::Command, A::Reply>>(A::MAILBOX_CAPACITY);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

        let join = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let mut actor = match init() {
                    Ok(actor) => actor,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                // 启动方已放弃等待（句柄被丢弃）时不再进入循环。
                if ready_tx.send(Ok(())).is_err() {
                    return;
                }
                tracing::info!(actor = name, "actor started");
                while let Some(envelope) = rx.blocking_recv() {
                    let reply = actor.handle(envelope.command);
                    if let Some(reply_tx) = envelope.reply {
                        let _ = reply_tx.send(reply);
                    }
                }
                tracing::info!(actor = name, "actor stopped");
            })
            .map_err(|e| format!("创建 {name} 线程失败: {e}"))?;

        ready_rx
            .recv()
            .map_err(|_| format!("{name} 启动失败: 通道关闭"))??;

        Ok(Self {
            handle: ActorRef { tx },
            join: Some(join),
        })
    }

    /// actor 的共享句柄。
    pub fn handle(&self) -> &ActorRef<A::Command, A::Reply> {
        &self.handle
    }

    /// 释放本 cell 持有的 sender、关闭 mailbox、等待 actor 线程退出。
    ///
    /// 只有所有外部 [`ActorRef`] 都已 drop 时才会真正关停；否则会一直等到
    /// 最后一个句柄释放。线程 panic 时返回错误。
    pub fn join(self) -> Result<(), String> {
        let Self { handle, join } = self;
        drop(handle);
        match join {
            Some(join) => join
                .join()
                .map_err(|_| format!("actor `{}` 线程 panic", A::NAME)),
            None => Ok(()),
        }
    }
}

impl<A: Actor> fmt::Debug for ActorCell<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActorCell")
            .field("name", &A::NAME)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct Adder {
        base: i64,
    }

    enum AddCmd {
        Add(i64),
    }

    impl Actor for Adder {
        type Command = AddCmd;
        type Reply = i64;
        const NAME: &'static str = "test-adder";

        fn handle(&mut self, command: Self::Command) -> Self::Reply {
            match command {
                AddCmd::Add(n) => {
                    self.base += n;
                    self.base
                }
            }
        }
    }

    #[tokio::test]
    async fn send_round_trips_typed_replies() {
        let cell = ActorCell::<Adder>::start(|| Ok(Adder { base: 0 })).unwrap();
        let handle = cell.handle().clone();

        assert_eq!(handle.send(AddCmd::Add(1)).await.unwrap(), 1);
        assert_eq!(handle.send(AddCmd::Add(41)).await.unwrap(), 42);

        drop(handle);
        cell.join().unwrap();
    }

    struct Probe {
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
    }

    impl Actor for Probe {
        type Command = ();
        type Reply = ();
        const NAME: &'static str = "test-serial";

        fn handle(&mut self, (): ()) {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(1));
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn commands_run_one_at_a_time() {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let (observed_in_flight, observed_max) = (in_flight.clone(), max_in_flight.clone());

        let cell = ActorCell::<Probe>::start(move || {
            Ok(Probe {
                in_flight: observed_in_flight,
                max_in_flight: observed_max,
            })
        })
        .unwrap();
        let handle = cell.handle().clone();

        let mut tasks = Vec::new();
        for _ in 0..20 {
            let handle = handle.clone();
            tasks.push(tokio::spawn(async move { handle.send(()).await.unwrap() }));
        }
        for task in tasks {
            task.await.unwrap();
        }

        drop(handle);
        cell.join().unwrap();
        assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
    }

    struct Gate {
        started: Option<std::sync::mpsc::Sender<()>>,
        release: std::sync::mpsc::Receiver<()>,
    }

    impl Actor for Gate {
        type Command = ();
        type Reply = ();
        const NAME: &'static str = "test-gate";
        const MAILBOX_CAPACITY: usize = 2;

        fn handle(&mut self, (): ()) {
            if let Some(started) = self.started.take() {
                let _ = started.send(());
                let _ = self.release.recv();
            }
        }
    }

    #[tokio::test]
    async fn try_send_reports_a_full_bounded_mailbox() {
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let cell = ActorCell::<Gate>::start(move || {
            Ok(Gate {
                started: Some(started_tx),
                release: release_rx,
            })
        })
        .unwrap();
        let handle = cell.handle().clone();

        // 第一条被 actor 取走后阻塞在 handle 里；此时 mailbox 空、容量 2。
        handle.try_send(()).unwrap();
        started_rx.recv().unwrap();
        handle.try_send(()).unwrap();
        handle.try_send(()).unwrap();
        assert_eq!(handle.try_send(()), Err(TrySendError::Full));

        release_tx.send(()).unwrap();
        drop(handle);
        cell.join().unwrap();
    }

    struct Counter {
        seen: Arc<AtomicUsize>,
    }

    impl Actor for Counter {
        type Command = ();
        type Reply = usize;
        const NAME: &'static str = "test-counter";

        fn handle(&mut self, (): ()) -> Self::Reply {
            self.seen.fetch_add(1, Ordering::SeqCst) + 1
        }
    }

    #[tokio::test]
    async fn try_send_does_not_wait_for_a_reply() {
        let seen = Arc::new(AtomicUsize::new(0));
        let observed = seen.clone();
        let cell = ActorCell::<Counter>::start(move || Ok(Counter { seen: observed })).unwrap();
        let handle = cell.handle().clone();

        handle.try_send(()).unwrap();
        for _ in 0..1_000 {
            if seen.load(Ordering::SeqCst) == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(seen.load(Ordering::SeqCst), 1);

        drop(handle);
        cell.join().unwrap();
    }

    #[test]
    fn init_failure_refuses_start() {
        let err = ActorCell::<Adder>::start(|| Err("boom".to_string())).unwrap_err();
        assert_eq!(err, "boom");
    }

    #[test]
    fn join_stops_the_actor_thread() {
        let cell = ActorCell::<Adder>::start(|| Ok(Adder { base: 0 })).unwrap();
        let handle = cell.handle().clone();
        drop(handle);
        cell.join().unwrap();
    }
}
