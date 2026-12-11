# Spec Delta

## ADDED Requirements

### Requirement: 重同步信号覆盖会话列表与聚焦会话

无载荷的 `session.resync` 信号到达时，客户端 SHALL 同时重取会话列表与聚焦会话快照（含审批读模型）。丢帧影响的不只是转录增量，也包括由帧驱动的会话行计数与相位，SHALL 一并收敛。

#### Scenario: 重同步重取列表与聚焦会话

- **WHEN** 客户端收到 `session.resync`
- **THEN** 会话列表与聚焦会话快照都被重取，rail 的计数与相位随之收敛

#### Scenario: 非聚焦会话不残留陈旧行

- **WHEN** 丢帧期间某非聚焦会话的计数或相位已推进，随后到达重同步信号
- **THEN** 该行在重同步后反映最新事实，不停留在丢帧前的值
