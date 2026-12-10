# Design

## Context

现行编辑器（`crates/sebas-webui/frontend/src/react/pages/SettingsPage.tsx` 的 `ModelsPanel`）是 4 控件弹窗：`name` / `baseUrl` / `apiKey` / `models`（逗号文本域）。三字段契约（`base_url` / `api_key` / `models`）不动，本 change 只改**形态**与**凭据语义**，并把规格里写死实现的句子放松成行为约束。

目标形态（单列、不滚动）：

```
新建 provider
 名称 *      [ anthropic                 ]   ← URL 失焦后若为空，用主机名建议
 Base URL *  [ https://api.anthropic.com ]   ← 失焦即校验；模型列表为空时自动抓
 API Key     [ ••••••••••                ]  [已配置]  清空
 模型 (3)                    [从 URL 抓取] [+ 添加模型]
   ★ claude-sonnet-4-5                        [✕]   ← 首条 = 默认，一键置顶
     claude-opus-4-1                          [✕]
   粘贴多行 / 逗号分隔的 id 自动拆成多行
                                      [取消]  [创建 ⌘↵]
```

## Decisions

### D1 模型是行，不是文本域

`ProviderForm.models` 由 `string` 改 `string[]`；每行一个 id，行内可删；「添加模型」追加空行；粘贴（换行 / `,` / `，`）当场拆成多行并去重（保留首次出现顺序），行失焦时再归一一次（含分隔符的行拆开、空行丢弃）；重复 id 在行内标出、提交时只留一条。提交 payload 形状不变（`models: string[]`），所以后端与契约零改动。首条仍是该 provider 的默认模型（契约不变），「设为默认」= 把该行移到首位，一次点击，不做拖拽。

### D2 抓取打表单里看到的东西

编辑态今天恒打库内行（`POST /api/providers/{name}/probe`），忽略表单里的 URL / Key。改为：

- URL 与库内不同，**或**操作员填了 key → 走草稿探测 `POST /api/providers/probe-draft {base_url, api_key?}`（顺带能在保存前验证新 key）；
- URL 未变且未填 key → 走库内行探测（带已存 key，匿名行也照常）。

能开编辑器的角色（`canManageProviders`）在 rbac 下正是 `settings.manage` 集合，草稿探测的权限门不会因此产生新的 403。草稿探测永不解析环境变量、永不落库。

### D3 自动抓取只填空列表

URL 失焦即触发（失焦本身就是一次提交动作，不再加 debounce），**仅当模型列表为空**时自动抓一次，同一端点不重复抓；失败给一行灰色提示（不升级成错误态，用户没主动点）。显式按钮仍整单替换（保持现行契约），列表非空时按钮旁提示"抓取会覆盖当前列表"。自动抓取永不覆盖操作员已编辑的列表——这是"减少无效交互"与"不毁掉用户输入"的分界线；抓取返回前若端点已变，结果丢弃并提示。

### D4 `api_key: null` = 显式清空

今天 `routes.rs` 的保留判断是 `api_key` 缺省 / `""` / `null` → 保留，**纯空格 → 不保留**（随后被 trim 成 `None`，静默清空）。改为：

- 缺省 / `""` / 纯空白 → 保留（先 trim 再判空）；
- `null` → 显式清空。

`null` 此前无人使用（前端只发字符串；shell CLI 的 provider 动词只读），语义变更安全。UI 侧给一个显式「清空」控件（带确认），绝不让"留空"承担清空语义。

### D5 换主机护栏在 UI，不在服务端

URL 主机与库内不同、Key 留空、库里仍有 key → 拦保存，要求填新 key 或显式清空。放 UI 而不是服务端拒绝：服务端无法区分"用户就是想沿用"与"用户没注意到"，硬拒绝会把一次合法操作变成 400；UI 拦下并说明即可。API 仍允许（无其他写入方）。

### D6 `fake://` 不提供 Key 输入

Base URL 为 `fake://` 时整行隐藏 API Key（服务端禁止 key 材料），模型区提示"留空 = 内置 `fake-provider`"，抓取回 9 个场景模型。

### D7 校验前置，但服务端错误仍在页面内

可见标签 + 必填标记；失焦 / 输入时字段级校验：名称非空、URL 形态（`http(s)://` / `fake://`）、real endpoint 至少一个模型、fake 不带 key。服务端拒绝（409 重名、400 契约违规、503 状态库不可达）仍走底部 Alert——`Probe errors stay legible` 的换行契约保持不变——并在输入时清除。

### D8 列表页的三处效率修正

- 「设为默认」带模型选择器：行内 1 个模型 → 直接设；多个 → 小选择器选模型（`PUT /api/provider-defaults` 本就接受 `model`，UI 今天只能钉 `models[0]`）。
- 删除加确认（一次误点即删，还会连带清掉默认选择）。
- `busy` 按行（今天所有行一起转圈）；模型 chip 超过 5 个折叠为「+N」；点行名也能进编辑。

### D9 明确不做

改名（name 是身份键，无路由）、preset / protocol / 多 URL 槽 / env key / 能力标签、拖拽排序、i18n。

## Risks

- `api_key: null` 语义变更：若未来有第三方客户端按"null = 保留"写入会静默清空密钥——当前无此类客户端，且规格已写明。
- 自动抓取是唯一的"魔法"行为：限定空列表触发，失败不升级为错误；若不接受可一行关掉（D3 的条件）。
- 编辑态改 URL 后抓取变成"打新端点"：新端点没 key 时会 401，提示由后端净化后呈现，不泄露材料。
