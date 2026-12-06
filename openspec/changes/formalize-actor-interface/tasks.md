## 1. 共享 actor runtime

- [x] 1.1 新建 `crates/libactor` crate（edition 2024、MSRV 1.90），加入 workspace members 与 `[workspace.dependencies]`；依赖仅 `tokio`（sync）、`tracing`、`thiserror`。验证：`cargo check -p libactor` 通过。
- [x] 1.2 实现 `Actor` / `ActorRef` / `ActorCell` / `ActorError` / `TrySendError`：命名线程、有界 mailbox、就绪握手、`send`/`try_send`/`join`、panic 不捕获语义。验证：`cargo test -p libactor`（类型化回复、串行执行、mailbox 满、init 失败、join）通过。
- [x] 1.3 `libactor` 模块文档写清三条约束（单线程所有者 / 有界 mailbox / 不捕获 panic）与「不依赖 sebas-*」的复用边界。

## 2. 首个实现：sebas-db 单写写者

- [x] 2.1 `sebas-db` 依赖 `libactor`；`writer.rs` 新增 `StateActor` + `StateCommand::Exec` 并 `impl Actor`（线程名 `sebas-state-db`、容量 128）。验证：`cargo check -p sebas-db`。
- [x] 2.2 `StateHandle` 改为包装 `ActorRef<StateCommand, CmdOutcome>`，`exec` 映射回既有错误文案；手写 `Clone`。验证：`writer.rs` 单测不改通过。
- [x] 2.3 `StateWriter` 持有 `ActorCell`，`start(PathBuf, &'static [TableSchema])` 签名与就绪语义不变。验证：损坏库拒启、50 并发串行、事务整体回滚三条用例通过。

## 3. 机械断言与文档

- [x] 3.1 `tests/persistence_runtime_test.rs` 增加 `libactor` 依赖树断言（无 `sebas-*`），并把 sebas-db 断言抽成共用 helper。
- [x] 3.2 `AGENTS.md`：crate 速查表加 `libactor`、`sebas-db` 行改为「基于 `libactor`」、准入规则加「actor 执行模型唯一定义处」。
- [x] 3.3 运行 `cargo test --test persistence_runtime_test`，确认两条叶子断言均绿。

## 4. 验收

- [x] 4.1 `cargo test -p libactor -p sebas-db`、`cargo test --test persistence_single_writer_contract_test --test restart_recovery_test` 全绿。
- [x] 4.2 `cargo clippy --workspace --all-targets -- -D warnings` 通过。
- [x] 4.3 `cargo build` 通过（根 crate 装配不受影响）。

## 5. 通用并行：ActorPool

- [x] 5.1 `ActorPool<A>`：N 个同构 worker（`start(workers, init(index))`）、`worker_count`/`worker`、轮询 `send`、按 key 分片 `worker_for`、扇出 `broadcast`、`join`。验证：`cargo test -p libactor`（10 passed）。
- [x] 5.2 `ActorCell::start_named` 支持 worker 可区分线程名；单个 actor 的 `start` 行为不变。
- [x] 5.3 crate 文档与 `AGENTS.md` 把 `libactor` 定位为 core 的通用执行库（并行 = worker 数，不替代 tokio），准入规则 5 覆盖 `ActorPool`。
