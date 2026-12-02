## Why

sebas 的目标是一个 agent 工作台，但约 8.5 万行生产代码里有近六成服务于别的产品：飞书机器人、模型网关、看门狗与自升级、远程执行节点、多用户角色。它们互相牵连出进程间通道和 webui 双形态，是「并存的两份」这类复杂度的根源。本次只做减法：把这些移出到二期，把产品收敛成一个进程。

## What Changes

- **BREAKING** 单进程：`sebas` 不带子命令即启动工作台（即原 `core --webui` 的进程内形态）。删除 `run`、`core`、`webui`、`router`、`im`、`ctl` 系列、`auth`、节点相关、`record`/`replay` 子命令。浏览器是唯一客户端。
- **BREAKING** 删除子系统：飞书/im、router 网关（别名、限流、指标、admin API）、看门狗与自升级、控制 RPC、远程节点、多用户登录与角色、独立 webui 与 core 会话通道。
- router 里属于工作台的部分先迁出再拆：模型目录、预设、探测、fake-provider 迁到新 crate `sebas-provider`；`test/<scenario>` 场景并入 `sebas fake-provider`；用量保留策略与查询解析迁到 `sebas-domain`。provider 模式只留 Off / Direct。
- **BREAKING** 无登录。新增两道反 DNS 重绑定护栏：Host 须为 IP 字面量或 localhost，WebSocket 须同源。
- 二期规格原样移入 `openspec/drafts/specs/` 并建索引。
- 二期相关的配置段启动时告警并忽略；旧数据零迁移。

## Capabilities

### New Capabilities

- `single-process-workbench`：单进程入口、已删子命令的拒绝方式、退休配置段的容忍、请求来源护栏、遗留文件不动。

### Modified Capabilities

- `cli-service`：子命令树收缩；删除服务单元生成、控制客户端、router 独立进程等需求。
- `webui`：路由面去掉 admin / users / auth / nodes；无鉴权；删除独立 core-client、看门狗生命周期、服务分区、多用户登录；新增来源护栏。
- `webui-ws-rpc`：连接不再以鉴权为前提。
- `provider-management`、`claude-env-cover`：模式只留 Off / Direct；删除 router 模式翻译与飞书 provider 卡片。
- `usage-statistics`：本地账本直出；删除 router 聚合端点。
- `fake-provider-upstream`：新增 `test/<scenario>` 场景模型。
- `channels`：只保留中立会话键。
- `agent-workbench`、`agent-driver`、`agent-settings`、`agent-skills`、`agent-core`、`acp-driver`、`permission-flow`、`session-lifecycle`、`session-unread-badge`、`project-session-actions`、`dispatch-commands`、`workspace-root`：去掉二期表述，保留工作台语义。
- `state-store`、`shared-domain-layer`：删除经通道访问状态的表述，依赖规则随 crate 删除更新。
- `agent-task-center`：无登录阶段不存在调用者身份，评审闸门降级为「记录并展示、不执法」。
- `local-usage-capture`、`react-webui`、`live-turn-stream`：本地账本为唯一数据源；单进程下无通道跃点，通信边界改由 Host / 同源护栏承担。
- `testsuite-process-e2e`、`testsuite-acceptance`、`testsuite-webui-browser`：改为单进程装配与 fake-provider 场景，删除二期旅程。

移入草稿、不写增量的规格：auth-cli、deployment、execution-node、feishu-bridge、feishu-cards、feishu-option、feishu-reactions、im-service、node-session-channel、replay-debug、router-admin-api、router-auth-rate-limit、router-core、router-metrics、router-model-aliases、watchdog、webui-user-management、core-session-channel、ipc-protocol-home。

## Impact

- **代码**：删除 `sebas-feishu`、`sebas-im`、`sebas-router`、`sebas-ipc`、`sebas-startup`、`sebas-node`、`sebas-node-link`；根 crate 的 watchdog、core_channel、node_link 及各子命令模块；dispatch 卡片模块；webui 鉴权与管理面；前端登录、服务、用户、别名、节点等界面。
- **测试**：删除二期用例；依赖 debug router 的 7 个测试文件改指向 fake-provider。
- **文档与工具**：AGENTS.md 沙箱配方、tasks.py、qa/、Dockerfile、compose、CI、config.toml.example。
- **数据**：settings / projects / usage_local 原样可用；usage.db、auth.db、services.json、nodes.json 不再读取，也不删除。
- **并行**：与 `feat/embed-pi-agent-runtime` 并行开发，最后合并。

## Non-goals

- 不换核：事件日志、单库、单一事件类型另立 change。
- 不删 legacy 内核（`sebas-agent`）与 `sebas-channels` crate。
- 不改驱动层与 pi 的接入方式；不重命名 `[acp]`。
- 不引入令牌、多用户或任何新的访问控制。
