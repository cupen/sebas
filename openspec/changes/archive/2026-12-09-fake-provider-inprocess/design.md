# Design — 进程内 fake provider

## D1 激活面双轨：provider 级 + model 级

- **provider 级**：provider 行 `protocol = "fake"`。解析层跳过端点与凭据要求，
  `llm_client()` 返回进程内客户端。
- **model 级**：任意 provider 上模型名 `fake` / `fake/<scenario>` 的回合走进程内
  fake（真实客户端外包一层 `FakeModelFallback`）。

理由：用户要求「在 provider / model 里指定一个 fake 来激活」。只做 model 级仍需
一个可解析的 provider 行（可达性闸看注册表），只做 provider 级则无法在已有真实
provider 上零配置试一次。`test/*` **不**在 model 级拦截——它是既有场景词表，真实
provider 上选 `test/*` 应照常出网并如实失败，拦截会掩盖配置错误。

备选：把 fake 做成第四种 `WireProtocol`。否决——协议面属于 `sebas-llm`，而 fake
复用它的解析器，不需要新协议。

## D2 应答形状单一事实源

进程内 fake 不自写第二套形状：场景模型走 `test_provider::anthropic_message`，
其余模型 id 走 `fake_provider::builtin_message`（从 HTTP 假上游的 `respond` 里抽出
共用）。`fake/<scenario>` 与 `test/<scenario>` 是同一张场景表的两个前缀
（`test_provider::scenario_from_model` 扩展）。

## D3 只换传输，解析走真链路

`FakeLlmClient::stream_turn` 用 `sebas_llm::anthropic::request_body`（提为 `pub` 的
请求体事实源）构造请求体 → 场景/内置规则产出 `AnthropicMessage` → `sse_frames()`
→ 内存字节流 → `sebas_llm::anthropic::consume_sse`。事件词表、usage 归并、工具环
全部是真实实现；进程内 fake 没有 HTTP 客户端、没有凭据、不占端口。

## D4 错误注入同分类

`test/error` 复用 `test_provider::anthropic_error_body()` 与
`sebas_llm::protocol::status_error`（从 `pub(crate)` 提为 `pub`），因此 5xx →
`UpstreamServer`、可重试位、`HTTP 500 …` 文案与 HTTP 假上游逐字一致。

## D5 `test/long` 保持逐帧节流

进程内 fake 对 `test/long` 仍按 `LONG_FRAME_INTERVAL` 逐帧 `sleep`，保住「流中取消
/ 增量呈现」的窗口（该场景的存在理由）。

## D6 解析层：`fake` 标记 + 非场景兜底模型

`ResolvedProvider` 加 `fake: bool`；fake 行 `base_url` / `api_key` 恒为空串（**不得**
被当作可出网地址）。fake 行未声明模型面时默认模型是 `fake-provider`——故意不是场景
id，于是走内置工具环规则，既有 e2e「故意不登记模型面」的形状不变。

## D7 探测面零网络

`state_store::is_fake_provider_item` + `providers_fetch_models` / 卡片
`fetch_models_for_item`：fake 行直接返回九个场景模型清单，不发任何请求；普通行
仍按槽位优先级解析 URL 并抓取。

## D8 改造范围：只换不需要 journal / 剧本 / 拨号断言的旅程

转换：`native_turn_streams_deltas_to_the_webui`、`native_tool_and_final_blocks_reach_the_transcript`、
`native_empty_upstream_answer_surfaces_the_zero_output_notice`、
`native_session_lifecycle_advances_working_done_on_the_operator_surface`、
`native_turn_start_reannounces_turn_engaged_for_subsequent_turns`、
`error_scenario_projects_an_error_entry`、验收
`builtin_sebas_slot_completes_a_turn_journey`。

保留在 HTTP 假上游：需要 journal 的（`agent_loop_journey_sebas_over_fake_upstream`、
`provider_governance_journey`、`fake_provider_spawn_helper_smoke`）、需要 `--scenario`
剧本的（`mode_mid_session_switch`、`permission_loop_allow_session_absorbs_the_signature`、
`native_turn_cancel_mid_tool_settles_and_the_session_stays_usable`、两条 error 剧本用例）。

新增：`fake_provider_row_needs_no_process_and_completes_a_turn`（可达性翻转 + 探测 +
整回合 + 用量入账 + 无假上游进程）、`fake_model_prefix_answers_without_dialing_the_endpoint`
（端点指向死端口仍成功；同 provider 的普通模型如实失败）。

## D9 人工沙箱 `--fake`

`tasks.py::_run_webui_sandbox(fake=…)`：不起 `sebas fake-provider`，启动后经 BFF 登记
`protocol = "fake"` 行（模型面与 native 装配一致），`invoke testsuite-webui-sandbox
--fake` 即得一个内置内核可达、零额外进程的验收沙箱。

## D10 已知边界

- Settings → Models 表单没有 protocol 输入框：UI 上建不出 fake 行，激活走
  `POST /api/providers` 或沙箱 `--fake`（model 级激活可经模型面写入 `fake/...` 后在
  composer 选到）。
- fake 行不产 auto-title（`resolve_title_target` 需要 HTTP 端点）。
- config.toml 的 `[provider.*]` 只是表单种子、不喂内核，故不能在那里声明 fake。
