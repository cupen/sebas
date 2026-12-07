//! Acceptance suite (testsuite-acceptance): multi-step, journey-level cases that
//! cross several capabilities over real process boundaries. Sandbox rules are
//! the same as `testsuite_e2e_test` (support::Sandbox): everything inside a
//! throwaway dir, probed ports, no operator instance touched.
//!
//! Opt-in only: `cargo test --test testsuite_acceptance_test -- --ignored`
//! or `invoke testsuite-acceptance` (`--case <name>` filters). Coverage accounting for
//! these cases lives in `tests/acceptance/COVERAGE.md`.
use std::sync::Arc;

use std::time::Duration;

mod support;

use support::{Sandbox, http_client, post_json, scene_project_id, wait_for};

const TURN: Duration = Duration::from_secs(60);

const STARTUP: Duration = Duration::from_secs(30);

/// 沙箱注入 provider 的 key（fake-provider journal 里看到的认证真值）。
const PI_ACCEPTANCE_KEY: &str = "sk-pi-acceptance-injected";

/// `sebas fake-provider` 的 `test/full` 场景在工具环闭合后的确定性终文本。
///
/// 该文本是 `crates/sebas-provider/src/test_provider.rs` 的私有常量
/// `TOOL_FINAL_TEXT`（test 模型走场景表应答，不是 fake 上游的内置
/// `FINAL_TEXT`），此处按 wire 文案钉字面量。
const TEST_PROVIDER_FINAL_TEXT: &str = "test provider: tool loop complete.";

/// 建会话（`body` 里不用自带 project_id：会话必须从属于项目，这里统一注入
/// 沙箱场景项目）。
async fn create_session(cli: &reqwest::Client, sb: &Sandbox, body: serde_json::Value) -> String {
    let mut body = body;
    if body.get("project_id").is_none() {
        let project_id = scene_project_id(cli, sb).await;
        if let Some(obj) = body.as_object_mut() {
            obj.insert("project_id".to_string(), serde_json::json!(project_id));
        }
    }
    let (status, resp) = post_json(cli, &format!("{}/api/sessions", sb.webui_url()), body)
        .await
        .expect("create session");
    assert_eq!(status, 201, "create session: {resp}");
    resp["key"].as_str().expect("session key").to_string()
}

/// Poll a session detail until its turn reaches Done; returns the
/// concatenated transcript text.
async fn wait_turn_done(cli: &reqwest::Client, sb: &Sandbox, key: &str) -> String {
    let url = format!("{}/api/sessions/{key}", sb.webui_url());
    let hint = sb.path.clone();
    let detail = wait_for("session turn to reach Done", TURN, &hint, move || {
        let cli = cli.clone();
        let url = url.clone();
        Box::pin(async move {
            let v = cli
                .get(&url)
                .send()
                .await
                .ok()?
                .json::<serde_json::Value>()
                .await
                .ok()?;
            let done = v["status_slug"].as_str() == Some("done")
                || v["status"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("done"));
            done.then_some(v)
        })
    })
    .await;
    detail["entries"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b["content"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

// ===========================================================================
// Shared helpers and constants (visible to every group below via
// `use super::*;`). Test functions live in the `mod` groups that follow.
// ===========================================================================

/// GET a session detail and return its ordered transcript entries (raw JSON
/// views, `{position, kind, element_type, content, …}`). Call after the turn
/// reached a stable state (`wait_turn_done` / a `wait_for` on the entries).
async fn session_entries(cli: &reqwest::Client, sb: &Sandbox, key: &str) -> Vec<serde_json::Value> {
    let detail = cli
        .get(format!("{}/api/sessions/{key}", sb.webui_url()))
        .send()
        .await
        .expect("session detail")
        .json::<serde_json::Value>()
        .await
        .expect("detail json");
    detail["entries"].as_array().cloned().unwrap_or_default()
}

/// Count agent-produced (`kind == "content"`) entries whose content carries
/// `needle`. The operator's own `kind == "prompt"` entry never counts — that
/// distinction is what keeps reply assertions from being satisfied by the
/// prompt text itself.
fn count_replies(entries: &[serde_json::Value], needle: &str) -> usize {
    entries
        .iter()
        .filter(|e| e["kind"].as_str() == Some("content"))
        .filter(|e| {
            e["content"]
                .as_str()
                .is_some_and(|content| content.contains(needle))
        })
        .count()
}

/// Concatenated agent-produced (`kind == "content"`) text. The native kernel
/// streams a reply as many delta entries (`test/full` chunks at 8 chars), so a
/// native reply assertion must join the content entries; the operator's
/// `kind == "prompt"` entry is deliberately excluded, which is what keeps the
/// check from being satisfied by the prompt text alone.
fn content_text(entries: &[serde_json::Value]) -> String {
    entries
        .iter()
        .filter(|e| e["kind"].as_str() == Some("content"))
        .filter_map(|e| e["content"].as_str())
        .collect()
}

/// `/api/summary` → the `execution_bodies` entry named `name` (None while the
/// webui is not serving, or when the backend omits the block).
async fn execution_body(
    cli: &reqwest::Client,
    sb: &Sandbox,
    name: &str,
) -> Option<serde_json::Value> {
    let summary = cli
        .get(format!("{}/api/summary", sb.webui_url()))
        .send()
        .await
        .ok()?
        .json::<serde_json::Value>()
        .await
        .ok()?;
    summary["execution_bodies"]
        .as_array()?
        .iter()
        .find(|body| body["name"].as_str() == Some(name))
        .cloned()
}

mod session_and_turn {
    use super::*;

    /// Core session-management journey (lifecycle + persistence + restart
    /// recovery): create → turn → follow-up message → core restart → mapping
    /// restored from the state file.
    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn session_lifecycle_journey() {
        let sb = Sandbox::new("acceptance", "lifecycle");
        let cli = http_client();
        // 桩的固定回复文案：`echo:<id>` 不含可断言的稳定正文，回复面断言
        // 必须钉在 agent 真实产出上（而不是操作者自己的 prompt 文本）。
        sb.append_acp_args(&["--default-reply", "hello from acp"]);
        // 单进程工作台：一个 `sebas` 进程承载 HTTP 面与会话引擎；
        // `start` 等 `/health` 即「启动即就绪」证据。
        let mut core = sb.start().await;

        // 1) create + first turn
        let key = create_session(
            &cli,
            &sb,
            serde_json::json!({ "prompt": "hello", "agent": "claude" }),
        )
        .await;
        let _ = wait_turn_done(&cli, &sb, &key).await;
        let entries = session_entries(&cli, &sb, &key).await;
        // 回复必须是 agent 侧产出的 `content` 条目（不再是「操作者的 prompt
        // 里也有 hello」这种假阳性）。
        let reply = entries
            .iter()
            .find(|e| {
                e["kind"].as_str() == Some("content")
                    && e["content"]
                        .as_str()
                        .is_some_and(|c| c.contains("hello from acp"))
            })
            .unwrap_or_else(|| panic!("the ACP reply must land as a content entry: {entries:?}"));
        assert_eq!(
            reply["element_type"].as_str(),
            Some("markdown"),
            "the reply renders as markdown: {reply}"
        );
        // 负向锚：prompt 条目只是操作者输入，绝不是满足上一条断言的那条。
        let prompt = entries
            .iter()
            .find(|e| e["kind"].as_str() == Some("prompt"))
            .unwrap_or_else(|| {
                panic!("the operator prompt must be in the transcript: {entries:?}")
            });
        assert_eq!(prompt["content"].as_str(), Some("hello"), "{prompt}");
        assert_eq!(
            count_replies(&entries, "hello from acp"),
            1,
            "exactly one agent reply for the first turn: {entries:?}"
        );

        // 2) follow-up message on the same session (continue)
        let (msg_status, msg_resp) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello" }),
        )
        .await
        .expect("send follow-up");
        assert_eq!(msg_status, 200, "follow-up message: {msg_resp}");
        // 「第二次回复到达」= 第二条 agent 产出条目，而不是「状态仍是上一轮
        // 的 done」这种时序假象：轮询条目计数，回到 idle 后即刻可判。
        let poll_cli = cli.clone();
        let poll_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let hint = sb.path.clone();
        wait_for("second ACP turn reply", TURN, &hint, move || {
            let cli = poll_cli.clone();
            let url = poll_url.clone();
            Box::pin(async move {
                let v = cli
                    .get(&url)
                    .send()
                    .await
                    .ok()?
                    .json::<serde_json::Value>()
                    .await
                    .ok()?;
                let entries = v["entries"].as_array()?;
                (count_replies(entries, "hello from acp") >= 2).then_some(())
            })
        })
        .await;

        // 3) Shutdown the core, then bring it back: the session mapping must
        //    survive via the state store (persist-session-map: per-mutation
        //    writes to projects.db). The SIGTERM segment stays unix-gated only
        //    for the portable-kill helper below, not because restore needs a
        //    graceful exit — per-mutation persistence no longer depends on one.
        #[cfg(unix)]
        let hint = sb.path.clone();
        #[cfg(unix)]
        {
            let pid = core.id().expect("core pid");
            let exit: Arc<tokio::sync::Mutex<Option<String>>> = Arc::default();
            {
                let exit = exit.clone();
                tokio::spawn(async move {
                    let s = core
                        .wait()
                        .await
                        .map(|s| s.to_string())
                        .unwrap_or_else(|e| format!("wait error: {e}"));
                    *exit.lock().await = Some(s);
                });
            }
            // SIGTERM 经 `kill` 子命令发送——测试只写安全 Rust，不碰 libc。
            let status = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status()
                .expect("send SIGTERM to the workbench");
            assert!(status.success(), "kill -TERM {pid} must succeed");
            let exited = wait_for(
                "core graceful exit",
                Duration::from_secs(20),
                &hint,
                move || {
                    let exit = exit.clone();
                    Box::pin(async move { exit.lock().await.clone() })
                },
            )
            .await;
            assert!(
                exited.contains("exit status: 0") || exited.contains("exit code: 0"),
                "graceful exit: {exited}"
            );
            // persist-session-map：映射按变更已落库（projects.db），关停不再写
            // 任何独立映射文件——重启恢复不依赖优雅退出。
            assert!(
                !sb.path.join("sessions.json").exists(),
                "no separate session-map file may be written on shutdown"
            );

            let mut core2 = sb.start().await;

            let list_url = format!("{}/api/sessions", sb.webui_url());
            let key_for_list = key.clone();
            let restored = wait_for(
                "session mapping restored after core restart",
                STARTUP,
                &hint,
                move || {
                    let cli = cli.clone();
                    let url = list_url.clone();
                    let key = key_for_list.clone();
                    Box::pin(async move {
                        let v = cli
                            .get(&url)
                            .send()
                            .await
                            .ok()?
                            .json::<serde_json::Value>()
                            .await
                            .ok()?;
                        v.to_string().contains(&key).then_some(v)
                    })
                },
            )
            .await;
            assert!(
                restored.to_string().contains(&key),
                "session must still be listed after core restart"
            );
            let _ = &mut core2;
        }
        #[cfg(not(unix))]
        {
            // Hard kill: no state dump, so only reachability recovery is
            // assertable on this platform.
            core.kill().await.expect("kill core");
            let _core2 = sb.start().await;
        }
    }

    /// 零输出回合的合成提示旅程（close-acceptance-blind-spots 4.3，spec
    /// session-lifecycle「Turn completing without visible output appends a
    /// notice」两个场景各半程）：empty 桩（回合 Done、零输出）走一条真实回合，
    /// 投影恰好落一条 notice 合成提示——回合在时间线上可见；对照面用 default
    /// 桩跑一条正常回合，断言不追加 notice（正常回合不受影响）。
    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn zero_output_turn_notice_journey() {
        let cli = http_client();

        // ── 场景「空回合有落点」：empty 桩（真实回合、零输出、正常 Done）──
        let sb = Sandbox::new("acceptance", "empty-notice");
        sb.append_acp_args(&["--scenario", "empty"]);
        let _core = sb.start().await;

        let key = create_session(
            &cli,
            &sb,
            serde_json::json!({ "prompt": "say nothing", "agent": "claude" }),
        )
        .await;
        let _ = wait_turn_done(&cli, &sb, &key).await;
        let url = format!("{}/api/sessions/{key}", sb.webui_url());
        let detail: serde_json::Value = cli
            .get(&url)
            .send()
            .await
            .expect("session detail")
            .json()
            .await
            .expect("detail json");
        let entries = detail["entries"].as_array().cloned().unwrap_or_default();

        // 投影恰好一条 notice 条目，文案说明「回合已结束且无输出」。
        let notices: Vec<_> = entries
            .iter()
            .filter(|e| e["element_type"].as_str() == Some("notice"))
            .collect();
        assert_eq!(
            notices.len(),
            1,
            "an empty turn must project exactly one notice entry: {entries:?}"
        );
        let notice_text = notices[0]["content"].as_str().unwrap_or_default();
        assert!(
            notice_text.contains("回合已结束且无输出"),
            "the notice must say the turn ended without output: {notice_text}"
        );
        // 回合时间线可见：prompt（操作者提交）之后紧跟 notice，此外无其他条目
        // ——零输出回合不再不可见地消失。
        assert_eq!(
            entries.len(),
            2,
            "the timeline must read prompt → notice, nothing else: {entries:?}"
        );
        assert_eq!(entries[0]["kind"].as_str(), Some("prompt"));
        assert_eq!(entries[1]["element_type"].as_str(), Some("notice"));
        assert_eq!(entries[1]["position"].as_u64(), Some(1));

        // ── 场景「正常回合不受影响」：default 桩（正文正常产出）──
        let sb_ok = Sandbox::new("acceptance", "normal-turn-no-notice");
        let _core_ok = sb_ok.start().await;

        let key_ok = create_session(
            &cli,
            &sb_ok,
            serde_json::json!({ "prompt": "hello", "agent": "claude" }),
        )
        .await;
        let transcript = wait_turn_done(&cli, &sb_ok, &key_ok).await;
        assert!(
            !transcript.is_empty(),
            "the normal turn must produce output"
        );
        let url_ok = format!("{}/api/sessions/{key_ok}", sb_ok.webui_url());
        let detail_ok: serde_json::Value = cli
            .get(&url_ok)
            .send()
            .await
            .expect("normal session detail")
            .json()
            .await
            .expect("detail json");
        let entries_ok = detail_ok["entries"].as_array().cloned().unwrap_or_default();
        assert!(
            entries_ok
                .iter()
                .all(|e| e["element_type"].as_str() != Some("notice")),
            "a normal turn must never get a zero-output notice: {entries_ok:?}"
        );
        assert!(
            entries_ok
                .iter()
                .any(|e| e["kind"].as_str() == Some("content")),
            "the normal turn's content must be in the projection: {entries_ok:?}"
        );
    }
}

mod model_and_provider {
    use super::*;

    /// Models-management journey (provider governance, single-process):
    /// `sebas fake-provider` 作独立场景上游 + 经工作台 BFF 注册的 provider
    /// （哑 key）→ provider 数据由工作台状态库持有 → 默认 selection（首启
    /// legacy `defaults.json` 一次性导入）在下一次会话 spawn 时解析到该
    /// provider，**内置 `sebas` 内核**把请求打到 fake 上游；断言经 fake 上游
    /// journal 离线完成（零真实凭据、零真实外呼）。
    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn provider_governance_journey() {
        let sb = Sandbox::new("acceptance", "providers");
        let cli = http_client();

        // 独立上游：`sebas fake-provider`（Anthropic 线协议、零外呼）。
        let fake = sb.spawn_fake_provider(None).await;
        // 默认 selection 的首启导入通道（HTTP 面没有写端点）；provider 本体
        // 随后经 BFF 注册——两个来源在工作台状态库合流。
        std::fs::write(
            sb.path.join("defaults.json"),
            r#"{"provider": "fake", "model": "test/full"}"#,
        )
        .expect("write defaults.json");

        let _core = sb.start().await;

        // 0) 注册前：provider 注册表为空，内置 `sebas` 执行体如实报不可用
        //    （可用性判定与 spawn 同源）。
        let before = execution_body(&cli, &sb, "sebas")
            .await
            .expect("summary must carry the sebas execution body");
        assert_eq!(
            before["ok"].as_bool(),
            Some(false),
            "an empty provider registry must report sebas unavailable: {before}"
        );
        assert!(
            before["cause"].as_str().is_some_and(|c| !c.is_empty()),
            "the unavailable body must carry an operator-facing cause: {before}"
        );

        // 1) 注册：哑 key + 指向 fake 上游的 anthropic 槽位 + 条目化模型目录。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/providers", sb.webui_url()),
            serde_json::json!({
                "name": "fake",
                "protocol": "anthropic",
                "base_url_anthropic": fake.base_url,
                "api_key": "sk-fake-upstream-dummy",
                "models": [
                    { "id": "test/full", "tags": [] },
                    { "id": "test/vision", "tags": ["vision"] }
                ]
            }),
        )
        .await
        .expect("create provider via webui BFF");
        assert_eq!(status, 201, "provider create: {body}");

        // 1b) 注册后：同一可用性判定立刻翻成可达（无需重启；spawn 也会在
        //     下一次开会话时重读同一注册表）。轮询吸收状态写的异步回水。
        let poll_cli = cli.clone();
        let poll_url = format!("{}/api/summary", sb.webui_url());
        let hint = sb.path.clone();
        let after = wait_for(
            "sebas execution body flips reachable",
            STARTUP,
            &hint,
            move || {
                let cli = poll_cli.clone();
                let url = poll_url.clone();
                Box::pin(async move {
                    let v = cli
                        .get(&url)
                        .send()
                        .await
                        .ok()?
                        .json::<serde_json::Value>()
                        .await
                        .ok()?;
                    let body = v["execution_bodies"]
                        .as_array()?
                        .iter()
                        .find(|b| b["name"].as_str() == Some("sebas"))?
                        .clone();
                    (body["ok"].as_bool() == Some(true)).then_some(body)
                })
            },
        )
        .await;
        assert_eq!(
            after["ok"].as_bool(),
            Some(true),
            "registering a provider must flip the sebas body reachable: {after}"
        );

        // 2) 读面：条目与模型目录可见；密钥只报「已配置」，原值不出现在响应里。
        let raw = cli
            .get(format!("{}/api/providers", sb.webui_url()))
            .send()
            .await
            .expect("provider list")
            .text()
            .await
            .expect("provider list body");
        assert!(
            !raw.contains("sk-fake-upstream-dummy"),
            "provider list must mask the stored key: {raw}"
        );
        let listed: serde_json::Value = serde_json::from_str(&raw).expect("provider list json");
        let row = listed["providers"]
            .as_array()
            .expect("providers array")
            .iter()
            .find(|p| p["name"] == "fake")
            .unwrap_or_else(|| panic!("registered provider must be listed: {listed}"));
        assert_eq!(row["api_key_configured"], true, "key is configured: {row}");
        assert_eq!(row["base_url_anthropic"], fake.base_url.as_str());
        let models = row["models"].as_array().expect("models entries");
        assert!(
            models.iter().any(|m| m["id"] == "test/full"),
            "the model catalog round-trips: {row}"
        );
        let vision = models
            .iter()
            .find(|m| m["id"] == "test/vision")
            .expect("vision entry");
        assert!(
            vision["tags"]
                .as_array()
                .is_some_and(|tags| tags.iter().any(|t| t == "vision")),
            "capability tags are stored per entry: {vision}"
        );

        // 3) 默认 selection 经首启导入可见（provider 与本轮注册同一权威）。
        let defaults = cli
            .get(format!("{}/api/provider-defaults", sb.webui_url()))
            .send()
            .await
            .expect("provider defaults")
            .json::<serde_json::Value>()
            .await
            .expect("provider defaults json");
        assert_eq!(defaults["default_provider"], "fake", "{defaults}");
        assert_eq!(defaults["default_model"], "test/full", "{defaults}");

        // 4) spawn 期解析：内置 `sebas` 内核跑一轮，请求打到已注册 provider
        //    的 fake 上游——provider 管理面与会话/执行体两条能力的接缝。
        //    `test/full` 场景会先要求一个工具调用（`mkdir -p .sebas-probe`，
        //    策略默认 Ask），显式 `mode: "allow"` 免审批让工具环收敛。
        let key = create_session(
            &cli,
            &sb,
            serde_json::json!({ "prompt": "hello", "agent": "sebas", "mode": "allow" }),
        )
        .await;
        let _ = wait_turn_done(&cli, &sb, &key).await;

        // 回复面钉在 agent 产出的 `content` 条目上（prompt 条目里的 "hello"
        // 不能冒充回复；native 内核把正文按 delta 分条落账，需拼接）。
        let entries = session_entries(&cli, &sb, &key).await;
        assert!(
            content_text(&entries).contains(TEST_PROVIDER_FINAL_TEXT),
            "the kernel turn must land the scenario's deterministic final text: {entries:?}"
        );
        let prompt = entries
            .iter()
            .find(|e| e["kind"].as_str() == Some("prompt"))
            .unwrap_or_else(|| {
                panic!("the operator prompt must be in the transcript: {entries:?}")
            });
        assert_eq!(prompt["content"].as_str(), Some("hello"), "{prompt}");

        // 上游离线证据：fake 上游 journal 是 `{method, path, headers, body}`
        // NDJSON。内核的 Anthropic 客户端带 `x-api-key` 与注册表里的模型。
        let journal_text = std::fs::read_to_string(&fake.journal).expect("fake upstream journal");
        let calls: Vec<serde_json::Value> = journal_text
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|line| line["path"].as_str() == Some("/v1/messages"))
            .collect();
        let first_call = calls.first().unwrap_or_else(|| {
            panic!("the kernel must hit the fake upstream /v1/messages: {journal_text}")
        });
        assert_eq!(
            first_call["headers"]["x-api-key"].as_str(),
            Some("sk-fake-upstream-dummy"),
            "the registry key must reach the upstream: {first_call}"
        );
        assert_eq!(
            first_call["body"]["model"].as_str(),
            Some("test/full"),
            "the default model imported from defaults.json must be requested: {first_call}"
        );

        // 5) core-owned：一次编辑立即被读面观察，无需重启。
        let resp = cli
            .put(format!("{}/api/providers/fake", sb.webui_url()))
            .json(&serde_json::json!({
                "name": "fake",
                "protocol": "anthropic",
                "base_url_anthropic": fake.base_url,
                "api_key": "",
                "models": ["test/full", "test/edited"]
            }))
            .send()
            .await
            .expect("edit provider");
        let edit_status = resp.status().as_u16();
        let edit_body = resp.text().await.unwrap_or_default();
        assert_eq!(edit_status, 200, "provider update: {edit_body}");
        let raw = cli
            .get(format!("{}/api/providers", sb.webui_url()))
            .send()
            .await
            .expect("provider list after edit")
            .text()
            .await
            .expect("list body");
        assert!(
            raw.contains("test/edited"),
            "the edit is observed without a restart: {raw}"
        );

        // 6) 删除：墓碑生效，列表不再出现，默认 selection 随之清空。
        let resp = cli
            .delete(format!("{}/api/providers/fake", sb.webui_url()))
            .send()
            .await
            .expect("delete provider");
        assert_eq!(resp.status().as_u16(), 200, "delete provider");
        let listed = cli
            .get(format!("{}/api/providers", sb.webui_url()))
            .send()
            .await
            .expect("provider list after delete")
            .json::<serde_json::Value>()
            .await
            .expect("list json");
        assert!(
            !listed["providers"]
                .as_array()
                .expect("providers array")
                .iter()
                .any(|p| p["name"] == "fake"),
            "deleted provider must leave the list: {listed}"
        );
        let defaults = cli
            .get(format!("{}/api/provider-defaults", sb.webui_url()))
            .send()
            .await
            .expect("provider defaults after delete")
            .json::<serde_json::Value>()
            .await
            .expect("defaults json");
        assert!(
            defaults["default_provider"].is_null(),
            "deleting the default provider clears the selection: {defaults}"
        );
    }

    /// Built-in `sebas` slot journey（own-sebas-agent 6.x）：`agent: "sebas"`
    /// 的会话跑**进程内**内核（无子进程、无安装），provider 经 BFF 登记、
    /// 密钥只在内存注入，上游是 `sebas fake-provider`。
    /// 断言：会话落 native 派发形 key、工具环收敛到 `test/full` 场景的确定性
    /// 终文本、模型面来自 provider 注册表（默认取模型面首个）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn builtin_sebas_slot_completes_a_turn_journey() {
        let sb = Sandbox::new("acceptance", "builtin-sebas");
        let cli = http_client();

        // 首启经 legacy `defaults.json` 把默认 provider 导入状态库（无 model →
        // 内核默认模型取注册表模型面的第一个）。
        std::fs::write(sb.path.join("defaults.json"), r#"{"provider": "sebasup"}"#)
            .expect("write defaults.json");
        let fake = sb.spawn_fake_provider(None).await;

        let _core = sb.start().await;

        // 经 BFF 登记 anthropic provider：端点指 fake 上游、密钥进 core 状态库
        // （内核侧经内存凭据注入，不落盘、不进 argv、不进子进程 env）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/providers", sb.webui_url()),
            serde_json::json!({
                "name": "sebasup",
                "protocol": "anthropic",
                "base_url_anthropic": fake.base_url,
                "api_key": PI_ACCEPTANCE_KEY,
                "models": ["test/full", "test/text"],
            }),
        )
        .await
        .expect("create sebas provider via webui BFF");
        assert_eq!(status, 201, "provider create: {body}");

        // `test/full` 场景先要求一个工具调用（`mkdir -p .sebas-probe`，策略
        // 默认 Ask）；显式 `mode: "allow"` 免审批让工具环收敛。
        let key = create_session(
            &cli,
            &sb,
            serde_json::json!({ "prompt": "hello", "agent": "sebas", "mode": "allow" }),
        )
        .await;
        // own-sebas-agent 5.2：内置 `sebas` 槽位走 native 派发通道。
        assert!(
            key.starts_with("feishu%00agent-"),
            "the built-in sebas slot runs under the native channel key: {key}"
        );

        let url = format!("{}/api/sessions/{key}", sb.webui_url());
        // 回合完成：场景模型驱动工具环收敛到确定性终文本。
        let hint = sb.path.clone();
        let poll_cli = cli.clone();
        let detail = wait_for("the sebas turn to complete", TURN, &hint, move || {
            let cli = poll_cli.clone();
            let url = url.clone();
            Box::pin(async move {
                let v = cli
                    .get(&url)
                    .send()
                    .await
                    .ok()?
                    .json::<serde_json::Value>()
                    .await
                    .ok()?;
                let body_text = v["entries"]
                    .as_array()
                    .map(|entries| content_text(entries))?;
                body_text.contains(TEST_PROVIDER_FINAL_TEXT).then_some(v)
            })
        })
        .await;
        assert_eq!(
            detail["agent_kind"].as_str(),
            Some("sebas"),
            "the session's bound agent kind is the built-in slot: {detail}"
        );
        // 模型面来自 provider 注册表：没有 `anthropic/` 前缀（模型 id 即注册表
        // 里的原值），默认模型取模型面首个。
        assert!(
            detail["available_models"]
                .as_array()
                .is_some_and(|models| models.iter().any(|m| m.as_str() == Some("test/full"))),
            "the model surface comes from the provider registry: {detail}"
        );
        assert_eq!(
            detail["current_model"].as_str(),
            Some("test/full"),
            "the registry's first model is the session default: {detail}"
        );

        let _ = &fake;
    }
}

mod workbench_and_projects {
    use super::*;

    /// Project-management journey: register a sandbox dir as a project, list it,
    /// then create a session bound to that project dir.
    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn projects_session_journey() {
        let sb = Sandbox::new("acceptance", "projects");
        let cli = http_client();
        let _core = sb.start().await;

        // Register the sandbox work dir as a project (exists + is a directory).
        let project_dir = sb.path.join("work");
        let (add_status, add_resp) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": project_dir.to_string_lossy() }),
        )
        .await
        .expect("register project");
        assert!(
            (200..300).contains(&add_status),
            "register project: {add_resp}"
        );

        let projects = cli
            .get(format!("{}/api/projects", sb.webui_url()))
            .send()
            .await
            .expect("list projects")
            .json::<serde_json::Value>()
            .await
            .expect("projects json");
        assert!(
            projects.to_string().contains("work"),
            "registered project must be listed: {projects}"
        );

        // Create a session bound to the project — wire 是稳定 id（不是路径），
        // 注册响应即新条目（带回填的 id）。
        let project_id = add_resp["id"]
            .as_str()
            .expect("registered project entry carries an id")
            .to_string();
        let key = create_session(
            &cli,
            &sb,
            serde_json::json!({
                "prompt": "hello",
                "agent": "claude",
                "project_id": project_id
            }),
        )
        .await;
        let transcript = wait_turn_done(&cli, &sb, &key).await;
        assert!(!transcript.is_empty(), "project-bound turn must reply");
    }

    /// Workbench aggregate journey: agent kinds feed the composer, sessions list
    /// and summary rows reflect a newly created session.
    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn workbench_aggregate_journey() {
        let sb = Sandbox::new("acceptance", "workbench");
        let cli = http_client();
        let _core = sb.start().await;

        // Composer agent dropdown has data (fake-acp-agent registered in config).
        // wire 改名（workbench-agent-wire-fix 3.2）：端点为 /api/agents。
        let kinds = cli
            .get(format!("{}/api/agents", sb.webui_url()))
            .send()
            .await
            .expect("agent kinds")
            .json::<serde_json::Value>()
            .await
            .expect("agent kinds json");
        assert!(
            kinds.to_string().contains("claude"),
            "agent kinds must include the configured claude agent: {kinds}"
        );
        // 内置 `sebas` 槽位恒在目录里；它的可用性如实反映 provider 注册表
        // （本沙箱未注册 provider → 不可用），与 /api/summary 的执行体上报同源。
        let sebas_row = kinds["agents"]
            .as_array()
            .expect("agents array")
            .iter()
            .find(|row| row["id"].as_str() == Some("sebas"))
            .unwrap_or_else(|| panic!("the catalog must carry the built-in sebas slot: {kinds}"));
        assert_eq!(
            sebas_row["reachable"].as_bool(),
            Some(false),
            "an empty provider registry must report sebas unreachable: {sebas_row}"
        );
        let sebas_body = execution_body(&cli, &sb, "sebas")
            .await
            .expect("summary must carry the sebas execution body");
        assert_eq!(
            sebas_body["ok"].as_bool(),
            Some(false),
            "catalog reachability and the execution body must agree: {sebas_body}"
        );

        // 0-turn placeholder create → listed.
        let key = create_session(&cli, &sb, serde_json::json!({ "agent": "claude" })).await;
        let rows = cli
            .get(format!("{}/api/sessions", sb.webui_url()))
            .send()
            .await
            .expect("sessions list")
            .json::<serde_json::Value>()
            .await
            .expect("sessions json");
        assert!(
            rows.to_string().contains(&key),
            "new session must appear in the workbench list: {rows}"
        );

        // Summary reflects the session row too.
        let summary = cli
            .get(format!("{}/api/summary", sb.webui_url()))
            .send()
            .await
            .expect("summary")
            .json::<serde_json::Value>()
            .await
            .expect("summary json");
        assert!(
            summary.to_string().contains(&key),
            "summary must reflect the session: {summary}"
        );
    }

    /// 创建对话框旅程（workbench-interaction-polish 6.3，design D2）：对话框
    /// 确认的 wire 面是 0-turn 占位创建（agent 必选 + 可选 mode/model），确认
    /// 即激活（set_focus）；取消不落任何东西；占位的首条消息 spawn 子进程。
    /// UI 交互本身（对话框开合、预选）由 testsuite-webui 浏览器旅程覆盖——
    /// 这条验收面钉的是对话框背后的 wire 契约跨真实进程成立。
    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn creation_dialog_journey() {
        let sb = Sandbox::new("acceptance", "creation-dialog");
        let cli = http_client();
        // 桩的固定回复文案：`echo:<id>` 不含 "world"，回合正文断言需要一个
        // 稳定、可区分于 prompt 的 agent 产出。
        sb.append_acp_args(&["--default-reply", "hello world"]);
        let _core = sb.start().await;

        // 1) 对话框 agent 数据源就绪（agent 必选的词汇表）。
        let kinds = cli
            .get(format!("{}/api/agents", sb.webui_url()))
            .send()
            .await
            .expect("agent kinds")
            .json::<serde_json::Value>()
            .await
            .expect("agent kinds json");
        assert!(
            kinds.to_string().contains("claude"),
            "dialog agent source must include claude: {kinds}"
        );

        // 2) 确认（mode=allow，模型缺省）→ 0-turn 占位创建且激活。
        let key = create_session(
            &cli,
            &sb,
            serde_json::json!({ "agent": "claude", "mode": "allow" }),
        )
        .await;
        let detail = cli
            .get(format!("{}/api/sessions/{key}", sb.webui_url()))
            .send()
            .await
            .expect("placeholder detail")
            .json::<serde_json::Value>()
            .await
            .expect("detail json");
        assert_eq!(
            detail["desired_mode"].as_str(),
            Some("allow"),
            "dialog mode choice must land on the wire: {detail}"
        );
        // 激活：占位即成为焦点会话（composer 就地进入跟随态的数据源）。
        let summary = cli
            .get(format!("{}/api/summary", sb.webui_url()))
            .send()
            .await
            .expect("summary")
            .json::<serde_json::Value>()
            .await
            .expect("summary json");
        assert_eq!(
            summary["active_session_key"].as_str(),
            Some(key.as_str()),
            "confirmed placeholder must be the focused session: {summary}"
        );

        // 3) 首条消息 spawn 子进程，turn 收敛 Done。
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello" }),
        )
        .await
        .expect("first message");
        assert_eq!(status, 200, "first message: {resp}");
        let _ = wait_turn_done(&cli, &sb, &key).await;
        let entries = session_entries(&cli, &sb, &key).await;
        assert_eq!(
            count_replies(&entries, "hello world"),
            1,
            "the first message must spawn the ACP child and land its reply: {entries:?}"
        );
        // 负向锚：prompt 条目只有操作者输入，不包含 agent 的 "world" 回复。
        let prompt = entries
            .iter()
            .find(|e| e["kind"].as_str() == Some("prompt"))
            .expect("the operator prompt must be in the transcript");
        assert_eq!(prompt["content"].as_str(), Some("hello"), "{prompt}");

        // 4) agent 词汇门：`agent` 里带 `:` 的命名空间形（如 `acp:claude`）不是
        //    合法 agent id——`POST /api/sessions` 的 `agent.contains(':')` 守卫
        //    直接 400（不是「旧 backend 字段被类型化拒绝」，请求里没有 backend
        //    字段）。对话框的 agent 词汇表只出配置键名 / 保留值 `sebas`。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id.clone(), "agent": "acp:claude" }),
        )
        .await
        .expect("namespaced agent create");
        assert!(
            (400..500).contains(&status),
            "an agent id containing ':' must be rejected: {status} {resp}"
        );

        // 5) 退役 wire 字段：请求体出现旧 `backend` 键（任意取值）同样 400，
        //    且文案点名必填的 `agent`——不静默忽略，旧调用方不能「看起来成功」。
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "agent": "claude",
                "backend": "acp",
            }),
        )
        .await
        .expect("legacy backend create");
        assert_eq!(
            status, 400,
            "a legacy `backend` key must be a typed 400: {resp}"
        );
        assert!(
            resp.to_string().contains("agent"),
            "the rejection must name the required `agent` field: {resp}"
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// agent-task-center 10.2：任务看板生命周期 + 双主体认领竞速
//
// 完整看板生命周期（惰性 `bd init` → 建任务 → 认领 → 释放 → 指派 → 评审 →
// 关闭）之上，加一条**真并发**的认领竞速：人（webui 的 bd actor = alice）
// 与 agent（`bd --actor claude` CLI）同时对同一个 open 任务 claim，beads 的
// 原子 claim 保证单赢家；输家经 WebUI 拿到 409 并点名持有者，看板显示赢家。
//
// 隔离红线（11.3）：`bd init` 向上发现祖先 `.beads`——项目目录必须落在仓库
// 之外的 /tmp 一次性目录（`sebas-task-center-acceptance-*`），workspace root
// 一并指过去；`SEBAS_HOME`/`HOME` 由沙箱钉住，bd 全局状态不出沙箱。
// ═══════════════════════════════════════════════════════════════════════════
mod task_center {
    use super::*;
    use std::path::Path;

    /// `bd` 可执行文件：`SEBAS_BD_BIN` 显式覆盖优先，否则 `PATH` 上的 `bd`。
    fn bd_bin() -> std::path::PathBuf {
        std::env::var_os(sebas_webui::beads_client::BD_BIN_ENV)
            .map(std::path::PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| "bd".into())
    }

    fn bd_available() -> bool {
        std::process::Command::new(bd_bin())
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    fn task_center_root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("sebas-task-center-acceptance-")
            .tempdir()
            .expect("create task-center root")
    }

    /// `bd -C <project> --json --actor <actor> <args…>`：agent 侧的进程级
    /// 主体（与 webui 进程内 spawn 的 `bd` 是两个独立进程——竞速才真实）。
    async fn bd_as(sb: &Sandbox, project_dir: &Path, actor: &str, args: &[&str]) -> (i32, String) {
        let output = tokio::process::Command::new(bd_bin())
            .current_dir(&sb.path)
            .env("HOME", &sb.path)
            .env("NO_COLOR", "1")
            .arg("-C")
            .arg(project_dir)
            .arg("--json")
            .arg("--no-color")
            .arg("--actor")
            .arg(actor)
            .args(args)
            .output()
            .await
            .expect("run bd");
        (
            output.status.code().unwrap_or(-1),
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    }

    async fn get_json(cli: &reqwest::Client, url: &str) -> (u16, serde_json::Value) {
        let resp = cli.get(url).send().await.expect("GET");
        let status = resp.status().as_u16();
        let json = resp.json::<serde_json::Value>().await.unwrap_or_default();
        (status, json)
    }

    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn task_board_lifecycle_and_claim_race_journey() {
        if !bd_available() {
            panic!(
                "任务中心验收旅程需要 bd >= 1.3.4：把 {} 指向可执行文件或加入 PATH",
                sebas_webui::beads_client::BD_BIN_ENV
            );
        }
        let sb = Sandbox::new("acceptance", "task-center");
        let root = task_center_root();
        let project_dir = root.path().join("board-project");
        std::fs::create_dir_all(&project_dir).expect("mkdir board project");
        let project_path = support::forward_slash(&project_dir);
        let root_path = support::forward_slash(root.path());

        let cli = http_client();
        // 人 = alice（bd 默认 actor 经 BEADS_ACTOR 钉定）；agent = claude 走
        // 独立 `bd` 进程（--actor claude）。
        let extra: Vec<(&str, &str)> = vec![
            ("SEBAS_WORKSPACE_ROOT", &root_path),
            ("BEADS_ACTOR", "alice"),
        ];
        let _core = sb.start_extra(&extra).await;

        // 1) 项目注册 → 任务面板首访（惰性 bd init）。
        let (status, project) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": project_path }),
        )
        .await
        .expect("register board project");
        assert_eq!(status, 201, "register project: {project}");
        let project_id = project["id"].as_str().expect("project id").to_string();
        let tasks_url = format!("{}/api/projects/{project_id}/tasks", sb.webui_url());
        let (status, board) = get_json(&cli, &tasks_url).await;
        assert_eq!(status, 200, "first visit: {board}");
        assert_eq!(board["tasks"], serde_json::json!([]));
        assert!(
            project_dir.join(".beads").is_dir(),
            "首访必须在项目目录内初始化 .beads/"
        );

        // 2) 建任务（reviewer = claude，评审闸门的元数据）。
        let (status, created) = post_json(
            &cli,
            &tasks_url,
            serde_json::json!({
                "title": "Race the claim",
                "description": "双主体认领竞速",
                "reviewer": "claude",
            }),
        )
        .await
        .expect("create task");
        assert_eq!(status, 201, "create task: {created}");
        let task_id = created["id"].as_str().expect("task id").to_string();
        assert_eq!(created["status"], "open", "新任务进公开队列: {created}");

        // 3) 双主体竞速：人（HTTP，actor alice）与 agent（bd CLI，actor
        //    claude）同时 claim 同一个 open 任务。
        let claim_url = format!("{tasks_url}/{task_id}/claim");
        let agent_dir = project_dir.clone();
        let agent_args = ["update", task_id.as_str(), "--claim"];
        let (human_result, agent_result) = tokio::join!(
            post_json(&cli, &claim_url, serde_json::json!({})),
            bd_as(&sb, &agent_dir, "claude", &agent_args),
        );
        let (human_status, human_body) = human_result.expect("human claim request");
        let (agent_code, agent_out) = agent_result;
        let human_won = human_status == 200;
        let agent_won = agent_code == 0;
        assert!(
            human_won ^ agent_won,
            "认领竞速必须单赢家（human={human_status} {human_body}, agent={agent_code} {agent_out}）"
        );

        // 4) 输家：agent 输 → HTTP 409 点名 claude；人输 → 409 点名 alice。
        if human_won {
            assert_ne!(agent_code, 0, "agent 输了却成功？{agent_out}");
            assert!(
                agent_out.contains("already claimed by alice"),
                "beads 必须在 agent 侧点名持有者: {agent_out}"
            );
            assert_eq!(human_body["assignee"], "alice");
        } else {
            assert_eq!(
                human_status, 409,
                "人输了必须 409（点名持有者）: {human_body}"
            );
            assert_eq!(
                human_body["holder"], "claude",
                "409 必须点名赢家: {human_body}"
            );
        }
        let winner = if human_won { "alice" } else { "claude" };

        // 5) 看板显示赢家：in_progress 列 + 唯一 assignee。
        let (status, board) = get_json(&cli, &tasks_url).await;
        assert_eq!(status, 200);
        let row = board["tasks"]
            .as_array()
            .expect("task list")
            .iter()
            .find(|task| task["id"] == task_id.as_str())
            .expect("task on the board");
        assert_eq!(row["status"], "in_progress", "赢家进 In progress 列: {row}");
        assert_eq!(row["assignee"], winner, "看板显示赢家: {row}");

        // 6) 归一：赢家释放回公开队列（跨 actor 的 unclaim 只有持有者能跑）。
        let (code, out) = bd_as(&sb, &project_dir, winner, &["unclaim", &task_id]).await;
        assert_eq!(code, 0, "赢家释放: {out}");
        let (status, released) = get_json(&cli, &format!("{tasks_url}/{task_id}")).await;
        assert_eq!(status, 200);
        assert_eq!(released["status"], "open", "释放回公开队列: {released}");
        assert!(
            released["assignee"].is_null(),
            "释放必须清空 assignee: {released}"
        );

        // 7) 人的完整动作面：认领 → 释放（经 HTTP，actor alice）。
        let (status, claimed) = post_json(&cli, &claim_url, serde_json::json!({}))
            .await
            .expect("human claim");
        assert_eq!(status, 200, "human claim: {claimed}");
        assert_eq!(claimed["assignee"], "alice");
        let (status, released) = post_json(
            &cli,
            &format!("{tasks_url}/{task_id}/release"),
            serde_json::json!({}),
        )
        .await
        .expect("release");
        assert_eq!(status, 200, "release: {released}");
        assert_eq!(released["status"], "open");

        // 8) 指派给 agent（词表：claude 是已配置 agent kind）——assign 只是
        //    归属，不改 status（仍 open，留在 Unassigned 列）；随后 agent 认领
        //    才进 In progress。
        let (status, assigned) = post_json(
            &cli,
            &format!("{tasks_url}/{task_id}/assign"),
            serde_json::json!({ "assignee": "claude" }),
        )
        .await
        .expect("assign");
        assert_eq!(status, 200, "assign: {assigned}");
        assert_eq!(assigned["assignee"], "claude");
        assert_eq!(
            assigned["status"], "open",
            "assign 不是 claim（状态机分离）: {assigned}"
        );

        let (code, out) = bd_as(
            &sb,
            &project_dir,
            "claude",
            &["update", &task_id, "--claim"],
        )
        .await;
        assert_eq!(code, 0, "assigned agent claims: {out}");

        let (status, reviewed) = post_json(
            &cli,
            &format!("{tasks_url}/{task_id}/review"),
            serde_json::json!({}),
        )
        .await
        .expect("review");
        assert_eq!(status, 200, "review: {reviewed}");
        assert!(
            reviewed["labels"]
                .as_array()
                .is_some_and(|labels| labels.iter().any(|label| label == "in-review")),
            "评审 = in-review label（status 保持 in_progress）: {reviewed}"
        );
        assert_eq!(reviewed["status"], "in_progress");

        // 人是放行档（非 agent kind）→ 关闭；任务落 done 区。
        let (status, closed) = post_json(
            &cli,
            &format!("{tasks_url}/{task_id}/close"),
            serde_json::json!({ "reason": "reviewed" }),
        )
        .await
        .expect("close");
        assert_eq!(status, 200, "close: {closed}");
        assert_eq!(closed["status"], "closed");
        let (status, board) = get_json(&cli, &tasks_url).await;
        assert_eq!(status, 200);
        let row = board["tasks"]
            .as_array()
            .expect("task list")
            .iter()
            .find(|task| task["id"] == task_id.as_str())
            .expect("closed task on the board");
        assert_eq!(row["status"], "closed", "done/cancelled 区: {row}");
    }
}
