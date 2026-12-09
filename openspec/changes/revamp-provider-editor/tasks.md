# Tasks

## 1. 后端：编辑保全（PUT merge 语义）

- [ ] 1.1 在 `crates/sebas-webui/src/routes.rs::provider_update` 以 store 旧条目为基底套用请求出现的键：缺省保留、`null`/空串清除该键、`api_key` 缺省或空串保留且仅 `null` 清除、`models: []` 保留为空数组；create 路径不变（验证：`cargo test -p sebas-webui` 新增用例覆盖五态——省略保留、显式空清除、空 key 保留、null key 清除、create 只写提交字段）
- [ ] 1.2 复核仓内 PUT 调用方仍兼容（`tests/testsuite_acceptance_test.rs`、`tests/testsuite-webui/tests/conversation.spec.ts` 均带全字段）（验证：这两处 provider 用例跑通）

## 2. 后端：草稿探测路由

- [ ] 2.1 新增 `POST /api/providers/probe-draft`：body 带单 `base_url` + `api_key` / `api_key_env` / `protocol`，按 `base_url_anthropic` 复用 `sebas_provider::probe::{resolve_fetch_url, fetch_models, fetch_client}`（解析出 `{base_url}/v1/models`），不落库、不经 `state_mutate`，响应只含 `{models}`，失败回净化原因；注册进 `router_mutations`（POST-only + loopback origin）并在权限表按只读 probe 豁免（验证：`cargo test -p sebas-webui` 覆盖不落库、405、403、错误净化四态）
- [ ] 2.2 草稿探测的两个边界：`protocol = "fake"` 回 `sebas_provider::inprocess::scenario_model_ids()` 且零网络；body 无 key 时上游请求不带 auth header（验证：对应单测通过）

## 3. 后端：fake 门标志下发

- [ ] 3.1 `GET /api/provider-presets` 响应追加 `fake_entry_enabled`：`cfg!(debug_assertions) || env SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1`（验证：单测覆盖 debug 为真、release 无 env 为假、release 有 env 为真三态）

## 4. 前端：表单骨架与字段集联动

- [ ] 4.1 重构 `ModelsPanel` 编辑器为单表单 + preset 联动：选 preset 只渲染 名称 / API Key / 默认模型（Base URL 与模型目录不渲染）；不选 preset 渲染 名称 / API Key / **一个** Base URL（存为 `base_url_anthropic`，标注是 Anthropic Messages 端点）/ 模型动态表单 / 默认模型，高级区只留 `api_key_env`；不暴露 `protocol`、`model_map` 与两个 OpenAI 槽（验证：`SettingsPage.test.tsx` 新增用例断言两种模式下的可见字段集，以及保存载荷只带实际编辑字段）
- [ ] 4.2 默认模型控件：选项 = 草稿模型条目（preset 行用代码表条目）+ 自定义输入，留空表示首条（验证：vitest 覆盖下拉选项、自定义值、留空三态）
- [ ] 4.3 preset 行保存只发实际编辑的字段，隐藏字段不靠前端回填（保全由 1.1 的 merge 承担）（验证：vitest 断言 preset 行保存载荷不含 URL 与 models）

## 5. 前端：凭据区

- [ ] 5.1 API Key 密码框（可切显、编辑态不回显、空提交不带 `api_key`、「清除已保存的 key」发 `api_key: null`）（验证：vitest 覆盖不回显、空提交保留、显式清除三态）
- [ ] 5.2 高级区 `api_key_env` 输入：折叠时不提交，展开后随载荷提交（验证：vitest 覆盖折叠与展开两种提交载荷）

## 6. 前端：模型动态表单

- [ ] 6.1 模型区动态表单：条目行（id + `vision` / `audio` / `video` 开关 + 删除）与添加输入（回车添加、逗号/换行批量、重复 id 与空值就地报错），可增删任意条（验证：vitest 覆盖增删、标签勾选、批量添加、重复报错）
- [ ] 6.2 抓取结果渲染为条目行：按 id 去重、id 幸存的条目保留手动标签（验证：vitest 覆盖去重与标签保留）

## 7. 前端：内核可用性

- [ ] 7.1 抽出纯函数判定内核可用性（Anthropic 端点含 preset 回退 + 凭据 + `protocol ≠ openai`；`fake` 视为可用）（验证：vitest 覆盖缺端点、缺凭据、openai、fake 四态）
- [ ] 7.2 表单顶部与列表每行渲染徽标并写明缺失项，且不阻塞保存（验证：vitest 断言徽标文案与「仍可保存」）

## 8. 前端：探测与抓取

- [ ] 8.1 `api/client.ts` 加 `probeDraft`；模型区标题旁「从 URL 抓取模型」按钮：编辑态走 `POST /api/providers/{name}/probe`、新建态走草稿探测，目标 `{base_url}/v1/models`；无可用 Base URL 时不渲染；失败不动草稿并呈现净化原因（不把失败呈现成空列表）（验证：vitest 覆盖新建态抓取、无 URL 隐藏、失败保留草稿）
- [ ] 8.2 preset 行抓取只报上游模型数量，不改任何列表（验证：vitest 断言 preset 行抓取后无条目变化、只出现数量提示）

## 9. 前端：fake 开关与文档

- [ ] 9.1 读 `fake_entry_enabled` 渲染「测试用：进程内 fake provider」开关：开启时隐藏 URL / 凭据 / 模型区，保存只写 `protocol = "fake"`（无 URL、无 key），抓取按钮回场景清单；为假时完全不渲染（验证：vitest 覆盖门开/门关两种渲染与保存载荷）
- [ ] 9.2 更新 `AGENTS.md` 中「Settings → Models 表单没有 protocol 输入框（UI 建不出 fake 行）」这条边界，改为门控描述（验证：文档与 3.1 / 9.1 的实际行为一致）

## 10. 前端：校验与警告

- [ ] 10.1 只拦名称必填与重名；其余（URL 为空、URL 非 http(s)、缺凭据、默认模型不在列表、重复 id）一律警告且可保存（验证：vitest 覆盖「只警告仍保存」与「名称缺失/重名被拒」）
- [ ] 10.2 长错误文本完整可读（沿用 `Probe errors stay legible`）（验证：vitest 断言错误块不被单行裁切）

## 11. 集成：浏览器旅程

- [ ] 11.1 改写 `tests/testsuite-webui/tests/models.spec.ts`：动态表单替代逗号 textarea、preset 行无模型输入、单 URL 输入（存量 `base_url_openai_chat` 种子行仍可经 store 探测抓取）、按钮与标签文案、新建态抓取（验证：该 spec 全绿）
- [ ] 11.2 改写 `tests/testsuite-webui/tests/settings.spec.ts` 中 provider 相关断言（验证：该 spec 全绿）

## 12. 集成：回归

- [ ] 12.1 `cargo test --workspace` 与前端 `pnpm test` 全绿（验证：两条命令退出码 0）
- [ ] 12.2 `invoke testsuite-e2e` 与 `invoke testsuite-acceptance` 中 provider 相关用例保持绿（验证：相关用例通过，无新增失败）
