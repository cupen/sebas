# Design

## Context

现状（事实已核）：

- 表单在 `crates/sebas-webui/frontend/src/react/pages/SettingsPage.tsx` 的 `ModelsPanel`：8 个只有 placeholder 的裸输入框；无 API Key 输入（只有 `api_key_env`）；模型列表是逗号分隔 textarea；`抓取模型列表` 只在编辑态出现；页面只**显示**默认 provider/model，不能设置。
- 后端 `PUT /api/providers/{name}`（`crates/sebas-webui/src/routes.rs::provider_update`）是整体替换，只特判 `api_key`（空/缺 → 保留旧值）。UI 表单不含 `protocol` / `model_map`，所以任何一次 UI 编辑都会静默丢掉这两字段。
- 域层 `put`（`crates/sebas-dispatch/src/state_store.rs`）拒绝未知字段、校验类型、归一化 `models`；`settings` 域已有 `set_defaults` / `clear_defaults` op，但**没有 HTTP 路由**。
- 内置内核只讲 Anthropic Messages（`src/provider_resolution.rs::resolve_provider_item`）：`protocol = "openai"` 直接 `NoEndpoint`；端点只取 `base_url_anthropic`（条目或 preset），请求打 `{base_url}/v1/messages`（`crates/sebas-llm/src/anthropic.rs:110`）；凭据 = 明文 `api_key` > `api_key_env`（读**工作台进程** env）> preset 默认 env 名。
- 探测：`sebas_provider::probe::{resolve_fetch_url, fetch_models, fetch_client}`（单 URL、5s、`data[].id`、key 可缺省）；`POST /api/providers/{name}/probe` 要求 provider 已入库。
- preset 代码表：`anthropic` / `deepseek` / `kimi` / `glm` / `minimax` / `ark` 有 Anthropic 槽；`openai` / `dashscope` / `gemini` 没有。
- 现行 `webui` / `provider-management` 规范与本次决策有 5 处冲突（preset 行模型可编辑、preset URL 只读展示、custom 必填 wire protocol、`api_key_env` 不得作为输入、三槽全空拒绝提交），已在本 change 的 spec 增量里改写。

## Goals / Non-Goals

**Goals:**

- 让「填什么、填完能不能用」在表单里自明：字段集随 preset 联动、API Key 可粘贴、内核可用性如实提示、新建即可探测。
- 结构上堵住「UI 编辑丢字段」这一类缺陷（后端 merge，而不是前端记得回填）。
- 保持数据面不变：store schema、域层 op、preset 代码表、内核解析链都不动。

**Non-Goals:**

- 默认 provider / model 的设置与清除（域层 op 已有、缺 HTTP 路由，另立项）。
- 内核协议扩展；config.toml 种子行可编辑；模型别名；删除二次确认。
- 同一 provider 多种协议面并存（一个 provider 只支持一种；需要多种就建多行，将来再扩展）。
- preset 行存量 URL 副本的一次性清理。
- 后端拒绝 fake 行（门只作用于 UI）。

## Decisions

### D1 单表单 + preset 联动，provider 只填一个 URL

选 preset → 表单只留 名称（默认 = preset 名）/ API Key / 默认模型，Base URL 与模型目录**不渲染**；不选 preset → 名称 / API Key / **一个** Base URL / 模型动态表单 / 默认模型，高级区只留 `api_key_env`。这一个 URL 存为 `base_url_anthropic`（内核唯一可用面，字段旁注明「Anthropic Messages 端点」）；`base_url_openai_chat` 与 `base_url_openai_responses` 不再是用户输入，存量值靠 D8 保全。备选「三条路径 / 向导」与「Anthropic 主 + OpenAI 折叠」都被否：前者多一层结构，后者仍让用户面对三个不知该填哪个的框。列表行仍显示 URL 与模型 chips，所以隐藏不等于信息丢失。

### D2 preset 行模型目录不提供（新建与编辑都只读）

规范原文要求「preset 派生与自定义 alike 可编辑」，本 change 收窄为仅自定义行；store 仍接受 API 写入的 preset 行模型列表（存量与脚本不受影响）。理由：preset 行的模型面来自代码表，UI 暴露编辑会立刻把代码表种子复制成条目副本，重演「URL 副本」那类漂移。

### D3 凭据：明文 `api_key` 密码框 + 高级 `api_key_env`

密码框（可切显）→ 明文 `api_key` 写入 `settings.db`；编辑态不回显，空提交保留旧值，显式 `null` 清除（编辑态给「清除已保存的 key」）。`api_key_env` 保留为高级项（与原规范「SHALL NOT be a user input field」冲突，已改写）。备选「只做环境变量引导」被否：内核读的是工作台进程 env，用户仍需改服务端环境并重启。

### D4 不暴露 `protocol` 输入

恒 `auto`；存量 `protocol` 靠 D8 保全。理由：内核只讲 Anthropic，暴露 protocol 只会让用户把行钉成内核不可用；fake 用独立开关（D10）。原规范「custom 创建必须含 wire protocol」已改写。

### D5 模型列表是动态表单（自定义行）

模型区是一张动态表单：每条一行（id + `vision` / `audio` / `video` 开关，`text` 隐含 + 删除），底部一行添加输入（回车添加、逗号/换行批量、重复 id 与空值就地报错），可增删任意条——即既有 `redesign-provider-models-settings` 要求的条目形态，本次只补「UI 真的可编辑」这一段。顺序即请求顺序，首条是兜底默认模型。

### D6 抓取：直接从该 URL 取，整体替换草稿、不可撤销

模型区标题旁一个「从 URL 抓取模型」按钮，打 `{base_url}/v1/models`（单 URL、无 fallback，与既有探测规则一致）——**只有部分厂家提供该接口**，失败时草稿保持原样并如实报净化原因（不把失败呈现成空列表）。成功则整体替换草稿（去重、id 幸存者保留标签、保存才落库），不做撤销。preset 行没有模型区，抓取只报上游模型数量，不改任何列表。编辑态抓取打的是**存量行**（store 探测，沿用既有槽位优先级），未保存的 URL 改动保存后才生效；新建态 preset 行只在代码表有 Anthropic 槽时提供入口；fake 行没有上游但保留入口，回场景模型清单。

### D7 草稿探测路由 `POST /api/providers/probe-draft`

body：`{base_url, api_key?, protocol?}`（单 URL）。**绝不按客户端给的名字读进程环境变量**——凭据只取请求体明文 `api_key`，`api_key_env` 只参与保存（内核自己读工作台进程 env），草稿探测当它不存在。理由（3c review 实证）：这条路由免角色门，客户端点名的 env 名 + 客户端指定的 URL = 把工作台进程里的密钥外带的通道。实现直接复用 `sebas_provider::probe::{resolve_fetch_url, fetch_models, fetch_client}`（把 `base_url` 当 `base_url_anthropic` 传入，解析出 `{base_url}/v1/models`；不落库、不经 `state_mutate`）；`protocol = "fake"` 回 `sebas_provider::inprocess::scenario_model_ids()`（零网络）。响应只有 `{models: string[]}`，失败回净化原因。路由注册进 `router_mutations`（POST-only + loopback origin），权限表按只读 probe 豁免。备选「先保存再抓」被否：新建时仍无从验证。

### D8 `PUT /api/providers/{name}` 改 merge

在 `routes.rs::provider_update` 内以 store 旧条目为基底套用请求里**出现的键**：缺省 → 保留；`null` / 空串 → 移除该键；`api_key` 例外——缺省或空串保留，仅 `null` 移除。`models: []` 保留为空数组（自定义行清空模型）。未知字段仍由域层 `validate_and_normalize_provider_item` 拒绝。`POST`（create）不变。备选「前端回填」被否：防线在前端，以后新增隐藏字段会再漏一次。仓内 PUT 调用方只有前端与两处测试（`tests/testsuite_acceptance_test.rs`、`tests/testsuite-webui/tests/conversation.spec.ts`），都带全字段，行为不变。

### D9 内核可用性徽标（前端纯本地判定）

一处纯函数，镜像 `resolve_provider_item` 的准入：Anthropic 端点（行/草稿的 `base_url_anthropic` 或 preset 代码表）+ 凭据（列表用后端 `api_key_configured`；草稿用「填了明文 key 或 env 名」）+ `protocol ≠ openai`；`fake` 视为可用。表单顶部与列表每行共用，报告不阻塞保存。后端仍是最终裁决（建会话时如实报错）。preset 派生草稿的凭据面另看 `GET /api/provider-presets` 每条 preset 的 `api_key_env_set`（该 preset 代码表 env 名在本进程是否已设），否则会把内核实际能解析的 preset 误报成缺凭据。徽标只打在 store 行：config.toml 种子行是只读投影、没有凭据状态，报「缺凭据」是伪造事实。

### D10 fake 门控

后端 `cfg!(debug_assertions) || env SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1` → 经 `GET /api/provider-presets` 响应追加 `fake_entry_enabled: bool`（Models 页已加载该端点，零额外请求）；前端仅在为真时渲染「测试用：进程内 fake provider」开关。开关开启时 URL / 凭据 / 模型区隐藏，保存只写 `protocol: "fake"`（+ 可选模型面），抓取按钮回场景模型清单。编辑态把存量行切到 fake 时，一并显式清空端点槽（含两个 OpenAI 槽）、`preset` 链接、key 与 `api_key_env`——merge 语义下不显式清就会留在存行里，违反「fake 行不带端点与凭据」。备选搭 `/api/about`：Models 面板不加载它，多一次请求。

### D11 校验只拦名称

前端只拦名称必填与重名（重名由后端 409 兜底）；URL 为空、URL 非 http(s)、缺凭据、默认模型不在列表、重复 id 一律警告。原规范「三槽全空拒绝提交」已改写。

### D13 一个 provider 只支持一种协议面

编辑器只暴露一个 Base URL（Anthropic 槽），一行 provider 就是一条协议面；需要第二种协议面就建第二个 provider 行，多槽并存留作将来扩展。备选「单行多槽 + 协议下拉」被否：内核只讲 Anthropic，多槽只会制造「填了但用不上」的组合，而 UI 已经因此丢过字段。存量多槽行（旧 UI 或脚本建的）不做迁移、不清理：merge 保全其值，探测仍按既有优先级（openai_chat > responses > anthropic）工作，只是 UI 不再提供编辑入口。

### D12 测试策略

vitest（字段集联动、key 不回显/空提交保留、条目增删与标签、抓取整体替换、徽标四态、警告不阻塞）；cargo test（merge 五态、草稿探测不落库 / 净化 / POST-only / origin / 权限豁免、create 不变）；Playwright `models.spec.ts` 与 `settings.spec.ts` 按新表单改写（逗号 textarea → 条目列表；preset 行不再有模型输入；按钮与标签文案）。

## Risks / Trade-offs

- **明文 key 落盘 `settings.db`** → 与写在 `config.toml` 同级风险；列表只显示已配/未配、编辑不回显、提供显式清除；文档写明。
- **只填一个 URL = 只认 Anthropic Messages 端点** → OpenAI 兼容端点本来也服务不了内核（`protocol = "openai"` 直接 `NoEndpoint`），不是新限制；但存量行若只存了 OpenAI 槽，UI 无处可改（保全不动），只能在 API 层调整。
- **抓取只有部分厂家支持** → `{base_url}/v1/models` 不存在时如实报失败、草稿不动；手动填模型是常态路径，不是降级。
- **草稿探测让客户端驱动服务端拨号任意 URL（SSRF 面）且凭据经请求体** → 沿用既有 probe 姿态：loopback origin guard、只回 id 列表、错误净化、不落盘、不入日志；**不解析客户端点名的环境变量**（否则等于把进程里的密钥交给客户端指定的 URL）；auth 模式下不要求 `settings.manage`（与既有 probe 一致，属已知取舍）。
- **前端可用性镜像与后端解析漂移** → 规则收进一个纯函数 + 四态单测；后端裁决为准。
- **PUT 语义变更是 BREAKING** → 仓内调用方已核（均带全字段）；proposal 已标注；回滚只需改回 replace，不需要数据修复。
- **preset 行存量 URL 副本**（旧 UI 写入）→ merge 会保留它们，preset 更新仍不生效；本次不清理，记为后续项。
- **隐藏字段让用户在编辑 preset 行时看不到代码表 URL / 模型** → 列表行仍展示 URL 与模型 chips。

## Migration Plan

1. 后端先行：merge 语义 + 草稿探测路由 + `fake_entry_enabled` 下发（前端未改时行为兼容）。
2. 前端表单重做 + 列表徽标 + fake 开关。
3. 测试改写与补齐（vitest / cargo test / Playwright）。
4. 无数据迁移；回滚可前后端独立回退，merge 改回 replace 不需要数据修复。

## Open Questions

- preset 行存量 URL 副本是否做一次性清理（不影响本次行为，另立项）。
- 默认 provider / model 的 HTTP 写路由（域层 op 已有，另立项）。
- fake 门是否演进成更广的「测试特性」标志位（当前只服务 fake 入口）。
