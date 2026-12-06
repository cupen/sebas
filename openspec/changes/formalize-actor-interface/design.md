## Context

`sebas-db` 的 `StateWriter` 已经是一个标准单写 actor，但执行模型与持久层耦合在一起：actor 的线程循环、mailbox 容量、oneshot 应答全部写死在 `writer.rs`。要让它「在各处可见、可复用」，同时不破坏以下红线：

- `sebas-db` 是叶子 crate：`cargo tree -p sebas-db` 不得出现任何 `sebas-*`；
- 持久层消费者只依赖 `sebas-db`，不应被迫直接了解 actor 细节；
- 不引入第二套运行时，也不接受一个外部 actor 框架的体积/语义。

## Decisions

### D1：独立叶子 crate `libactor`，不带 `sebas-` 前缀

若放在 `sebas-db` 内，非持久层组件复用 actor 就必须依赖持久层 crate；若命名为 `sebas-actor`，`sebas-db` 的依赖树会命中 `sebas-` 子串，机械叶子断言即红。`libactor` 既符合「共享底层库」的定位，又让 `cargo tree -p sebas-db` 保持干净。crate 只依赖 `tokio`（sync）、`tracing`、`thiserror`。

### D2：单命令枚举 + 类型化回复（sync handler）

```rust
pub trait Actor: Sized + Send + 'static {
    type Command: Send + 'static;
    type Reply: Send + 'static;
    const NAME: &'static str;
    const MAILBOX_CAPACITY: usize = 128;
    fn handle(&mut self, command: Self::Command) -> Self::Reply;
}
```

- 每个 actor 用 `enum` 表达命令集（当前写者只有 `Exec`，为后续 `Checkpoint`/`Backup` 留位）；
- `ActorRef::send` 返回 `Result<R, ActorError>`，`ActorRef::try_send` 供 `Reply = ()` 的旁路 actor；
- `handle` 同步执行：actor 线程不内置 runtime，避免与 tokio 主运行时、pi 的 asupersync 形成第三套运行时；异步 actor 需要时另行扩展。

### D3：有界 mailbox、就绪握手、不捕获 panic（与迁移前一致）

- mailbox 用 `tokio::sync::mpsc`，容量 = `A::MAILBOX_CAPACITY`；`send` 在满时等待，`try_send` 返回 `Full`/`Closed`；
- `ActorCell::start` 在新线程执行 `init`，成功后经 std mpsc 发就绪信号再返回——写者的 `open_and_sync` 失败仍在启动期暴露；
- handler panic 不捕获：线程退出、mailbox 关闭，在飞回复得到 `ReplyDropped`，后续 `send` 得到 `MailboxClosed`。监督/重启不在本 crate 职责内（与现状一致，避免行为漂移）。

### D4：`sebas-db` 只做组合，不复制执行模型

`StateActor` 独占 `rusqlite::Connection`，`StateHandle` 只把 `exec` 闭包包进 `StateCommand::Exec` 并映射错误文案。`StateWriter` 持有 `ActorCell`，公共构造签名 `start(PathBuf, &'static [TableSchema])` 与所有句柄方法不变。

### D5：并行 = 同构 worker 池，不做工作窃取

`ActorPool<A>` 启动 N 个 `ActorCell<A>`，每个 worker 一条命名线程（`<A::NAME>-<i>`）与独立有界 mailbox：

- `send`：轮询派发（`AtomicUsize` 自增取模），适合无关联的独立命令；
- `worker_for(key)`：`DefaultHasher` 分片，**同一进程内**同一 key 恒定落到同一 worker；哈希种子随进程变化，跨重启不保证——需要跨进程稳定分片时由调用方自带确定性映射；
- `broadcast`：经 `futures_util::future::join_all` 把同一命令扇出到全部 worker（并发执行），按 worker 顺序收集回复；
- `join`：先释放池持有的全部句柄，再逐个 join worker 线程。

不引入共享工作队列或工作窃取：本项目是 I/O 型负载，CPU 并行需求用显式 worker 数表达即可；窃取式调度与 tokio 已有职责重叠，且会让“哪个 worker 处理了哪条命令”不可预测。

## Risks

- `ActorRef`/`StateHandle` 的 `Clone` 必须手写：derive 会对泛型参数错误地添加 `C: Clone`/`R: Clone` 约束。
- 错误文案是行为契约的一部分（`"state writer 已关闭"` 等），迁移时逐字保留。
- 不捕获 panic 意味着未来若需要监督，必须在 `libactor` 之上另加一层，而不是改 `StateWriter`。

## Migration

单次落地：新 crate → `StateWriter` 替换执行层 → 机械断言与文档。既有 `writer.rs` 单测、`persistence_single_writer_contract_test`、`restart_recovery_test` 不改一行通过，作为语义不变的验收。
