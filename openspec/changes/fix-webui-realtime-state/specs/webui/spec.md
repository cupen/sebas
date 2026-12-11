# Spec Delta

## ADDED Requirements

### Requirement: 可达性事实单一来源

核心可达性 SHALL 归一为单一状态：`core.reachability` 推送与主动查询的结果同源写入，横幅与 composer 提交门 SHALL 读取同一份状态。提交门 SHALL NOT 另行读取 `/api/summary` 的 reachability 段。

#### Scenario: 推送翻转时提交门同步

- **WHEN** `core.reachability` 推送把可达性翻为不可达
- **THEN** fatal 横幅与 composer 提交门在同一时刻反映该状态，不等待下一次 summary 刷新

#### Scenario: 恢复可达时同步解除

- **WHEN** 可达性恢复为可达
- **THEN** 横幅与提交门同时解除，不出现一端仍被禁用

### Requirement: 在途快照被实时帧作废后重新收敛

会话列表与 summary 的快照请求在被实时帧作废（世代令牌推进）后 SHALL 重新收敛：客户端 SHALL 重新发起或复用一次快照读取，SHALL NOT 因在途响应被丢弃而无限期停留在旧快照。

#### Scenario: 刷新在途时来了相位帧

- **WHEN** 一次 `refresh()` 在途，期间到达一条会话相位帧
- **THEN** 该快照被作废后客户端重新收敛到最新状态，不停留在旧快照

#### Scenario: 持续帧不饿死刷新

- **WHEN** 会话持续高频产生相位帧
- **THEN** 快照读取仍能在有限时间内提交，不被帧无限期作废
