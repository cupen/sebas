# Proposal

## Why

「设置 → 模型」的 provider 表单是 8 个只有 placeholder 的裸输入框：没有 API Key 输入（只能填环境变量名，而它读的是工作台进程 env）、三个 Base URL 槽并列却不说明内置内核只走 Anthropic、模型列表是逗号分隔文本、能力标签不可编辑、新建时无从验证填得对不对。叠加两个数据丢失缺陷——UI 编辑整体替换会静默丢掉 `protocol` / `model_map`，选 preset 会把 URL 副本写进条目——操作者要到建会话失败时才发现配错。

## What Changes

- 表单重做：单表单 + preset 联动；provider 只填**一个** Base URL（存为 `base_url_anthropic`，即内置内核唯一可用面；另两个 OpenAI 槽不再是用户输入，存量值靠 merge 保全）；选 preset 即隐藏 Base URL 与模型目录（新建与编辑都不可编辑）；API Key 密码框（明文入库、不回显、空提交保留）；模型列表是**动态表单**（每条一行：id + vision/audio/video + 增删）；默认模型下拉 + 可自定义；模型区带「从 URL 抓取模型」按钮——只有部分厂家提供该接口，失败如实报、草稿不动。
- 内核可用性如实提示：表单顶部与列表每行给「内置内核可用 / 不可用（原因）」徽标。
- 新建即可验证：新增不落库的草稿探测路由（body 带该 URL + 凭据），新建态也能从该 URL 抓模型；抓取整体替换草稿、保存才落库。
- 校验放宽为「只拦名称必填 / 重名，其余一律警告」，不再因 URL 为空拒绝提交。
- 修数据丢失：`PUT /api/providers/{name}` 改 merge 语义——缺省字段保留旧值，显式 `null` / 空串清除；`api_key` 空串或缺省一律保留。前端只发实际编辑的字段。
- UI 可建 `protocol = "fake"` 行（测试用开关），受门控：debug 构建或 `SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1` 才渲染，发布版隐藏。
- **BREAKING**：`PUT /api/providers/{name}` 由整体替换改为 merge；依赖「省略字段即清空」的调用方须显式传空。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `provider-management`: 表单字段集（单 URL、动态模型表单）与校验放宽、preset 行不可编辑 URL / 模型目录、编辑保全未暴露字段（merge）、草稿探测、内核可用性提示。
- `webui`: `Provider management page` 与 `Fetch models from the provider's official base URL` 按新表单重写；`HTTP route surface and agent catalog` 增加草稿探测路由。
- `fake-provider-upstream`: UI 建 fake 行的构建 / 环境门控。

## Impact

- 前端：`crates/sebas-webui/frontend/src/react/pages/SettingsPage.tsx`（ModelsPanel）、`api/client.ts`（新路由 + 门标志）、`SettingsPage.test.tsx`。
- 后端：`crates/sebas-webui/src/routes.rs`（PUT merge、草稿探测）、`server.rs`（路由注册与权限表）。
- 测试：`tests/testsuite-webui/tests/models.spec.ts`、`settings.spec.ts` 随新表单改写；`tests/testsuite_acceptance_test.rs` 的 PUT 用例带全字段，与 merge 兼容。
- 无新增依赖；内核协议面不变（OpenAI 槽位仍只服务探测）。

## Non-goals

- 默认 provider / model 的设置与清除（域层 op 已有、缺 HTTP 路由，另立项）。
- 删除二次确认、config.toml 种子行可编辑或提升为 store 行、模型别名。
- 内核协议扩展（仍只讲 Anthropic Messages）。
- 同一 provider 暴露多种协议面（多个 Base URL 槽并存）：一个 provider 只支持一种，需要多种就建多个 provider 行，将来再扩展。
- preset 行存量 URL 副本的一次性清理。
- 后端拒绝 fake 行（门只作用于 UI）。
