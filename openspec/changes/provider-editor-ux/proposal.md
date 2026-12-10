# Proposal

## Why

Settings → Models 的 provider 编辑器仍是"填四个框"的形态，实测最耗时的是三处：

1. **填模型**：模型是一个只认 ASCII 逗号的 3 行文本域（换行或中文逗号会被当成一个假 id）；"默认模型"靠"第一条"隐式表达，换默认要改字符串顺序；抓取整单覆盖，手写的模型直接没了。
2. **凭据状态**：编辑框里 Key 永远空着，看不出配没配；留空 = 保留，**没有任何清空入口**；只填空格会绕过保留判断、把库里的 key 静默清掉；改了 Base URL 还会把旧 key 带到新主机。
3. **抓取**：编辑态「从 URL 抓取」打的是库里已存的端点与 key，表单里刚改的 URL / Key 被忽略——改完地址点抓取，会把旧主机的模型存到新主机上，也没法在保存前验证新 key。

同时现行规格把实现写死了（`models` 必须是 free text、抓取按钮必须在模型标题旁），更顺手的形态落不了地。

## What Changes

- **模型 = 动态行**：一行一个 id，可增删；粘贴按换行 / 逗号 / 中文逗号自动拆行；实时去重；「设为默认」把该行移到首位。提交值仍是字符串数组（三字段契约不变）。
- **抓取打表单里看到的东西**：编辑态 URL 与库内不同或填了新 key → 走草稿探测；URL 未变且未填 key → 走库内行探测。URL 失焦后**仅在模型列表为空**时自动抓一次（失败只给提示，不动草稿）。
- **凭据显式化**：编辑态显示「已配置 / 未配置」；新增显式清空（`api_key: null`），省略 / 空串 / 纯空白一律保留（堵掉静默清空）；换主机且未填新 key 时拦保存。
- **`fake://`**：隐藏 API Key 输入，模型可留空并提示回落 `fake-provider`。
- **校验前置**：可见标签 + 字段级校验；服务端拒绝仍在页面内可读。
- **列表页**：默认模型可选（现在只能钉首条）、删除确认、按行 busy、模型 chip 折叠。

## Capabilities

### Modified Capabilities

- `provider-management`: `models` 由 free text 改为有序 id 列表（编辑器可按行呈现、可接受粘贴）；修掉 `name` 既必填又非法的措辞矛盾；`Secret masking` 增加显式清空语义；`Model probing` 规定编辑态抓取打表单当前端点，并允许空列表时自动抓。
- `webui`: `Provider management page` 放开模型区形态（行列表、标签、字段级校验、删除确认、显式清空控件、换主机护栏）；`Fetch models …` 不再钉死按钮位置，改为"在模型区内"，并规定打表单端点。
- `fake-provider-upstream`: `fake://` 行表单不提供 API Key 输入。

## Impact

- 代码：`crates/sebas-webui/src/routes.rs`（key 保留 / 显式清空）、`crates/sebas-webui/frontend/src/{react/pages/SettingsPage.tsx, react/pages/settings.module.css, api/client.ts}`。
- 测试：`crates/sebas-webui/frontend/src/react/pages/SettingsPage.test.tsx`、`tests/testsuite-webui/tests/{models,settings,qa-round3}.spec.ts`、`crates/sebas-webui` 的 key 语义单测。
- 契约变更：`api_key: null` 由"保留"改为"显式清空"。已确认无其他写入方——shell CLI 的 provider 动词只读，前端今天只发字符串。
- 协调：主规格的 provider-management / webui 两份在 `main@1ff41dc4` 之后无人改动，本 delta 直接叠在其上。

## Non-goals

- 不做改名（name 是身份键，后端无路由）。
- 不做 preset / protocol / 多 URL 槽 / env key / 能力标签（现行契约已废）。
- 不做拖拽排序（「设为默认」一键置顶即可）。
- 不做 i18n 改造。
