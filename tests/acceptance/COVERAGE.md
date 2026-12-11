# 验收矩阵（testsuite-acceptance）

> 账本规则：每个能力一行，requirement 簇逐条标注命中证据（验收旅程 J*、进程级 e2e E*、
> 既有测试引用）或豁免（注明 cause）。未命中且未豁免 = 缺口（⚠️）。
> **核心功能集**（=100% 硬指标；lean-workbench-phase1 起按单进程产品重定为四簇）：
> ① 会话管理 = session-lifecycle + session-persistence + acp-session-mapping；
> ② 模型管理 = acp-model-selection + provider-management；
> ③ agent workbench 相关 = agent-workbench + permission-flow；
> ④ 项目管理 = project-session-actions + state-store(projects) + webui(projects 面)。
> 界定见主 spec「核心功能集界定」；核心集增删必须留变更说明。
> 二期退场面（router-* / watchdog / core-session-channel / execution-node / 飞书）
> 随 specs 移入 `openspec/drafts/specs/` 一并移出本账本；登录与角色面
> （`webui-user-management` / `auth-cli`）已由 restore-webui-auth 抬回主规格并重新登记。
>
> 旅程用例：`invoke testsuite-acceptance`（`tests/testsuite_acceptance_test.rs`）
> 冒烟用例：`invoke testsuite-e2e`（`tests/testsuite_e2e_test.rs`）
> 浏览器级旅程：`invoke testsuite-webui`（`tests/testsuite-webui/`，Playwright + chromium，
> 旅程账本见 `tests/testsuite-webui/README.md` 与 `openspec/changes/add-webui-playwright-tests`）

> **定向（lean-workbench-phase1，2026-12-02；own-sebas-agent 5c 复核）：工作台行为
> 验收 = fake-provider 场景模型 + ACP 桩。**
> 单进程工作台不再有 debug router / watchdog / 独立 webui：涉及 agent 回合与场景形状的
> 验收以 `sebas fake-provider` 为独立上游（`test/<scenario>` 场景模型，零凭据、零外呼）
> 驱动；provider 直连拨号路径以注册的自定义 provider（哑 key）指向 fake 上游，断言经
> `sebas fake-provider` 的 NDJSON 请求 journal（`{method, path, headers, body}`）离线完成。
> ACP 通路（`agent: "claude"` 等配置键名）由 `fake-acp-agent` 桩承载（`--default-reply`
> 提供稳定回复文本，`--journal` 记录帧）；内置 `sebas` 槽位走进程内内核。**分母与 100%
> 口径随工作树 specs 重算**（own-sebas-agent 再 REMOVED 4 条 provider-mode/env
> requirement，见下）。

## 矩阵图例

- ✅ = 命中（含证据）　⚠️ = 缺口（未命中且未豁免）　🚫 = 豁免（cause）　➖ = 出账（requirement 自 spec REMOVED，不计分母不计豁免）

## 核心功能集统计（达标复核 2026-12-02；单 base_url provider 契约重数 2026-12-10，四簇 =100% 口径）

复核基数 = 工作树 specs 全量重数（`grep -c '^### Requirement:'` 对应 capability 目录），
减去 `lean-workbench-phase1` delta 的 REMOVED requirement；豁免不计分母。命中口径不变：
任一测试层（验收旅程 J、进程级 e2e E、集成/单元/前端单测、浏览器旅程）完整命中该
requirement 即计入。router-model-aliases、core-session-channel、watchdog 与所有
router/node/login/feishu 能力已随二期移入 `openspec/drafts/specs/`，不计分母。

| 核心簇 | requirement 数（计分分母） | 命中 | 命中率 | 豁免 | 套件内旅程 |
|---|---|---|---|---|---|
| ① 会话管理 | 23 | 23 | 100% | 0 | `session_lifecycle_journey`、`zero_output_turn_notice_journey` |
| ② 模型管理 | 11 | 11 | 100% | 0 | `provider_governance_journey`、`builtin_sebas_slot_completes_a_turn_journey` |
| ③ agent workbench 相关 | 103 | 103 | 100% | 0 | `workbench_aggregate_journey`、`projects_session_journey`、`creation_dialog_journey` |
| ④ 项目管理 | 21 | 21 | 100% | 0 | `projects_session_journey`；browser `projects.spec.ts` |
| **核心合计** | **158** | **158** | **100%** | **0** | 每簇 ≥1 条 ✓（own-sebas-agent 5c：全套件 8 旅程复跑绿；restore-webui-auth：② +2 条角色门禁 requirement 回归计分；单 base_url provider 契约：② −2 条退役 requirement）|

本期重数来源（own-sebas-agent 5c 复核：四簇 163 → 158 计分；口径 = 工作树 specs − REMOVED，豁免不计分母）：

- **① 会话管理 18 → 23**：session-lifecycle 当前 19 条，减本 change REMOVED
  「Remote session lifespan is bound to its node」1 条 = 18；+ session-persistence 3
  + acp-session-mapping 2。
- **② 模型管理 22 → 11**：router-model-aliases（5 条）随 router 退场出账；
  own-sebas-agent 再 REMOVED 5 条 provider-mode/env/角色 requirement（「Off 模式解析」
  「直连模式 env 翻译」「模型旗标优先级」「Provider 错误中止」——`spawn_env` 退役、
  provider env 注入不再进 agent 子进程；「Provider and alias mutations are role-gated」
  ——单进程无登录主体与角色，执法档位移入二期草稿 `webui-user-management`，
  restore-webui-auth 已把它 ADDED 回主规格，见下一条）；
  provider-management 余 8 条计分；acp-model-selection 3 + 8 = 11。
- **② 模型管理 11 → 13（restore-webui-auth）**：「Provider and alias mutations are
  role-gated」按 `2026-12-02-fix-webui-qa-round10` 原文 ADDED 回主规格（按现存写面
  收窄：create / edit / delete provider + 拨测豁免），并新增「Provider role gating
  depends on the auth mode」（写面门禁随 auth 三态：未配置无门、rbac 按角色、token
  视为 root）；provider-management 8 → 10，acp-model-selection 3 + 10 = 13。
- **② 模型管理 13 → 11（单 base_url provider 契约）**：provider-management 删
  「Preset 数据跟随代码表」「Model entries carry capability tags」两条（preset 表与
  能力标签整体退役，模型 id 是不透明字符串），余 8 条计分；acp-model-selection
  3 + 8 = 11。
- **② 模型管理 11 → 13（provider-model-facts，delta 待归档）**：provider-management
  新增「Per-model facts」（操作员声明的 `model_facts`，只记录与展示、不接内核）与
  「Model check」（一次最小 `/v1/messages` 同时判定凭据与模型名）两条；归档后计入
  分母，命中证据见②两行新行。
- **③ agent workbench 相关 55 → 103**：agent-workbench 当前 90 条，减本 change
  REMOVED「Execution node availability is stated, not discovered」1 条 = 89；
  permission-flow 15 − REMOVED「Remote approval requests survive control-plane
  absence」1 条 = 14。计数随主 spec 后续归档变化，按 `grep` 可重跑。
- **④ 项目管理 21 → 21**：project-session-actions 13 + state-store（9 − REMOVED
  「State methods on the core channel」1 条 = 8）；webui 只计 projects 面，
  唯一一条「项目注册降级如实提示」随 detached 形态 REMOVED，故 projects 面计 0
  （项目增删/排序按界定归 project-session-actions，不重复计分）。
- **⑤ 通道与监督（33）出账**：core-session-channel / watchdog 能力移入二期草稿，
  不计入核心集；对应验收旅程（含 watchdog 监督恢复 E 用例）同步删除。

本期无新增 requirement 级缺口，「未命中且未豁免」残留 0 条。非核心簇维持「可见不设
门槛」；冒烟入口（`invoke smoke-real`）为 operator 手跑演练、无持久化自动化用例。

全量 41 个能力目录（`ls openspec/specs`，含 restore-webui-auth 抬回的
`webui-user-management` / `auth-cli`）＋ 20 个二期草稿（`openspec/drafts/specs`）。
核心豁免 0 条（provider 写面角色执法已随登录面回归计分，见②）；
非核心豁免面（opencode CLI 等）不变。

## 能力矩阵

### ① 会话管理（核心）

| 能力 | requirement 簇 | 状态 | 证据 |
|---|---|---|---|
| session-lifecycle | 身份按会话/线程 | ✅ | `crates/sebas-channels/src/key.rs` 单测（`ChannelKey` = channel × reference 的转义编码）；J: `session_lifecycle_journey`（web key 创建/消费/删除全链）；`acp_session_mapping_test`（路由 key ↔ ACP id）|
| | 首条消息懒 spawn | ✅ | J: `session_lifecycle_journey`（首条消息 spawn 并回复）；`state_test::dormant_first_text_claims_resume_then_queues`（映射激活排空队列）|
| | 双 spawn 竞争保护 | ✅ | `spawn_race_test`（`second_text_during_spawn_is_queued_not_spawned`、`rapid_double_new_emits_single_spawn`、`pending_queue_capped_at_16`）；`state_test::overflow_rejects`（溢出丢最新）|
| | 会话并行 spawn 活性（session-parallel-liveness-and-unread-polish 新增）| ✅ | sebas（core 层）`dispatch::tests::web_spawn_instruction_is_not_blocked_by_a_stalled_handshake`（出站泵不再同步 await 握手：WebSpawn/SpawnResume 投递独立任务，第一会话僵住时第二 spawn 指令照发不阻塞）；spawn 失败 wire 透传 `server::workspace_root_tests::spawn_failed_session_row_and_detail_carry_the_reason`（失败行/详情带 status_slug=failed + spawn_failure_reason 原文）；E `two_sessions_spawn_and_turn_concurrently`（testsuite_e2e_test，--ignored，ACP 桩 `fake-acp-agent --delay-init-ms 2500` 双会话握手重叠）|
| | Dormant 懒恢复 | ✅ | `restart_recovery_test`；J: lifecycle（unix 段）|
| | 终态错误拆除 | ✅ | `error_test`、`terminal_error_test`；`turn_card_test::terminal_error_clears/abandons_queued_turns`（终态清队列）|
| | 正常回合完成保活 | ✅ | J: `session_lifecycle_journey`（回合完成后会话存活、可继续下一回合）；`tests/pump_unit_test.rs`（回合泵结算）|
| | 流式背压排队 | ✅ | `state_test`（fifo/priority 队列）、`turn_card_test::btw_command_queues_with_priority_ahead_of_existing_fifo`（/btw 插队）；E `turn_queue_timing_and_dropped_accounting`（忙中提交不切开在跑回合 + 排队回合自动开轮 + 丢弃记账）|
| | 并发会话容量上限 | ✅ | sebas-dispatch `state_test`（`SessionMap::with_capacity` 溢出拒绝）、`spawn_race_test::capacity_rejection_propagates_instead_of_a_phantom_key` |
| | 重启恢复与损坏容忍 | ✅ | `restart_recovery_test`、`state_persistence_test`；J: lifecycle |
| | Pending submissions 可观察可管理（turn-queue 新增）| ✅ | sebas-dispatch `state::tests::pending_ids_unique_order_stable_and_void_after_delivery`、`remove_pending_covers_rejections_and_success`、`move_pending_covers_rejections_and_success`（快照可见 + 移除/重排/已开始 typed rejection）；`session_endpoints_test::session_payloads_carry_pending_submissions_in_delivery_order`、`pending_remove_and_move_endpoints`；前端 `pending-stack.test.ts`（顺序/priority/乐观移除/AlreadyStarted 静默和解/拖拽越组拒绝）|
| | Spawn independence is observable in the workbench（execution-node 归档新增）| ✅ | sebas（core 层）`dispatch::tests::web_spawn_instruction_is_not_blocked_by_a_stalled_handshake`（跨会话 spawn 不互堵）；spawn 窗口暂存不排队：`spawn_race_test`；spawn 失败点名成因：`workspace_root_tests::spawn_failed_session_row_and_detail_carry_the_reason` + browser `errors.spec.ts`（spawn failure inline）；E `two_sessions_spawn_and_turn_concurrently` |
| | Persisted spawning states settle on restore（close-acceptance-blind-spots Δ）| ✅ | E `restarted_spawning_session_redispatches_and_activates`、`restarted_spawning_session_failed_redispatch_lands_synthetic_error`；sebas-dispatch `state.rs::spawning_settle_tests`（僵尸 spawning 重启落定不阻塞其余恢复）|
| | Turn completing without visible output appends a notice（close-acceptance-blind-spots Δ）| ✅ | J: `zero_output_turn_notice_journey`；E `empty_scenario_projects_zero_output_notice`、`test_model_empty_turn_appends_the_zero_output_notice`（native 载体：notice 落在收尾标记之前，且正常回合不追加）；browser `test-model-scenarios.spec.ts`（native 载体 notice 条目呈现）；sebas-dispatch `tests/zero_output_notice_test.rs`；前端 `transcript-view.test.ts`（terminal slugs expire the receipt fact）+ `dashboard.test.ts`（receipt phase 到期）|
| session-persistence | 默认选择语义 | ✅ | `state_persistence_test` |
| | 运行态不入该库 | ✅ | `state_persistence_test` |
| acp-session-mapping | 路由 id ↔ ACP id 映射 | ✅ | `acp_session_mapping_test` |
| | 缺映射诚实回退 | ✅ | `acp_session_mapping_test` |

### ② models 管理（核心）

| 能力 | requirement 簇 | 状态 | 证据 |
|---|---|---|---|
| acp-model-selection | 会话模型清单暴露 | ✅ | sebas-acp `acp_resume_test::spawn_outcome_carries_model_info_from_config_options`（ConfigOptions 进快照）；模型面 = agent 自报的 `configOptions`（own-sebas-agent 5.2 起通用 ACP 方言，桩 `fake-acp-agent --model-options <ids>` 反射，无 claude 别名表 / 无 `--model` argv / 无 slot 映射）；E `test_model_switch_takes_effect_on_the_next_turn`（stub 自报 `bad-model,ok-model`，快照跟随 configOptions 初值）；前端 `workbench-composer.test.ts`（dropdown 喂清单/无 option 无 dropdown/只读 current 芯片/会话清单与创建目录独立 D8）；browser `models.spec.ts`（`fakeacp` 档 `/api/sessions/{key}/model` happy-path；claude 档不通报模型面 → 诚实缺省由 `session-mgmt.spec.ts` 承载）|
| | set_config_option 换模型 | ✅ | add-acp-model-selection 测试（sebas-acp）；通用 ACP 方言（own-sebas-agent 5.2）：`session/set_config_option` 送达 wire（E `test_model_switch_takes_effect_on_the_next_turn` 的 journal）+ 快照跟随、下一回合不回跳；内置内核侧切换生效：`src/agent_backend.rs::native_model_override_lands_model_change_entry`（模型 override 落 `model_change` 条目）、`dual_set_session_model_routes_legacy_native_key_and_rejects_unknown`（按 key 分发 + 未知模型拒绝） |
| | 模型切换被拒终态化、不遗留挂起回合（fix-webui-qa-round7 修订：双驱动拒绝回执带 sebas-acp::MODEL_UNCHANGED_MARKER，core pump 归即时事件臂——拒绝即 DONE 收尾，不等 600s watchdog；cancelled_turns 改按回合锚（最后一条 prompt position）关联消费，杜绝虚假「操作者中断」）| ✅ | 引擎注入式单测 `model_rejection_and_cancel_anchor_test` 5 例（拒绝即收尾/SEED 不被推进/陈旧标记不注入后续回合/真实中断仍标注/无标记配对语义不变）+ `pump_unit_test` 2 例；进程级 E `fakeacp_model_rejection_settles_the_session_and_leaves_no_false_interrupt`（stub `--model-options bad-model,ok-model --reject-model bad-model`：ok-model→bad-model 时拒绝条目点名模型、≪600s 终态、无 turn stalled 日志、后续回合正常、全程无操作者中断条目）；browser `models.spec.ts`（`fakeacp` 档同锚）|
| | 会话级 token 用量可见（add-webui-round7-gaps 新增：SessionInfo/summary/相位帧带 usage（serde default + None 不上 wire，协议演进规则 1）；引擎 usage_reported 门控 + usage_total 会话累计（不随 Finished 清零，feishu footer 回合缓冲语义不动）；webui 转录区会话头用量芯片，未上报显「未上报 token」不以 0 冒充；session.updated 帧就地补丁）| ✅ | 引擎 `session_usage_projection_test`（未上报投影 None/全 None 帧不算上报/跨回合累计 250·35 且 Finished 不清）；webui routes/events/models 投影形状钉 + 前端 `session-usage.test.ts`/`dashboard.test.ts`（芯片渲染 + 帧补丁）；browser `session-usage.spec.ts`（own-sebas-agent 5d-1：ACP 两侧——缺省 `claude` 桩与 `fakeacp` 桩——均**无 token 上报**，两载体都如实呈现「token 未上报」、绝不伪造 0）；真实用量只在内核回合落 `local_usage_records`（见「local-usage-capture」行）|
| | 模型选择存活于会话生命周期 | ✅ | 同上 |
| provider-management | Provider selection does not shape the ACP child spawn | ✅ | `src/session_boot.rs::acp_spawn_and_activate`（ACP 子进程 `extra_env = Vec::new()`、配置 argv 原样下发；resume 同形）；`crates/sebas-acp/tests/acp_resume_test.rs` 建/恢复会话全程空 `extra_env`；会话权限 mode（与 provider 选择无关）由 `session_endpoints_test::create_session_with_mode_threads_spawn_and_mid_session_mode_switch_works` 承载；J: `provider_governance_journey`（provider 注册后仅内置内核在进程内解析，fake 上游 journal 可见，无子进程 env 面）|
| | Provider CRUD 表单（API 面：三字段 + 可选 `model_facts`）| ✅ | `sebas-provider/src/config.rs` 契约单测 11 条（最小真实行 / 模型去重保序 / 空 key 匿名 / 未知字段点名拒绝 / base_url 须 http 或 fake / 真实行至少一个模型 / models 形态 / fake 行拒 key / 往返 / seeds 拒退休键 / 草稿行同规则但免 models）；sebas-webui `gateway_bff_test::provider_mutation_semantics_preserved_over_core_store`、`provider_create_is_immediately_visible_without_restart`；state_store `provider_item_validation_is_the_shared_contract`、`legacy_model_entry_objects_are_rejected`；browser `settings.spec.ts` S5a/S5b（三字段创建/编辑/删除 + 类型化 400）；前端 `SettingsPage.test.tsx` ModelsPanel 10 条（含新建态草稿抓取 / 无 URL 隐藏 / 失败保留草稿 / 只带 base_url+key）；J: provider_governance；`model_facts` 四条契约单测（接受 / 归一 / 点名拒绝 / 往返）见「Per-model facts」行 |
| | 密钥脱敏 | ✅ | `gateway_bff_test::provider_probe_fetches_models_without_persisting`、`provider_probe_draft_fetches_models_without_persisting`（响应无 key、上游带 `x-api-key`）、`provider_probe_draft_upstream_failure_answers_sanitized_502`（错误体无 key、无上游 body）；`sebas-provider/src/config.rs::empty_or_null_api_key_is_anonymous`（空 key = 匿名；契约已无 env 引用字段）；前端 `SettingsPage.test.tsx`（编辑态留空保留已存密钥、列表只显「已配/未配」）；browser `settings.spec.ts` S5a |
| | 模型探测（`{base_url}/v1/models` 单 URL）| ✅ | state_store `fetch_target_is_the_anthropic_models_url_with_the_plaintext_key`、`provider_fetch_target_rejects_when_no_base_url`、`fake_provider_item_is_recognized_and_has_no_fetch_target`；`gateway_bff_test::provider_probe_fetches_models_without_persisting / provider_probe_unknown_provider_answers_404 / provider_probe_unreachable_core_answers_503 / provider_probe_without_base_url_answers_400`；草稿探测（未落库行）`gateway_bff_test::provider_probe_draft_fetches_models_without_persisting`（不写状态库、不产生 provider 行）、`provider_probe_draft_upstream_failure_answers_sanitized_502`、`provider_probe_draft_rejects_invalid_drafts_and_short_circuits_fake`（400 点名 / `fake://` 零网络）、`mutation_routes_guarded`（GET 405、非 loopback origin 403）；browser `models.spec.ts`（编辑态抓取替换草稿、保存才落库、取消丢弃；新建态从草稿端点抓取、未保存不落库）；前端 `SettingsPage.test.tsx`（新建态整单替换、无 URL 不渲染入口、失败保留草稿并呈现净化原因）；J: provider_governance |
| | Off 模式解析 ➖ 出账（REMOVED：provider mode 整体删除）| — | 面退役：`spawn_env` 与 provider mode（`off`/`direct`）均已删除，默认选择只经内置内核在进程内解析；由「Provider selection does not shape the ACP child spawn」承接 |
| | 直连模式 env 翻译 ➖ 出账（REMOVED：不再向 agent 子进程注入 provider env）| — | 面退役：ACP 子进程 `extra_env` 恒空；内置 `sebas` 内核在进程内解析凭据（见上行）|
| | 模型旗标优先级 ➖ 出账（REMOVED：无 `--model` argv / model cover 变量面）| — | 面退役：模型选择只经 `configOptions` 的 `session/set_config_option` |
| | Provider 错误中止 ➖ 出账（REMOVED：spawn 期 provider 解析面退役）| — | 面退役：内置内核不可用性由 `/api/summary` execution body 的 cause 呈现（J: `provider_governance_journey`）|
| | Preset 数据跟随代码表 ➖ 出账（REMOVED：preset 表整体删除）| — | 面退役：provider 条目只有 `base_url` / `api_key` / `models`（外加可选 `model_facts`）；preset 表、`GET /api/provider-presets` 与 `api_key_env` 一并删除（`gateway_bff_test::provider_presets_route_is_retired` 钉 404）|
| | 页面设置默认 provider/model（读写双路由）| ✅ | `gateway_bff_test::router_api_defaults_reads_core_store_and_degrades_honestly`（读 core store + 诚实降级）、`provider_defaults_write_routes`（PUT/DELETE：未知 provider 404、模型不在行内 400、省略 model 存 null）；state_store `default_selection_wire_shape`、`delete_provider_atomically_clears_default`、`repair_clears_default_selection_pointing_at_a_tombstone`；browser `settings.spec.ts` S4（读对账 + 设为默认/清除默认经写路由落库）；前端 `SettingsPage.test.tsx`（设为默认随行下发首条模型、清除默认）；J: provider_governance |
| | Core owns provider and model data（core-owned 新增）| ✅ | `gateway_bff_test`（3.2 create 立即可见无重启、3.3 不可达 503 不回陈数据）；`tests/spawn_env_store_authority_test.rs`（`resolves_endpoint_and_credential_from_store`、`store_tombstone_is_excluded`、`empty_registry_reports_operator_language_cause`——provider 注册表为唯一真源，无 legacy 文件权威面）；J: `provider_governance_journey`（CRUD 经 `/api/providers` 直达 store、编辑即读即改、删除清默认）|
| | Model entries carry capability tags ➖ 出账（REMOVED：无内置能力标签 / 无本地静态参数表）| — | 面退役：`models` 仍是纯 id 字符串数组，无内置能力标签、无本地静态参数表、不从模型名推断；state_store `legacy_model_entry_objects_are_rejected` 钉旧条目形态被拒。操作员声明的 `model_facts` 作为新 requirement 回归（见下两行）|
| | Per-model facts（provider-model-facts 新增，delta 待归档）| ✅ | `sebas-provider/src/config.rs`（`model_facts_are_parsed_and_survive_the_wire_round_trip` / `entries_without_facts_stay_three_field_on_the_wire` / `model_facts_reject_unknown_ids_keys_and_values` / `seeds_accept_a_model_facts_table`）；`sebas-models` `model_facts_slot_round_trips_and_stays_absent_when_unset` + `tests/persistence_runtime_integration_test.rs::legacy_providers_table_gains_the_model_facts_column_on_sync`（旧库补列）；state_store `model_facts_survive_the_write_path`；`gateway_bff_test::provider_model_facts_round_trip_and_merge`（缺省保留 / `{}` 清空）；前端 `SettingsPage.test.tsx`（开关 / 数字 / 拆行保事实 / 编辑回填 / payload 断言）；browser `models.spec.ts`（声明 → 保存 → API 真值断言 `model_facts`）|
| | Model check（provider-model-facts 新增，delta 待归档）| ✅ | `sebas-provider/src/probe.rs`（200 / 401 / 404 / 429 / 500 分类、请求形状 `POST /v1/messages` + `max_tokens: 1`、脱敏、连接失败 = `unreachable`、fake 短路）；state_store `check_target_is_the_plaintext_base_url_and_key`；`gateway_bff_test::provider_check_answers_classified_result_without_persisting` / `provider_check_draft_answers_classified_result_without_persisting`；`api_endpoints_test::provider_check_stays_open_to_every_authenticated_role` / `provider_check_draft_is_role_gated_unlike_the_stored_check`；前端 `SettingsPage.test.tsx`（库内 / 草稿两条路径、结论渲染与失效、空白行禁用）；browser `models.spec.ts`（死端点 → 不可达、fake 行中性结论、控制台零错误）|
| | Provider and alias mutations are role-gated（restore-webui-auth ADDED 回，按现存写面收窄）| ✅ | `api_endpoints_test::provider_role_gate`（8 条：create / edit / delete 需 `settings.manage`——root+admin 200、member/viewer 403、匿名 401；`POST /api/providers/{name}/probe` 对任何已认证角色开放；`POST /api/providers/probe-draft` 同挂 `settings.manage`——调用者自带端点与 key，member/viewer 403、root 200、匿名 401；auth 未配置时写面完全无门）；browser `qa-round14-rbac.spec.ts`（viewer 浏览器只读 + 服务端 403、member 控制面）|
| | Provider role gating depends on the auth mode（restore-webui-auth 新增）| ✅ | 同上 `provider_role_gate`（三态：off 无门 / rbac 按角色 / token 视为 root）；进程级 `auth_startup_gates_test`（8 条：三道启动闸 + 配置键 / CLI 旗标 / auth 已配置三条放行）|

### ③ agent workbench 相关（核心）

| 能力 | requirement 簇 | 状态 | 证据 |
|---|---|---|---|
| agent-workbench | 项目为组织单元 | ✅ | J: `projects_session_journey`；state-store projects |
| | 项目注册表 webui 持有 | ✅ | state-store 测试；J: workbench |
| | 会话归属 | ✅ | sebas-webui `session_endpoints_test` |
| | 并发项目 | ✅ | state-store 并发测试；`session_endpoints_test::concurrent_project_sessions_run_simultaneously_and_leave_a_untouched` |
| | 未读 turn 接缝 | ✅ | sebas-webui `ws_test`（事件流）；前端 `transcript-view.test.ts`（多 chunk 未读回合计一次、seam 不切开回合、mark-all-seen 写入并消隐、msg_count 随 payload 推进共享锚）；`unread-cursor.test.ts`（rail-declutter-unread D3：seam 与徽标共用游标、首访/清缓存不冒红点、单调写）；browser `unread-badge.spec.ts`（跨层旅程：fake-acp-agent 完整回复 → API `msg_count` 投影 +1 → 离焦会话徽标免刷新亮起「1」→ 聚焦清零且 localStorage `anchor_count` 推进到服务端当前值）|
| | 徽标与相位帧驱动（session-parallel-liveness-and-unread-polish 新增）| ✅ | `ws_rpc_contract_test::events_serialize_with_dotted_type_tag` + `all_seven_events_travel_as_notifications_with_params_verbatim`（session.created/updated 五键相位帧：status_slug/turn_engaged/msg_count/pending 每帧必带、旧 `status` 字段删除）；前端 `project-rail.test.ts`（session.updated 帧免 HTTP 刷新推进未读徽标 + 圆点翻转；未读行 accent-soft 强调与已读行可分辨）；`dashboard.test.ts`（帧同步补丁 focusedDetail、turn_engaged 真读无 slug 回退链）；`transcript-view.test.ts`（单字段 `{anchor_count}` 段锚：流式推进=聚焦推进=手动读到底同字段，旧 seen_ts 数据读为 fully-read 并被覆写）|
| | composer 只承诺进程能力 | ✅ | sebas-webui `agent_kinds_test`；J: workbench（agent-kinds）|
| | 会话来源可见 | ✅ | sebas-webui 内联测试 |
| | 项目视图真实工作副本上下文 | ✅ | browser `projects.spec.ts` 1.2（rail-declutter-unread D8 改写：分支探测链路 + 30s TTL 过期后 API 刷新仍断言；rail 不再显示分支名，可达性标记仍由探测驱动）|
| | 内置 sebas 会话执行 | ✅ | J: `builtin_sebas_slot_completes_a_turn_journey`（E 级；`agent: "sebas"` 的会话走进程内内核，key 形如 `feishu%00agent-<8hex>`；终文本由**进程内 fake provider**（`base_url = "fake://"`，零假上游进程）的 `test/full` 场景模型确定性给出，模型面/当前模型随快照回读）|
| | 内置内核 gated call 审批 | ✅ | `sebas-agent` kernel `crates/sebas-agent/src/agent/mod.rs` 单测 `allow_once_runs_once_then_asks_again`、`static_deny_escalates_once_with_approval`、`ask_without_approver_fails_closed`（审批往返与 fail-closed）；WebUI 卡面通道（ACP 桩 `session/request_permission`）：`crates/sebas-webui/tests/acp_permission_roundtrip_test.rs`、E `permission_loop_allow_once` / `permission_loop_deny` / `permission_loop_allow_session_absorbs_the_signature`；**浏览器 native 载体**（own-sebas-agent 5d-3 恢复）：`tool-call-fold.spec.ts`（真实内核 Ask 卡：工具名 + JSON 参数、允许一次 → 三件齐、拒绝可辨）、`test-model-scenarios.spec.ts`（多卡独立 `request_id`、逐张决策互不串扰、回合末泊车清空） |
| | 目录浏览器加项目 | ✅ | sebas-webui `api_endpoints_test`（browse-dirs）|
| | 无 prompt 新会话（interaction-polish 修订：创建收拢进项目行「+」对话框）| ✅ | J: `workbench_aggregate_journey`（占位会话）、`creation_dialog_journey`（对话框确认 wire 面：agent+mode 落表、确认即激活、首条消息 spawn、未知 agent 4xx）；前端 `project-rail.test.ts`（+ 打开对话框/确认创建/失败留盒/取消不创建）、`new-session-dialog.test.ts`（agent 必选禁用/预选/目录两级/诚实降级）；browser `first-paint.spec.ts`、`session-roundtrip.spec.ts`（对话框旅程）|
| | 会话归档 | ✅ | sebas-webui `api_endpoints_test`（archive 路由）|
| | 历史组即归档 | ✅ | 同上 |
| | 归档过期 | ✅ | src `archive.rs` 内联测试 |
| | 执行体可用性如实呈现 | ✅ | 前端 `workbench-composer.test.ts`（模型下拉/切换）；browser `first-paint.spec.ts`（创建对话框 `sebas` 行随 catalog 可用态：无 provider 时 disabled + 原因「未配置模型 provider」（`SEBAS_NO_PROVIDER_CAUSE`），配 provider 后免刷新恢复可选；composer 不再承载 provider label）|
| | 内置内核模型选择 | ✅ | src `agent_backend.rs`（`dual_set_session_model_routes_legacy_native_key_and_rejects_unknown`、`native_model_override_lands_model_change_entry`、spawn 期模型落快照 override）；前端 `workbench-composer.test.ts` 模型下拉/切换；浏览器 native 载体 `qa-round8-native.spec.ts`（回合中途切模型落 `model_change` 新旧模型名 + 切前校验 `available_models` 含目标模型）；进程级 E `builtin_kernel_model_switch_applies_and_leaves_a_receipt`（fake provider 双模型：切换后 `current_model` 跟随 + 转录落 `model_change` 回执 + 下一回合按新模型应答且不回跳）|
| | 会话前模型目录（backend catalog；interaction-polish 修订：目录选择移入创建对话框，loadModelCatalog 共用）| ✅ | 前端 `new-session-dialog.test.ts`（两级选择/预选/目录不可得诚实标注/不伪造 default）；`model-catalog.test.ts`（providers × models 展平、空目录不造假、loadModelCatalog 读取失败不抛）；browser `conversation.spec.ts`「the creation dialog offers provider → model from the Settings catalog」+ `models.spec.ts`「a fetched-and-saved catalog reaches the creation dialog without a restart」（编辑器抓取→保存→同页免刷新可读的设置↔工作台接缝旅程，2026-09-11 补）|
| | Rail project removal entry（审计补行；rail-declutter-unread D5 修订）| ✅ | `session_endpoints_test::projects_remove_project / projects_remove_unknown_returns_404 / projects_remove_blocked_while_live_sessions_exist`（有存活会话 409 typed rejection 带会话数、无会话放行）；browser `projects.spec.ts`「removed project disappears」+「… menu removal: blocked while live sessions exist」（… 菜单 → 移除弹窗就地预检 + 后端拒绝一致）；前端 `project-rail.test.ts`（预检文案/旧「迁移 Inbox」文案废除/拒绝内联）|
| | Rail session close entry（turn-queue 修订；rail-declutter-unread 3.2 修订）| ✅ | 前端 `project-rail.test.ts`（close 移入会话行 `…` 菜单：inactive 直删/active 先确认/关闭 danger、点名丢弃 pending 条数/无 pending 省略、无行内直删按钮）；`dashboard.test.ts`（close 确认点名丢弃数）；`session_endpoints_test::close_response_names_discarded_pending_count`；browser `session-mgmt.spec.ts`、`pending-stack.spec.ts`（archive names the loss，经 `…` 菜单归档确认——workbench-live-conversation-flow 4.2 归档即关闭，点名语义由归档确认框承接）|
| | Placeholder session is immediately writable（审计补行）| ✅ | `spawn_race_test`（占位首条消息必须 SpawnNew、0-turn 占位同样 spawn、标记 dump/restore 存活）；J: workbench（占位会话）；browser `session-roundtrip.spec.ts` |
| | Session agent binding is immutable（wire-fix 补行；interaction-polish 修订：agent 选择唯一入口在创建对话框）| ✅ | 前端 `workbench-composer.test.ts`（🔒 只读小字、工具条无任何 agent/创建/设置控件）、`new-session-dialog.test.ts`（对话框是唯一选 agent 处）；browser `models.spec.ts`「detail head shows the bound agent with the lock affordance」|
| | Composer submissions always deliver（wire-fix 补行）| ✅ | `spawn_race_test`（占位标记一次性消费/生产发射路径 WebSpawn 携带 kind/model/0-turn 占位同样 spawn——「输入框发不出消息」回归锁）；E `session_round_trip_via_webui_http` |
| | Project-level default agent（wire-fix 补行）| ✅ | `session_endpoints_test::project_default_agent_follows_last_use`（创建即记录/跟随最近一次/项目间互不串/无记录如实空，2026-09-11 补）；前端 `new-session-dialog.test.ts`（defaultAgent 预选、无记录兜底首个可达）、`project-rail.test.ts`（对话框绑定项目 default_agent）|
| | Pending submissions stack above the composer（turn-queue 新增）| ✅ | 前端 `pending-stack.test.ts`（顺序/disposition 措辞/priority 钉住/移除与重排和解）；browser `pending-stack.spec.ts`（忙中提交上栈、刷新存活、归档点名损失）|
| | Workbench renders the focused session as a conversation（conversation-view 新增）| ✅ | 前端 `transcript-view.test.ts`（两侧交替、N chunk 一气泡、tool 组可展开不混排、submission 回合开始即现）；`dashboard.test.ts`（聚焦会话内联 conversation）；browser `conversation.spec.ts`（两侧按序交替 + gated tool 组展开）|
| | Workbench is the single conversation surface（conversation-view 新增）| ✅ | 前端 `project-rail.test.ts`（点击就地切换留在 workbench 3.1、current 标记跟随焦点指针 3.2）；`dashboard.test.ts`（深链 `/sessions/:key` 经 deepLinkKey 渲染、聚焦会话 head 带 close+archive）；browser `conversation.spec.ts`「rail click focuses the session in place on the workbench」|
| permission-flow | 工具调用触发审批请求 | ✅ | ACP 桩 `fake-acp-agent` 的 `perm` 触发词发 `session/request_permission`（`crates/sebas-acp/tests/acp_scenarios_test.rs`）；E `permission_loop_allow_once` / `permission_loop_deny`（`agent: "claude"` + `prompt: "perm"` 全链泊车）；`crates/sebas-webui/tests/acp_permission_roundtrip_test.rs` |
| | 三种决定结果 | ✅ | sebas-webui `acp_permission_roundtrip_test.rs`（allow_once/deny/escalate 降级）；`session_backend::tests::answer_permission_allow_once_and_deny_do_not_switch_mode`、`answer_permission_allow_session_also_switches_mode_to_auto`；E `permission_loop_allow_once` / `permission_loop_deny` / `permission_loop_allow_session_absorbs_the_signature`（ACP 桩 `perm` 真实泊车全环；own-sebas-agent 5.2 后 allow_session 由内核同签名吸收表达） |
| | allowlist 命中自动批准 ➖ 出账（REMOVED：`6bbbc25` mode 唯一门控，allowlist/grant_all 退役，不计分母）| — | 面退役：模式门控由「Session mode gates whether a decision is requested」承接 |
| | allowlist 作用域与生命周期 ➖ 出账（REMOVED：同上）| — | 同上 |
| | 迟到点击处理 | ✅ | `sebas-dispatch` `engine::stall::tests::resolve_is_targeted_and_tolerates_unknown_ids`、`release_session_clears_every_parked_request_idempotently`；`approval_restore_identity_test::released_request_id_is_no_longer_answerable`（已释放/已决 id 不可再批，fail-closed）；`session_backend` answer_permission 只认当前泊车 request_id；browser `stop-settle.spec.ts`（迟到批复 404、卡面 expired）|
| | 无应答者 fail-closed | ✅ | `sebas-agent` kernel `crates/sebas-agent/src/agent/mod.rs::tests::ask_without_approver_fails_closed`；`sebas-dispatch` `engine::stall::tests::release_session_clears_every_parked_request_idempotently`（cancel/终结一次性释放泊车）；browser `stop-settle.spec.ts`（停止释放泊车：读模型清空、迟到批复 404）|
| | 待批请求可按会话枚举（读模型）（归档波新增）| ✅ | sebas-webui `api.rs::approvals_route_lists_parked_requests / approvals_route_returns_empty_list_when_nothing_is_parked / approvals_route_rejects_unknown_session_with_404`（读模型即时反映增减、不依赖事件推送）；browser `approval-restore.spec.ts`（刷新后读模型重建）|
| | Cancel 释放泊车审批（fail-closed）（归档波新增）| ✅ | sebas-dispatch `approval_restore_identity_test`（2.1 cancel 释放泊车：pending 清空 + `turn_engaged` 复位；2.3 `released_request_id_is_no_longer_answerable`）；browser `stop-settle.spec.ts`（停止释放泊车：读模型清空、迟到批复 404、卡面 expired）+ `stop-reachability.spec.ts`（泊车态停止控件可达）|
| | Approval answer surfacing and observability（fix-webui-qa-round9 新增：卡片 answering 态 10s 上限——超时回 pending + 「应答超时，请重试」可重试；core 应答留痕 info!(request_id, decision, session_id) 两执行体同一入账点）| ✅ | 前端 `review-card.test.ts`（悬挂 POST 10s 内回 pending 带文案、按钮恢复可点 fail-closed 不变；10s 前不触发）；core 留痕：`session_backend.rs` native/acp 两条成功投递点 info!（沙箱 deny 目视见 change tasks.md 2.3 记录）；browser 复核（双卡先拒后允）归主 agent GUI 清单 |
| | Session mode gates whether a decision is requested（add-agent-mode-selection 修订）| ✅ | E `mode_mid_session_switch`（own-sebas-agent 5.2 重指内核：desired/effective 同步、ask 泊车 vs allow 直放行为对照）；未知 mode 400：`session_endpoints_test::create_session_with_mode_threads_spawn_and_mid_session_mode_switch_works`；内核策略门 `crates/sebas-agent/src/policy/engine.rs` 单测；browser `mode.spec.ts` |
| | webui：会话创建携带 mode | ✅ | `session_endpoints_test::create_session_with_mode_threads_spawn_and_mid_session_mode_switch_works`（wire 透传 + 未知 mode 400）；E `mode_mid_session_switch`；browser `mode.spec.ts` |
| | webui：会话中途切换 mode | ✅ | 同上（SetMode 经 SendAcp）；E `mode_mid_session_switch`（运行时切换后快照 desired/effective 落定 + 策略门即时生效）；通用 ACP `session/set_mode`（sebas-san）：`sebas-acp` `acp_resume_test` 4 例（已广告 id 送达 wire 并回 `ModeChanged` / 被 agent 拒 / 未广告 id 不触 wire / 无模式面如实拒绝）；切换失败回执（sebas-da14）：引擎单测 `operator_mode_switch_failure_writes_receipt_and_rolls_back_desired`（失败写 `permission_mode_result` + desired 回滚）+ E `acp_mode_switch_applies_advertised_mode_and_reports_refusal`（桩 `--mode-options ask,edit`：成功落 journal；拒绝落失败回执且 desired 复位）+ 前端 `TranscriptView.units.test.tsx`（回执按成败渲染，非裸 JSON）|
| | webui：会话 mode 在 dashboard 可见可切 | ✅ | 前端 `dashboard.test.ts`（mode-tag 本机/远端同通道）；browser `mode.spec.ts`（head tag 展示 + composer 底沿 mode-switch 切换）|
| | webui：SessionBackend seam 承载 mode | ✅ | `spawn_race_test`（WebSpawn 携带 mode=None 透传）；`session_endpoints_test::create_session_with_mode_threads_spawn_and_mid_session_mode_switch_works`（seam 透传 + 中途切换）；`sebas-webui/src/session_backend.rs` in-process backend 单测 |
| | Submit control reflects submission and turn state（interaction-polish 新增）| ✅ | 前端 `workbench-composer.test.ts`（disabled/send/sending/stop/queued 逐态、停止走 cancelSession、排队复用 sendMessage、turn 结束复位）；browser `submit-control.spec.ts`（working 停止方块 → cancel 链路 → 会话存活可继续；有字排队形态 → pending-stack；取消不丢排队提交）|
| | Composer toolbar composition（interaction-polish 新增）| ✅ | 前端 `workbench-composer.test.ts`（左下 🔒 agent、右下模型芯片+发送；无创建/设置/mode 控件）；browser `mode.spec.ts`（无聚焦时 composer 无 mode 控件）、`first-paint.spec.ts`（无聚焦 = 指向 rail 创建入口的提示，无任何创建控件）|
| | Workbench layout is resizable（interaction-polish 新增）| ✅ | 前端 `split-persist.test.ts`（假 storage 持久化与恢复、180–480/120–半高 clamp、隐私模式退化）、`app-shell.test.ts`（frame 分割面板 + railWidth clamp）、`dashboard.test.ts`（vsplit + composerHeight）；browser `layout.spec.ts`（两道分割线拖拽、localStorage `sebas.rail-width`/`sebas.composer-height`、刷新恢复、<640px 禁拖退化）|
| | Workbench regions read as floating islands（interaction-polish 新增）| ✅ | 前端 `app-shell.test.ts`（nav 圆角浮岛、无通高 border-right、frame 分割缝）；browser `layout.spec.ts`（canvas 与浮岛异色、分隔缝 rest 透明 hover 亮起、舞台浮岛在位）|
| | Desired and effective session mode are both visible（execution-node 归档新增）| ✅ | 前端 `dashboard.test.ts`（shows both modes and says the desired mode is not enforced when they differ；desired==effective 无 mismatch 注记）；browser `mode.spec.ts`（head tag 展示 desired/effective 双态）|
| | Parked remote approvals surface in the workbench（execution-node 归档新增）| ✅ | 前端 `dashboard.test.ts`（presents a parked session as waiting + lifts the parked fact from review-cards）；E `turn_stall_test`（泊车登记 → `parked_approvals` 计数帧，批复即归零）；刷新重建/幂等合并：browser `approval-restore.spec.ts` + `approval-reconcile.spec.ts`（读模型重建、request_id 去重、waiting 退避补卡）|
| | Assistant turn identity shows the bound agent（对话流归档新增）| ✅ | 前端 `transcript-view.test.ts`（shows the catalog display name with a first-grapheme avatar 3.1、缺 display 回退 slug）|
| | Operator submission receipt（对话流归档新增）| ✅ | 前端 `transcript-view.test.ts`（receipt badge 显示/回复到达即清/完成保持清零 3.2）+ `dashboard.test.ts`（receiptPhaseActive：非终端 slug 活性/终端 slug 到期/agent 条目即清）；空回合到期落点见①「zero-output notice」行 |
| | Process fold titles summarize entries（对话流归档新增）| ✅ | 前端 `transcript-view.test.ts`（2.3：折叠标题含工具名与关键参数、长标题中部省略、legacy 无 title 回退）|
| | Conversation incremental sync（3482df9 新增）| ✅ | `session_endpoints_test::detail_without_entries_after_returns_full_sequence`、`detail_entries_after_returns_only_newer_entries_with_intact_fields`（`entries_after` 排他参数语义）；前端 `dashboard.test.ts`（WS 触发增量 append、per-session 游标、失败不推进、reload 全量重拉、resync/位点回收两例 5.3）|
| | Rail selection hierarchy is visually distinct（归档波新增）| ✅ | 前端 `project-rail.test.ts`（project active goes neutral while the focused session keeps the accent——样式钉死：项目行选中中性提亮不沾 accent、会话行 current 保留 accent 底）|
| | Creating a session lands focus on the placeholder（归档波新增）| ✅ | 前端 `dashboard.test.ts`（创建落地 `sebas:composer-focus` 落焦输入框）+ `project-rail.test.ts`（确认创建后 current 标记跟随、项目组不收起 3.1+3.2）；J: `creation_dialog_journey`（确认即激活）；browser `session-roundtrip.spec.ts` |
| | Workbench chrome density and alignment（归档波新增）| ✅ | browser `layout.spec.ts`（rail/stage 分割线实测拖拽与持久化、浮岛缝呈现）；前端 `split-persist.test.ts`、`app-shell.test.ts`（分割面板 clamp 与 frame 结构）|
| | Focused session drives project context（归档波新增）| ✅ | 前端 `dashboard.test.ts`（PROJECT_FOLLOW_EVENT 反投影项目上下文）；browser `rail-expand.spec.ts`（「rail 切换会话后项目标题跟随」+ 深链/刷新半边 + 「项目行点击仍独立生效」）|
| | Stop reply fully settles the turn（归档波新增）| ✅ | browser `stop-settle.spec.ts`（三 scenario 逐字：停止条目落地、停止控件随结算消失、刷新不复活在飞）；前端 `dashboard.test.ts`（turn_engaged 复位）|
| | Rail expansion state is persistent and predictable（归档波新增）| ✅ | browser `rail-expand.spec.ts`（三 scenario 逐字：跨刷新保持、聚焦项目缺省展开、无操作不自行收起，`sebas.rail-expanded` 持久化）|
| | Session status lives in one place（round4 对齐新增）| ✅ | 前端 `project-rail.test.ts`（`.session-dot` 按 slug 着色，每行唯一状态表达）；`dashboard.test.ts`（head 卡 `data-status` 为空——head 不渲染状态徽标/描边）；queued 只在 pending-stack 呈现（`pending-stack.test.ts`）|
| | Compact island spacing（归档波新增）| ✅ | browser `layout.spec.ts`（浮岛缝实测、divider hover 可拖不消失）；前端 `app-shell.test.ts`（分割缝 token 结构）|
| | Sessions belong to a project（require-session-project 新增）| ✅ | `api_endpoints_test::create_session_without_a_project_is_rejected_400`（缺/空/未知 project_id 一律 400 点名）；`session_endpoints_test::detail_projection_carries_the_owning_project_id`、`create_session_with_project_dir_binds_to_path`（归属落各层）；spawn 失败不脱离归属：`spawn_race_test`；前端 `new-session-dialog.test.ts`（项目必选）；browser `projects.spec.ts`、`errors.spec.ts`（无 Inbox 回归钉）|
| | 每一轮工具环的审批请求都到达审批面 / 第二轮审批不丢（fix-webui-qa-round6 修订：request_id 以会话内单调序号消歧，tool_use_id 复用不再撞已决墓碑）| ✅ | driver 层 sebas-acp `acp_scenarios_test::second_perm_turn_parks_under_a_fresh_request_id`（两轮各自泊车、request_id 互异、乱序安全不变）；中间层 `crates/sebas-webui/tests/acp_permission_roundtrip_test.rs`（生产 pump + 引擎读模型登记）；进程级 E `second_turn_permission_request_still_parks_and_is_decidable`（先红后绿的回归钉）；browser `agents.spec.ts`（表单全键盘链路）|
| | thinking 折叠组展开显示实际内容（fix-webui-qa-round6 修订：thinking 条目按 element_type 分支，展开的外层折叠内内容默认在场，二级折叠退役）| ✅ | 前端 `transcript-view.test.ts`（an expanded process fold shows the thinking content inline by default——一次点击内容即在 DOM，thinking 无二级按钮）；browser `thinking-process-fold.spec.ts`（3.5 只点外层折叠内容即在场的真链路断言）+ `qa-round3.spec.ts`（data-kind/glyph 可区分合同在无按钮结构下保持）|
| | Dialog entrance never swallows the opening click / 分区按钮点击即生效（fix-webui-qa-round6 新增：agent 表单/删除对话框改条件渲染，根除 wa-dialog handleOpenChange 强制重开竞态与 hide 期顶层遮罩吞点击；设置遮罩关闭加 pointerdown 锚点，重定向 click 不再误关）| ✅ | browser `qa-round6-settings-interaction.spec.ts`（打开设置→立即点＋新建 agent→表单打开→取消→**再点一次**→全新空表单可开可保存；模型/技能分区**首次点击**即 aria-current 翻转）；前端 `settings-modal.test.ts`（save reads the live DOM value / reopens fresh / 重定向 click 不关闭三例）+ `agents.spec.ts`（键盘输入 id → 保存成功 → 免重启可 spawn 全链路）|
| | 等价模式有标注（fix-webui-qa-round6 修订 scenario：helper text 通道）| ✅ | 前端 `workbench-composer.test.ts`（mode menu states allow/auto equivalence——allow/auto 选项 title 互相点名等价、标签保持裸词；round2 2.3 的 MODE_OPTIONS 快照单测同文件在位）|
| | 「上次使用」预选标注（fix-webui-qa-round6 5.2：创建对话框预选 agent 标注锚定打开时快照，改选不漂移）| ✅ | 前端 `new-session-dialog.test.ts`（the preselected agent option carries the last-used tag——预选项带标注、他项不带、改选不移动）|
| | 粘滞 toast 自动消失（fix-webui-qa-round6 5.3：WA toast rAF 倒计时后台标签页停摆的 store 侧 setTimeout 兜底）| ✅ | 前端 `notice-layer.test.ts`（a transient toast auto-dismisses via the fallback timer past its duration——假时钟推进过 duration 即回写清空）|
| | 转录任意内容不破坏布局（fix-webui-qa-round7 新增：.body 挂 overflow-wrap:anywhere 参与 min-content 收缩，break-word 逐标签规则退役；GFM table 块级横滚 + 表内 normal 守卫——anywhere 继承会把文字表格压死、横滚不可达；.meta .author 收缩守卫；时间戳两侧统一「紧随作者名」）| ✅ | 前端 `transcript-view.test.ts` layout contract 5 例（anywhere 在场/break-word 退役/table 横滚+normal/author 收缩/时间戳单约定）；browser `qa-round7-transcript-layout.spec.ts`（2100+ 无空格字符 scrollWidth 不超视口 + 明暗两态 + 离开重进不回漂；160 列表格横滚、pre 滚动不回退、CJK 长句折行不撑破）|
| | core 连接状态常驻指示（add-webui-round7-gaps 新增：app-shell header 常驻徽标，三态 ok 低调/down 醒目+cause 悬停/unknown 中性；与 fatal 横幅同一入账点 applyCoreReachability；markAuthReady 就绪即补 get（fresh load 即真实态）；WS 断连徽标回中性不与横幅矛盾）| ✅ | 前端 `app-shell.test.ts`（未知/健康/断连联动/恢复翻回/kind-less 退化 + 就绪即补发两例）；browser 半边（原 detached `core-link-badge.spec.ts`）随双进程拓扑移出，单进程下的断连呈现由 `singleprocess-dead-core.spec.ts` 承载（唯一进程死亡 → ws-down 横幅 + rail 不可达）|
| | 停滞收尾通知如实描述时序（fix-webui-qa-round9 新增：判定阈值 + 扫描迟滞如实——「静默超过 N 秒即判定停滞，最迟约 N+间隔 秒内强制收尾」，不把阈值宣称成收尾时刻）| ✅ | `turn_stall_test.rs`（600s 阈值 → 「静默超过 600 秒即判定停滞」+「最迟约 615 秒内强制收尾」断言 + 阈值即时刻误述反断言）|
| | 回合帧呈现生效模型（fix-webui-qa-round9 新增：agent 回合块 model 芯片与会话头同源；模型不可知如实缺省）| ✅ | 前端 `transcript-view.test.ts` 2 例（有模型出芯片、不可知不伪造）；dashboard 同源下传（`current_model` 双源回退与 composer 一致）|
| | 设置弹窗可访问语义（fix-webui-qa-round9 新增：role="dialog" + aria-modal + 可访问名，分区在可访问性树内）| ✅ | 前端 `settings-modal.test.ts`（panel dialog 语义三件套 + nav aria-label + content 在树内）|
| | 会话重命名弹窗 Enter 提交（fix-webui-qa-round9 新增：输入框 Enter 与确认按钮等效；普通字符键不提交）| ✅ | 前端 `project-rail.test.ts` 2 例（Enter 提交生效走同一条 confirmRename 链、普通字符键不触发）|
| | 重启后工作台状态恢复（fix-webui-qa-round9 新增：聚焦会话 key 存 localStorage（`sebas.workbench-focus`）启动恢复；项目分组展开态由既有 `sebas.rail-expanded` 承载）| ✅ | 前端 `workbench-persist.ts` 单测姿态由 `dashboard.test.ts` 6 例承载（重启恢复/服务端指针在场不打架/陈旧形态自清/深链优先/清空抹形态/首用默认）；browser 重启手测归主 agent GUI 清单 |
| | /router 退役路径重定向（fix-webui-qa-round9 合规修复）| ✅ | 前端 `router.test.ts`（redirectFor('/router') === '/'，其余退役路径不回归）|

### ④ 项目管理（核心）

| 能力 | requirement 簇 | 状态 | 证据 |
|---|---|---|---|
| project-session-actions | 目录选择器加项目 | ✅ | J: `projects_session_journey` |
| | 无 prompt 新会话 | ✅ | J: `workbench_aggregate_journey` |
| | 会话归档 | ✅ | sebas-webui `api_endpoints_test` |
| | 历史组即归档（rail-declutter-unread 修订：倒序 + Inbox 移除）| ✅ | sebas-webui `api_endpoints_test`；前端 `project-rail.test.ts`（History 按 archived_at 降序渲染、Inbox 组不存在断言、无项目会话无 rail 展示位）；browser `session-mgmt.spec.ts`「History lists newly archived sessions newest-first」（两次归档间隔 >1s，倒序相对位置在真实 rail 中钉住）|
| | 归档过期 | ✅ | src `archive.rs` 内联测试 |
| | Project removal from the rail（rail-declutter-unread D5 修订）| ✅ | 见簇③「Rail project removal entry」同行证据|
| | Session close from the rail（审计补行）| ✅ | sebas-dispatch `web_close_test`（active/dormant/spawning/unknown/focused 全语义）；`session_endpoints_test::close_active_session_drops_mapping_and_returns_200` 等 close 族；browser `session-mgmt.spec.ts`「close removes the session from the active list」|
| | Placeholder session is immediately writable（审计补行）| ✅ | `spawn_race_test` 占位三态（见簇③同行）；browser `session-roundtrip.spec.ts` |
| | crash 重生后行名仍取首条 prompt / 未发消息的占位会话行名可读（fix-webui-qa-round6 修订：首条 prompt 在 seed_card 捕获并随映射落库（projects.db），user_prompt 行名回退删除；零消息占位 rail 行名显「未命名会话」）| ✅ | 进程级 E `row_name_stays_anchored_to_the_first_prompt_across_crash_respawn`（hello → crash → hi 重生，行名三段全程锚定首条；**先红后绿**——修复前 retire 迁移把崩溃回合 prompt 写进命名位）；引擎/state 单测 `prompt_preview_captures_the_first_message_only`（只写一次）；前端 `project-rail.test.ts`（占位行「未命名会话」、首条 prompt 落地切预览、终止通知同链）+ `dashboard.test.ts` 同步更新 |
| | Rename a project（fix-webui-qa-round9 新增：`POST /api/projects/{id}/rename` + rail 行菜单「重命名」+ per-mutation 落库重启保留；只碰 name 列——路径/排序/节点归属/会话从属不动；空名 400 内联报错、未知 id 404）| ✅ | sebas-webui `server.rs` api 单测 3 例（改名落库列表回读/空名与纯空白 400/未知 id 404）；前端 `project-rail.test.ts` 4 例（trim 提交/空名内联报错不关框/服务端拒绝不关框/Enter 提交）；mutation 层 `state_store.rs` rename op（未知 id「不存在」→ 404）；重启持久 `tests/state_persistence_test.rs::project_rename_survives_writer_restart_and_moves_only_the_name`（写者重启名字保留 + 只碰 name 列逐列钉住）；沙箱 curl 验证见 change tasks.md 3.3 记录；browser 复核归主 agent GUI 清单 |
| state-store (projects 面) | DB 位置与单写者 | ✅ | `tests/state_persistence_test.rs`（库落点 + 写者重启后数据完整）、`src/sebas_state` writer 单测；J: lifecycle（迁移日志）|
| | Schema self-description and startup sync（`70f7180` 上位；迁移链「schema 版本与自动迁移」「迁移前备份」REMOVED 出账）| ✅ | src/sebas_state `migration.rs` 单测 8 例（fresh_db_creates_schema_and_stamps_version_keys、missing_column_is_added_in_place_and_old_rows_stay_readable、extra_column/type_mismatch/missing_table_resets_database、legacy_user_version 与 unknown_version_format_resets、version_value_differs_but_structure_matches_never_resets——自描述版本元数据 + 缺列原地补 + 不兼容重置 + 版本值单独不触发重置）|
| | 变更持久性 | ✅ | state_store 测试 |
| | store 不可用诚实降级 | ✅ | state_store 测试 |
| | 损坏 store 不静默重置 | ✅ | state_store 测试 |
| | Runtime state boundaries for persisted session state（retire-session-persistence 补行；persist-session-map 修订：映射入状态库**按变更落库**，关停快照与独立映射文件退休）| ✅ | 占位/非持久形态不落库：`spawn_race_test::rows_filter_spawning_and_persist_the_persistable`、`placeholder_marker_survives_persist_restore_round_trip`；按变更落库 + 信号后库中映射完整 + sessions.json 全程不存在：`sigterm_cleanup_test`（SIGTERM/SIGKILL 各一例）；E `graceful_exit_removes_channel_socket`（优雅退出后无 sessions.json）、E `sigkill_committed_session_map_survives_restart`（SIGKILL → projects.db 行完整 → 重启恢复原身份与 desired_mode）；J: lifecycle（重启段）|
| session-transcript-durability（fix-webui-qa-round9 新能力，delta 未归档，暂不计分母）| 周期 checkpoint 落盘（转录/泊车审批/会话级 usage → projects.db `session_checkpoints` 单行快照；审批事件驱动即时 + 30s 周期兜底；内容未变不重写；checkpoint 不阻塞回合）| ✅ | 引擎单测 `sebas-dispatch/src/engine/checkpoint.rs` 9 例（快照与内存态一致/未变跳过/空壳不落行/周期只写脏会话/事件触发点接线）；DB 往返 `tests/state_persistence_test.rs::session_checkpoint_rows_round_trip_through_the_projects_engine`（upsert 单行 + 写者重启存活 + 删除幂等 + 不可用库诚实拒绝）；进程级 e2e `testsuite_e2e_test::parked_approval_transcript_and_usage_survive_a_hard_kill_restart`（强杀→重启→回放：杀前快照屏障 + taskkill 强杀 + 回放留痕/转录/usage/泊车审批恢复可决定 + 截断诚实 + 决定后可继续对话）|
| | 启动回放（转录/usage/泊车登记回填；注册表与回放一致——checkpoint 缺失按空转录、孤儿行删除；截断诚实）| ✅ | 引擎单测 `restore_session_checkpoints` 5 例（回放后 turns() 与 checkpoint 一致/未上报不冒充/孤儿行清理/close 删行/无引擎降级）；`SessionMap::lookup_key_by_transcript`（Dormant 恢复行命中）；进程级 e2e 同行（恢复的审批读模型可见、deny 可决定、留痕、登记解除）|
| | 归档语义不受影响（close 删 checkpoint 行、不复活、不重复计数）| ✅ | 引擎单测 `close_deletes_the_checkpoint_row`；归档快照落盘（archive.json）路径零改动 |

> ④ 的「webui」面唯一 requirement 是「项目注册降级如实提示」，它随 detached 形态
> 从主 spec REMOVED，故不计分母；projects 的增删/排序等其余 webui 行为经
> project-session-actions 与 agent-workbench 的同名 requirement 命中，不重复计分。

### 其余能力（非核心：矩阵可见，不设数字门槛）

| 能力 | 状态 | 证据 / 缺口 / 豁免 |
|---|---|---|
| acp-driver | ✅ | `tests/pump_unit_test.rs`、sebas-acp `acp_resume_test`（spawn/resume/timeout）、`acp_scenarios_test`（perm/parallel/drip 剧本）、`spawn_test`/`parse_test`/`vocabulary_boundary_test`（注：`kill_reaps_child_process` 在 Windows 既有失败，与本套件无关）|
| | └ add-agent-mode-selection：启动权限模式 / 运行时切换 / 探针不覆盖 | ✅ | E `mode_mid_session_switch`（own-sebas-agent 5.2 重指内核：desired/effective 同步、allow 档免泊车、探针共存）；ACP 未知 mode 由 `POST /api/sessions` 400 分支（`session_endpoints_test::create_session_with_mode_threads_spawn_and_mid_session_mode_switch_works`）承担；`--permission-mode` argv 注入面随 `claude` 驱动退役 |
| acp-session-mapping | ✅ | 见核心簇① |
| session-slash-commands | ✅ | 前端 `workbench-composer.test.ts`（面板触发/前缀过滤/两段式补全/拦截与诚实退化 + workbench-composer-input-polish 3.1/3.2：行收敛单行化守卫、hover∨高亮同源 markdown 气泡、Esc/移开收泡、360×240 内部滚动、sanitize 结构守卫）；sebas-acp `canned/no_duplicate_prompt`（命令表先导事件契约）；claude 命令发现 E `slash_commands_advertise_and_reach_stub` |
| acp-model-selection | ✅ | 见核心簇② |
| agent-core | ✅ | sebas-agent 91 项内联测试（policy/tools/turn loop/budgets/streaming）|
| agent-driver | ✅ | sebas-webui `agent_kinds_test`、src `agent_backend` 内联测试 |
| agent-task-center | ✅ | 任务中心（beads 薄封装）：J `task_board_lifecycle_and_claim_race_journey`（完整看板生命周期 + 人/agent 双主体认领竞速，输家 409 点名赢家、看板显示赢家）；E `task_center_lifecycle_journey`（项目注册 → 面板首访惰性 `bd init` → 建任务 → 认领 → 从任务开会话 → fake-acp-agent 回合 → 关闭会话 → 自动进评审 → reviewer 关闭）；fixture 级 `sebas-webui/tests/task_center_api_test.rs`（假 bd：词表 400 / claim 409 / refresh；restore-webui-auth 6.2 另加 auth 三态断言——off 无身份裁决、token 评审限制被绕过且词表只剩 agent kind、rbac 的 `--actor <username>` / 评审闸 / 已注册用户名词表 6 条在默认门禁内）、`task_center_integration_test.rs`（真 bd + WS `task_updated` 推送）、`task_terminal_hook_integration_test.rs`（终态联动 7 例）；E `task_center_rbac_journey`（进程级 rbac：沙箱写 `auth = "rbac"` + env 引导 root + 登录 cookie——未登录 401、`/api/auth/me` 如实报 rbac、member 管不了用户 403、claim 以会话用户名做 `bd --actor`（`BEADS_ACTOR` 钉成别的名字作对照）、评审闸三态（agent 主体非 reviewer 403 且任务不变 / reviewer 200 / 人类恒放行）、登出后 cookie 失效）；🚫 跨机 `bd dolt pull` 同步（v1 单机边界，Refresh tasks 重新基线兜底） |
| auth-cli | ✅ | `sebas auth add｜passwd｜list`（restore-webui-auth 抬回）：`tests/auth_cli_test.rs` 14 条进程级用例（逐子进程钉 `SEBAS_WEBUI_AUTH_DB` + `SEBAS_HOME`/`HOME`；零用户缺省 root / 非零缺省 member / `--role` 覆盖 / `passwd` 拒 `--role` / `--password-stdin` XOR `--password` / 短密码仅告警）+ `src/auth_cmd.rs` 12 条路径注入单测；`cli_refusal_test::auth_is_a_real_subcommand_not_a_refused_stub`（`sebas webui` 仍是被拒桩）|
| channels | ✅ | sebas-channels crate 测试 |
| cli-service | ✅ | `config_test`、`config_env_test`、`daemon_path_repro_test`、src `cli` 内联测试；E: startup_failure（fail-fast-on-startup-errors：garbage config → 退出码 75 + stderr 末行 `startup-failure:` 摘要 + `SEBAS_STARTUP_ERROR_FILE`，core 与 run 双形态，`testsuite_e2e_test`）|
| dispatch-commands | ✅ | sebas-dispatch `commands_test.rs`（解析/路由）、`control_commands_test.rs`（控制命令 → 事件、bare confirm 用法回执、core 命令不路由）|
| fake-provider-upstream | ✅ | 两条载体、同一张场景表：① **进程内 fake provider**（`base_url = "fake://"` 或模型名 `fake/<scenario>`）：零进程/零端口/零凭据，应答经真实 SSE 解析链；`sebas-provider` `inprocess` 13 条单测 + 根 crate 解析 6 条 + dispatch 2 条；E `fake_provider_row_needs_no_process_and_completes_a_turn`、`fake_model_prefix_answers_without_dialing_the_endpoint`（端点指向死端口仍成功）、`native_turn_streams_deltas_to_the_webui`、`native_tool_and_final_blocks_reach_the_transcript`、`native_empty_upstream_answer_surfaces_the_zero_output_notice`、`native_session_lifecycle_advances_working_done_on_the_operator_surface`、`native_turn_start_reannounces_turn_engaged_for_subsequent_turns`、`error_scenario_projects_an_error_entry`；J `builtin_sebas_slot_completes_a_turn_journey`。② `sebas fake-provider`：零凭据、零外联的独立上游（journal + `--scenario` 剧本），`tests/fake_provider_cli_test.rs`；E `fake_provider_spawn_helper_smoke`、`agent_loop_journey_sebas_over_fake_upstream`；J `provider_governance_journey`（注册 provider 指向 fake 上游，断言 `/v1/messages`、`x-api-key`、`model`）|
| local-usage-capture | ✅ | 内置内核回合逐行落 `local_usage_records`（保留策略按时间/条数裁剪）：`src/usage_local.rs` 单测（表 DDL/写入/裁剪/查询）、`src/native_dispatch_bridge.rs` 读回；E `test_model_tool_loop_runs_with_permission_and_records_usage`（确定性用量行）|
| opencode-agent | 🚫 | opt-in，operator 手跑：真实 ACP CLI 回合由 `invoke testsuite-real-agents` 承载（`tests/real_agent_e2e_test.rs`；argv 经 `SEBAS_REAL_AGENT_ARGV`，缺省 `["opencode","acp"]`），需真实 CLI 与其自身登录。CLI 无法启动时用例打印一行「未验证」并返回——**未验证不等于通过**，报告须如实写「真实 ACP CLI 回合未验证」；driver 抽象由 agent-driver / `acp_resume_test` 覆盖 |
| permission-flow | ✅ | 见核心簇③ |
| project-session-actions | ✅ | 见核心簇④ |
| provider-management | ✅ | 见核心簇② |
| session-lifecycle | ✅ | 见核心簇① |
| session-persistence | ✅ | 见核心簇① |
| single-process-workbench | ✅ | 单进程 `sebas -c <config> --host --port` 同载 HTTP/WS、会话引擎与 agent 子进程：`Sandbox::start`/`start_extra`（acceptance/e2e 全部旅程的装配）；browser `singleprocess-dead-core.spec.ts`（唯一进程死亡 → ws-down 横幅 + rail 不可达 + 提交 NetworkError 内显）|
| state-store | ✅ | 见核心簇④ |
| testsuite-acceptance | ✅ | 套件本体：`invoke testsuite-acceptance` 旅程（`tests/testsuite_acceptance_test.rs`，`#[ignore]` 不进默认 cargo test、失败保留沙箱、`--case` 单跑）；达标复核即本文件统计段 |
| testsuite-process-e2e | ✅ | 套件约定（沙箱隔离/显式超时/失败保留现场/平台门控）由 `tests/testsuite_e2e_test.rs` + `tests/testsuite_acceptance_test.rs` 落地并被其用例遵循；E: 全部 e2e 用例 |
| webui | ✅ | sebas-webui 全套端点测试（turn-queue：`session_payloads_carry_pending_submissions_in_delivery_order`、`pending_remove_and_move_endpoints`（已开始 409 typed rejection）、`message_overflow_is_a_visible_rejection`；conversation-view：`summary_focused_session_matches_detail_entry_view` 等 payload 两侧条目同序/退役字段不回流断言）；E: `turn_queue_timing_and_dropped_accounting`（`testsuite_e2e_test`）；浏览器级 UI 旅程 ✅（`testsuite-webui-browser`，含 conversation/pending-stack 新 spec，见下）|
| webui-user-management | ✅ | rbac 多用户 + 四角色（restore-webui-auth 抬回）：`api_endpoints_test::multiuser_rbac`（9 条：login / logout / `me` 形状、users 面 root-only、last-root 按「最后一个启用的 root」、自我保护 400、短密码 400、撞车 409、改密 / 禁用 / 删除踢会话、角色实时生效）；`auth_guard_tests` 20 条（401 与 403 语义分离、off / token 下 rbac-only 路径 404）；进程级 `auth_startup_gates_test`（8 条：零用户拒绝、缺 token 拒绝、非 loopback 闸 + 三条放行）与 `bind_gate_test`（4 条）；browser `auth.spec.ts`(8) / `users-admin.spec.ts`(11) / `qa-round14-rbac.spec.ts`(4) / `qa-round7-ws-auth.spec.ts`(2) / `react-auth.spec.ts`(6)；token 模式 `token.spec.ts`(7)；进程级 rbac 旅程 E `task_center_rbac_journey`（沙箱 `auth = "rbac"` + env 引导 root + 登录 cookie：未登录 401、member 403、claim 的 actor 取会话用户名、评审闸三态、登出失效——详见 agent-task-center 行） |
| webui-ws-rpc | ✅ | `ws_rpc_contract_test` + 前端 `ws.test.ts`（封套/关联/拒付）；fix-webui-qa-round7 3.1/3c：never-opened 升级失败立即静默（无周期性 /ws 噪音）、已建立连接的凭据失效经 ≤3 次未打开重连容忍窗（MAX_UNOPENED_RECONNECTS，瞬时抖动自愈不回退）收敛静默——前端 ws.test.ts 静默/双路径解除/有界收敛 4 例；登录 / 鉴权形态已由 restore-webui-auth 回归（`qa-round7-ws-auth.spec.ts` 2 条 + `token.spec.ts` 的 `/ws` 两例）|
| webui/projects | ✅ | 见核心簇④；add-webui-round7-gaps 3.1–3.3：`POST /api/fs/mkdir`（safe_path 单点 + validate_dir_name，单层创建父须存在；viewer 只读档 RBAC）；fs.rs 6 例负路径（越界/`..`/父缺失/父为文件/非法名×7/同名，均零副作用）+ 路由级 3 例（201 即时可见/负路径矩阵/RBAC 表）；browser `folder-picker-mkdir.spec.ts`（边界内建目录成功可注册为项目、非法名内联类型化拒绝、越界父 API oracle 400）|

### testsuite-webui-browser（非核心：浏览器级 UI 旅程，Playwright）

> 入口 `invoke testsuite-webui`（`tests/testsuite-webui/`，独立 pnpm 包）；后端为一次性沙箱
> （单进程 `sebas -c <config> --host --port` 同时承载 HTTP/WS 与场景上游 +
> `sebas fake-provider`（`test/<scenario>` 模型，零凭据、零外联）+ `fake-acp-agent` 桩），
> chromium headless。本账本只登记单进程载体的浏览器面；detached 双进程、飞书与
> router/watchdog 监督面随二期 specs 移入 `openspec/drafts/specs/`，不在本账本
> 计分；登录 / 鉴权三态已由 restore-webui-auth 抬回，见下方「鉴权装配」。

树形账本（converge-webui-e2e-tree）：大功能 = spec 顶层 `test.describe`（对应
requirement），子功能 = 二层 `test.describe`，一行 = 一条用例；锚点格式
`<requirement>「<scenario>」`，与 `openspec/specs/testsuite-webui-browser/spec.md`
的 scenario 名逐字对应。

#### React 入口装配（redesign-webui-with-react-antd 5.1/5.2）

> React 自 5.3 起是生产的唯一入口（`index.html` → `src/react/main.tsx`）。以下
> 旅程对着这份生产文档跑（主套件 Vite 5294 → 沙箱 9899；React 装配
> Vite 5290 → 9893；native 装配由 9894 直接服务构建产物），含
> `/sessions/{key}` 深链，无专用预览文档；
> 选择器只用角色、可访问名称与稳定 `data-testid`（`tests/helpers/pages/react.ts`）。
> `invoke testsuite-webui` 默认链已加入这两套装配，也可 `--case react` 单跑。
> 鉴权三套装配（auth / react-auth / token）已随 restore-webui-auth 回归，登记在
> 下方「鉴权装配」；首启 setup 装配不恢复（产品没有设置页）。

| 大功能 | 子功能 | 用例名 | spec 文件 | 锚点 |
|---|---|---|---|---|
| React 工作台旅程 | 首屏与信息架构 | renders the shell, rail and honest empty states (desktop) | `react-workbench.spec.ts` | agent-workbench（delta）「桌面完成项目与会话切换」 |
| React 工作台旅程 | 会话创建与深链 | creates a session from the project context and keeps it across reload | `react-workbench.spec.ts` | agent-workbench（delta）「桌面完成项目与会话切换」 |
| React 工作台旅程 | 会话创建与深链 | deep-link switching never leaks model, transcript or draft across sessions | `react-workbench.spec.ts` | agent-workbench（delta）「深链不是另一套详情页」 |
| React 工作台旅程 | 归档与历史 | archives from the row menu, shows the read-only snapshot and restores | `react-workbench.spec.ts` | agent-workbench（delta）「归档保持安全语义」 |
| React 工作台旅程 | 归档与历史 | archive confirmation names the pending submissions it will discard | `react-workbench.spec.ts` | agent-workbench（delta）「归档保持安全语义」 |
| React 工作台旅程 | 审批与待办 | allow-once resolves only the current request and the turn completes | `react-workbench.spec.ts` | agent-workbench（delta）「并行审批逐一完成」（单请求半边） |
| React 工作台旅程 | 长转录与设置窗口 | rich markdown stays readable and never overflows the page | `react-workbench.spec.ts` | agent-workbench（delta）「长转录阅读与输入」 |
| React 工作台旅程 | 长转录与设置窗口 | settings is a floating window without a URL and preserves inputs and focus context | `react-workbench.spec.ts` | agent-workbench（delta）「设置中往返不丢工作上下文」 |
| React 工作台旅程 | 设置关于与项目路径边界 | about renders instance and build truth from /api/about | `react-workbench.spec.ts` | 蓝图 §4.4「关于」、add-about-build-info |
| React 工作台旅程 | 设置关于与项目路径边界 | manual project path outside the workspace states its reason and blocks submit | `react-workbench.spec.ts` | workspace-root「手填越界路径给出禁用原因」 |
| React 工作台旅程 | 总览与用量 | sessions overview focuses a conversation; usage page keeps its controls | `react-workbench.spec.ts` | 会话管理覆盖「多会话切换」、usage-statistics「/usage」（语义等价迁移） |
| React 响应式与可访问性旅程 | 375px 窄屏关键旅程 | drawer navigation switches sessions and preserves unsent input | `react-responsive-a11y.spec.ts` | agent-workbench（delta）「窄屏切换会话后回到对话」、testsuite-webui-browser（delta）「窄屏关键旅程」 |
| React 响应式与可访问性旅程 | 375px 窄屏关键旅程 | composer and approval stay operable at 375px | `react-responsive-a11y.spec.ts` | testsuite-webui-browser（delta）「窄屏关键旅程」 |
| React 响应式与可访问性旅程 | 375px 窄屏关键旅程 | settings opened from the narrow drawer keeps the context | `react-responsive-a11y.spec.ts` | testsuite-webui-browser（delta）「窄屏关键旅程」、agent-workbench（delta）「设置中往返不丢工作上下文」 |
| React 响应式与可访问性旅程 | 深浅主题与键盘 | theme choice flips tokens, persists and keeps text contrast | `react-responsive-a11y.spec.ts` | testsuite-webui-browser（delta）「主题与键盘关键旅程」 |
| React 响应式与可访问性旅程 | 深浅主题与键盘 | keyboard focus is visible and opens and closes settings | `react-responsive-a11y.spec.ts` | testsuite-webui-browser（delta）「主题与键盘关键旅程」 |
| React 响应式与可访问性旅程 | 深浅主题与键盘 | closing settings returns focus to the settings trigger | `react-responsive-a11y.spec.ts` | testsuite-webui-browser（delta）「主题与键盘关键旅程」 |
| React 响应式与可访问性旅程 | 减少动态效果 | reduced motion suppresses drawer animation | `react-responsive-a11y.spec.ts` | testsuite-webui-browser（delta）「主题与键盘关键旅程」 |
| React 响应式与可访问性旅程 | 导航轨尺寸与浮层 | rail resize by keyboard persists across reload | `react-responsive-a11y.spec.ts` | 蓝图 §3 导航轨 240–360px 可调、split-persist |
| React 响应式与可访问性旅程 | 导航轨尺寸与浮层 | 768 rail is a 56px icon gutter whose labels fly out without reflow | `react-responsive-a11y.spec.ts` | 蓝图 §3 768 图标轨 + hover/focus 浮层 |
| React 响应式与可访问性旅程 | 横向溢出矩阵 | key pages never scroll horizontally at 375/768/1024/1440 | `react-responsive-a11y.spec.ts` | testsuite-webui-browser（delta）「窄屏关键旅程」 |

本轮实测：`react-workbench` 11/11、`react-responsive-a11y` 10/10 按断言执行（21 条
全绿，无 `test.fail()` 残留）。日志 `/tmp/sebas-react-antd-review3/`。实现偏差与
收敛记录见 `journey-migration-matrix.md` §6。

**账本已知滞后（如实登记，不是本轮缩面）**：本表仍缺 16 个基线 spec 的树形
行——`agents-slots`、`core-freeze-pending-ack`、`empty-turn-notice`、
`parallel-approval-routing`、`project-focus-reconcile`、
`qa-round14`、`qa-round6-row-name`、`qa-round8-native`、`qa-round8-transcript-scroll`、
`qa-round8`、`singleprocess-dead-core`、`skills`、`slash-commands`、
`tool-call-fold`、`unread-seam`、`usage`。这些 spec 在单进程装配下运行；把剩余
旅程逐条回填本表，是后续账本维护的未完成项（矩阵 §4/§7 同源记录；
agents-gate/provider-gate/services 等二期用例已随 5.3 删除；auth/RBAC 六个
spec 已由 restore-webui-auth 回归，见「鉴权装配」）。

#### 鉴权装配（restore-webui-auth）

> 三套装配由 `invoke testsuite-webui --case auth|react-auth|token` 驱动：auth
> （沙箱 9898 + Vite 5286）、react-auth（9892 + Vite 5289）、token（9891，后端
> 直出、无 Vite）。`playwright.config.ts` / `playwright.react.config.ts` 以
> `testIgnore` 排除这六个 spec，默认链（main 170 / react 26）不收；`auth-off.spec.ts`
> 留在默认链（auth 未配 = 直达）。实测：auth 25 passed、token 7 passed、
> react-auth 6 passed，三套沙箱均自清理。逐条用例的树形行待后续回填（与上方
> 「账本已知滞后」同源），此处按 spec 文件登记覆盖面与锚点。

| 大功能 | 子功能 | 用例数 | spec 文件 | 锚点 |
|---|---|---|---|---|
| 鉴权门与登录闭环 | 未认证门、`/api/auth/me` 恒 200、登录 / 登出、禁用账号统一 401、cookie 属性、限速 429 与衰减 | 8 | `auth.spec.ts` | webui「登录、登出与身份端点」、webui-user-management「会话绑定用户」 |
| 用户管理面 | 建用户 / 撞名 409 / 弱密码前端拦截 / 改角色 / 禁用启用 / 删除 / 自我保护 / 第二个 root / 改密踢会话 | 11 | `users-admin.spec.ts` | webui-user-management「用户管理（root 专用）」 |
| 角色执法（浏览器半边） | viewer 只读 + 服务端 403、member 控制面 | 4 | `qa-round14-rbac.spec.ts` | webui-user-management「RBAC 角色与权限执法」 |
| WS 鉴权 | 未认证 `/ws` 401 且无重连噪音；已登录 101 + 实时回复 | 2 | `qa-round7-ws-auth.spec.ts` | webui-ws-rpc「鉴权与连接姿态不变」 |
| React 鉴权旅程 | 深链落登录门、错密原地拒绝、登录后回落深链、cookie 跨重载、viewer 入口裁剪 + 服务端 403、root 名册读面无口令材料 | 6 | `react-auth.spec.ts` | testsuite-webui-browser「鉴权旅程重新纳入套件」 |
| token 模式 | 未认证提示页、错 token 401、`/?token=` 换 cookie 且 token 从 URL 消失、Bearer 呈递、`/ws` 的 `?token=` 与 cookie、用户面 404、设置面无用户分区 | 7 | `token.spec.ts` | webui「Token 模式」 |

| 大功能 | 子功能 | 用例名 | spec 文件 | 锚点 |
|---|---|---|---|---|
| 工作台首屏 | 首屏结构与 reachability | renders rail, composer and honest reachability | `first-paint.spec.ts` | 工作台、项目与会话管理面旅程「首屏与 reachability」 |
| agent 对话覆盖 | 首回合往返与重载恢复 | composer submit → reply → done → reload restores | `session-roundtrip.spec.ts` | agent 对话覆盖「首回合往返」、会话核心旅程「重载恢复」 |
| agent 对话覆盖 | 流式分批 | chunks arrive in batches and the turn converges to done | `streaming.spec.ts` | agent 对话覆盖「流式分批渲染」⁸（聚合半边：服务端 API oracle 轮询 5 个 chunk 条目 + 回合结束后 DOM 一气泡） |
| agent 对话覆盖 | 流式分批 | incremental reply text reaches the DOM while the turn is still running | `conversation-streaming.spec.ts` | agent 对话覆盖「流式分批渲染」⁸（实时半边：placeholder + composer 提交，50ms 轮询 DOM 与 `status_slug`，DOM 有增量正文时会话仍 running；`retries: 0` 零固定 sleep） |
| agent 对话覆盖 | 流式分批 | incremental reply text reaches the DOM while the turn is still running | `conversation-streaming.spec.ts` | live-turn-stream「text streams during a turn」（结算切换半边，add-acp-stream-approval-journeys delta⁹：同一用例增强——回合进行中末尾正文以 live-tail 纯文本上屏（`div.body.text-live`），回合结算后同一正文转 markdown 渲染（`<p>`）、live-tail 形态消失、拼接与流式前缀一致且每段只出现一次；保留原中途断言与 `retries: 0`） |
| 工作台首屏 | 长文本布局（fix-webui-qa-round7）| 2100+ 字符无空格消息不撑破面板；主题切换与重进入复断言 | `qa-round7-transcript-layout.spec.ts` | agent-workbench「转录任意内容不破坏布局」（无空格超长文本 scenario） |
| 工作台首屏 | 长文本布局（fix-webui-qa-round7）| 宽 GFM 表格块级横滚、pre 滚动语义不回退、CJK 长句折行不撑破 | `qa-round7-transcript-layout.spec.ts` | agent-workbench「转录任意内容不破坏布局」（GFM 表格横滚 scenario + pre 不回退 + CJK 半边） |
| 会话面 | 会话级用量（add-webui-round7-gaps）| one turn shows non-zero totals, a second turn grows them | `session-usage.spec.ts` | usage-statistics「会话级 token 用量可见」（claude 会话累计增长场景）|
| 会话面 | 会话级用量（add-webui-round7-gaps）| fakeacp 未上报如实呈现（「未上报 token」，不以 0 冒充）| `session-usage.spec.ts` | usage-statistics「会话级 token 用量可见」（未上报如实呈现场景）|
| 工作台首屏 | 单进程 core 死亡（原连接徽标三态）| core 死亡：ws-down 横幅 + rail 不可达 + 提交 NetworkError 内显且草稿保留 | `singleprocess-dead-core.spec.ts` | agent-workbench「core 连接状态常驻指示」（单进程载体：唯一进程死亡 → 横幅/不可达；健康低调与帧翻转由前端 `app-shell.test.ts` 单测承载）|
| 项目管理 | 目录选择器建目录（add-webui-round7-gaps）| 边界内建目录成功：树内即时可见、可进入、可用于项目注册 | `folder-picker-mkdir.spec.ts` | webui/projects「目录选择器可新建子目录」（边界内成功场景）|
| 项目管理 | 目录选择器建目录（add-webui-round7-gaps）| 非法名类型化拒绝；越界父目录 API oracle 400（树被 browse-dirs 边界圈死即 fail-closed 本意）| `folder-picker-mkdir.spec.ts` | webui/projects「目录选择器可新建子目录」（越界与非法名被拒场景）|
| agent 对话覆盖 | 过程折叠：thinking 呈现 | thinking/正文交替回合：thinking 进默认收起的过程折叠、正文独立按序，结算后顺序与内容不丢失 | `thinking-process-fold.spec.ts` | agent-workbench「process folds interleave in arrival order」+「folds stay collapsed with a live summary while streaming」（add-acp-stream-approval-journeys delta⁹：沙箱第四驱动 agent `[acp.agents.claude-thinking]`（ACP 桩 `fake-acp-agent --scenario thinking --slow-ms 800`）真链路——两段 thinking 各成默认收起的过程折叠、正文 run 独立于折叠之外按序（fold→text→fold→text）、结算后展开折叠内容不丢失；与 native 侧 test/thinking 有意双载体） |
| agent 对话覆盖 | 多轮连续 | 4.1 two consecutive rounds append in order and survive reload | `dialog.spec.ts` | agent 对话覆盖「同会话多轮连续」 |
| agent 对话覆盖 | 输入守卫 | 4.2 empty and blank input creates no turn, session stays usable | `dialog.spec.ts` | agent 对话覆盖「composer 输入守卫」 |
| agent 对话覆盖 | 输入守卫 | 4.2 special-char long text round-trips without loss or console errors | `dialog.spec.ts` | agent 对话覆盖「composer 输入守卫」 |
| agent 对话覆盖 | 错误诚实呈现 | refuse — non-terminal: session survives, next message works | `errors.spec.ts` | 会话核心旅程「错误呈现」 |
| agent 对话覆盖 | 错误诚实呈现 | crash — honest death: row retires to dormant, transcript retained, no fabricated success | `errors.spec.ts` | 会话核心旅程「错误呈现」（round4 1.2 retire-to-record 语义：行留存 dormant、转录含死前帧与 error 条目、无假成功；round6 改写钉新契约） |
| agent 对话覆盖 | spawn 失败内显 | spawn failure inline: error event in transcript, session stays as spawn-failed | `errors.spec.ts` | webui「web_spawn 失败的立即内显」（fail-fast-on-startup-errors）；聚焦触发的 activate 会重排 SpawnFailed 致转录换址（sebas-il7s），旅程暂以 route 拦截 stabilize，产品修复后移除 |
| 审批卡片旅程 | 拒绝路径 | deny path — refusal semantics, turn completes | `permission.spec.ts` | 审批卡片旅程「拒绝路径」 |
| 审批卡片旅程 | 单次允许路径 | allow-once path — allowed semantics, turn completes | `permission.spec.ts` | 审批卡片旅程「单次允许路径」 |
| 审批卡片旅程 | 会话级允许 | allow-session path — session switches to auto mode, follow-up is no longer gated | `permission.spec.ts` | 审批卡片旅程「会话级允许」 |
| 项目管理覆盖 | 增删 | add via project dialog appears in rail; removed project disappears | `projects.spec.ts` | 项目管理覆盖「项目增删」 |
| 项目管理覆盖 | 异常拒绝 | 1.1 illegal path 400, duplicate 409, removal persists across reload | `projects.spec.ts` | 项目管理覆盖「项目异常拒绝」 |
| 项目管理覆盖 | 排序与持久化 | 1.2 reorder persists; branch probe drives state, rail hides the branch name (D8) | `projects.spec.ts` | 项目管理覆盖「项目排序与分支呈现」（rail-declutter-unread 改写：分支名不再上 rail） |
| 项目管理覆盖 | 增删 | … menu removal: blocked while live sessions exist, precheck and typed rejection agree | `projects.spec.ts` | project-session-actions「Project removal from the rail」removal-blocked/rejection scenarios（rail-declutter-unread） |
| 项目管理覆盖 | 选择器交互 | P1 tree expand, click-select fills path, submit lands in rail | `projects.spec.ts` | 项目管理覆盖「folder-picker 树展开点选回填」 |
| 项目管理覆盖 | 选择器交互 | P2 empty path disables submit; missing path errors inline, dialog stays | `projects.spec.ts` | 项目管理覆盖「选择器空路径与非法路径」 |
| 会话管理 | close 与 archive | close removes the session from the active list | `session-mgmt.spec.ts` | 会话管理覆盖「close 与 archive」 |
| 会话管理 | close 与 archive | archive hides from list, shows in History | `session-mgmt.spec.ts` | 会话管理覆盖「close 与 archive」 |
| 会话管理 | 深链与退役路径 | deep link renders the session via SPA fallback; /settings redirects to / | `session-mgmt.spec.ts` | 会话管理覆盖「深链与退役路径」 |
| 会话管理 | claude 芯片在场诚实形态（原「模型面诚实缺省」随 claude 自报模型面退役）| model surface honest default — the claude chip renders the observed current, never the placeholder | `session-mgmt.spec.ts` | 工作台、项目与会话管理面旅程「模型面诚实缺省」（workbench-composer-input-polish 改写：chip 在场 + 误导占位不得出现；无模型诚实缺省由前端单测 + 无 configOptions 通用 ACP 承载）|
| 会话管理 | close 与 archive | History lists newly archived sessions newest-first (rail-declutter-unread D7) | `session-mgmt.spec.ts` | project-session-actions「History is sorted newest-first」（rail-declutter-unread） |
| 未读徽标 | 真实回复点亮与聚焦清零 | a reply to an unfocused session lights the badge; focusing clears it and parks the anchor | `unread-badge.spec.ts` | session-unread-badge「new reply on an unfocused session」「focusing the session clears the badge」「first visit shows no unread」（rail-declutter-unread，跨层旅程：ACP 桩完整回复 → API `msg_count` 投影 → 徽标免刷新亮起 → 聚焦清零且锚落 localStorage） |
| 未读徽标 | 聚焦到达与重复聚焦 | focused arrivals never badge; repeated same-session clicks keep it cleared | `unread-badge.spec.ts` | session-unread-badge「Streaming arrival into the focused session does not badge」+「Repeated focus keeps the badge cleared」（fix-webui-qa-defects-round3 delta⁷：聚焦 + 可见不点灯且锚被 transcript 贴底真推进——localStorage 佐证，非「抑制遮旧账」；重复同会话点击保持清零。⚠ detail 读取即设焦点的探针纪律见 waitListStatus⁷） |
| 会话管理 | 多会话切换 | 2.1 dual-session switch (rail + deep-link) does not crosstalk | `sessions.spec.ts` | 会话管理覆盖「多会话切换」 |
| 会话管理 | archive 写保护 | 2.2 archive → 400 write-protection → restore unhides honestly | `sessions.spec.ts` | 会话管理覆盖「archive 写保护与 restore 诚实语义」（restore 语义随 fix-webui-qa-defects 翻转为重建会话行，见下行） |
| 会话管理 | 归档恢复重建 | archive → restore: rail row back, transcript intact, History cleared, writable again | `archive-restore.spec.ts` | project-session-actions「restore archived session」+「restore preserves the transcript」（fix-webui-qa-defects delta²：恢复确认弹窗含重建文案、rail 行回原项目、detail 全 N 条、History 清空、首条消息可写） |
| 会话管理 | rail 切换即时聚焦 | 4.2 focusing A and clicking B in the rail renders B within the throttle window, with no other events | `rail-focus.spec.ts` | agent-workbench「rail selection renders the conversation immediately」（fix-webui-qa-defects delta²：switch 后无任何会话事件介入，`sebas:rail-focus` → 节流刷新 → 主区渲染 B） |
| 审批卡片旅程 | 审批读模型恢复 | reload rebuilds the review card from the read model under the same request_id, and deciding clears it for good | `approval-restore.spec.ts` | permission-flow「刷新或重连后仍可取得」+ agent-workbench「刷新后审批面从读模型重建」（fix-webui-approval-restore-and-session-identity delta³：刷新后卡片按同 request_id 重建、唯一决策面、批复后读模型清空、rail waiting 投影） |
| 审批卡片旅程 | 并行工具调用：卡片各自独立（ACP 桩） | parallel 触发词：两个 tool_use 各自一张卡（独立 request_id / 工具名 / 参数），逐一决策后回合推进、两工具结果呈现 | `parallel-permissions.spec.ts` | permission-flow「Parallel tool calls each get their own request id」（add-acp-stream-approval-journeys delta⁹，**ACP 桩侧载体**：`claude` 档 + `parallel` 触发词——桩在一个回合里经 `join!` 连发两条 `session/request_permission`（并发在飞），各自 request_id / 工具名 / 参数；与 native 侧 `test-model-scenarios.spec.ts` 的 `test/tools-parallel` 有意双载体、互不替代。断言「各自独立泊车与决策、逐一决策后回合推进、两工具结果呈现」，不写死卡片顺序；桩侧并发与 wire 契约由进程级 `parallel_scenario_parks_each_approval_and_settles_the_turn` 钉死）。**native 侧（own-sebas-agent 5d-3 恢复并跑绿）**：内核按破坏面门控——`bash` + 目标已存在的 `write`/`edit` 各开一张卡，只读 `read`/`glob`/`grep` 不出卡；断言卡面工具名非空、`pre` 含 JSON、泊车读模型 `request_id` 非空且互异、逐张决策后该 id 从泊车消失而其余原样留存、回合末泊车清空并推进到 `test provider: tool loop complete.` |
| 审批卡片旅程 | 相位对账与挂载去重 | waiting-phase empty pull backs off and retries until the card lands without any phase change (round3 7.1) | `approval-reconcile.spec.ts` | fix-webui-qa-defects-round3 tasks 7.1⁷（无 delta scenario，task 级验收）：route 模拟「拉取先于落库」——waiting 下 ≥2 次扑空拉取证明退避环在转，放行后 ≤4s 免刷新免相位翻转补卡（sessionPhase 钉在 waiting、reload 探针）。实施期曾发现 detail 投影缺泊车合并把 sessionPhase 遮成 working（当时以 fulfill detail 舞台绕行上报）；实现修复（api.rs detail 补 `with_parked_approvals`，与 session_phase_frame 同款）落地后已拆舞台直跑真实投影 |
| 审批卡片旅程 | 相位对账与挂载去重 | mount and session switch pull the approvals read model exactly once (round3 7.2) | `approval-reconcile.spec.ts` | fix-webui-qa-defects-round3 tasks 7.2⁷（无 delta scenario，task 级验收）：rail 切换与冷深链各恰好一次 approvals GET 且卡片照常从读模型重建（挂载期三路并发收敛为单次请求，pullSeq 防陈旧语义不回归） |
| 停止收尾 | 回合被停止条目 | stopping a streaming turn appends the stop entry, resets the control, and stays settled across reloads | `stop-settle.spec.ts` | agent-workbench「停止后 transcript 有停止条目」+「刷新后不复活在飞状态」（同上 delta³：错误类停止条目、控件复位、reload 稳定、会话存活可继续） |
| 停止收尾 | 停止释放泊车审批 | stopping a parked turn releases the approval fail-closed: read model drains, late decision is rejected, stop entry lands | `stop-settle.spec.ts` | permission-flow「停止回复清空未决审批」+「释放的请求不可再批复」（同上 delta³：读模型清空、迟到批复 404、卡面 expired、turn_engaged 复位） |
| 停止收尾 | 泊车审批态下停止控件可点 | parked: stop control is unobstructed by the composer input and a plain click lands | `stop-reachability.spec.ts` | agent-workbench「停止控件随回合结算消失」+ permission-flow「停止回复清空未决审批」（round6 GUI 验收固化：泊车卡挤压 composer 时 textarea 盒体不得溢出 `.input-wrap` 遮挡停止控件——几何断言 + 无 force 点击生效；修复为 36px 地板从 wa-textarea 挪到 .input-wrap） |
| 停止收尾 | 流式中经 UI 取消（sebas 载体） | test/long 流式期间经 composer 停止：流停在半截、取消以中性 notice 如实呈现（无 error 面）、控件复位，同一会话随后可再跑完新回合 | `test-model-scenarios.spec.ts` | testsuite-webui-browser「test 场景驱动的浏览器呈现覆盖」→「流式中经 UI 取消」（sebas 通路半边；ACP 半边 = `stop-settle.spec.ts`，双载体互不替代） |
| 会话管理 | 聚焦联动与展开持久 | rail switch and creation landing drive the project title; project-row clicks stay independent | `rail-expand.spec.ts` | agent-workbench「rail 切换会话后项目标题跟随」+「项目行点击仍独立生效」（同上 delta³：`sebas:project-follow` 反投影 shell selectedPath，rail 点击/新建落地均跟随） |
| 会话管理 | 聚焦联动与展开持久 | expansion persists across reloads; the focused project defaults to expanded with no record | `rail-expand.spec.ts` | agent-workbench「展开状态跨刷新保持」+「聚焦会话所在项目缺省展开」（同上 delta³：`sebas.rail-expanded` 持久、聚焦缺省展开并物化、无操作不自行收起） |
| 会话管理 | 聚焦联动与展开持久 | deep link lands the focused session project in the main title, never 「未选择项目」 | `rail-expand.spec.ts` | agent-workbench「rail 切换会话后项目标题跟随」深链/刷新直达半边（fix-webui-qa-defects-round3 tasks 4.2/6.3⁷：detail 先于 projects.list 落地的竞态不再把标题钉死在「未选择项目」，冷加载与刷新双查） |
| 会话管理 | 行重命名 | label takes precedence over the first-prompt preview, survives reloads, and clearing falls back | `session-label.spec.ts` | project-session-actions「operator label takes precedence」+「renaming from the rail」（同上 delta³：rail … 菜单改名就地生效、对话框同源命名、清空回退首条 prompt 预览） |
| 会话管理 | 行重命名 | a label write through the API flips the rail row live, without a reload (round5 C) | `session-label.spec.ts` | project-session-actions「label writes through any path update the row live」（fix-webui-qa-defects-round5 delta⁷：API 写 label → session.updated 帧 → rail 400ms 防抖重取就地翻名，≤3s 窗口钉死帧链路、清空同形，reload 探针免刷新） |
| 会话管理 | 行菜单可达性 | closed row menus expose no menu items to the a11y tree; open ones do | `row-menu-a11y.spec.ts` | project-session-actions「renaming from the rail」（fix-webui-qa-defects-round5 tasks 4.1⁷：`wa-dropdown:not([open]) wa-dropdown-item { display:none }`，ariaSnapshot 关闭态无「重命名/归档/移除项目」、会话行与项目行展开态在场、Escape 再收） |
| 会话管理 | 归档恢复身份 | archived→restored keeps agent_kind, mode and the model catalog; legacy entries fall back honestly | `archive-identity.spec.ts` | project-session-actions「恢复保留 agent 身份与模型面」+「旧归档条目如实回退」（同上 delta³：fakeacp+ask 身份四项随归档→恢复原样带回、头部如实显示；旧档 strip 身份后 default agent 回退） |
| 项目管理覆盖 | 越界禁用原因 | out-of-root and missing paths state their reason with submit disabled; a valid path enables it | `add-scope-reason.spec.ts` | workspace-root「手填越界路径给出禁用原因」（同上 delta³：越界/不存在各给原因、提交保持禁用、合法路径恢复可用；本树全量主套件复跑已绿，阻塞注记作废） |
| 工作台首屏 | 图标本地化 | blocking the icon CDN changes nothing: zero CDN requests, local /icons assets, icons still render | `icons-local.spec.ts` | fix-webui-approval-restore-and-session-identity tasks 5.4（无 delta scenario：阻断 ka-f.fontawesome.com 零请求 + wa-icon 资源同源 /icons；本树全量主套件复跑已绿，阻塞注记作废） |
| 模型管理覆盖 | 有模型面的正向切换（acp:fakeacp）| set_session_model happy path — POST ok-model → ModelChanged → current_model 同步 + 选择器呈现；bad-model typed rejection 会话存活、current_model 不变 | `models.spec.ts` | acp-model-selection「会话模型清单暴露」+「set_config_option 换模型」（own-sebas-agent 5.4：claude 别名表退役，模型面 = agent 自报 `configOptions`；fakeacp 档通告 `bad-model,ok-model` 并拒绝 `bad-model`）|
| 模型管理覆盖 | UI 模型切换下一回合生效（sebas 载体） | test/text 首回合纯文本 → composer 切到 test/tool-use → 下一回合弹审批卡（bash + `mkdir -p .sebas-probe`），前后回合各留其呈现形状（切换前无折叠无徽章，切换后带 turn-model 徽章） | `test-model-scenarios.spec.ts` | testsuite-webui-browser「test 场景驱动的浏览器呈现覆盖」→「UI 模型切换下一回合生效」（后半句「新场景行为生效」只有 sebas 通路可证：ACP 载体的切换只改 configOption） |
| 模型管理覆盖 | settings provider 抓取 + 模型 id 编辑 | 3.2 providers are editable: the model id list persists; browsing stays probe-free | `models.spec.ts` | webui「Provider management page」（redesign-provider-models-settings）|
| 模型管理覆盖 | settings provider 抓取 + 模型 id 编辑 | editor fetch replaces the draft wholesale, storage moves only on save; cancel discards | `models.spec.ts` | webui「Fetch models from the provider's official base URL」 |
| 模型管理覆盖 | settings provider 抓取 + 模型 id 编辑 | a fetched-and-saved model face reaches the creation dialog without a restart | `models.spec.ts` | webui「Fetch models…」+ agent-workbench「Model selector offers the backend catalog before any session」reflected-without-restart（revamp-settings-nav-and-models-editor；设置编辑器抓取→保存→创建对话框同页免刷新可读的接缝旅程） |
| 模型管理覆盖 | settings provider 抓取 + 模型 id 编辑 | a row without a base URL cannot be created — the API refuses with a typed 400 | `models.spec.ts` | provider-management「Provider CRUD forms」（缺 `base_url` 的类型化拒绝，面内无该行）|
| agent 绑定不可变 | 锁定提示 | detail head shows the bound agent with the lock affordance | `models.spec.ts` | agent-workbench「Session agent binding is immutable」 |
| 设置面 ¹ | 只读呈现 | S2 about table matches /api/about truth | `settings.spec.ts` | 设置面只读呈现覆盖「只读分区与 API 对账」¹ |
| 设置面 ¹ | 只读呈现 | S3 env table renders placeholder semantics under Env Vars | `settings.spec.ts` | 设置面只读呈现覆盖「只读分区与 API 对账」¹ |
| 设置面 ¹ | 分区导航 IA | nav order Generic→Appearance→Services→Models→Env Vars→About(pinned), default focus, memory, stale-value fallback | `settings.spec.ts` | webui「设置弹窗分区与缺省首项」：缺省聚焦 Generic 分区／历史记忆恢复上次分区／缺省聚焦 Settings 分区（旧值回退）／分区顺序与 About 压底（revamp-settings-nav-and-models-editor） |
| 设置面 ¹ | 写降级 | S4 defaults read parity; set/clear default persists through the write routes | `settings.spec.ts` | provider-management「Set default provider and model from the page」¹ |
| 设置面 ¹ | 写降级 | S5a create/edit journeys persist through the core store (three-field item) | `settings.spec.ts` | webui「Provider management page」（core store 持久化）¹ |
| 设置面 ¹ | 写降级 | S5b delete persists; malformed items are refused with typed 400s | `settings.spec.ts` | webui「Provider management page」+ provider-management「Provider CRUD forms」（未知字段 / 缺 base_url / 空 models 的类型化拒绝）¹ |
| 对话视图 | 两侧交替 | submissions and replies alternate in order across several turns | `conversation.spec.ts` | agent-workbench「Workbench renders the focused session as a conversation」 |
| 对话视图 | 工具组展开 | the gated tool call renders as the turn tool group and expands | `conversation.spec.ts` | 同上（tool 组不混排 scenario）|
| 对话视图 | 就地聚焦 | rail click focuses the session in place on the workbench | `conversation.spec.ts` | agent-workbench「Workbench is the single conversation surface」 |
| 对话视图 | 模型两级选择 | creation mode offers provider → model from the Settings catalog; empty catalog is stated honestly | `conversation.spec.ts` | agent-workbench「Model selector offers the backend catalog before any session」 |
| agent mode 选择 | composer 模式下拉形态 | composer mode dropdown options stay single-line (round3 6.2) | `mode.spec.ts` | fix-webui-qa-defects-round3 tasks 4.1/6.2⁷（无 delta scenario，task 级验收）：展开真实下拉量测五选项盒高度 <40px（单行 ≈26px 量级，折行 ≥2×行高必越线）+ label part computed white-space:nowrap（shadow 内样式表命中证据——4.1 的 document 级规则够不到组件 shadow 树，agent 下拉当时的单行是短文案假阳性） |
| 待执行堆叠区 | 忙中提交上栈 | busy-time submission rides the stack, survives refresh, and archive names the loss | `pending-stack.spec.ts` | agent-workbench「Pending submissions stack above the composer」+「Rail session close entry」 |
| 待执行堆叠区 | 确定性拒绝可见 | deterministic rejection of a removal surfaces a low-severity notice naming the entry | `pending-stack.spec.ts` | agent-workbench「Pending submissions stack above the composer」rejection 两级反馈（fix-pending-queue-liveness 3.3：拦截 remove → 404 类型化拒绝 → warn 通知点名条目与原因 + 对账） |
| 待执行堆叠区 | 队列管理面 | move up and remove ride the composite to the hosting backend; queue and API agree (round5 A) | `pending-stack.spec.ts` | agent-workbench「Pending submissions stack above the composer」+ session-lifecycle「Pending submissions 可观察可管理」（fix-webui-qa-defects-round5 delta⁷：单进程宿主形态下 GUI 点「上移/移除」→ 复合后端按 key 转发，队尾相对序换位与条目消失经 GET pending 全量对账、GUI 行序一致） |
| 分级通知层 | error toast 寿命 | an error toast auto-dismisses after ~8s without manual closing | `error-toast.spec.ts` | webui「error 默认自动消失且参与挤占」的寿命半边（fix-webui-qa-defects-round5 delta⁷：真实 error 生产者 = 归档恢复失败上报，restore 注入 404 → toast 出现、2s 驻留、≈8s 自动消失（8–20s 断言窗），全程无手动关闭；挤占半边由 notify/notice-layer 单测承载。本套件无时钟 fake 惯例，WS 驱动的 Lit 应用挂 fake clock 会误伤重连/节流计时器——8s 真实等待） |
| 模型管理覆盖 | 有模型面的正向切换（acp:fakeacp） | set_session_model happy path — POST ok-model → ModelChanged → current_model 同步 + 选择器呈现 | `models.spec.ts` | webui「set_session_model happy-path via webui」（cover-core-channel-test-gaps B2.2）⁶ |
| 模型管理覆盖 | 有模型面的正向切换（acp:fakeacp） | set_session_model rejects unknown model — typed rejection 到达但 webui 无内联错误面（observed product gap），会话存活、current_model 不变 | `models.spec.ts` | webui「set_session_model rejects unknown model」（cover B2.2）⁶ |
| 工作台首屏 | 转录直播态与超宽内容（fix-webui-qa-round10） | 宽表回合在场时流式回合（会话仍 running 时采样）：转录容器 scrollWidth 钉在布局宽（不再出现数千 px 隐藏溢出）、直播条目非零布局盒；结算后宽表在条目内层横滚 + computed `scrollbar-width:thin` + 影子样式 `::-webkit-scrollbar` 可见滚动条 | `qa-round10.spec.ts` | agent-workbench「Live transcript never blank-paints」+「Oversized content stays inside the transcript container」（布局/DOM 半边；绘制级截图复核属 GUI 验收） |
| 工作台首屏 | rail 历史徽章（fix-webui-qa-round10） | 历史组头计数徽章 === GET /api/sessions 的 `total_sessions`（会话页统计同源）；建会话 +1、关闭回落，全程免整页 reload（WS/轮询刷新通道） | `qa-round10.spec.ts` | agent-workbench「Rail history badge reflects live session counts」（Badge tracks session creation scenario 的浏览器半边） |
| 模型管理覆盖 | composer 模型切换的类型化拒绝（fix-webui-qa-round10，acp:fakeacp） | composer 菜单切 ok-model 成功（current_model + 芯片跟服务端真值）→ 再选 bad-model：切换真实下发、类型化拒绝（含「模型未变」稳定标记）上屏、current_model 与芯片回退会话有效模型 | `qa-round10.spec.ts` | acp-model-selection「Composer picking a reject-listed model surfaces the typed rejection」两 scenario 的 **composer UI 半边**（models.spec 既有两例走 API 直调，不点菜单） |

> 本账本只登记单进程载体的浏览器面。设置面 S1（Services）/S6（裸 core 降级）
> 随 router/watchdog 监督面移入二期草稿，detached 双进程审批同样移出，不再在本表
> 登记；登录 / 免登录 / token 三态已回归（见「鉴权装配」），首启 root 不恢复
> （产品无设置页）；S2–S5 只读/写降级锚点仍按下表。
> conversation.spec.ts / pending-stack.spec.ts 为本期新增 spec。

> ⁶ cover-core-channel-test-gaps（2026-09-08）：模型面两例在册；沙箱 harness 新增
> `[acp.agents.fakeacp]`（generic-ACP 驱动 + `sebas-acp` 的 fake-acp-agent，通告
> bad-model/ok-model 且拒绝 bad-model）。observed product gap：generic-ACP 驱动不产
> `Finished`（会话停留 working）且 agent 级 non-terminal Error 在 webui 无渲染面——
> 用例按可观测契约断言（无假成功），缺口待后续。

> ¹ 设置面（S2–S4）的锚点指向尚未归档的 change `expand-webui-e2e-settings` 的 delta
> scenario（该 change 尚未同步进主 spec，主 spec 暂无设置面 requirement）；S5a/S5b 的
> provider 写 503 语义已由主 spec `模型管理覆盖`「settings provider 只读」吸收，故锚到
> 主 spec；「分区导航 IA」行锚到工作树 change `revamp-settings-nav-and-models-editor`
> 的 delta scenario。会话核心旅程的「首回合往返」「流式分批渲染」与 `agent 对话覆盖` 同名
> scenario 文本相同（工作台旅程的「项目增删」「close 与 archive」「深链与退役路径」
> 同理），经上表 tree 侧行同源锚定。harness 级 scenario（沙箱装配：启动即隔离 /
> 成功退出清理 / 失败保留现场；一键入口：一键运行 / 单旅程过滤 / 渐进补用例不改入口 /
> 顶层裸 test 拒绝）由入口机制承担，均不设单用例行。
>
> ³ 审批读模型恢复 / 停止收尾 / 聚焦联动与展开持久 / 行重命名 / 归档恢复身份 /
> 越界禁用原因各行的锚点指向尚未归档的 change
> `fix-webui-approval-restore-and-session-identity` 的 delta scenario（2026-09-19
> review/e2e 阶段补齐）；同步主 spec 时随该 change 归档一并落锚。其中
> add-scope-reason 与 icons-local 两旅程当前被两个既有实现缺陷阻塞（Add project
> 手填路径 @input 绑定失效；`/icons/{*path}` 路由漏拼 `icons/` 前缀），旅程本身
> 即缺陷的回归钉，修复后应转绿。
>
> 旅程加固波（2026-09-11，交付终验前）：新增 4 例——未读徽标跨层旅程
> （`unread-badge.spec.ts` 新 spec）、History 倒序浏览器旅程（`session-mgmt.spec.ts`）、
> 设置分区导航 IA 旅程（`settings.spec.ts`）、编辑器抓取→保存→创建对话框接缝旅程
> （`models.spec.ts`）。
>
> ⁷ round3/round5 QA 缺陷收尾补测（2026-09-20）：新增 9 例——聚焦到达不点灯与
> 重复聚焦（`unread-badge.spec.ts`）、深链项目标题（`rail-expand.spec.ts`）、
> composer 模式下拉单行（`mode.spec.ts`）、waiting 相位对账退避 + 挂载期拉取
> 去重（`approval-reconcile.spec.ts` 新 spec）、队列管理面复合转发（
> `pending-stack.spec.ts`）、API 写 label 行名即时翻新（`session-label.spec.ts`）、
> 行菜单 a11y（`row-menu-a11y.spec.ts` 新 spec）、error toast 8s 寿命
> （`error-toast.spec.ts` 新 spec）。锚点指向尚未归档的 change
> `fix-webui-qa-defects-round3` / `fix-webui-qa-defects-round5` 的 delta scenario
> 与任务级验收；同步主 spec 时随归档一并落锚。
> 同源测试纪律（waitListStatus）：detail 读取（GET /api/sessions/{key}）即设
> 服务端焦点（api.rs「Reading the detail focuses this session」）——聚焦敏感旅程
> 在点击聚焦后轮询详情会把焦点偷回被观测会话（unread-badge 原用例曾因此假红，
> 测试自己的探针流量成了焦点小偷）；聚焦敏感段一律走列表轮询。
> 同批上报实现缺口（round3 7.1 review 补口，已修复落地）：detail 投影
> （GET /api/sessions/{key}）缺 `with_parked_approvals` 合并（api.rs，列表/相位帧/
> summary 在 review 3c 补过）——泊车期间 detail 说 working，dashboard 据此喂
> review-card 的 sessionPhase，round3 7.1 的 waiting 退避在默认形态下被 detail
> 遮死。修复（detail 补同款 remote 二选一合并）落地前 approval-reconcile 7.1 以
> fulfill detail 的舞台绕行，落地后已拆舞台直跑真实投影。
>
> ⁸ add-conversation-streaming-journey（2026-09-22）：对话流实时性从「服务端 API
> 瞬态」升级为「浏览器 DOM 中途硬断言」。`streaming.spec.ts` 保留其**聚合口径**
> （多 chunk 合并为一气泡 + 回合结束收敛，API 为主 oracle）；新增
> `conversation-streaming.spec.ts` 承担**实时口径**——沙箱第三驱动 agent
> `[acp.agents.claude-stream]`（fake-claude `--delta-gap-ms 500`，帧间静默
> < driver 控制探针的 1.5s 应答预算）确定性构造「回合进行中」窗口，用例建
> placeholder → 深链 → composer 提交 → 50ms 轮询 focused conversation 的 DOM 与
> 服务端 `status_slug`，断言「增量正文已上屏」发生在会话进入终态之前，再收敛
> done；该 spec 局部 `retries: 0`、零固定 sleep。两份用例职责分离、同锚
> `agent 对话覆盖「流式分批渲染」`。实施实测时间线（`drip` 触发）：DOM 增量正文
> +22ms 上屏（status=working，文本仅 `drip0`）vs done +1310ms——上屏早于终态
> 约 1.29s，且是部分正文。
>
> 进程级半边补测（`tests/testsuite_e2e_test.rs`，不入浏览器套件）：
> `claude_delta_gap_spreads_ws_frame_arrivals_over_time`（drip + `--delta-gap-ms 700`：
> webui `/ws` 的 `turn.append` 到达时刻随时间散开——首末 content 帧到达差 ≥0.5s，
> 且回合照常收敛 Done，坐实 spec「间隔落在挂起探测预算内」）与
> `claude_delta_gap_spaces_the_default_scenario_deltas`（默认场景两段文本在 700ms
> 间隔下必落**两个**独立帧；N=0 时两段背靠背并成一帧，故该判据把「flag 生效 vs
> 缺省」钉死）。二者与浏览器 DOM 用例互补：浏览器证「回合中 DOM 已上屏」，进程级
> 证「帧本身就是随时间到达的」，与前端渲染管线解耦。
>
> ⁹ add-acp-stream-approval-journeys（2026-09-24，未归档 delta）：ACP 通路补三处真实
> 缺口，全部走**桩侧**（fake-claude）驱动，与 extend-test-model-scenarios 的 router
> `test` 模型/native 侧**有意双载体**（事件生产者与链路不同，互不替代、互不豁免）：
> ① **并行审批卡片**——桩新增 `parallel` 触发词（单回合并发两个 tool_use + 连发两个
> hook_callback），进程级 `parallel_scenario_parks_each_approval_and_settles_the_turn`
> / `parallel_scenario_decision_combinations_map_to_their_own_tool`（allow/allow、
> allow/deny、deny/deny 三组合）/ `parallel_scenario_transcript_shape_is_deterministic_across_runs`
> （两跑形状逐条一致）+ 浏览器 `parallel-permissions.spec.ts`（`claude` 档 + 触发词，
> 零装配改动）。**实施实测偏离 design D3**：cc-agent-sdk 0.1.7 在 hook 回调分发处跨
> await 持回调表锁（`internal/query_full.rs`），第二条 hook_callback 要等第一条决定
> 返回才开始——驱动侧一次只泊一条，两卡**不同时**在读模型；故断言口径为「两个
> request_id 各自独立泊车与决策、逐一推进至终态」，桩侧「连发 / 第二个发出时第一个
> 仍待批」的 wire 契约由 journal（`hook_lines[1] < first_decision`）单独钉死。
> ② **thinking 过程折叠真链路**——沙箱新增 `[acp.agents.claude-thinking]`
> （`--scenario thinking --slow-ms 800`），浏览器 `thinking-process-fold.spec.ts`
> 断言两段 thinking 各成默认收起的过程折叠、正文独立按序（fold→text→fold→text）、
> 结算后展开不丢内容。③ **流式结算切换**——增强既有
> `conversation-streaming.spec.ts`（claude-stream + `drip`，保留原中途断言与
> `retries: 0`）：回合进行中末尾正文为 live-tail 纯文本（`div.body.text-live`），
> 结算后同正文换 markdown 渲染、live-tail 消失、拼接一致且每段只出现一次。锚点行见
> 上表；本 change 不动生产代码（`git status --short` 无 src/frontend 改动）。

原「浏览器级 UI 渲染」豁免条目：workbench 首屏、审批卡片操作、登录页闭环等
浏览器面由本套件覆盖（豁免范围收窄为「飞书端卡片渲染」等其余条目）。

> Settings 语义修正（fix-settings-menu-and-services-semantics）：实施 commit
> `93bdfdc`（projects 增删断言对齐 dashboard basename 渲染、解除 §4.4 blocker 后
> 全量 3 连绿 35/35）；实施清单 `openspec/changes/fix-settings-menu-and-services-semantics/tasks.md`。

## 豁免清单（cause + 替代验证）

| 面 | cause | 替代验证 |
|---|---|---|
| 浏览器级 workbench UI 渲染 | ~~簇 C 另行立项~~ 已由 testsuite-webui-browser 落地（`invoke testsuite-webui`）| `tests/testsuite-webui/` 旅程套件（Playwright + 单进程 `sebas` + `sebas fake-provider` 场景上游 + `fake-acp-agent` 桩）|
| opencode-agent 真实代理 | 需真实 opencode CLI；opt-in 入口 `invoke testsuite-real-agents`（operator 手跑，agent 不代跑） | AcpDriver 抽象层测试 + 进程级 `real_agent_e2e_test`（未跑时如实报「未验证」）|
| 「刷新后约 3 分钟对话框/切换失效窗口」（fix-webui-qa-round6 4.4 现象 A；计入豁免）| 无法稳定复现：修复后构建的探针旅程（Playwright，刷新后 0/20/40/60/90/120/150/180/200s 逐点采样「新建会话对话框打开 + rail 会话切换」）全程无失效点（DEAD WINDOWS: []）；QA 原观测伴随当时环境（旧构建 + 背景标签页 rAF 节流）且「受控重试未能稳定复现」 | 4.2/4.3 的条件渲染修复消除了已定位的吞点击机制（hide 期顶层遮罩）；若再现，用本轮探针方法论（采样点击活性）定位 |
| /goal 等 agent 自广告命令的英文描述（fix-webui-qa-round7 P3 观察①）| agent 侧内容，UI 不翻译不改写（design「按设计」）| 命令面板结构/过滤/补全由 session-slash-commands 既有测试承载 |
| 「对话框无操作自关」残留面（fix-webui-qa-round6 4.4 现象 D；部分修复 + 残余豁免）| 已定位并修一个机制：设置遮罩的 click 重定向误关（面板内子元素在 mousedown→click 之间被 Lit 重渲移除 → click 重定向到遮罩 → target===currentTarget 误判，pointerdown 锚点守卫掐断，单测钉住）。wa-dialog 关闭链自关无法稳定复现（QA 自述「受控重试未能稳定复现」，1～2 次观测）| agent 表单/删除对话框已改条件渲染（open 属性不再翻转，handleOpenChange 竞态面整体消失）；guardedHide 来源守卫全站在位 |

## 缺口清单（未命中且未豁免）

requirement 级残留：**0 条**（四簇复核 2026-12-02 收口）。历史收口留痕：

0b. Project-level default agent（agent-workbench，workbench-agent-wire-fix 引入）—
    已收口：`session_endpoints_test::project_default_agent_follows_last_use`
    （创建即记录/跟随最近一次/项目间互不串/无记录如实空）+ 前端 composer
    `projectDefaultAgent` 预选单测。

历史缺口去向：

1. ~~项目视图工作副本上下文~~（agent-workbench）— 已收口：browser
   `projects.spec.ts` 1.2 断言 API branch 值、rail `.branch` 标签与 TTL 刷新。
2. router 订阅 core provider 数据闭环 — 随 router 能力移入二期草稿出账；
   provider 数据的进程级闭环由 J `provider_governance_journey`（fake-provider
   上游 + `/api/providers` CRUD，断言 fake 上游 journal 的 `x-api-key` / `model`）
   与 `gateway_bff_test` 承接。

## 实施期发现（只记录不顺手修，见 design Non-goals）

1. **（own-sebas-agent 后已消解）~~native 会话状态卡在 Queued~~**：单进程装配下内置 `sebas` 内核自己推进 workbench 相位（回合帧进程内直达）；`src/native_router_bridge.rs` 已删除。相位断言由 E `mode_mid_session_switch`（desired/effective）与 J `builtin_sebas_slot_completes_a_turn_journey` 承接。
2. **（unify-router-process-shape 后已消解）~~`run --router` 忽略 `SEBAS_ROUTER_LISTEN`~~**：内嵌形态删除，router 只以独立进程运行（`[router] listen` 是唯一地址来源）。内置 `sebas` 内核经 provider 注册表在进程内解析端点/凭据（无 env 直连面）；`SEBAS_AGENT_ROUTER_URL` 仅门控共享本地用量账本的落账 sink（`src/agent_backend.rs`）。
3. **（persist-session-map 后已消解）~~会话状态落盘仅在优雅退出~~**：硬杀丢映射的根因是「持久化只发生在关停快照」；映射改为**按变更落库**（projects.db）后，非优雅退出不再丢已提交映射——E `sigkill_committed_session_map_survives_restart` 钉住（杀后库中行完整 + 重启恢复）；Windows 无便携优雅信号不再是恢复正确性的前提。
4. **路由状态已入 SQLite**：`[router] state_file`（sessions.json）不再是重启恢复的活性来源，state store DB（sebas.db）承担持久化——矩阵断言已按此更新。
5. **restore 不复活会话**（二期浏览器旅程发现）：`archive` 先 close（mapping + transcript 丢弃），`restore` 只删归档条目；恢复后详情页如实 404（`sessions.spec.ts` 2.2 已按此诚实语义断言）。与 project-session-actions「History 点击恢复可写」条文不一致，产品语义变更另立项。
6. **无模型会话 set_model 是终态杀伤**（二期浏览器旅程发现）：webui 只投递（200 ok），Claude 驱动以终态 Error 应答 SetModel，会话被拆除（`models.spec.ts` 3.2 已按终态诚实断言）。正向模型切换需驱动模型面（configOptions 透出 + ModelChanged），待另立项。
7. **sebas-agent 内联测试环境依赖**（fail-fast-on-startup-errors 实施期发现）：`cargo test -p sebas-agent` 在 Windows Git Bash 环境下 17 项失败（tools::bash / tools::search / loop_ 等，依赖 POSIX shell 语义）；清理树同样失败（71 passed / 17 failed 前后一致），与 change 无关，属环境缺口。同批发现 `card_stream_e2e_test` 在并行负载下偶发 5s deadline 超时（隔离运行稳定通过）。
8. **（fix-webui-qa-round6 已消解）rail 行名跟随最新 prompt，与「named by the first prompt」字面不符**（旅程加固波 2026-09-11 发现，round6 收口）：rail-declutter-unread delta 要求会话行以「首条用户消息」预览命名，但后端 `emit_turn_card`（sebas-dispatch `engine/mod.rs`）每轮开轮 `card_states.drop` + `seed_card`（新 prompt），`SessionInfo.user_prompt` → `SessionRow.prompt_preview` 投影因此携带**最新**一轮 prompt——首次跟发消息后行名即从首条漂移到最新。前端单测 mock 行数据、既有浏览器用例均为单消息会话，都探不到；`unread-badge.spec.ts` 跨层旅程首次踩中（已按「不依赖行名稳定」改写断言）。倾向视为产品语义决策（最新 prompt 作行名有其 UX 理由），若确认按 spec 字面收口需后端在首条消息后冻结 prompt_preview，另立项。
   **（round6 收口注记）**：fix-webui-qa-round6 2.1 已按 spec 字面收口——首条 prompt 在 seed_card 捕获并随映射持久化（`set_prompt_preview_if_empty`），webui 行投影删除 user_prompt 回退，crash 重生漂移由 E `row_name_stays_anchored_to_the_first_prompt_across_crash_respawn` 钉死（先红后绿）。
9. **users-admin「最后一个启用的 root 受保护」浏览器用例超时**（fix-webui-qa-round7 review 发现）：单跑亦 30s 超时，settings-modal 用户管理流程的既有失败，与本轮改动无关，另案排查；同批 `core-freeze-pending-ack` 需 POSIX 信号（Windows 环境限制，README 已声明 linux-first）。另：ACP 命令通道串行化使「拒绝打断真实运行中回合」的进程级时序不可确定复现（拒绝总在在飞回合 Finished 后到达），该缺陷半边由引擎注入式单测确定性承载；「拒绝后前回合残余输出落进已收尾回合」的 GUI 观感风险记录在案（会话存活、下条消息可用，design 明文接受）。**（restore-webui-auth 已收口）**：用户管理面随登录面回归为 `users-admin.spec.ts` 11 条并全绿（含最后一个启用 root 的保护、自我保护与改密踢会话）；`core-freeze-pending-ack` 的 POSIX 限制与 ACP 时序半边不受影响。
10. **（own-sebas-agent 后已消解）~~`permission_mode_gate::set_mode_auto_silences_the_next_tool_call_without_respawn` 偶发失败~~**（add-webui-round7-gaps 3c 全量时踩中）：基线 `5064c37` worktree 复现（10 连跑内失败），与本轮改动无关——fake 主循环档位更新与测试 hook 计数窗口的既有竞态（hook_callback 计数 `==2` 断言在 fake 自身提前进 bypass tier 时读 to 1）。own-sebas-agent 5.2 后 `permission_mode_gate.rs` 与 fake claude 驱动的 bypass tier 面一并退役（模式经控制面/内核策略门表达），该偶发面不复存在。

## 变更账本（core-set 增删与能力面变更说明）

| 日期 | change | commit | 说明 |
|---|---|---|---|
| 2026-12-10 | provider-model-facts（工作树实施） | 未提交（工作树在 `main`） | provider 条目新增可选第四字段 `model_facts`（`{模型 id: {text, vision, video, context_window, max_output_tokens}}`；只记录与展示、不接内核、不从模型名或本地表推断；`models` 仍是纯 id 数组，三字段写入方零改动，`settings.db` providers 表加 nullable 列靠 diff-sync 补）；新增单模型检查 `POST /api/providers/{name}/check`（角色豁免）与 `POST /api/providers/check-draft`（`settings.manage`）——一次最小 `POST {base_url}/v1/messages`（`max_tokens: 1`、prompt `ping`）同时判定凭据与模型名，结论恒 200 按 `ok`/`auth`/`model`/`rate_limited`/`upstream`/`unreachable`/`fake` 分类，不落库、不回 key、不回上游 body；编辑器行内补回 text/vision/video 开关 + 上下文窗口 + 最大输出 + 检查小图标（改 id / 端点 / 密钥 / 行结构即让结论失效）。计分：delta 归档后 ② 模型管理 11 → 13、核心 158 → 160（待归档）。门禁：clippy 干净、`cargo test --workspace` 1749 passed / 0 failed、前端 `pnpm test` 497 passed、Playwright `models.spec.ts` 10 passed（含新旅程）+ `settings` / `qa-round3` 绿、`invoke testsuite-e2e` 83 passed、`invoke testsuite-acceptance` 8 passed；沙箱实跑（一次性 `SEBAS_HOME` + 挑刺上游）核到 ok / auth / model / unreachable / fake 五种结论与缺省保留 / 显式清空语义。 |
| 2026-12-10 | 单 base_url provider 契约（工作树实施） | 未提交（`feat/provider-single-url`） | provider 条目收敛为 `base_url` / `api_key` / `models` 三字段：preset 表、`protocol`、三个 base URL 槽位、`model_map`、`api_key_env`、`default_model` 与模型能力标签整体删除（未知字段点名拒绝）；内核按 `{base_url}/v1/messages` 发回合、`{base_url}/v1/models` 探测；进程内 fake 改由 `base_url = "fake://"` 激活；provider `mode`（off/direct）与 IM provider 卡片路径删除；`/api/provider-defaults` 新增 PUT/DELETE 写路由（Models 面板「设为默认 / 清除默认」）；provider 增删改后刷新内核 provider 槽位（注册即生效，无需重启）。计分：② 模型管理 13 → 11（「Preset 数据跟随代码表」「Model entries carry capability tags」出账），核心 160 → 158（①23 ②11 ③103 ④21，豁免 0）。门禁：`cargo test --workspace` 绿、前端 `pnpm test` 465/465、Playwright `settings.spec.ts` + `models.spec.ts` 13 passed。 |
| 2026-12-09 | fake-provider-inprocess（工作树实施） | 未提交（`feat/fake-provider-e2e`） | 进程内 fake provider：`protocol = "fake"` 的 provider 行免端点免凭据解析，任意 provider 上模型名 `fake` / `fake/<scenario>` 亦走进程内 fake（`test/*` 不拦截）；场景表与内置工具环规则同源、应答经真实 SSE 解析链；fake 行探测零网络回场景清单。e2e 转换 6 条 + 验收 1 条到进程内载体，新增 2 条（零进程、零拨号）；人工沙箱新增 `--fake`。计分不变（核心四簇分母与命中口径未动；`provider-management` / `agent-workbench` 只改既有 requirement 正文与新增 scenario）。已知边界：UI 表单无 protocol 输入框、fake 行不产 auto-title。 |
| 2026-12-08 | restore-webui-auth（工作树实施） | 未提交（`feat/restore-webui-auth`） | 登录与角色面从二期草稿抬回主规格（`webui-user-management` / `auth-cli` 移回 `openspec/specs/`，drafts 20 条）；`[service.webui] auth` 改模式串（缺省/`""` 不开、`"rbac"` 多账户四角色、`"token"` 单 token 视为 root），`enabled` 键删除且两键解析即拒；非 loopback 绑定闸由本 change 接管（auth 已配置即放行，否则需显式 opt-in）。计分：② 模型管理 11 → 13（「Provider and alias mutations are role-gated」ADDED 回 + 新增「Provider role gating depends on the auth mode」），核心 158 → 160（①23 ②13 ③103 ④21，豁免 0）。账本新增 `auth-cli` / `webui-user-management` 两行与浏览器「鉴权装配」小节（auth 25 / token 7 / react-auth 6，`invoke testsuite-webui --case auth|token|react-auth`），agent-task-center 行改记 rbac 评审闸已接线（fixture 级 6 条进默认门禁，`invoke testsuite-e2e --case task_center` 2 passed）并如实登记进程级 rbac 旅程缺口；实施期发现 9（users-admin 超时）随之收口。 |
| 2026-12-08 | own-sebas-agent 5c（工作树实施） | 未提交 | 验收套件迁移到 post-change 产品并复跑全绿（`invoke testsuite-acceptance`：8 passed / 0 failed）：① 旅程 1/7 用 ACP 桩 `--default-reply` 钉真实回复文本（`hello from acp` / `hello world`），断言 content 条目 + prompt 负向锚，消灭空断言；② `provider_governance_journey` 删 `journal_fake_agent`/`meta_env` 断言，改注册 provider 指向 `sebas fake-provider`，断言上游 NDJSON journal（`/v1/messages`、`x-api-key`、`model=test/full`）与 `/api/summary` 的 sebas execution body 由 ok=false 翻 true；③ 内置槽位旅程更名 `builtin_sebas_slot_completes_a_turn_journey`：`agent: "sebas"`、key `feishu%00agent-`、注册表模型 `test/full|test/text`、`mode: "allow"`，终文本 = test_provider 的 `test provider: tool loop complete.`（不是 fake 上游 `FINAL_TEXT`）；④ 旅程 7 补 `agent` 含 `:` 与旧 `backend` 键的双 400 断言。账本 de-account `spawn_env`/provider-env 四条 requirement 与 `loop_`/`permission_flow_test`/claude 别名表/`core-link-badge`/`agent-bench` 等退役证据，新增 `fake-provider-upstream`/`local-usage-capture`/`single-process-workbench` 能力行；provider 写面角色执法随二期登录面豁免（核心 1 条豁免），核心计分重数 158（①23 ②11 ③103 ④21）。 |
| 2026-12-02 | lean-workbench-phase1 5.3（工作树实施） | 本提交 `test(acceptance): 单进程旅程与覆盖面账本` | 验收套件改单进程装配：删除 `mod remote_node` 与 `remote_node_workbench_journey` / `remote_node_mode_journey` / `router_downstream_auth_journey`（delta REMOVED「远端节点 mode 旅程」+ 二期 execution-node 能力移入草稿），移除 `spawn_webui`/`core_secret`/`wait_router_addr`/`spawn_router`/`enable_node_link`/`spawn_node` 与 detached 拓扑，8 条旅程统一 `Sandbox::start/start_extra`（沙箱内单进程 `sebas -c <config> --host --port`）。debug router/test 模型载体改 `sebas fake-provider`：`provider_governance_journey` 以 fake-provider + dummy key 注册 provider、defaults.json 隐式 Direct、fake-claude `--journal` 断言 `ANTHROPIC_BASE_URL`/`ANTHROPIC_AUTH_TOKEN` 原样到达子进程，并覆盖列表脱敏、编辑、删除清默认。账本删 ⑤ 通道与监督簇及 router/watchdog/node/login/feishu 行，核心集重数 163/163（①23 ②16 ③103 ④21，豁免 0）；fake-provider 场景上游替代原 debug-router 载体。（2026-12-08 own-sebas-agent 5c 复核：fake-claude `--journal` / `meta_env` 面已随 claude 桥退役，provider 治理改断言 fake 上游 NDJSON journal（`x-api-key`/`model`），见上一行；核心重数随之 163 → 158 计分 + 1 豁免。） |
| 2026-10-03 | fix-webui-qa-round10 review 补测轮（工作树实施） | 未提交 | 变更评审的 e2e 补课：新增 4 条浏览器级旅程——转录直播态与超宽内容（`qa-round10.spec.ts`：宽表在场时流式回合容器不撑破 + 直播条目非零布局盒 + 表格条目内横滚带可见滚动条，agent-workbench 两 requirement 的布局/DOM 半边）；rail 历史徽章免刷新联动（同 spec：徽章 === `/api/sessions` `total_sessions`，建/关双向）；composer 模型切换类型化拒绝（同 spec，fakeacp：菜单切 bad-model → 类型化拒绝上屏 + 芯片/current_model 回退——acp-model-selection「Composer picking a reject-listed model」的 composer UI 半边，models.spec 既有两例只走 API 直调）；provider 变更面角色执法（`provider-gate.spec.ts` 新 spec，auth 链：member/viewer 全写面 403 + 无 store 变化 + UI 零写控件 + cookie 直调 403，admin 全管闭环——provider-management 三 scenario 浏览器半边，登记进 playwright.auth/main 两 config 名单）。评审佐证：5 例 testsuite-e2e 失败（pending_management_unavailable / test_model_tool_loop / sebas_home_journey / receipt_phase_cancel / test_model_long_stream）经 `git stash` 对照为 pristine 树同样失败的既有环境缺口，与本 change 无关。回归：qa-round10 3 绿 + provider-gate 3 绿；全套件结论见本轮评审报告。 |
| 2026-10-02 | fix-webui-qa-round8（工作树实施） | 未提交 | 第八轮 GUI 全量验收（86 测试点）10 项 P2 + P3 打磨收口，缺陷→修复证据映射：① 审批升级静默降级（ACP 面 escalate→allow_once 只进日志）→ 域层一等契约条目 `escalate_downgrade`（`TurnEntry::escalate_downgrade`，wire 含 request_id/tool/reason/detail），InProcessBackend::answer_permission 降级时落账；证据：`session_backend::escalate_downgrade_lands_a_visible_transcript_entry`（条目存在 + allow_once 出站）+ 前端 `transcript-view.test.ts` 中性渲染 + `review-card.test.ts`。② native 用户气泡缺失 → `NativeAgentBackend` 投递内核前落 `TurnEntry::prompt`（spawn 首条 + message，与 ACP seed_card 等价）；证据：`native_transcript_renders_operator_prompts` + 面板桥 parity 测试更新。③ native 待执行栈缺失 → 宿主影子队列（提交即记、终态帧对账推进、终结清空，`SessionInfo.pending` 透出 + remove/move 可用子集）；证据：`native_shadow_queue_records_advances_and_clears` 三相 + `dual_pending_management_routes_by_key` 契约更新。④ 转录滚动门控失效 → 未读缝开卷保持脱离 + 「跳到最新」浮标（回底即恢复跟随，全读开卷不再把 sticky 翻 false）；证据：transcript-view 浮标三态 + 未读缝开卷两例。⑤ 连接徽标遮挡（归档恢复按钮/聚焦链接）→ 绝对定位悬浮退役，改文档流徽标行；证据：`app-shell.test.ts` 徽标行契约（实机点击归浏览器验收）。⑥ 未读锚竞速 → 锚只反映已见内容（切会话/焦点转换不再推锚到 msg_count；开卷「全读基线/可视高度内已见/溢出不写」三态结算）；证据：rail `后台完成→切换→打开` 竞速例 + dashboard 焦点转换两例 + transcript 开卷结算例。⑦ 模型切换无痕 → 域层 `model_change` 条目双执行体落账（ACP `apply_model_changed` 带新旧模型、native override 同形）；证据：`model_change_lands_a_transcript_entry_with_old_and_new_model` + `native_model_override_lands_model_change_entry`。⑧ 零输出误报 → sebas-agent 终态先行、summary 后发（`run_turn` 返回 `TurnSummary`，会话层按 终态→summary 序发射）；证据：`failed_turn_emits_error_before_summary` + bench 尾帧适配；⑨ key 友好化 → 前端 `session-key-label.ts`（渠道 · 本地段）接审批面板/聚焦链接（wire 不变）；⑩ P3：thinking 相邻增量聚合、未闭合围栏条目级收口、操作者取消中性化（域层 `TURN_CANCELLED_NOTICE`，ACP/native 两面同一文案）、复制按钮 ✓/✗ 双向反馈 + execCommand 兜底、技能预览剥离 frontmatter、项目菜单动作后关闭（显式 hide）；证据：各自单测（`skill-frontmatter` / `settings-modal` 7.4 例 / rail 菜单关闭例 / dispatch+native 取消例）。工具链：`testsuite-webui-sandbox --native` 透传（TESTSUITE_NATIVE 等价，native 端口派生 9894）；无调用方的 `client.settings()` 删除（豁免名单测试同步）。别名管理 UI（router-model-aliases「WebUI 入口」）→ 设置弹窗「别名」分区（独立模块 `sebas-model-aliases`，providers 读面增 `model_aliases` 段 + 既有 CRUD 写面 + 删除确认）；证据：`settings-aliases.test.ts` 5 例 + `gateway_bff_test` 别名读路径 + BFF 契约。回归：`cargo test -p sebas-webui -p sebas-dispatch -p sebas-agent`（webui 216 lib + dispatch 全绿 + sebas lib 472 全绿；sebas-agent 17 项 Windows 环境既有失败前后一致）、vitest 867 全绿。浏览器级旅程（native 装配、滚动浮标、别名 CRUD 往返、test/error 空回合）归下一阶段验收。 |
| 2026-10-01 | fix-webui-qa-round7（工作树实施） | 未提交 | 第七轮 GUI 验收缺陷收口：① 转录长文本布局破坏（.body 升 overflow-wrap:anywhere、GFM table 块级横滚+表内 normal 守卫、.author 收缩守卫、时间戳两侧统一「紧随作者名」；browser qa-round7-transcript-layout）；② ACP 模型拒绝终态化（双驱动拒绝回执带 sebas-acp::MODEL_UNCHANGED_MARKER，core pump 归即时事件臂拒绝即 DONE、SEED 不被推进；cancelled_turns 改按回合锚消费；E fakeacp_model_rejection_…）；③ 未认证 WS 静默（never-opened 立即静默 + 已建立连接 ≤3 次未打开重连容忍窗后收敛；browser qa-round7-ws-auth）；④ P3 打磨（MODE_OPTIONS 双语、浅色 --sebas-signal #c2410c→#b45309 色相几何单测、时间戳单约定；mode.spec 断言随双语更新）。review 修复 3 处（table normal 守卫/会话失效收敛有界化/mode.spec 旧合同）。豁免 +2（/goal 英文=agent 内容、watchdog 时长非缺陷）；实施期发现 +1（users-admin 既有超时另案）。回归：cargo 754 全绿、vitest 818 全绿、新 journey 全绿、auth 套件 20 过 1 既有失败 1 POSIX skip。 |
| 2026-10-01 | add-webui-round7-gaps（工作树实施） | 未提交 | 第七轮验收三项缺失补齐：① 会话级 token 用量可见（SessionInfo/summary/相位帧带 usage，serde default + None 不上 wire；引擎 usage_reported 门控 + usage_total 会话累计——review 实证原投影把未上报会话投成 {0,0}，0 冒充缺陷已修；转录区会话头用量芯片，未上报显「未上报 token」；fake-claude 桩补回合递增 usage）；② core 连接常驻徽标（app-shell 三态徽标与 fatal 横幅同源；markAuthReady 就绪即补 get 修 fresh-load 竞态；WS 断连徽标回中性不与横幅矛盾；detached 旅程承载翻转三态）；③ 目录选择器新建子目录（POST /api/fs/mkdir 复用 safe_path 单点 + validate_dir_name，单层创建；RBAC sessions.write 档；folder-picker 内联命名 + 局部刷新，全仓复用点实际仅 project-rail 一处）。review 修复 2 缺陷 + 装配归位（core-link-badge 归 detached config）。既有发现 +1（permission_mode_gate 偶发失败，基线复现，另案）。回归：cargo 754+2 全绿、vitest 836 全绿、新旅程 session-usage 2 绿 + folder-picker-mkdir 3 绿 + core-link-badge detached 2 绿。 |
| 2026-10-01 | fix-webui-qa-round6（工作树实施） | 未提交 | 四缺陷 + 交互簇 + P3 打磨收口：① 审批丢失（claude driver request_id 加会话内单调序号——tool_use_id 只保证回合内唯一，跨轮复用撞已决墓碑；E `second_turn_permission_request_still_parks_and_is_decidable` 先红后绿 + driver/中间层双层回归）；② 行名漂移（seed_card 捕获首条 prompt 落库、webui 删 user_prompt 回退、占位行「未命名会话」；E `row_name_stays_anchored_to_the_first_prompt_across_crash_respawn` 先红后绿；实施期发现 #8 就此收口）；③ thinking 内容渲染（transcript-view 按 element_type 分支，外层展开即默认在场，二级 thinking 折叠退役；browser thinking-process-fold + qa-round3 更新）；④ agent 表单（保存实时读 DOM 值 + 表单/删除对话框条件渲染根除 wa-dialog 重开竞态；browser qa-round6-settings-interaction 新 spec + agents.spec）；遮罩 pointerdown 锚点守卫（重定向 click 误关掐断）；⑤ P3：allow/auto 等价 helper 标注钉测、创建对话框预选「上次使用」、粘滞 toast 的 rAF 停摆兜底定时器（notice-layer 单测）。豁免 +2（3 分钟失效窗口探针未复现、对话框自关残余），实施期发现 #8 标注消解。回归：`openspec validate` 通过；e2e 审批旅程（scenario_projection 10/10 + permission 6/7——`test_model_tool_loop_runs_with_permission_and_records_usage` 为 native 侧既有失败与本 change 无关）；浏览器 16 journey 绿（agents/thinking/qa-round3/qa-round6）；vitest 810 全绿；cargo 单元全绿（card_state_test 一例 stale 断言按 fix-webui-qa-findings D2 现行契约更新）。 |
| 2026-09-17 | fix-pending-queue-liveness（工作树实施） | 未提交 | 待执行队列前进性：引擎停滞看门狗（`[dispatch] turn_stall_timeout` 默认 600s、0=关；WORKING/SEED + 无泊车审批 + 超阈值无事件 → 非终端 Error 同款收尾 DONE + drain + `SessionEvent::TurnStalled` warn 事实）；快照加 `turn_engaged`（只在 true 上 wire，旧 core 缺省回退 slug 判定）；WS 新增 `session.turn_stalled` 通知帧（同 socket 推送，非新端点）；前端 composer 消费 turn_engaged + 泊车「等待你的审批」指示（review-cards 待决计数上报）、pending-stack 阻塞原因 + 起等时刻标注、pending 操作两级反馈（竞态竞输静默 / 确定性拒绝 warn 通知点名条目与原因，网络失败归后者）。证据：引擎 `turn_stall_test` 6 例 + `engine/stall.rs` 单测、`session_endpoints_test::session_payloads_carry_turn_engaged_fact`、前端 composer/pending-stack/dashboard 扩展单测、E `stalled_turn_force_settles_and_the_queue_self_heals` + `parked_permission_does_not_trip_the_stall_guard`、browser `pending-stack.spec.ts` 拒绝反馈旅程。核心集 ⑤ +1 requirement（117 → 118，见簇⑤新行）。 |
| 2026-09-16 | add-webui-tiered-notices（工作树实施，spec-go 过渡提交） | 未提交 | 分级通知层：四级通知（info/warn/error/fatal，top-center，wa-toast 栈 + 自研驻留横幅）+ fatal 锁定语义（core 不可达时 `wa-split-panel.frame` inert 全锁 + 遮罩卡，恢复即解锁 + 「核心已恢复」info toast）；`client.ts` 统一拦截未豁免 API 失败自动判级（豁免名单集中一处）；旧 ws-banner/core-banner 退役收编（WS 断线 = 持续 warn 驻留横幅）；`ReachabilityInfo` 接 `kind` 三档分文案。证据：notify store 单测（栈上限/去重/退订）、notice-layer/banner 组件单测（四级变体/时长/手关/焦点）、app-shell 单测（get 初始化/翻转 fatal+解锁+toast/重连收敛/轮询退役守卫）、client 拦截器单测；浏览器级 `tiered-notices.spec.ts`（detached 停核→fatal+inert、恢复→解锁+toast）+ deployment 旅程同步新语义。**语义碰撞裁决留痕**：fatal 全锁使「停核期间经 UI 加项目看降级提示」不可达（rail 连同入口 inert），deployment 旅程移除该步并注明，降级注册契约由 API 级 `projects_add_degraded_when_core_unreachable`（201 + degraded.cause）承载，两 spec 文本均无需改动。回归：cargo 587 全绿、vitest 454 全绿、detached 套件 4 passed。 |
| 2026-09-16 | add-core-reachability-ws-push（工作树实施，spec-go 过渡提交） | 未提交 | 前端两处 5s `/api/summary` 轮询（app-shell 横幅 + composer 提交门）退役，core 通道可达性改 WS 推送：trait 新增 `reachability_updates()` 广播通道（channel 后端 `set_status()` 收口发布、真翻转才发；in-process/fake 走默认立即关闭接收端）；协议方法 `core.reachability.get`（当前态）+ `core.reachability` 翻转 Notification（payload 与 `/api/summary.reachability` 同形）；订阅权上收 app-shell（`sebas:ws-state` connected 时 get 初始态 + 订阅翻转），composer 经 property 链消费下传状态，提交门判定单一出处。证据：`core_channel/tests.rs` 3 例（翻转序列/零重复帧/startup 富化）、`ws_test.rs` FlipBackend 集成（get 当前态/翻转推帧/恢复推 ok:true）、前端 shell+composer 单测（get 初始化/翻转更新/重连收敛/无 `setInterval`+`api.summary` 残留守卫）；浏览器套件 69-70/72（1-2 例串行多播 flaky 隔离全绿，失败点跨 run 漂移为既有遗留类）。「停 core→横幅/禁用翻转」旅程由 Rust FlipBackend 集成测试承载（浏览器级无停 core 旅程，留待呈现层 change 需要时补）。 |
| 2026-09-16 | add-ws-rpc-protocol（工作树实施，spec-go 过渡提交） | 未提交 | `/ws` 协议层落地：三帧封套（Request/Response/Notification）+ 可换 codec 缝（Rust `WsCodec` trait / TS `WsFrameCodec`，JSON 首实现）；7 种既有事件帧迁入 Notification（method=原 type、params 字段名逐字保真），裸帧退役；服务端 `ping` 自证 + unknown_method 拒单不断连；客户端 `request()` id 关联/超时/断线批量拒付。证据：`sebas-webui/tests/ws_test.rs`（集成：id 回显、unknown_method、畸形帧容忍）+ `ws_rpc_contract_test.rs`（codec 可换性两侧、7 事件 params 保真、视图字段抽查）+ 前端 `ws.test.ts` 18 例（关联/超时/拒付/乱序/换 codec 字节级差异）；进程级 e2e `turn_appends_stream_over_ws` 解封改断言后单跑绿（真实二进制 turn.append 以 Notification 到达）。回归：cargo 584+ 全绿、vitest 414 全绿。已知串行套件遗留：session-roundtrip 全量下受前序旅程在途回合事件多播影响（操作者在途 spec 注释自述，隔离跑 1.9s 绿，与本 change 无关）。 |
| 2026-09-12 | 套件卫生加固轮（工作树实施） | fix/testsuite-hardening | 四件套：① Sandbox 每个顶层子进程自成进程组、SandboxDir 析构 killpg 整树（堵 sebas-gc7 孙进程泄漏，e2e 全程 0 残留）；② tasks.py `_sweep_orphan_test_processes` 孤儿清扫（Rust 套件路径直接杀、sbtestsuite 仅目录已消失时杀）+ detached teardown TERM→宽限→KILL 升级（收口 sebas-oo2）+ `.tests-failed` 保留现场豁免（此前被同次 finally 清理秒删）；③ submit-control 两条流式用例把 working 轮询提前到 goto 之前（冷窗口 flake 根修）；④ deployment 旅程自足化——起点自建会话深链聚焦（原先依赖字母序在前的 approval-detached 留下的服务端焦点指针，单跑 `--case deployment` 必挂）、降级注册改用每次尝试唯一的子目录（重试 attempt 撞 409）、恢复后新建会话重建聚焦（重启后深链会话暂离 summary、convergence 清 deepLinkKey 不回头——产品面登记 sebas-5mj/sebas-an1）。**附带发现并修复沙箱隔离违例**：archive.json 落在 `SEBAS_HOME`（~/.sebas）而沙箱 env 未覆盖，Rust 套件与 webui 沙箱长期读写操作员真实归档（93 条测试污染，已备份为 `archive.json.polluted-backup-20260912` 后清空）；两个 harness 现均注入 `SEBAS_HOME`+`SEBAS_ARCHIVE_PATH`，全量套件后真实归档保持 0 条。回归：e2e 19/19、acceptance 9/9、webui 58+3+4 全绿（deployment 单跑与全量均过）。 |
| 2026-09-11 | 旅程加固波（交付终验前，工作树实施） | 未提交（feat/webui 工作树） | 对照三个已实现 change（rail-declutter-unread、workbench-interaction-polish、revamp-settings-nav-and-models-editor）盘点 Scenario→层覆盖缺口，补 4 条浏览器级旅程：未读徽标跨层旅程（`unread-badge.spec.ts` 新 spec：真实回复→API msg_count→徽标免刷新亮起→聚焦清零+锚落 localStorage，覆盖 session-unread-badge 三个此前仅组件单测的 scenario）；History 倒序浏览器旅程（D7，此前仅前端单测）；设置分区导航 IA 旅程（分区顺序/分隔线/About 压底/缺省聚焦/记忆/旧值回退，revamp 后仅沙箱目检）；编辑器抓取→保存→创建对话框免重启接缝旅程（设置↔工作台接缝，此前两半各测各的）。发现并记录实施期问题 #8（rail 行名跟随最新 prompt）。testsuite-webui 61→65（58+3+4）全绿。 |
| 2026-09-11 | rail-declutter-unread（工作树实施） | 未提交（feat/webui 工作树） | rail 收敛 + 未读徽标：Inbox 分组移除（无项目会话不再进 rail，API 仍可达）；移除项目遇非归档会话改 typed rejection 409（废除「迁移 Inbox」承诺，`session_endpoints_test` 两例 + browser 旅程）；项目/会话行操作收敛 `…` 菜单（wa-dropdown）；会话行新增未读徽标（服务端 `msg_count` = 可见回复段口径，dispatch 引擎 `count_chat_messages` 派生 + native 后端 flush 处累计；浏览器 localStorage 游标 `unread-cursor.ts` 与 seam 同锚）；会话名改 prompt_preview（40 码点截断）；History 倒序；composer 创建强制选项目。浏览器用例改写 6 处（projects 1.2 分支呈现按 D8 改写）+ 新增 1 例（主 config 42→43）；全套件 3 配置 50 例全绿（46+3+4）。 |

| 2026-09-11 | 五 change 归档复核（make-core-own-provider-data、add-fetch-models、redesign-provider-models-settings、workbench-turn-queue、workbench-conversation-view） | specs 同步在工作树（归档目录 `openspec/changes/archive/2026-09-11-*`） | 五簇 requirement 级全量重数：117/117 = 100%（豁免 1 条不计分母）。分母 100 → 117：五 change 新增 +7（① Pending submissions observable/manageable；② Core owns provider and model data、Model entries carry capability tags；③ Pending submissions stack、conversation render、single surface；⑤ Model list fetch over the channel）；上期基数后归档补入账 +10（③ agent-workbench +6：审计 `982b4cc` rail/placeholder 三条 + wire-fix `bad057e` 三条；④ +4：project-session-actions rail 三条 + state-store Runtime state boundaries）；router-admin-api REMOVED 4 条退役出账（非核心面）。证据行全面改写（router CRUD/探测/默认值证据迁到 webui BFF + core store + 通道契约面；turn-queue/conversation-view 新 scenario 落行）。本期两处真缺口当场补测收口：E `core_owned_provider_reaches_router_without_restart`（router 订阅 core provider 数据的进程级闭环，此前零覆盖）+ `project_default_agent_follows_last_use` 与前端预选单测。树形账本 41 → 49 行（conversation/pending-stack 新 spec）。实施清单见各归档 change `tasks.md`。 |
| 2026-09-08 | raise-core-coverage-to-90 | `feat/raise-core-coverage-to-90`（基数：fail-fast `5eb1d85`、harden `52847f1`、cover-channel `f14767e`） | 核心集门槛 80%→90% 且扩为五簇（新增 ⑤ 通道与监督 = core-session-channel + watchdog，界定写死进主 spec「核心功能集界定」）；五簇 requirement 级全量重数入账（100/100 = 100%，豁免 1 条不计分母）；三期变更新用例证据归行（fail-fast → watchdog/webui/testsuite 行；harden → ⑤/webui/④/testsuite 行；cover-channel → ⑤/webui 行）；缺口清单收口（detached 审批、projects_branch、watchdog 监督旅程均已有交付命中；spawn-fail 进程级注入转豁免）；复核 grep 清单落 tasks 1.1。实施清单为本期 `tasks.md`。 |
| 2026-09-09 | harden-core-channel-deployment | `feat/harden-core-channel-deployment`（694c2a5 起） | 核心通道部署加固：core 无条件自动装配（生成密钥写 `<config dir>/core.secret` 0600，env 优先）、客户端每次连接 env→文件发现（轮换自愈）、ready 后移至 bind 成功后（bind 失败→75）、im/router/webui 订阅侧共享 resolver、webui 全局核心不可达横幅 + 项目注册降级标记/提示。证据：E `no_secret_assembly_end_to_end` / `secret_rotation_self_heal_across_core_restart` / `watchdog_supervised_core_recovery`（`testsuite_e2e_test`，3 连绿 11 passed ×3）；browser `deployment.spec.ts` 部署韧性旅程（detached 双进程，3 连绿）；`testsuite-webui/tests/helpers/detached.ts` 双进程 fixture（交付物，cover-B 复用）。实施清单为本期 `tasks.md`。 |
| 2026-09-07 | fail-fast-on-startup-errors | `feat/fail-fast-startup-errors`（2e4d952 起，5.3 收尾 commit 为该分支末端） | 启动失败 fail-fast 规约：生命周期子命令启动失败统一退出码 75 + stderr 末行 `startup-failure:` 摘要 + `SEBAS_STARTUP_ERROR_FILE` 覆盖写；watchdog `[watchdog] max_spawn_failures`（默认 3）→ 服务终态 `failed-startup` + watchdog 整体退出 75；rollback 失败不再 silently continue；`sebas ctl status` 新增 `startup_failure` 摘要、`/api/summary` 的 `reachability.cause` 富化；webui web_spawn 失败 inline 进 transcript（spawn-failed 状态 + error 事件 + 相邻同类合并计数）。证据：E `startup_failure_core/run`（`testsuite_e2e_test`）、browser「spawn 失败内显」（`errors.spec.ts`）、supervisor 终态策略/`SpawnFailurePolicy` 单测。实施清单为本期 `tasks.md`。 |
