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
        let first = wait_turn_done(&cli, &sb, &key).await;
        assert!(first.contains("hello"), "first turn reply: {first:?}");

        // 2) follow-up message on the same session (continue)
        let (msg_status, msg_resp) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello" }),
        )
        .await
        .expect("send follow-up");
        assert_eq!(msg_status, 200, "follow-up message: {msg_resp}");
        let second = wait_turn_done(&cli, &sb, &key).await;
        assert!(!second.is_empty(), "second turn must produce output");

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
    /// provider，Direct 环境变量指向 fake 上游；断言经 fake-claude journal
    /// 离线完成（零真实凭据、零真实外呼）。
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
        // Direct 环境变量注入面的离线证据（fake-claude 把子进程 env 记进 journal）。
        let journal = sb.journal_fake_agent();

        let _core = sb.start().await;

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

        // 4) spawn 期解析：会话跑一轮，fake-claude journal 证明 Direct env
        //    （上游端点 + 哑凭据）确实到达 agent 子进程——provider 管理面与
        //    会话/执行体两条能力的接缝。
        let key = create_session(
            &cli,
            &sb,
            serde_json::json!({ "prompt": "hello", "agent": "claude" }),
        )
        .await;
        let transcript = wait_turn_done(&cli, &sb, &key).await;
        assert!(transcript.contains("hello"), "turn reply: {transcript:?}");

        let journal_text = std::fs::read_to_string(&journal).expect("fake-claude journal");
        let env = journal_text
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|line| line["dir"] == "meta_env")
            .map(|line| line["msg"]["env"].clone())
            .unwrap_or_else(|| panic!("fake-claude journal must carry meta_env: {journal_text}"));
        assert_eq!(
            env["ANTHROPIC_BASE_URL"].as_str(),
            Some(fake.base_url.as_str()),
            "the default provider's upstream reaches the agent child: {env}"
        );
        assert_eq!(
            env["ANTHROPIC_AUTH_TOKEN"].as_str(),
            Some("sk-fake-upstream-dummy"),
            "the stored (dummy) key reaches the agent child: {env}"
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

    /// Built-in-slot (native/PI) journey（embed-pi-agent-runtime 6.3）：
    /// `agent: "native"` 的会话跑**进程内** pi（无子进程、无 pi 安装），provider
    /// 经 BFF 登记、密钥只在内存注入，上游是 `sebas fake-provider`。
    /// 断言：native 槽位会话 key 为 web 形态、工具环收敛到 fake 上游终文本、
    /// 模型面来自 provider 注册表。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "acceptance journey; run with -- --ignored or invoke testsuite-acceptance"]
    async fn builtin_pi_slot_completes_a_turn_journey() {
        use sebas_provider::fake_provider::FINAL_TEXT;

        let sb = Sandbox::new("acceptance", "builtin-pi");
        let cli = http_client();

        // embedded pi 的会话落点 + fake 上游（provider 经 BFF 登记，见下）。
        let pi_sessions = sb.path.join("pi-sessions");
        std::fs::create_dir_all(&pi_sessions).expect("mkdir pi-sessions");
        sb.set_agent_pi_sessions_dir(&support::forward_slash(&pi_sessions));
        // 首启经 legacy `defaults.json` 把默认 provider 导入状态库——embedded pi
        // 的桥/凭据解析只枚举 `default_selection` 指向的 provider。
        std::fs::write(sb.path.join("defaults.json"), r#"{"provider": "piup"}"#)
            .expect("write defaults.json");
        let _fake = sb.spawn_fake_provider(None).await;

        let (mut core, dashboard) = sb.spawn_core_inprocess_webui(&[]);
        let dashboard_url = format!("http://127.0.0.1:{dashboard}");
        let hint = sb.path.clone();
        let health_cli = cli.clone();
        let health_url = dashboard_url.clone();
        wait_for("in-process webui health", STARTUP, &hint, move || {
            let cli = health_cli.clone();
            let url = health_url.clone();
            Box::pin(async move {
                cli.get(format!("{url}/health"))
                    .send()
                    .await
                    .ok()?
                    .text()
                    .await
                    .ok()
                    .map(|b| b.trim() == "ok")
                    .filter(|ok| *ok)
            })
        })
        .await;

        // 经 BFF 登记 anthropic provider：端点指 fake 上游、密钥进 core 状态库
        // （pi 侧经内存凭据注入，不落盘）。
        let (status, body) = post_json(
            &cli,
            &format!("{dashboard_url}/api/providers"),
            serde_json::json!({
                "name": "piup",
                "protocol": "anthropic",
                "base_url_anthropic": _fake.base_url,
                "api_key": PI_ACCEPTANCE_KEY,
            }),
        )
        .await
        .expect("create pi provider via webui BFF");
        assert_eq!(status, 201, "provider create: {body}");

        // 会话必须从属于项目：先注册沙箱场景项目并带上（进程内 webui 的端口与
        // `$sb.webui_url()` 不同，注册走 dashboard_url）。
        let (pstatus, pbody) = post_json(
            &cli,
            &format!("{dashboard_url}/api/projects"),
            serde_json::json!({ "path": support::forward_slash(&sb.path) }),
        )
        .await
        .expect("register scene project");
        assert_eq!(pstatus, 201, "register scene project: {pbody}");
        let project_id = pbody["id"].as_str().expect("project id").to_string();

        let (status, resp) = post_json(
            &cli,
            &format!("{dashboard_url}/api/sessions"),
            serde_json::json!({
                "prompt": "hello",
                "agent": "native",
                "project_id": project_id,
            }),
        )
        .await
        .expect("create native(PI) session");
        assert_eq!(status, 201, "native spawn must not be rejected: {resp}");
        let key = resp["key"].as_str().expect("session key").to_string();
        assert!(
            key.starts_with("web") && !key.contains("agent-"),
            "the native slot runs on pi under a web-form key: {key}"
        );

        let url = format!("{dashboard_url}/api/sessions/{key}");
        // 回合完成：fake 上游内置规则驱动工具环收敛到确定性终文本。
        let detail = wait_for("the pi turn to complete", TURN, &hint, move || {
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
                let body_text = v["entries"].as_array().map(|b| {
                    b.iter()
                        .filter_map(|x| x["content"].as_str())
                        .collect::<Vec<_>>()
                        .join("")
                })?;
                body_text.contains(FINAL_TEXT).then_some(v)
            })
        })
        .await;
        assert!(
            detail["available_models"]
                .as_array()
                .map(|m| m
                    .iter()
                    .filter_map(|x| x.as_str())
                    .any(|m| m.starts_with("anthropic/")))
                .unwrap_or(false),
            "the model surface comes from the provider registry: {detail}"
        );

        let _ = &mut core;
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

        // Composer agent dropdown has data (fake-claude registered in config).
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
        let transcript = wait_turn_done(&cli, &sb, &key).await;
        assert!(
            transcript.contains("hello") && transcript.contains("world"),
            "first message must spawn and answer: {transcript:?}"
        );

        // 4) agent 词汇门（对话框的 agent 词汇表 = 配置键名/native；旧 backend
        //    词汇在 wire 上被类型化拒绝——对话框选不出也发不出这些值）。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id.clone(), "agent": "acp:claude" }),
        )
        .await
        .expect("legacy agent create");
        assert!(
            (400..500).contains(&status),
            "legacy backend word must be rejected: {status} {resp}"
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
