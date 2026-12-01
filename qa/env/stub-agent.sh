#!/bin/sh
# 显式登记的场景桩 agent（qa 专用，不是真实 agent）。
#
# core 启动期要求至少一个可达 agent（default_kind 探测链：显式 default → 单
# agent → pi → claude），零 agent 会直接启动失败；而 runtime 镜像不含任何
# agent CLI（与生产一致，agent 由部署方提供）。本桩只满足「存在且可执行」的
# 启动校验——任何 spawn 都非零退出、如实失败。
#
# 产物冒烟不跑会话回合；会话链路由 run.py 第 4/5/6 层（带 fake-claude 的
# 进程级 e2e 与 GUI 装配）覆盖。
echo "qa-stub-agent: no agent CLI in this artifact; sessions are covered by process-level e2e / GUI layers" >&2
exit 1
