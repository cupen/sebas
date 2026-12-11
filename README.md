# sebas

**忠诚的 AI 同事，永不下班。**

sebas 是一个单进程 Agent 工作台：Web UI 与会话核心跑在同一个 `sebas` 进程里，按项目管理多个 Agent 会话，内置 `sebas` 内核或任意 ACP Agent 持续为你工作。

工位上打开浏览器，与 AI 同事并肩协作；多项目、多会话并行，互不干扰。

> **项目状态**：开发中，功能与配置可能随版本演进调整。本机当前形态是**一期单进程工作台**；IM 遥控、远程节点与模型路由属二期，详见下方移出说明。

---

## 长期愿景

**自由、开放的 Agent 协作平台。**

- **自由交互**：Web 是当前唯一客户端；IM / 其它客户端作为可插拔适配器的能力在二期草稿中保留。
- **多 Agent 并行协作**：一个需求可拆分给多个 Agent 实例同时推进。
- **跨机器协同**：远程执行节点属二期草稿，恢复时按 `openspec/drafts/` 的规格走增量 change。

---

## 功能特性

- **Agent 工作台**：一个 `sebas` 进程 = 会话核心 + Web UI；按项目组织会话，多会话并行、互不干扰。
- **权限审批**：工具权限请求以按钮形式呈现，支持允许一次 / 允许本会话 / 拒绝（Auto 档直通）。
- **两种 Agent 执行体**：`sebas`（**进程内**自研内核，无需安装任何二进制）、`acp`（任意 Agent Client Protocol CLI，如 `opencode`）。
- **Provider 注册表**：一个 provider 三个必填字段——`base_url`（Anthropic Messages 端点根）、可选 `api_key`、模型 id 列表 `models`（首条即默认模型）——外加可选 `model_facts`（每个模型的能力与 token 上限，只记录与展示）；端点与密钥只存在状态库；前端模型目录与本地用量账本同源。编辑器里每个模型行带一个检查按钮，点一下就知道 API Key 与模型名是否正确。
- **项目与任务**：项目注册 / 目录浏览 / 会话归属；任务中心用 beads（`bd`）做存储，看板与认领竞速由 sebas 薄封装。
- **Skills 仓**：agentskills 布局的本地 skill 仓，`sebas skills list|add|remove|sync` 与 Settings → Skills 同源。

> 二期能力（router 独立进程、watchdog 自更新、远程执行节点、飞书 IM、跨进程通道）已移出产品，规格保存在 [`openspec/drafts/`](openspec/drafts/README.md)，恢复时走增量 change。多用户登录/RBAC 已抬回为可选模式：`[service.webui] auth` 模式串（缺省不开 / `"rbac"` 多账户四角色 / `"token"` 单 token 视为 root）。

---

## 快速开始

前置条件：Rust 工具链（1.97+）。内置 `sebas` 内核的会话不需要任何额外二进制；要用 ACP 执行体时，才需要对应的 Agent CLI。

```bash
# 1. 克隆并准备配置（无必填项）
git clone git@github.com:cupen/sebas.git
cd sebas
cp config/config.toml.example config.toml

# 2. 构建并启动（单进程：Web UI 默认监听 127.0.0.1:9797）
cargo build --release
./target/release/sebas -c ./config.toml
```

浏览器打开 <http://127.0.0.1:9797>，新建项目、创建会话、发送指令，Agent 输出会实时出现在时间线上。

已移出的子命令（`core` / `webui` / `router` / `ctl` / `service` / `update` / `im` / `node-link` / `feishu` 等）保留为隐藏拒绝桩：执行时打印一行指引并以非零退出，不启动任何服务。`sebas auth add|passwd|list` 已恢复（管理 `auth.db` 用户库，不读 `config.toml`、不依赖运行中实例）。

---

## sebas home（数据与落点）

sebas 的全部自有落点从**一个 sebas home 目录**派生（环境变量 `SEBAS_HOME`，缺省 `~/.sebas`）：
分层状态库（`settings.db` 存 providers / agents / settings，`projects.db` 存 projects / session_map）、
登记册 `archive.json`、本地用量账本 `usage_local.db`、config 缺省
（`<SEBAS_HOME>/config.toml`）与 media 下载缓存（`cache/downloads`）。逐文件变量
（`SEBAS_SETTINGS_DB` / `SEBAS_PROJECTS_DB` / `SEBAS_ARCHIVE_PATH`）仍可覆盖单个落点；
`SEBAS_STATE_DIR` 是旧名，仍生效但启动 warn，与 `SEBAS_HOME` 同设时以 `SEBAS_HOME` 为准。
`SEBAS_STATE_DB` / `SEBAS_PROJECTS_PATH` / `SEBAS_CORE_SECRET` 已退休，导出不改变任何行为。

**从旧版本升级**：config 缺省改为 `<SEBAS_HOME>/config.toml`（不再看 cwd 的 `./config.toml`），
依赖 cwd 缺省的脚本请显式传 `-c`。旧的 `services.json`、`nodes.json`、`run/*.sock`
不再被创建或读取；`auth.db` 只在 `[service.webui] auth = "rbac"` 时由 webui 重新使用
（`SEBAS_WEBUI_AUTH_DB` 可覆盖落点）。开着 `[router]` / `[watchdog.*]` / `[feishu]` /
`[node_link]` / `[service.core]` 的配置仍能解析，启动时逐键告警并忽略；
`[service.webui] enabled` 与非模式串的 `auth`（合法取值 `""` / `"rbac"` / `"token"`）
则解析即拒。

**想把数据搬到新目录**（无自动迁移）：停机（Ctrl-C 或停 systemd 单元）→
`mv ~/.sebas /new/home` → 起机（`SEBAS_HOME=/new/home` 或保持缺省）。

---

## 工作区根目录

WebUI 的项目注册、项目列表、会话打开与目录浏览都收敛在**一个 workspace root**之内。建议显式配置：

```toml
[workspace]
root = "/srv/sebas-work"
```

也可用环境变量 `SEBAS_WORKSPACE_ROOT`（优先于配置）。两者都缺省时回退到**进程当前工作目录**并在启动日志打一条 warn——生产部署请显式配置，避免边界随启动目录漂移。旧的 `[watchdog.webui] allowed_roots` 键已退休并被忽略：多根场景请把原根目录用符号链接合并进单一 root。

---

## 部署

### systemd

单进程部署就是一个系统的 systemd 单元（没有自更新监督进程）：

```ini
[Unit]
Description=sebas workbench
After=network.target

[Service]
User=sebas
ExecStart=/opt/sebas/sebas -c /etc/sebas/config.toml
Restart=on-failure
Environment=SEBAS_HOME=/var/lib/sebas

[Install]
WantedBy=multi-user.target
```

运行账户需要能写 `SEBAS_HOME`；用 ACP 执行体时还需能读对应的 Agent CLI。非 loopback 绑定
（`--host 0.0.0.0`）默认**拒绝启动**：要么配好 auth 模式（`auth = "rbac"` 且用户库有启用用户，
或 `auth = "token"` 且 `SEBAS_WEBUI_TOKEN` 非空），要么显式放行
（`[service.webui] allow_non_loopback_bind = true` / `--allow-non-loopback-bind`）。
`auth = "rbac"` 且用户库零用户、或 `auth = "token"` 缺 token 时同样拒绝启动，stderr 点名
`sebas auth add <name>` 与 `SEBAS_WEBUI_USER` / `SEBAS_WEBUI_PASSWORD`。

### Docker

镜像以单进程工作台启动（`CMD ["-c", "/app/config.toml"]`）；镜像不带任何 Agent CLI，只影响
acp 执行体，内置 `sebas` 内核与 Web UI 照常可用：

```bash
docker run -d --name sebas \
  --restart unless-stopped \
  -p 127.0.0.1:9797:9797 \
  -v /path/to/config.toml:/app/config.toml:ro \
  ghcr.io/cupen/sebas:latest
```

需要暴露到宿主机其他地址时传 `--host 0.0.0.0`（容器内默认只绑 loopback）。查看日志：
`docker logs -f sebas`；本地构建镜像：`invoke build-image`。

---

## 模型与 Provider

Provider 真相只有状态库注册表：Settings → Models（或 BFF `POST /api/providers`）登记的
provider 只有三个必填字段——**一个** `base_url`（Anthropic Messages 端点根）、可选 `api_key`
与模型 id 列表 `models`（首条即默认模型），内置 `sebas` 内核的会话在创建时把密钥经内存
注入内核（不进子进程 env、不进 argv）。`config.toml` 的 `[provider.*]` 段只是表单种子。

可选的第四字段 `model_facts` 按模型 id 记录操作员声明的事实——`text` / `vision` /
`video` 能力开关与 `context_window` / `max_output_tokens` 两个正整数——**只记录与展示**，
内核请求行为不读它（不作为请求上限、不裁历史、不拦附件），也不从模型名或本地表推断。

编辑器里每个模型行带一个检查小图标：打一次最小真实请求（`POST {base_url}/v1/messages`、
`max_tokens: 1`、prompt `ping`）同时判定凭据与模型名，结论按 `ok` / `auth`（Key 无效）/
`model`（模型名不存在或路径不对）/ `rate_limited` / `upstream` / `unreachable` / `fake`
分类行内呈现；结论恒 200，不落库、不回 key、不回上游 body。

**已知限制（密钥落盘）**：provider 的 `api_key` 以**明文**存在状态库 `settings.db`——
库文件收紧到 0600、状态目录 0700（破坏性迁移的整库备份同样收紧），但能读该文件的人
就能拿到密钥，拷贝/备份整库即带走密钥。加密落盘尚未实现。

### 本地假上游（`sebas fake-provider`，测试与演示用）

零 token 的 Anthropic `/v1/messages` 假上游：确定性应答、可编排剧本、请求留痕。把
provider 的 `base_url` 指向它（登记时带至少一个模型 id），即可在无真实凭据的沙箱里跑
完整回合路径。

```bash
# 随机端口启动，stdout 打可解析的 ready 行：fake-provider listening addr=127.0.0.1:<port>
sebas fake-provider --listen 127.0.0.1:0 --journal /tmp/fake-journal.jsonl

# 可选剧本（JSON，按序消费，耗尽回落内置规则）
sebas fake-provider --listen 127.0.0.1:0 --scenario /tmp/scenario.json
```

- **内置确定性规则**（无剧本）：请求带非空 `tools` 且消息历史无 `tool_result` → 首个
  （优先只读类）tool 的 `tool_use`；已含 `tool_result` → 终文本；无 `tools` → 纯文本。
  相同请求恒相同应答，usage 恒定非零（12/7）。
- **scenario 文件**：`{"responses":[{"text":"…"}|{"tool":"Bash","input":{…}}|
  {"status":429,"retry_after":3}]}`（也接受顶层数组）。文件缺失/非法 JSON = 启动失败
  （退出码 75 + `startup-failure:` 末行）。
- **`--journal <file>`**：NDJSON 逐行追加收到的请求（method / path / headers / body），
  供离线断言。**journal 明文记录 header——只应把 dummy key 的测试上游指向它，绝不可指向生产。**

---

## 架构

一个进程承载全部角色：

```
┌─────────────────────────────────────────────────────┐
│ sebas（单进程工作台）                                │
│  sebas-webui    HTTP API + WS + React 前端           │
│  sebas-dispatch 会话映射 · 命令 · 权限状态机 · 编排  │
│  执行体：sebas (进程内内核) · acp (ACP 子进程)   │
│  状态：settings.db / projects.db（单写 actor）       │
└──────────────────────┬──────────────────────────────┘
                       ▼  直连（provider 注册表：Anthropic / OpenAI）
                   上游 LLM
```

浏览器是唯一客户端；没有 core/webui 拆分、没有 IPC 通道、没有 router 进程。

---

## 项目结构

```
sebas/
├── src/                  # 主二进制：单进程装配、CLI、会话、状态、skills、用量账本
├── crates/               # 工作区 crate（libactor + sebas-*）
│   ├── sebas-agent/      # 内置 Agent 内核（进程内，`agent = "sebas"`）
│   ├── sebas-llm/        # Anthropic / OpenAI wire + `LlmClient`（叶子 crate）
│   ├── sebas-acp/        # 通用 ACP 驱动（任何 ACP CLI 都能接）
│   ├── sebas-webui/      # WebUI：React 前端 + HTTP API + WS（auth 模式串可选）
│   ├── sebas-dispatch/   # 会话调度与状态（映射、命令、权限状态机）
│   ├── sebas-provider/   # provider 条目契约 / 场景模型 / `sebas fake-provider`
│   ├── sebas-channels/   # 通道中立抽象（本期无 IM 实现）
│   └── sebas-domain/ sebas-db/ sebas-models/ sebas-schema-derive/ libactor/
├── drafts/               # 停放区（claude 桥、v1 内核、xtask），不在 workspace members
├── config/               # 配置文件示例（单进程形态）
├── tests/                # 集成测试（fake-acp-agent 桩 + fake-provider 上游）
│   └── testsuite-webui/  # 浏览器级 UI 旅程（Playwright + Chromium）
└── docs/                 # 设计文档（架构、前端联调等）
```

## 测试

- **进程级 e2e**：`invoke testsuite-e2e`（`tests/testsuite_e2e_test.rs`）；单用例 `invoke testsuite-e2e --case <name>`。
- **旅程级验收**：`invoke testsuite-acceptance`（`tests/testsuite_acceptance_test.rs`）；单旅程 `invoke testsuite-acceptance --case <name>`。
- **浏览器级 UI 旅程**：`invoke testsuite-webui`。一键构建（dist 自动重建）→ 装配一次性单进程沙箱（fake-acp-agent 桩 + 按需 `sebas fake-provider`，不触碰真实 `~/.sebas` 与 9797）→ 运行全部旅程 → 按运行结果清理。
  - 单旅程：`invoke testsuite-webui --case <spec 文件名>`（如 `--case first-paint`）。
  - 任一用例失败会保留沙箱现场，并在输出中打印路径（含后端日志），便于复现：`TESTSUITE_REUSE=1 TESTSUITE_KEEP=1 invoke testsuite-webui --case <name>`。
- **验收账本**：`tests/acceptance/COVERAGE.md`（能力 → 旅程 → 用例对照，含豁免与缺口）。`qa/` 目录已删除，现行验收就是上面三个 `invoke testsuite-*` 入口加前端 `pnpm test`。
