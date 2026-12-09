# Tasks

## 1. 服务端：`focus=0`（webui）

- [x] 1.1 `crates/sebas-webui/src/api.rs` 的 `SessionDetailQuery` 加 `focus: Option<String>`：字面量 `0` 抑制 `set_focus`，缺省保持聚焦，其余值 400 且不改指针（验证：`cargo test -p sebas-webui` 新增三态用例通过）
- [x] 1.2 详情读路径回归：`entries_after` 增量与缺省聚焦行为不变（验证：`cargo test -p sebas-webui` 全绿）

## 2. 骨架：接线、HTTP 客户端、地址、鉴权、输出与退出码

- [x] 2.1 `src/cli.rs` 加 `Cmd::Shell(ShellArgs)`（global `-c/--config`，另有 `--url`、`--user`、`--password-stdin`、`--json`），`src/main.rs` 分派到 `sebas::shell_cmd::run`；`tests/cli_refusal_test.rs` 断言 `shell` 是保留子命令、15 个退休桩不变（验证：`cargo test --test cli_refusal_test`）
- [x] 2.2 `src/shell_cmd.rs` 的 HTTP 客户端与地址发现四级（`--url` > `SEBAS_SHELL_URL` > `-c` 的 `[service.webui] host/port` > `127.0.0.1:9797`）；Host 非 IP 字面量 / `localhost` 本地拒绝退出 2；连接失败退出 4 且不拉起任何进程（验证：单测覆盖优先级与 DNS 拒绝；`tests/shell_cli_test.rs` 用 axum mock 断言请求 URL 与退出码 4）
- [x] 2.3 鉴权三态：无 auth 直连 / token Bearer / rbac 每进程登录一次（cookie 只留内存）；401·403 退出 5 并查 `/api/auth/me` 点名模式与所需 env；口令只走 `SEBAS_SHELL_PASSWORD` 或 `--password-stdin`（验证：mock 覆盖三态与 401 提示，argv 不含口令）
- [x] 2.4 输出与退出码骨架：数据 stdout / 诊断 stderr、`--json` 逐字透传、退出码常量表、服务端类型化拒绝逐字透出退出 1（验证：mock 覆盖 400 / 404 / 409 / 503 逐字透传与 `--json` 逐字）

## 3. 只读动词

- [x] 3.1 进程面只读：`status`（`/health` + `/api/summary`）、`about`、`env`、`whoami`（验证：mock 覆盖；沙箱里与 curl 对照一致）
- [x] 3.2 项目与目录：`projects list|add|remove|rename|reorder|branch`、`fs browse|mkdir`（验证：mock 覆盖各动词的方法 / 路径 / 请求体）
- [x] 3.3 会话只读：`sessions list`、`sessions show`（恒带 `focus=0`，支持 `--after` 游标）、`--focused` 寻址（验证：mock 断言 `focus=0`；沙箱里 show 之后聚焦指针不变）
- [x] 3.4 运维只读：`archive list|show`、`usage`、`providers list|presets|defaults|probe`、`agents list`、`skills list|show`（验证：mock 覆盖；`providers list` 输出不含密钥值）

## 4. 会话创建：项目解析、agent 默认、模式

- [x] 4.1 项目解析三级（`--project` > 最近已注册祖先（仅 loopback）> 自动注册当前目录本身）、`--no-register`、非 loopback 必须 `--project <id>`；服务端闸的 400 逐字透出；注册与复用在 stderr 打一行（验证：单测覆盖三级与两个 opt-out；mock 覆盖 400 透传）
- [x] 4.2 agent 默认链 `--agent` > 项目行 `default_agent` > `/api/about.default_agent_kind`，对 `GET /api/agents` 校验：未知 id 退出 2 并点名目录里的 id，目录请求失败只 warn（验证：单测 + mock）
- [x] 4.3 `new "<prompt>"|-` 与 `sessions create`：共享参数与默认，缺省在请求体显式写 `mode: "auto"`，`--mode` 词表外退出 2，`--model` / `--task`；不带 `--wait` 只打 bare reference，`--json` 打 create 响应，`-` 读 stdin；`--help` 写明只有内置 `sebas` 内核对四档生效（验证：单测 + mock 断言请求体 `mode`）

## 5. 回合：`message`、`--wait`、`watch`

- [x] 5.1 `message <session> <text>` fire-and-forget（受理即退，不报回合结果）；`--wait` 轮详情（`entries_after`）与审批，done→0 / failed→1 / 泊车审批→3（stderr 打 request_id · tool_name · args）/ `--timeout`（缺省 600s）→6，并打印增量 entries（验证：mock 覆盖四态退出码；e2e 真回合）
- [x] 5.2 `watch <session>`：NDJSON 帧（新增 entry / phase 变化 / 审批出现与消失），`--until done` 阻塞到该 phase，会话消失即停（验证：mock 覆盖帧序；e2e 真回合）

## 6. 会话写动词与审批

- [x] 6.1 `sessions cancel|close|archive|restore|activate|focus|label|mode|model|pending remove|move`；mode / model 只报 accepted，不报 effective；危险动作不弹确认（验证：mock 覆盖各动词的路径与请求体）
- [x] 6.2 `approvals list <session>`、`approvals answer <id> allow_once|allow_session|deny`：delivered ≠ effective，未知 id 退出 1（验证：mock 覆盖；e2e 用 fake-acp-agent `perm` 剧本）

## 7. 任务中心

- [x] 7.1 `tasks list|show|create|claim|release|assign|review|close|comment|refresh`（按项目寻址）；409 点名 holder、503（`bd` 缺失 / 任务中心关闭）逐字透出（验证：进程级用例复用既有 `task_center` 夹具，项目目录钉在 `/tmp/sebas-task-center-*`）

## 8. 集成验收与文档

- [x] 8.1 `tests/testsuite_e2e_test.rs` 新增 `shell_cli` 用例：沙箱工作台（`SEBAS_HOME` / `HOME` / `[workspace] root` / `[skills] dir` / `[media] download_dir` 全钉进 `/tmp/sebas-shell-*`，端口 ≠ 9797）+ 进程内 fake provider + fake-acp-agent；覆盖 `new` → `message --wait` → `approvals` → `close`、退出码三态、CLI 零落盘（验证：`invoke testsuite-e2e --case shell_cli` 或 `cargo test --test testsuite_e2e_test shell_cli -- --ignored`）
- [x] 8.2 文档：AGENTS.md 子命令清单与沙箱说明、`docs/architecture/process-ipc-subcommands.md` 例外注记（验证：文档逐条与 `sebas shell --help` 实际输出一致）

## Workflow follow-up

- 验收与 review 通过后再归档本 change；归档时两份 delta 的 MODIFIED 块整块替换，若 `run` 子命令改动已先落地主规格，需先重套再归档。
