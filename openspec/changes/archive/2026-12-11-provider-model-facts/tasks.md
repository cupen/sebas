# Tasks

## 1. 契约与存储

- [x] 1.1 `crates/sebas-provider/src/config.rs`：`KNOWN_FIELDS` 加 `model_facts`；新增 `ModelFacts` 与解析 / 校验 / 归一（键必须在 `models` 里、未知事实键点名拒绝、布尔必须是布尔、数字必须是正整数、无声明条目丢弃）；`to_item()` 仅在非空时发出（验证：`cargo test -p sebas-provider`）
- [x] 1.2 `crates/sebas-models/src/provider.rs` + `src/sebas_state/repo.rs`：`ProviderRow.model_facts: Option<String>`（JSON 文本）+ DDL 列 + 两处钉列清单测试（验证：`cargo test -p sebas-models`、`cargo test --test persistence_runtime_integration_test`，含旧库补列用例）

## 2. 检查

- [x] 2.1 `crates/sebas-provider/src/probe.rs`：`messages_url` + `check_model`（最小 `POST /v1/messages`、`max_tokens: 1`、5 s 上界、不读 body、状态码分类、`fake()` 短路）（验证：`cargo test -p sebas-provider`）
- [x] 2.2 `crates/sebas-dispatch/src/state_store.rs`：`provider_check_target` + `providers_check_model`（`check_model: ` 前缀、未知 provider、fake 短路、缺 base_url）（验证：`cargo test -p sebas-dispatch`）
- [x] 2.3 `crates/sebas-webui/src/{routes.rs,server.rs,session_backend.rs}` + `src/agent_backend.rs`：`POST /api/providers/{name}/check`（角色豁免）与 `POST /api/providers/check-draft`（`settings.manage`）、结论恒 200、错误映射、读面投影 `model_facts`、`merge_stored_model_facts`（缺省保留 + 剪枝 / 显式替换）（验证：`cargo test -p sebas-webui --test gateway_bff_test --test api_endpoints_test`）

## 3. 前端

- [x] 3.1 `api/client.ts`：`ModelFacts` / `ModelCheckResult` / `ProviderAdmin.model_facts` / `ProviderPayload.model_facts` / `checkProviderModel` / `checkDraftModel`
- [x] 3.2 `SettingsPage.tsx`：表单状态改 `rows: {id, facts}[]`；行内能力开关 + 两个数字框 + 检查小图标；检查路由选择与结论失效；`save()` 永远显式发 `model_facts`；抓取保留已声明事实（验证：`pnpm --dir crates/sebas-webui/frontend test`）
- [x] 3.3 `settings.module.css`：`.modelRow` 列向 + `.modelRowMain` / `.modelFacts` / `.modelCheckResult`

## 4. 测试与门禁

- [x] 4.1 单测：`config.rs`（接受 / 归一 / 点名拒绝 / 往返）、`probe.rs`（200/401/404/429/500 + 请求形状 + 脱敏）、`state_store`（事实随写入存活、检查目标）、`sebas-models` / `repo`（列清单 + 往返 + 旧库补列）、`gateway_bff_test`（事实往返与合并、检查各分类与不落库）、`api_endpoints_test`（`/check` 豁免、`/check-draft` 门禁）
- [x] 4.2 前端：`SettingsPage.test.tsx` 覆盖 payload 事实、开关 / 数字、拆行保事实、编辑回填、检查两条路径、结论渲染与失效、空白行禁用（验证：496 passed）
- [x] 4.3 `tests/testsuite-webui/tests/models.spec.ts` 新增旅程：声明事实 → 保存 → API 真值断言 `model_facts`；死端点检查给「不可达」且不污染控制台；fake 行检查给中性结论
- [x] 4.4 `cargo clippy --workspace --all-targets -- -D warnings`（No issues found）、`cargo test --workspace`（1749 passed / 0 failed）、`invoke testsuite-e2e`（83 passed）、`invoke testsuite-acceptance`（8 passed）
- [x] 4.5 `invoke testsuite-webui --case models`（先手动 `pnpm run --dir crates/sebas-webui/frontend build`——harness 只按 `.ts/.css/.html` 判断是否重建）（验证：10 passed，含新旅程）
- [x] 4.6 `openspec validate provider-model-facts --type change --no-interactive` 与 `openspec validate --specs`（验证：change valid、specs 43 passed / 0 failed）

## 5. 文档

- [x] 5.1 `README.md`、`config/config.toml.example`、`AGENTS.md`（provider 三字段措辞）、`tests/acceptance/COVERAGE.md`（账本两行新 requirement + 重数来源 + 「能力标签」行改口）

## 6. 验证

- [x] 6.1 沙箱实跑（一次性 `SEBAS_HOME` + 端口 9877 + 自带挑刺上游）：事实落库并出现在读面（无 key 材料）；检查给出 `ok` / `auth`（错 key）/ `model`（错模型名）/ `unreachable`（死端点）/ `fake`（`fake://` 零网络）；未知 provider 404、空 model 400；缺省 `model_facts` 保留、显式 `{}` 清空；越界 id 与非正整数各 400 点名
