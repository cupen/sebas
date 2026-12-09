# Tasks

## 1. 后端：编辑保全（PUT merge 语义）

- [x] 1.1 在 `crates/sebas-webui/src/routes.rs::provider_update` 以 store 旧条目为基底套用请求出现的键：缺省保留、`null`/空串清除该键、`api_key` 缺省或空串保留且仅 `null` 清除、`models: []` 保留为空数组；create 路径不变（验证：`cargo test -p sebas-webui` 新增用例覆盖五态——省略保留、显式空清除、空 key 保留、null key 清除、create 只写提交字段）
- [x] 1.2 复核仓内 PUT 调用方仍兼容（`tests/testsuite_acceptance_test.rs`、`tests/testsuite-webui/tests/conversation.spec.ts` 均带全字段）（验证：这两处 provider 用例跑通）
  - 两处均带全字段、无「省略即清空」依赖；`invoke testsuite-acceptance --case provider_governance_journey` 1 passed、`invoke testsuite-webui --case conversation` 6 passed。仓内另有两处 PUT 调用方同样兼容（`crates/sebas-webui/tests/gateway_bff_test.rs`、`crates/sebas-webui/tests/api_endpoints_test.rs`）。

## 2. 后端：草稿探测路由

- [x] 2.1 新增 `POST /api/providers/probe-draft`：body 带单 `base_url` + `api_key` / `protocol`（`api_key_env` 静默忽略，见 13.1），按 `base_url_anthropic` 复用 `sebas_provider::probe::{resolve_fetch_url, fetch_models, fetch_client}`（解析出 `{base_url}/v1/models`），不落库、不经 `state_mutate`，响应只含 `{models}`，失败回净化原因；注册进 `router_mutations`（POST-only + loopback origin）并在权限表按只读 probe 豁免（验证：`cargo test -p sebas-webui` 覆盖不落库、405、403、错误净化四态）
- [x] 2.2 草稿探测的两个边界：`protocol = "fake"` 回 `sebas_provider::inprocess::scenario_model_ids()` 且零网络；body 无 key 时上游请求不带 auth header（验证：对应单测通过）

## 3. 后端：fake 门标志下发

- [x] 3.1 `GET /api/provider-presets` 响应追加 `fake_entry_enabled`：`cfg!(debug_assertions) || env SEBAS_WEBUI_ALLOW_FAKE_PROVIDER=1`（验证：单测覆盖 debug 为真、release 无 env 为假、release 有 env 为真三态）

## 4. 前端：表单骨架与字段集联动

- [x] 4.1 重构 `ModelsPanel` 编辑器为单表单 + preset 联动：选 preset 只渲染 名称 / API Key / 默认模型（Base URL 与模型目录不渲染）；不选 preset 渲染 名称 / API Key / **一个** Base URL（存为 `base_url_anthropic`，标注是 Anthropic Messages 端点）/ 模型动态表单 / 默认模型，高级区只留 `api_key_env`；不暴露 `protocol`、`model_map` 与两个 OpenAI 槽（验证：`SettingsPage.test.tsx` 新增用例断言两种模式下的可见字段集，以及保存载荷只带实际编辑字段）
- [x] 4.2 默认模型控件：选项 = 草稿模型条目（preset 行用代码表条目）+ 自定义输入，留空表示首条（验证：vitest 覆盖下拉选项、自定义值、留空三态）
- [x] 4.3 preset 行保存只发实际编辑的字段，隐藏字段不靠前端回填（保全由 1.1 的 merge 承担）（验证：vitest 断言 preset 行保存载荷不含 URL 与 models）

## 5. 前端：凭据区

- [x] 5.1 API Key 密码框（可切显、编辑态不回显、空提交不带 `api_key`、「清除已保存的 key」发 `api_key: null`）（验证：vitest 覆盖不回显、空提交保留、显式清除三态）
- [x] 5.2 高级区 `api_key_env` 输入（仅自定义行渲染）：折叠时不提交，展开后随载荷提交（验证：vitest 覆盖折叠与展开两种提交载荷）

## 6. 前端：模型动态表单

- [x] 6.1 模型区动态表单：条目行（id + `vision` / `audio` / `video` 开关 + 删除）与添加输入（回车添加、逗号/换行批量、重复 id 与空值就地报错），可增删任意条（验证：vitest 覆盖增删、标签勾选、批量添加、重复报错）
- [x] 6.2 抓取结果渲染为条目行：按 id 去重、id 幸存的条目保留手动标签（验证：vitest 覆盖去重与标签保留）

## 7. 前端：内核可用性

- [x] 7.1 抽出纯函数判定内核可用性（Anthropic 端点含 preset 回退 + 凭据 + `protocol ≠ openai`；`fake` 视为可用）（验证：vitest 覆盖缺端点、缺凭据、openai、fake 四态）
- [x] 7.2 表单顶部与每个 store 行渲染徽标并写明缺失项，且不阻塞保存（验证：vitest 断言徽标文案与「仍可保存」）

## 8. 前端：探测与抓取

- [x] 8.1 `api/client.ts` 加 `probeDraft`；模型区标题旁「从 URL 抓取模型」按钮：编辑态走 `POST /api/providers/{name}/probe`、新建态走草稿探测（载荷只有 `base_url` / `api_key` / `protocol`），目标 `{base_url}/v1/models`；无可用 Base URL 时不渲染；失败不动草稿并呈现净化原因（不把失败呈现成空列表）（验证：vitest 覆盖新建态抓取、无 URL 隐藏、失败保留草稿）
- [x] 8.2 preset 行抓取只报上游模型数量，不改任何列表（验证：vitest 断言 preset 行抓取后无条目变化、只出现数量提示）

## 9. 前端：fake 开关与文档

- [x] 9.1 读 `fake_entry_enabled` 渲染「测试用：进程内 fake provider」开关：开启时隐藏 URL / 凭据 / 模型区，保存只写 `protocol = "fake"`（无 URL、无 key；编辑态一并清空存量行的端点槽与 `preset` 链接，见 13.2），抓取按钮回场景清单；为假时完全不渲染（验证：vitest 覆盖门开/门关两种渲染与保存载荷）
- [x] 9.2 更新 `AGENTS.md` 中「Settings → Models 表单没有 protocol 输入框（UI 建不出 fake 行）」这条边界，改为门控描述（验证：文档与 3.1 / 9.1 的实际行为一致）

## 10. 前端：校验与警告

- [x] 10.1 只拦名称必填与重名；其余（URL 为空、URL 非 http(s)、缺凭据、默认模型不在列表、重复 id）一律警告且可保存（验证：vitest 覆盖「只警告仍保存」与「名称缺失/重名被拒」）
- [x] 10.2 长错误文本完整可读（沿用 `Probe errors stay legible`）（验证：vitest 断言错误块不被单行裁切）

## 11. 集成：浏览器旅程

- [x] 11.1 改写 `tests/testsuite-webui/tests/models.spec.ts`：动态表单替代逗号 textarea、preset 行无模型输入、单 URL 输入（存量 `base_url_openai_chat` 种子行仍可经 store 探测抓取）、按钮与标签文案、新建态抓取（验证：该 spec 全绿）
- [x] 11.2 改写 `tests/testsuite-webui/tests/settings.spec.ts` 中 provider 相关断言（验证：该 spec 全绿）
  - 连带修掉 `tests/testsuite-webui/tests/qa-round3.spec.ts` 里同一处旧文案「抓取模型列表」→「从 URL 抓取模型」。

## 12. 集成：回归

- [x] 12.1 `cargo test --workspace` 与前端 `pnpm test` 全绿（验证：两条命令退出码 0）
  - 另跑 `cargo clippy --workspace --all-targets -- -D warnings`（干净）与浏览器三套（`models` 9 / `settings` 8 / `qa-round3` 10 全绿）。
  - 更正：集成前复核时 `models` 实为 8 passed / 1 failed——fake 提示行与抓取结果行都含「场景模型清单」，`getByText(/场景模型清单/)` 触发 strict mode violation；断言收紧为 `/场景模型清单（\d+ 个）/` 后 9 全绿（`test(webui): 收紧场景清单断言`）。
- [x] 12.2 `invoke testsuite-e2e` 与 `invoke testsuite-acceptance` 中 provider 相关用例保持绿（验证：相关用例通过，无新增失败）
  - e2e 76 passed、acceptance 8 passed。首次全量 e2e 有一条偶发失败（`fake_model_prefix_answers_without_dialing_the_endpoint`：死端口上的普通模型拿到 `dormant` 而非 `failed`）；单用例重跑通过、全量重跑 76/76 绿，且本次改动不涉及会话状态与内核解析——判为并行下的端口 TOCTOU 偶发，非回归。

## 13. Review 跟进（3c 独立 review 结论）

- [x] 13.1 修安全缺陷：草稿探测不得按请求体 `api_key_env` 读本进程环境变量、再把值发到请求体 `base_url`——`draft_probe_key` 只认请求体明文 `api_key`；前端 `fetchFromUrl` 不再发 `api_key_env`（验证：`cargo test -p sebas-webui` 断言带 `api_key_env` 的草稿探测请求不带 auth header；vitest 断言新建态抓取载荷无 `api_key_env`）
  - 回归锚点用 `PATH`（进程里必然已设）：`draft_probe_key({"api_key_env":"PATH"})` 必须 `None`，残留任何 env 解析都会红；路由级用本地 mock 上游断言请求头无 `authorization`。
- [x] 13.2 编辑态切到 fake 时一并清空存量行的 `base_url_openai_chat` / `base_url_openai_responses` / `preset`（验证：vitest 断言编辑态 fake 载荷；存行只剩 `protocol`）
- [x] 13.3 preset 派生草稿的凭据面：`GET /api/provider-presets` 每条 preset 追加 `api_key_env_set`，前端 `draftCredential` 据此判定（验证：cargo test 覆盖已设/未设两态；vitest 覆盖徽标不误报缺凭据）
- [x] 13.4 spec 措辞收口（主 agent 落笔）：`api_key_env` 高级区仅自定义行；fake 行保留抓取入口；徽标仅 store 行；编辑态抓取打存量行；新建态 preset 抓取仅在代码表有 Anthropic 槽时提供；草稿探测不解析客户端点名的环境变量（验证：`openspec validate --change revamp-provider-editor` 通过）
