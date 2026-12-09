# Proposal

## Why

工作台今天只有浏览器一个客户端：建会话、发消息、答审批、看任务都得开 WebUI。脚本与终端里的 agent 需要一个可组合的控制面——`sebas shell` 以纯 HTTP 客户端打同一套 JSON API，不新增进程、不新增协议、不新增依赖。

## What Changes

- 新增保留子命令 `sebas shell`：脚本化动词组（无交互层），覆盖业务面读写（项目、会话、审批、任务中心）与运维 / 进程面只读（archive、usage、providers、agents、skills、env、about、health、summary）。
- 快捷动词 `sebas shell new "<prompt>"`：缺省项目 = 当前目录（已注册则复用，未注册则自动注册），缺省 `--mode auto`；agent 取 `--agent` > 项目 `default_agent` > `/api/about.default_agent_kind`。
- 回合结果靠轮询：`message --wait` 与 `watch <session>` 轮 `GET /api/sessions/{key}?entries_after=N`（加 `/approvals`），不接 `/ws`；审批泊车时 `--wait` 以退出码 3 交回。
- `GET /api/sessions/{key}` 新增 `focus=0`：读详情不改聚焦指针，CLI 恒带它。
- 契约：数据走 stdout、诊断走 stderr，`--json` 逐字透传服务端 JSON；退出码 0 成功 / 1 失败 / 2 用法 / 3 待审批 / 4 不可达 / 5 鉴权 / 6 超时。
- 鉴权跟随工作台模式：无 auth 直连；token 读 `SEBAS_WEBUI_TOKEN`；rbac 用 `SEBAS_SHELL_USER` / `SEBAS_SHELL_PASSWORD` 每进程登录一次。凭据不进 argv、不落盘。
- 危险动作（close / archive / remove / answer）不弹确认、不追问。
- 无 BREAKING：退休桩、既有保留子命令、工作台启动路径都不变。

## Capabilities

### New Capabilities

- `shell-cli`: `sebas shell` 的动词面、会话寻址、项目 / agent / 模式默认推断、输出与退出码契约、地址发现与鉴权。

### Modified Capabilities

- `cli-service`: 「exactly the subcommands」加入 `shell`（顺带补上已落地却未入句的 `auth`）。
- `single-process-workbench`: 保留子命令清单加 `shell`；新增「shell 是短命客户端进程，不构成第二服务进程、不产通道产物」。
- `webui`: 会话详情新增 `focus=0`（读不改聚焦）。

## Impact

- 代码：根 crate 新增 `src/shell_cmd.rs`，`src/cli.rs` / `src/main.rs` 接线；`crates/sebas-webui/src/api.rs` 的 `SessionDetailQuery` 加 `focus`。
- 依赖：零新增（reqwest / serde_json / clap / tokio 已在根 crate）。
- 测试：`tests/cli_refusal_test.rs`；`tests/testsuite_e2e_test.rs` 新增 `shell_cli` 用例（进程内 fake provider + fake-acp-agent，零凭据）。
- 文档：AGENTS.md 子命令清单、`docs/architecture/process-ipc-subcommands.md` 的例外注记。
- 协调：主工作区 `feat/fake-provider-e2e` 有未提交的 `run` 子命令改动，与本 change 落在同一批文件（`src/cli.rs` / `src/main.rs` / `tests/cli_refusal_test.rs`）和两份主规格的同两句；本 delta 按 `main@7f0ccfe7` 写，后落地的一方需重套。

## Non-goals

- 不做交互式 TUI / REPL。
- 不做进程生命周期（启动 / 停止 / 重启 / 升级工作台）；不可达即退出码 4。
- 不做 provider / agent / skills / users 写面，不碰 `/api/settings`。
- 不接 `/ws`；不做远程节点 / router / watchdog / IM。
- 不做凭据文件、配置落盘或跨进程会话缓存。
