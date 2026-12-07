//! End-to-end coverage of the Claude model-setting feature.
//!
//! Two layers, one journey（add-claude-model-slots 2.2：模型 env 的来源改为
//! claude agent 的档位映射）:
//!
//! 1. **env 注入层**：`sebas::spawn_env::resolve_spawn_overrides` 算出来的
//!    `extra_env`（endpoint 键 `ANTHROPIC_BASE_URL` /
//!    `ANTHROPIC_AUTH_TOKEN` + 由 agent 档位映射派生的模型键
//!    `ANTHROPIC_MODEL` / `ANTHROPIC_DEFAULT_{FABLE,OPUS,SONNET,HAIKU}_MODEL`
//!    / `CLAUDE_CODE_SUBAGENT_MODEL`）真的进了 fake-claude 子进程，由
//!    fake-claude 启动期 journal `meta.env` 行回读断言。
//! 2. **SetModel 控制协议层**：环境里钉了默认模型后，`mgr.set_model(...)`
//!    走 cc-agent-sdk 的 set_model 控制协议依然把 assistant 帧 model 字段
//!    从默认值切到请求值；切回 "default" 后 fake 的 init 帧观察值 "fake"
//!    覆盖乐观值（D5 自愈）。
//!
//! 整个测试与既有 `sebas-acp/tests/claude_model_selection.rs` 的形态
//! 对齐：fake-claude binary 通过 `--journal PATH` 把 argv/env/frame 写盘，
//! 断言用轮询读 journal。

use sebas::spawn_env::resolve_spawn_overrides;
use sebas_acp::claude::ClaudeCodeDriver;
use sebas_acp::claude::manager::SessionManager;
use sebas_acp::claude::session::{DriverCommand, DriverEvent};
use sebas_dispatch::provider_state::{ProviderMode, ProviderRuntimeState};
use sebas_dispatch::state_store::{DefaultSelection, PersistedState};
use sebas_dispatch::test_engine;
use sebas_models::agent::{ModelSlot, ModelSlotMapping};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// （add-claude-model-slots）测试用档位映射。
fn mapping(slots: &[(ModelSlot, &str)], default_slot: ModelSlot) -> ModelSlotMapping {
    ModelSlotMapping::new(
        slots
            .iter()
            .map(|(s, m)| (*s, m.to_string()))
            .collect::<BTreeMap<_, _>>(),
        default_slot,
    )
    .expect("test mapping is valid")
}

/// 串行化所有 env 读写（api key 变量跨进程可见，并发跑会让别的测试误读
/// 错的值；与 `src/spawn_env.rs` 测试同惯例）。状态库隔离由 test_engine
/// 的全局串行锁自理。
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn workspace_target() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug")
}

fn fake() -> PathBuf {
    workspace_target().join(format!("fake-claude-cli{}", std::env::consts::EXE_SUFFIX))
}

/// 每个测试独享的 journal 路径（并行测试互不串写）。
fn journal(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sebas-model-env-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("journal dir");
    dir.join(format!("{tag}.jsonl"))
}

/// 轮询 journal 直到出现 `meta_env` 行（fake-claude 启动期写入），返回
/// `msg.env` 子对象。
fn wait_meta_env(journal_path: &PathBuf) -> serde_json::Value {
    for _ in 0..200 {
        if let Ok(content) = std::fs::read_to_string(journal_path) {
            for line in content.lines() {
                if !line.contains("\"dir\":\"meta_env\"") || !line.contains("ANTHROPIC_BASE_URL") {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line)
                    && let Some(env) = v.pointer("/msg/env").cloned()
                {
                    return env;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("no meta_env line in {} within 10s", journal_path.display());
}

/// 装一个预置 provider 条目的内存状态引擎（retire-legacy-state-json 3.4：
/// provider 目录只认状态库，overlay 文件与 `SEBAS_ROUTER_PROVIDER_OVERLAY`
/// env 已退休），再 export provider 用的 API key 环境变量。RAII guard 在
/// 析构时还原 env 并清空引擎（`EngineGuard` 自带的全局串行锁与 ENV_LOCK
/// 互不冲突——前者只锁引擎安装，后者锁 env）。
struct FixtureGuard {
    _engine_guard: test_engine::EngineGuard,
    api_key_env: String,
}

impl FixtureGuard {
    fn new(provider: &str, api_key_env: &str, api_key_value: &str, provider_body: &str) -> Self {
        // `provider` is documentation for the call site — asserts that
        // provider_body actually names it (catches copy-paste typos).
        assert!(
            provider_body.contains(&format!("\"{provider}\"")),
            "provider body must mention provider {provider:?}"
        );
        let item: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(provider_body).expect("provider item JSON");
        let mut state = PersistedState::default();
        state.providers.insert(provider.to_string(), item);
        let (_, guard) = test_engine::install_fresh_with(state);
        // SAFETY: ENV_LOCK held across the whole test body.
        unsafe {
            std::env::set_var(api_key_env, api_key_value);
        }
        Self {
            _engine_guard: guard,
            api_key_env: api_key_env.to_string(),
        }
    }
}

impl Drop for FixtureGuard {
    fn drop(&mut self) {
        // SAFETY: ENV_LOCK held across the whole test body.
        unsafe {
            std::env::remove_var(&self.api_key_env);
        }
    }
}

async fn drain_until<F: Fn(&DriverEvent) -> bool>(
    mgr: &SessionManager,
    id: &str,
    pred: F,
) -> DriverEvent {
    for _ in 0..20 {
        let evt = tokio::time::timeout(Duration::from_secs(5), mgr.next_event(id))
            .await
            .expect("event timeout")
            .expect("stream open");
        if pred(&evt) {
            return evt;
        }
    }
    panic!("no matching event within 20 reads");
}

/// 第一关：Direct 模式 + deepseek provider + agent 档位映射，
/// resolve_spawn_overrides 输出的 (extra_env, extra_args) 完整到达 claude
/// 子进程。
///
/// fake-claude 的 `meta.env` journal 行把这些键原样记下：
///   - ANTHROPIC_BASE_URL, ANTHROPIC_AUTH_TOKEN（来自 driver.resolve_env 的
///     Direct+Anthropic 分支——preset "deepseek" 给出 base_url_anthropic）
///   - 档位映射派生的模型键：ANTHROPIC_MODEL = 默认档值、各启用档
///     ANTHROPIC_DEFAULT_*_MODEL、CLAUDE_CODE_SUBAGENT_MODEL = 最弱启用档值
#[allow(clippy::await_holding_lock)] // 串行锁有意横跨整个测试调用
#[tokio::test(flavor = "multi_thread")]
async fn direct_provider_injects_endpoint_and_slot_mapping_env_into_claude_child() {
    let _g = ENV_LOCK.lock().unwrap();
    let journal_path = journal("slot_env");
    let _ = std::fs::remove_file(&journal_path);

    let state = ProviderRuntimeState {
        mode: ProviderMode::Direct {
            provider: "deepseek".into(),
        },
        default_selection: Some(DefaultSelection::new("deepseek")),
    };
    let _env_guard = FixtureGuard::new(
        "deepseek",
        "DEEPSEEK_API_KEY",
        "sk-test-deepseek",
        r#"{
            "preset": "deepseek",
            "api_key_env": "DEEPSEEK_API_KEY"
        }"#,
    );

    // 档位映射：opus/sonnet 启用，sonnet 默认；haiku/fable 停用。
    let m = mapping(
        &[
            (ModelSlot::Opus, "deepseek-v4-pro"),
            (ModelSlot::Sonnet, "deepseek-v4-flash"),
        ],
        ModelSlot::Sonnet,
    );

    // 走真实调用链：resolve_spawn_overrides 是 session_boot::spawn_overrides
    // 的核心，被 acp_spawn_and_activate / acp_resume_and_activate 用。
    let (extra_env, extra_args) = resolve_spawn_overrides(&ClaudeCodeDriver, &state, Some(&m));

    let keys: std::collections::HashSet<&str> = extra_env.iter().map(|(k, _)| k.as_str()).collect();
    for required in [
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "CLAUDE_CODE_SUBAGENT_MODEL",
    ] {
        assert!(
            keys.contains(required),
            "resolve_spawn_overrides must produce {required}, got keys={keys:?}"
        );
    }
    assert!(
        !keys.contains("ANTHROPIC_DEFAULT_HAIKU_MODEL"),
        "停用档不得出键：{keys:?}"
    );
    let auth = extra_env
        .iter()
        .find(|(k, _)| k == "ANTHROPIC_AUTH_TOKEN")
        .map(|(_, v)| v.as_str())
        .expect("checked above");
    assert_eq!(
        auth, "sk-test-deepseek",
        "API key must propagate from env var to ANTHROPIC_AUTH_TOKEN"
    );

    // Spawn fake-claude with the resolved env + args.
    let mut command = vec![fake().to_str().unwrap().to_string()];
    command.push("--journal".into());
    command.push(journal_path.to_str().unwrap().into());
    command.extend(extra_args.iter().cloned());

    let mgr = SessionManager::claude_only(Duration::from_secs(15));
    let _session_id = mgr
        .create_claude_session(
            command[0].as_str(),
            command[1..].to_vec(),
            None,
            extra_env.clone(),
            "".into(),
        )
        .await
        .expect("spawn");

    // fake-claude dumps `meta.env` at startup (before any prompt arrives),
    // so we can read it immediately without driving a turn.
    let env_dump = wait_meta_env(&journal_path);
    let s = |k: &str| env_dump[k].as_str().unwrap_or("<missing>").to_string();

    // Endpoint keys
    assert!(
        s("ANTHROPIC_BASE_URL").starts_with("http"),
        "BASE_URL must be a URL string, got {:?}",
        env_dump["ANTHROPIC_BASE_URL"]
    );
    assert_eq!(
        s("ANTHROPIC_AUTH_TOKEN"),
        "sk-test-deepseek",
        "AUTH_TOKEN must match the api_key_env value"
    );

    // Slot-mapping-derived model env.
    assert_eq!(
        s("ANTHROPIC_MODEL"),
        "deepseek-v4-flash",
        "default slot (sonnet) → ANTHROPIC_MODEL"
    );
    assert_eq!(s("ANTHROPIC_DEFAULT_OPUS_MODEL"), "deepseek-v4-pro");
    assert_eq!(s("ANTHROPIC_DEFAULT_SONNET_MODEL"), "deepseek-v4-flash");
    assert_eq!(
        s("CLAUDE_CODE_SUBAGENT_MODEL"),
        "deepseek-v4-flash",
        "weakest enabled slot (sonnet)"
    );
    assert!(
        env_dump["ANTHROPIC_DEFAULT_HAIKU_MODEL"].is_null(),
        "disabled slot must not be injected; got {:?}",
        env_dump["ANTHROPIC_DEFAULT_HAIKU_MODEL"]
    );

    // ANTHROPIC_API_KEY is not injected by sebas; null is correct.
    assert!(
        env_dump["ANTHROPIC_API_KEY"].is_null(),
        "ANTHROPIC_API_KEY must remain unset (sebas only injects AUTH_TOKEN); got {:?}",
        env_dump["ANTHROPIC_API_KEY"]
    );

    let _ = std::fs::remove_file(&journal_path);
}

/// 第三关（add-claude-model-slots 2.2/spec claude-env-cover「Mapping applies
/// identically across provider modes」）：档位映射派生的模型 env 与 provider
/// 模式解耦——真实子进程回读，证明模式特判确实消亡。
///
/// lean-workbench-phase1 D5：`router` 模式退役后，本关的 Router 半边不再存在；
/// Direct 模式已在上一关覆盖，此处只保留 Off（无凭据）模式下模型键仍到达子进程
/// 的正交性断言。
#[allow(clippy::await_holding_lock)] // 串行锁有意横跨整个测试调用
#[tokio::test(flavor = "multi_thread")]
async fn off_mode_injects_slot_mapping_env_into_claude_child() {
    let _g = ENV_LOCK.lock().unwrap();
    let journal_path = journal("off_slot_env");
    let _ = std::fs::remove_file(&journal_path);

    // Off 模式没有 provider 凭据解析（凭据半边为空），模型 env 仍由档位
    // 映射独立注入——正是本关要钉的正交性。
    let state = ProviderRuntimeState {
        mode: ProviderMode::Off,
        default_selection: None,
    };
    // 映射：opus/sonnet 启用，opus 默认；fable/haiku 停用。
    let m = mapping(
        &[
            (ModelSlot::Opus, "off-opus"),
            (ModelSlot::Sonnet, "off-sonnet"),
        ],
        ModelSlot::Opus,
    );
    let (extra_env, extra_args) = resolve_spawn_overrides(&ClaudeCodeDriver, &state, Some(&m));
    assert!(
        extra_args.is_empty(),
        "no --model argv in any provider mode: {extra_args:?}"
    );

    let mut command = vec![fake().to_str().unwrap().to_string()];
    command.push("--journal".into());
    command.push(journal_path.to_str().unwrap().into());
    command.extend(extra_args);

    let mgr = SessionManager::claude_only(Duration::from_secs(15));
    mgr.create_claude_session(
        command[0].as_str(),
        command[1..].to_vec(),
        None,
        extra_env,
        "".into(),
    )
    .await
    .expect("spawn under Off mode");

    let env_dump = wait_meta_env(&journal_path);
    let s = |k: &str| env_dump[k].as_str().unwrap_or("<missing>").to_string();
    assert_eq!(
        s("ANTHROPIC_MODEL"),
        "off-opus",
        "default slot → ANTHROPIC_MODEL under Off mode"
    );
    assert_eq!(s("ANTHROPIC_DEFAULT_OPUS_MODEL"), "off-opus");
    assert_eq!(s("ANTHROPIC_DEFAULT_SONNET_MODEL"), "off-sonnet");
    assert_eq!(
        s("CLAUDE_CODE_SUBAGENT_MODEL"),
        "off-sonnet",
        "weakest enabled slot → SUBAGENT"
    );
    assert!(
        env_dump["ANTHROPIC_DEFAULT_HAIKU_MODEL"].is_null(),
        "disabled slot must not be injected under Off mode; got {:?}",
        env_dump["ANTHROPIC_DEFAULT_HAIKU_MODEL"]
    );

    let _ = std::fs::remove_file(&journal_path);
}
///
/// 验证「env 钉默认模型」与「运行时切模型」不冲突：映射给的是
/// "deepseek-v4-flash"，但 fake-claude 跑 hello 场景时 set_model("opus")
/// 切完下一回合报 "opus"；切回 "default" 时 fake 的 init 帧 "fake" 覆盖
/// 乐观值（D5 自愈）。
#[allow(clippy::await_holding_lock)] // 串行锁有意横跨整个测试调用
#[tokio::test(flavor = "multi_thread")]
async fn set_model_after_slot_env_takes_effect_from_next_turn() {
    let _g = ENV_LOCK.lock().unwrap();
    let journal_path = journal("set_model_under_slots");
    let _ = std::fs::remove_file(&journal_path);

    let _env_guard = FixtureGuard::new(
        "deepseek",
        "DEEPSEEK_API_KEY",
        "sk-test-deepseek",
        r#"{
            "preset": "deepseek",
            "api_key_env": "DEEPSEEK_API_KEY"
        }"#,
    );

    let state = ProviderRuntimeState {
        mode: ProviderMode::Direct {
            provider: "deepseek".into(),
        },
        default_selection: Some(DefaultSelection::new("deepseek")),
    };
    let m = mapping(
        &[
            (ModelSlot::Opus, "deepseek-v4-pro"),
            (ModelSlot::Sonnet, "deepseek-v4-flash"),
        ],
        ModelSlot::Sonnet,
    );
    let (extra_env, extra_args) = resolve_spawn_overrides(&ClaudeCodeDriver, &state, Some(&m));

    let mut command = vec![fake().to_str().unwrap().to_string()];
    command.push("--journal".into());
    command.push(journal_path.to_str().unwrap().into());
    command.extend(extra_args);

    let mgr = SessionManager::claude_only(Duration::from_secs(15));
    let session_id = mgr
        .create_claude_session(
            command[0].as_str(),
            command[1..].to_vec(),
            None,
            extra_env,
            "".into(),
        )
        .await
        .expect("spawn");

    // 1) First turn: init 帧 model = "fake" → ModelChanged("fake").
    mgr.send(
        &session_id,
        DriverCommand::CreateSession {
            session_id: session_id.clone(),
            prompt: "hello".into(),
        },
    )
    .await
    .expect("first prompt");
    let evt = drain_until(&mgr, &session_id, |e| {
        matches!(e, DriverEvent::ModelChanged { .. })
    })
    .await;
    assert!(
        matches!(evt, DriverEvent::ModelChanged { ref model_id, .. } if model_id == "fake"),
        "first turn's init frame must observe the agent's actual model 'fake', got {evt:?}"
    );
    drain_until(&mgr, &session_id, |e| {
        matches!(e, DriverEvent::Finished { .. })
    })
    .await;

    // 2) Switch to "opus": optimistic ModelChanged("opus"), fake's assistant
    //    frame next turn reports "opus".
    mgr.set_model(&session_id, "opus").await.expect("set opus");
    let evt = drain_until(&mgr, &session_id, |e| {
        matches!(e, DriverEvent::ModelChanged { .. })
    })
    .await;
    assert!(
        matches!(evt, DriverEvent::ModelChanged { ref model_id, .. } if model_id == "opus"),
        "optimistic update must announce the requested model, got {evt:?}"
    );

    // 3) Switch back to "default": optimistic ModelChanged("default"); next
    //    turn's init-frame observation "fake" must overwrite the optimistic
    //    value (D5 self-heal). The cover env in the child process is
    //    irrelevant here — fake's init frame still reports "fake" because
    //    it ignores the cover env (it's not a real claude).
    mgr.set_model(&session_id, "default")
        .await
        .expect("set default");
    let evt = drain_until(&mgr, &session_id, |e| {
        matches!(e, DriverEvent::ModelChanged { .. })
    })
    .await;
    assert!(
        matches!(evt, DriverEvent::ModelChanged { ref model_id, .. } if model_id == "default"),
        "switching to default first emits optimistic default, got {evt:?}"
    );

    mgr.send(
        &session_id,
        DriverCommand::CreateSession {
            session_id: session_id.clone(),
            prompt: "hello".into(),
        },
    )
    .await
    .expect("third prompt");
    let evt = drain_until(&mgr, &session_id, |e| {
        matches!(e, DriverEvent::ModelChanged { .. })
    })
    .await;
    assert!(
        matches!(evt, DriverEvent::ModelChanged { ref model_id, .. } if model_id == "fake"),
        "frame observation must overwrite optimistic 'default' with the agent's real model; \
         cover env does not change fake's reported model, got {evt:?}"
    );
    drain_until(&mgr, &session_id, |e| {
        matches!(e, DriverEvent::Finished { .. })
    })
    .await;

    let _ = std::fs::remove_file(&journal_path);
}
