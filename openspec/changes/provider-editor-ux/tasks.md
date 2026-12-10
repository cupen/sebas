# Tasks

## 1. 服务端：凭据显式清空

- [x] 1.1 `crates/sebas-webui/src/routes.rs` 的 `provider_update` 保留判断改为：缺省 / 空串 / 纯空白 → 保留（先 trim 再判空，堵掉静默清空）；`api_key: null` → 显式清空（验证：`cargo test -p sebas-webui` 覆盖五态——省略保留、空串保留、纯空白保留、null 清空、非空覆盖）
- [x] 1.2 create 路径不受影响（`null` / 空串 / 空白仍=匿名）（验证：既有 create 用例全绿）

## 2. 前端：编辑器形态

- [x] 2.1 `ProviderForm.models` 由 `string` 改 `string[]`；模型区改为动态行（一行一个 id、添加、删除），粘贴按换行 / `,` / `，` 拆行，实时去重、忽略空行；「设为默认」把该行移到首位（验证：vitest 覆盖拆行、去重、置顶、提交数组顺序）
- [x] 2.2 可见标签 + 必填标记 + 字段级校验（名称非空、URL 形态、real endpoint 至少一个模型）；服务端错误仍在底部 Alert、输入时清除（验证：vitest 覆盖三态；`qa-round3` 错误可读性旅程仍绿）
- [x] 2.3 凭据显式化：编辑态显示「已配置 / 未配置」；显式「清空」控件（带确认）发 `api_key: null`；换主机且 Key 留空时拦保存并说明（验证：vitest 覆盖清空载荷与拦保存两态）
- [x] 2.4 `fake://` 隐藏 API Key 输入，模型区提示可留空（验证：vitest 覆盖 fake 行表单无 Key 输入）
- [x] 2.5 抓取打表单当前端点：URL 变了或填了 key → 草稿探测；否则库内行探测；URL 失焦后仅空列表自动抓，失败只给提示（验证：vitest 覆盖两条路径与自动抓取不覆盖已编辑列表）
- [x] 2.6 键盘：模型行内 Enter 追加一行、⌘/Ctrl+Enter 保存、Esc 关闭（验证：vitest 覆盖 Enter 追加与 Ctrl+Enter 保存）

## 3. 前端：列表页效率

- [x] 3.1 「设为默认」带模型选择器（1 个模型直接设，多个则选）（验证：vitest 断言 `PUT /api/provider-defaults` 带所选 model）
- [x] 3.2 删除加确认；`busy` 按行；模型 chip 超过 5 个折叠为「+N」；点行名可进编辑（验证：vitest 覆盖确认与折叠）

## 4. 测试与门禁

- [x] 4.1 `SettingsPage.test.tsx` 锚点重写（payload 形状不变、模型改行）（验证：`pnpm --dir crates/sebas-webui/frontend test` 全绿）
- [x] 4.2 `tests/testsuite-webui/tests/{models,settings,qa-round3}.spec.ts` 更新 + 新增旅程（粘贴拆行、默认模型选择、显式清空、换主机护栏、fake 隐藏 Key、失焦自动抓）（验证：三条 spec 全绿）
- [x] 4.3 `cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`invoke testsuite-e2e`、`invoke testsuite-acceptance`（验证：退出码 0）
- [x] 4.4 `openspec validate provider-editor-ux --type change` 与 `openspec validate --specs`（验证：0 failed）
