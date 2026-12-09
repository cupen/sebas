# embed-pi-agent-runtime 验证报告（tasks 7.4）

- 分支：`feat/embed-pi-agent-runtime`，HEAD `5c5d786`
- 校验：`openspec validate embed-pi-agent-runtime --strict` → `Change 'embed-pi-agent-runtime' is valid`
- 本文只对账 `specs/pi-embedded-runtime/spec.md` 的 7 条 requirement / 15 个
  scenario 与仓库内测试；R1（驱动与装配）、R2（桥/可用性/配置）、R3（本段：
  6.1–6.5、7.3–7.5）的用例并列，不按接力段割裂。

## 1. 逐场景对账

| # | Requirement / Scenario | 测试（R1/R2/R3） | 结论 |
|---|---|---|---|
| 1.1 | pi sessions run in-process / pi session completes without a pi binary | `sebas-pi-embedded/tests/embedded_driver_test.rs::spawn_creates_in_process_session_with_pi_id_and_thread_name`；`tests/pi_driver_integration_test.rs::create_session_reports_pi_identity_and_model_surface`；`testsuite_e2e_test::builtin_pi_agent::native_slot_runs_pi_via_sebas_bridge`；`testsuite_acceptance_test::builtin_pi_slot_completes_a_turn_journey` | ✅ |
| 1.2 | operator-defined pi agent also runs in-process | `src/agent_store.rs::pi_kind_registers_the_embedded_driver`；`builtin_pi_config_synthesizes_default_when_unconfigured` | ✅ |
| 1.3 | cancel settles the turn | `embedded_driver_test::cancel_settles_the_turn_and_session_stays_reusable`；`pi_driver_integration_test::cancel_settles_the_turn_and_session_stays_reusable`；`testsuite_e2e_test::native_turn_cancel_mid_tool_settles_and_the_session_stays_usable` | ✅ |
| 2.1 | Per-session isolation and panic containment / panic in one session does not take down core | `sebas-pi-embedded/src/driver.rs::panic_in_session_is_contained` | ✅ |
| 2.2 | dropping a session releases its runtime | `embedded_driver_test::dropping_a_session_releases_its_thread`；`concurrent_sessions_are_isolated_and_cancel_is_per_session` | ✅ |
| 3.1 | Credentials in memory / configured provider reaches the upstream without login | `tests/pi_bridge_e2e_test.rs::bridge_feeds_the_upstream_with_the_in_memory_key_only`；`pi_driver_integration_test::prompt_turn_streams_events_and_settles_once` | ✅ |
| 3.2 | keys stay out of disk, env, and argv | `embedded_driver_test::injected_key_stays_out_of_disk_env_and_argv`；`pi_bridge_e2e_test::bridge_feeds_the_upstream_with_the_in_memory_key_only`；`spawn_refuses_placeholder_models_json_key_without_memory_credential` | ✅ |
| 3.3 | credential rotation applies to new sessions only | `src/spawn_env.rs::resolve_pi_credentials_returns_memory_keys_and_writes_base_url_only`（每次 spawn 重解析）；无「同一进程内两代会话轮换前后各一回合」的显式旅程 | ⚠️ 未覆盖（见 §3） |
| 4.1 | Availability reflects provider configuration / configured provider makes the slot available | `tests/pi_agent_kinds_e2e_test.rs::agent_kinds_reports_pi_reachable_from_the_settings_registry`；`testsuite_e2e_test::builtin_pi_agent::native_slot_runs_pi_via_sebas_bridge`；`detached_topology_native_reachability_transmitted` | ✅ |
| 4.2 | no provider reports an honest cause | `pi_agent_kinds_e2e_test::agent_kinds_reports_pi_unavailable_without_probing_its_binary`；`src/agent_backend.rs::native_body_follows_provider_presence`；`testsuite_e2e_test::builtin_pi_agent::native_slot_is_unavailable_without_a_provider` | ✅ |
| 4.3 | availability recovers after configuration | `testsuite_e2e_test::builtin_pi_agent::native_slot_runs_pi_via_sebas_bridge`（先启动、后经 BFF 登记 provider → 行翻转 true）；`detached_topology_native_reachability_transmitted` ① | ✅ |
| 5.1 | Session persistence and resume / resume continues the persisted conversation | `embedded_driver_test::resume_locates_the_previous_pi_session_or_falls_back_fresh`；`pi_driver_integration_test::resume_locates_the_pi_session_or_falls_back_fresh` | ✅ |
| 5.2 | missing or corrupt session falls back honestly | 同上（同一用例覆盖「找不到」与「加载失败回落 fresh」两条分支） | ✅ |
| 6.1 | pi agent configuration ignores launch keys / legacy path and args are ignored with a warning | `pi_agent_kinds_e2e_test::core_startup_warns_ignored_pi_launch_keys`；`embedded_driver_test::package_dir_ignores_pi_coding_agent_dir` | ✅ |
| 7.1 | No permission gating on pi sessions / tool call runs without an approval card | `embedded_driver_test::tool_turn_runs_without_permission_request`；`pi_driver_integration_test::tool_turn_runs_without_permission_requests`；`testsuite_e2e_test::native_tool_and_final_blocks_reach_the_transcript` | ✅ |
| 7.2 | mode change is reported unsupported | `embedded_driver_test::set_mode_is_reported_unsupported_without_ending_the_session`；`pi_driver_integration_test::watchdog_set_mode_probe_is_tolerated` | ✅ |

## 2. 执行记录

| 命令 | 结果 |
|---|---|
| `cargo test --test pi_driver_integration_test` | 7 passed / 0 failed |
| `cargo test --test pi_bridge_e2e_test` | 2 passed / 0 failed |
| `cargo test --test pi_agent_kinds_e2e_test` | 3 passed / 0 failed |
| `cargo test --test testsuite_e2e_test -- --ignored` | 96 passed / 0 failed（5 个非 ignored 用例被过滤） |
| `cargo test --test testsuite_acceptance_test -- --ignored` | 11 passed / 0 failed（5 个非 ignored 用例被过滤） |
| `openspec validate embed-pi-agent-runtime --strict` | valid |
| `cargo clippy --test testsuite_e2e_test --test testsuite_acceptance_test --test pi_driver_integration_test --test pi_bridge_e2e_test -- -D warnings -A clippy::useless_conversion` | 0 error |

日志：`/tmp/sebas-r3-logs/`（`e2e-full.log`、`acceptance-full.log`、
`r3-unit.log`、`release-build.log` 等）。

R2 遗留的两条 ignored 旅程已恢复：`builtin_pi_agent::native_slot_runs_pi_via_sebas_bridge`、
`builtin_pi_agent::detached_topology_native_reachability_transmitted`。fake-pi 桩
（`FAKE_PI` / `FAKE_PI_SCENARIOS` / `FAKE_PI_ACCEPTANCE`）已删除；pi 旅程统一走
`sebas fake-provider` + BFF provider 注册 + `defaults.json` 默认 provider 导入。

## 3. 未覆盖与行为差异（诚实标注）

1. **thinking 块呈现**：fake 上游的 `AnthropicMessage` 不支持 thinking 内容块，
   `scenario/thinking` 面的 thinking/markdown 分型断言不再可达；现由
   `native_tool_and_final_blocks_reach_the_transcript` 覆盖工具环与终文本块序。
2. **多帧滴流 / long 流式**：fake 上游保持单帧 delta（`chunk_size: None`），
   「30 窗口增量到达 + 中途截断」不可复现；现由
   `native_turn_streams_deltas_to_the_webui`（正文帧先于 done 的次序与对账）与
   `native_turn_cancel_mid_tool_settles_and_the_session_stays_usable`（长工具
   调用窗口内取消）承载。
3. **零输出 notice**：归因更正（主 agent 裁决）——该 notice 由 `sebas-dispatch` 引擎在 `Finished` 时按
   transcript 判定派生（`append_zero_output_notice_if_empty`），**与驱动无关**；旧 `PiDriver` 的
   codec/driver 从未透传 `session_summary`（grep 零命中）。旧路径能触发是因为 fake-pi 桩按剧本
   返回空回合；embedded pi 对空上游应答会自动重试并终态报错（`native_empty_upstream_answer_is_retried_and_settles`），
   「错误终态」按设计不发零输出 notice。引擎判定路径未动、`zero_output_notice_test` 仍绿。
   **结论：上游行为差异（pi 重试 vs 桩空回），非 sebas 契约破坏，不需补事件透传。**
4. **进程崩溃 → dormant**：embedded 无子进程生命周期，panic 被隔离成会话内终态
   错误，原 `scenario/crash` 的 dormant 失败终态路径退役；生命周期旅程改钉
   working → done 与计数一致性。
5. **凭据轮换的显式端到端**：解析函数与「每次 spawn 重解析」有单测，但缺
   「会话 A（旧钥）→ 改 provider → 会话 B（新钥）」的双会话旅程。
6. **6.2 的 header 形态偏差**：pi 对本项目的凭据形态实际发送
   `Authorization: Bearer <key>`（标准 API key 形态才是 `x-api-key`）。断言接受
   两者且逐字符等于注入真值；任务原文的「journal 收到 x-api-key」未字面成立。

## 4. 跟进项

- `bd` issue **sebas-17wh**：上游 `pi_agent_rust` 发布含 fsqlite 0.5.x 与
  rustc 1.100 HRTB 修复的 crates.io 版本后，删除 `vendor/pi_agent_rust`、切回
  版本依赖。
- `testsuite_e2e_test` 里 `task_center` 的两处 `clippy::useless_conversion`
  为既有代码告警（本次未改动的 `tasks.watch` 子串），CI 若开 `-D warnings`
  需单独清理。
- 若要求 pi 路径继续提供零输出 notice / thinking 呈现，需要 fake-provider 或
  embedded 事件翻译补齐（前者加 SSE 分块/thinking，后者透传 session summary）。
