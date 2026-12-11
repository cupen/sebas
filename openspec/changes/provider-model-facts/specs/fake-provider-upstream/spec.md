## MODIFIED Requirements

### Requirement: fake provider 行是普通 provider 行

fake provider SHALL 只是 `base_url` 为 `fake://` 的普通 provider 行：provider 表单不设独立开关，也不设构建或环境门——Base URL 填 `fake://` 即建出 fake 行。该行 SHALL 不带 `api_key`（带 key 材料的 fake 行被拒绝），`models` MAY 省略（缺省回落非场景 id `fake-provider`）。provider 表单在 Base URL 为 `fake://` 时 SHALL 不提供 API Key 输入，并在模型区如实说明可留空。任何客户端 SHALL 都能写入 fake 行，内核照常解析。fake 行 MAY 照常携带 `model_facts`（与任何 provider 行同一套校验与持久化），且其单模型检查 SHALL 短路：零网络、中性结论（`category: "fake"`），不声称 key 或模型名被验证过。

#### Scenario: 表单建 fake 行只需 Base URL

- **WHEN** 操作员在 provider 表单把 Base URL 填成 `fake://` 并保存
- **THEN** 该行被存下并如实出现在列表里，不存在被构建或环境变量隐藏的入口

#### Scenario: fake 行表单不提供 API Key 输入

- **WHEN** 操作员在 provider 表单把 Base URL 填成 `fake://`
- **THEN** 表单不渲染 API Key 输入，模型区说明可留空（缺省回落 `fake-provider`）

#### Scenario: fake 行拒绝 key 材料

- **WHEN** 提交 `base_url = "fake://"` 且带 `api_key`
- **THEN** 请求被拒绝并点名 `api_key`，不写行

#### Scenario: fake 行探测零网络

- **WHEN** 对 `fake://` 行或草稿发起模型探测
- **THEN** 直接回场景模型清单，不发起任何网络请求

#### Scenario: fake 行检查零网络

- **WHEN** 对 `fake://` 行或草稿发起单模型检查
- **THEN** 结论为 `category: "fake"`（恒 200），不发起任何网络请求，也不声称 key 或模型名被验证

#### Scenario: fake 行照常存事实

- **WHEN** 提交 `base_url = "fake://"` 且带合法的 `model_facts`
- **THEN** 事实按与普通行相同的规则校验并落库
