# Proposal

## Why

`provider-editor-ux` 把模型区改成了动态行，但每行只有「模型 id」一个可填项。用户要的三样东西今天一个都没有：

1. **text / vision / video** 能力开关（历史上存在过，删掉后规格写死「无 per-model 能力标签」）。
2. **上下文窗口** 与 **最大输出 token**（历史上来自本地静态注册表，随「不得从模型名推断参数」一起废掉）。
3. 一个**小图标按钮**，点一下就知道 **API Key 或模型名是否正确**。

第三样最缺面：现有的 `POST /api/providers/{name}/probe` 只抓 `GET /v1/models` 清单——清单证明不了 key 有效（很多上游对未授权请求也回清单），也证明不了某个 id 真能跑通。

## What Changes

- **模型事实**（新增可选字段 `model_facts`）：`{ "<模型 id>": { text?, vision?, video?, context_window?, max_output_tokens? } }`。`models` 仍是纯 id 有序数组，三字段写入方零改动。
- **只记录与展示**：事实不接内核（不作为请求上限、不裁历史、不拦附件）。规格明写「操作员声明的 `model_facts` 是 per-model 参数的唯一来源」，保留「不得从本地静态表或模型名推断」。
- **单模型检查**（新增两条路由）：一次 `POST {base_url}/v1/messages`（`max_tokens: 1`、prompt `ping`）同时判定凭据与模型名，按状态码分类（`ok` / `auth` / `model` / `rate_limited` / `upstream` / `unreachable` / `fake`）。结论恒 200（诊断不是错误），不落库、不回 key、不回上游 body。
- **编辑器行内两行平铺**：第 1 行 = 默认标记 + 模型 id + 检查图标 + 删除；第 2 行 = 三个能力开关 + 上下文 + 最大输出；检查结论作为第 3 行小字。任何改动拨号或行结构的动作都让结论失效。

## Capabilities

### Modified Capabilities

- `provider-management`: `Provider CRUD forms` 的合法字段集加入 `model_facts`；`Model probing` 保留「不得推断」并指明操作员声明是唯一来源。
- `webui`: `Provider management page` 允许行内事实控件与检查按钮（替换「无 per-model 能力标签」），并规定检查结论的行内呈现与失效。
- `fake-provider-upstream`: fake 行的检查短路（零网络、中性结论）与事实照常可存。

### New Capabilities

- `provider-management`: `Per-model facts`（形状、校验、归一、持久化与读面、缺省保留 / 显式替换、只记录不执行）。
- `provider-management`: `Model check`（两条路由、分类、脱敏、不落库、权限切分、fake 短路）。

## Impact

- 代码：`crates/sebas-provider/src/{config.rs,probe.rs}`、`crates/sebas-models/src/provider.rs`、`src/sebas_state/repo.rs`、`crates/sebas-dispatch/src/state_store.rs`、`crates/sebas-webui/src/{routes.rs,server.rs,session_backend.rs}`、`src/agent_backend.rs`、`crates/sebas-webui/frontend/src/{api/client.ts,react/pages/SettingsPage.tsx,react/pages/settings.module.css}`。
- 存储：`settings.db` 的 providers 表新增 nullable 列 `model_facts TEXT`（JSON 文本），靠既有 diff-sync 补列；旧行读出为「未声明」。
- 契约：`models` 语义不变；`model_facts` 可选且仅在非空时出现在条目上——既有三字段往返用例逐字不变。
- 协调：本 change 叠在 in-flight 的 `provider-editor-ux` 之上，MODIFIED 正文完整重述其措辞；归档顺序先 `provider-editor-ux` 再本 change。

## Non-goals

- 不接内核行为（`max_output_tokens` 不作请求上限、`context_window` 不裁历史、能力标签不拦附件）。
- 不做能力标签的自动推断 / 抓取（上游清单不给这些参数）。
- 列表页 chip 与会话模型选择器不展示事实（本轮只要编辑器）。
- 不加二次确认（用户要「点一下」；代价约 1 token）。
