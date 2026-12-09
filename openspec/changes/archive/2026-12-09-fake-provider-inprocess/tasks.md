# Tasks — 进程内 fake provider

## 棒 0：规格

- [x] 0.1 写本 change 工件：`proposal.md`（含 Non-goals）、`design.md`（D1–D10）、`tasks.md`、`.openspec.yaml`
- [x] 0.2 写 delta：`fake-provider-upstream`（ADDED 进程内激活）、`provider-management`（MODIFIED Model probing：fake 行零网络探测）、`agent-workbench`（MODIFIED 内置槽位前置条件）、`testsuite-process-e2e` / `testsuite-acceptance`（MODIFIED 场景载体双轨）；MODIFIED 逐块携带既有 scenario（脚本从主规格抽取，断言 scenario 名一个不少）；验证 `openspec validate fake-provider-inprocess` 有效

## 棒 1：产品

- [x] 1.1 `sebas-llm`：`anthropic::request_body` 提为 `pub`（请求体形状唯一事实源）、`protocol::status_error` 提为 `pub`（fake 注入失败走同一分类与文案）
- [x] 1.2 `sebas-provider`：`test_provider` 接受 `fake/<scenario>` 前缀 + `is_scenario_model` / `scenario_model_ids` / `anthropic_error_body`；`fake_provider::builtin_message` 抽出共用；新增 `inprocess`（`FakeLlmClient` / `FakeModelFallback` / `is_fake_protocol` / `is_fake_model`），`test/long` 保持逐帧节流
- [x] 1.3 根 crate 解析：`ResolvedProvider.fake`、`protocol = "fake"` 免端点免凭据解析（无模型面落非场景兜底 `fake-provider`）、`llm_client()` 按 fake 分支并给 HTTP 行包 model 级激活
- [x] 1.4 探测面：`state_store::is_fake_provider_item` + `providers_fetch_models` / 卡片 `fetch_models_for_item` / `handle_probe` 对 fake 行零网络返回场景清单

## 棒 2：测试

- [x] 2.1 单测：`sebas-provider` 13 条进程内 fake 用例（九个场景、`fake/*` 同表、内置规则、错误分类、model 级只拦 `fake/*`、协议判定、清单）；根 crate 6 条（免端点免凭据解析、模型面、忽略端点、注册表可达、大小写、进程内应答、HTTP 行上 `fake/*` 零拨号 + 普通模型如实 Network 失败）；`sebas-dispatch` 2 条（fake 条目识别、卡片取数零网络）
- [x] 2.2 e2e 改造（不需要 journal / 剧本 / 拨号断言的旅程）：`native_turn_streams_deltas_to_the_webui`、`native_tool_and_final_blocks_reach_the_transcript`、`native_empty_upstream_answer_surfaces_the_zero_output_notice`、`native_session_lifecycle_advances_working_done_on_the_operator_surface`、`native_turn_start_reannounces_turn_engaged_for_subsequent_turns`、`error_scenario_projects_an_error_entry`；验收 `builtin_sebas_slot_completes_a_turn_journey`
- [x] 2.3 e2e 新增：`fake_provider_row_needs_no_process_and_completes_a_turn`（可达性翻转 + 探测 + 整回合 + 用量入账 + 无假上游进程）、`fake_model_prefix_answers_without_dialing_the_endpoint`（死端口仍成功 / 普通模型如实失败）
- [x] 2.4 harness：`tasks.py` 人工沙箱与 server 的 `--fake`（`TESTSUITE_FAKE=1`）：不起 `sebas fake-provider`，登记 `protocol = "fake"` 行

## 棒 3：文档与验收

- [x] 3.1 `AGENTS.md`：沙箱菜谱补进程内 fake 激活面（provider 级 / model 级）、场景模型载体的两条路径、`--fake`；`tests/testsuite-webui/README.md` 补 `--fake`
- [x] 3.2 `tests/acceptance/COVERAGE.md`：`fake-provider-upstream` 与「内置 sebas 会话执行」证据改指进程内载体；变更账本补一行
- [x] 3.3 全量门禁：实测（逐项读原始日志）`cargo clippy --workspace --all-targets -- -D warnings` exit 0（含顺带修掉鉴权分支 `tests/auth_startup_gates_test.rs` 遗留的 10 条 clippy：1 条 collapsible_if + 8 条 needless_borrow，只改写法不改行为，该目标 8 条仍绿）、`cargo test --workspace` 1661 passed / 0 failed / 89 ignored、`invoke testsuite-e2e` 76 passed、`invoke testsuite-acceptance` 8 passed、前端 52 文件 / 463 用例、`invoke testsuite-webui --case native` 8 passed
- [x] 3.4 人工沙箱实测（端口 9879，`--fake`）：`sebas` 可达、provider 行 `protocol=fake` 无端点无 key、探测回 9 个场景模型、`test/text` 回合 done 且转录为确定性回显、`pids.json` 只有 `core`、退出后端口释放且现场清理
- [x] 3.5 delta 同步进主规格：实测 5 个能力全部合并（4 条 MODIFIED 整块替换 + 1 条 ADDED 追加；主规格无 delta 头 / `<!-- -->` / `**Reason**`），`openspec validate --specs` 42 passed / 0 failed；**归档时须用 `--skip-specs`**（ADDED 已在主规格里）
