# 体积 / 构建时长基线（tasks 7.3）

测量对象：分支 `feat/embed-pi-agent-runtime`，HEAD `5c5d786`，Rust/cargo 1.100.0，
Linux x86_64。测量日期 2026-12-02。

## 命令与口径

```bash
start=$(date +%s)
cargo build --release
end=$(date +%s)            # 1252 s
stat -c '%s' target/release/sebas
```

- 依赖数量：`Cargo.lock` 里 `^name = ` 的行数（同一 crate 的多个版本各计一行）。
- 二进制大小：`stat` 的字节数；`--strip-all` 副本只用于估算发布 strip 后的体积，
  不改动构建产物本身。
- 时长不是受控 benchmark：本机冷/热 target 缓存混合，只作为同机前后对比的
  数量级参考（不是 CI SLA）。

## 测量结果

| 指标 | main（规划记录） | 本 change（实测） | 差异 |
|---|---|---|---|
| `Cargo.lock` 包条目 | 424 | 723 | +299 |
| `cargo build --release` 时长 | 未记录（规划值：依赖图 ~660 crate） | 1252 s（20m51s） | — |
| `target/release/sebas` | 未记录 | 156,891,880 B（149.6 MiB） | — |
| 同上 `strip --strip-all` | 未记录 | 136,903,488 B（130.6 MiB） | — |
| `target/debug/sebas` | 规划值 19 MB（未注明 strip/profile 口径） | 99,160,536 B（94.6 MiB） | 口径不可比 |

依赖增量主要来自 `pi_agent_rust` 的传递依赖（QuickJS / swc / ast-grep / fsqlite /
asupersync），与 design「Risks」预告一致；实测包条目（723）高于预告的 ~660，
差值来自版本分裂与测试/构建依赖。二进制大幅增重同样来自这些静态编入的引擎。

## 结论

- 数据已落盘，满足 7.3 的验证要求。
- 构建时长与产物体积的增长是可量化的代价；是否可接受由发布流程（Docker 层缓存、
  可选 strip）裁决，不在本 change 内做性能优化。
- 后续若 strip 发布产物，按本表第二行 `strip --strip-all` 估算约 130 MiB。
