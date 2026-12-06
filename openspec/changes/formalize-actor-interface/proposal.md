## Why

单写 actor 模型已在 `sebas-db` 内部落地（`StateWriter`：命名线程 + mpsc(128) + oneshot 应答 + 阻塞就绪握手），但它只以 `StateWriter`/`StateHandle` 的具象形式存在——actor 抽象本身不可见、不可复用。任何其他需要「单线程所有者 + 有界 mailbox + 类型化回复」的组件（未来的状态存储、旁路账本、缓存刷新器）只能再手抄一遍线程/通道循环，或者引入 actix 这类外部 actor 框架与第二套运行时。前者制造重复实现，后者与本项目的单进程、tokio 主运行时、域无关纪律都不匹配。

## What Changes

- 新增叶子 crate `libactor`：`Actor`（单命令枚举 + 类型化回复）、`ActorRef`（`send`/`try_send`/`is_closed`）、`ActorCell`（命名线程、有界 mailbox、就绪握手、`join`）。只依赖 `tokio::sync`/`futures-util`/`tracing`/`thiserror`，不内置运行时、不依赖任何 `sebas-*` crate。
- 同构并行：`ActorPool` 启动 N 个同构 actor worker，提供轮询派发、按 key 稳定分片与扇出收集（`broadcast`）；并行度 = worker 数，不做工作窃取。
- `sebas-db` 的单写库写者迁移为 `libactor` 的首个实现：`StateActor` + `StateCommand::Exec`，`StateHandle` 改为包装 `ActorRef`。公共 API、线程名（`sebas-state-db`）、mailbox 容量（128）、错误文案、启动/关停语义全部保持不变。
- 机械断言扩展：`cargo tree -p libactor` 不得出现任何 `sebas-*` crate，锁住「可被任意组件复用」的叶子属性。
- 文档：`AGENTS.md` crate 速查表与准入规则加入 actor 执行模型的唯一定义处。

## Capabilities

### New Capabilities

- `actor-runtime`: **core 的通用执行库**——单线程 actor（线程/就绪握手/有界 mailbox/类型化回复/关停/panic 语义）与同构并行池（`ActorPool`：轮询/按 key 分片/扇出），以及它与 tokio 的边界。

### Modified Capabilities

- `persistence-runtime`: 「Serialized single-writer execution is the shared model」由「持久层 crate 自带实现」改为「共享 actor runtime 提供、持久层 crate 组合」；持久层消费者仍只依赖 `sebas-db`。

## Impact

- 依赖图：新增叶子 crate `libactor`（tokio sync / futures-util / tracing / thiserror）；`sebas-db` 新增一条 path 依赖，但 `cargo tree -p sebas-db` 仍无 `sebas-*`。
- 代码：`crates/libactor/src/lib.rs`（新）、`sebas-db/src/writer.rs`（执行层替换，公开面不变）、根 `Cargo.toml`、`sebas-db/Cargo.toml`、`tests/persistence_runtime_test.rs`。
- 行为：无 wire/前端变化；数据库写者线程名、容量、错误字符串、关停语义不变。
- 非持久层 actor（`DispatchHandle` 的锁 + broadcast、`LocalUsageSink` 的批量聚合、`SessionManager` 的事件流）本期不迁移。

## Non-goals

- 不引入 actix 或任何外部 actor 框架；不新增运行时。
- 不提供 actor 监督树、panic 自动重启、异步 handler（`handle` 同步执行）。
- 不提供工作窃取或全局任务队列：`ActorPool` 的并行度由 worker 数决定，负载均衡靠按 key 分片。
- 不迁移 `DispatchHandle` / `LocalUsageSink` / `SessionManager`。
- 不做批量 drain 的 actor 变体（usage 账本的 batching 语义维持现状）。
- 不改任何 HTTP/WS 行为或前端。
