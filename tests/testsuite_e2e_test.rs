//! Process-level e2e for the single-process workbench
//! (lean-workbench-phase1 D1/D10): one bare `sebas` child serves the HTTP/WS
//! surface, owns the session engine, and spawns the agent children (the
//! workspace-built `fake-acp-agent` ACP stub) or runs the in-process `sebas`
//! kernel. `sebas fake-provider` is spawned as an independent upstream when a
//! journey needs the `test/<scenario>` scenario models.
//!
//! Every case runs in a throwaway sandbox (`support::Sandbox`) — config file,
//! state DBs, skills dir and every log inside it; the webui binds a probed free
//! port. Nothing touches the operator's real `~/.sebas`.
//!
//! Opt-in only (`#[ignore]`): process spawning is seconds-scale, so these
//! never run in the default `cargo test` gate. Run them with
//! `cargo test --test testsuite_e2e_test -- --ignored` or `invoke testsuite-e2e`.
//! Any panic keeps the sandbox dir (with the workbench log) for postmortem —
//! the path is printed on drop.
use std::path::Path;

use std::time::Duration;

mod support;

use support::{
    Sandbox, WsStream, forward_slash, free_port, http_client, next_ws_frame, post_json,
    scene_project_id, spawn_title_stub_upstream, wait_for, wait_reachable, ws_connect,
};

// ===========================================================================
// Shared helpers and constants (visible to every group below via
// `use super::*;`). Test functions live in the `mod` groups that follow.
// ===========================================================================

// ---------------------------------------------------------------------------
// fake-provider-upstream：本地 Anthropic 线协议假上游（零 token）接线
// ---------------------------------------------------------------------------
/// 假上游内置规则的确定性文案（`sebas_provider::fake_provider` 常量；测试侧
/// 独立钉死字面量，避免断言随实现漂移而静默放宽）。
const FAKE_PLAIN_TEXT: &str = "fake-provider: no tools requested";

/// 读 NDJSON 行（fake-provider journal），空行跳过。
fn read_jsonl(path: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// 读 core 的**本地**回合用量账本（`usage_local.db`，add-local-usage-statistics
/// 3.2/D5）全表，按 id 升序（= 完成顺序）。ACP/pi 会话的回合永不经过 router
/// → 恒落本地账；库文件/表尚未出现时返回空表——配合 `wait_for` 轮询。
fn read_local_usage_rows(path: &std::path::Path) -> Vec<sebas::usage_local::LocalUsageRow> {
    use sebas::usage_local::LocalUsageRow;
    use sebas_db::record::Record;

    if !path.exists() {
        return Vec::new();
    }
    let Ok(conn) = sebas_db::conn::open_readonly(path) else {
        return Vec::new();
    };
    let sql = format!(
        "SELECT {} FROM local_usage_records ORDER BY id",
        <LocalUsageRow as Record>::COLUMNS.join(", ")
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], LocalUsageRow::from_row) else {
        return Vec::new();
    };
    rows.filter_map(|r| r.ok()).collect()
}

/// Poll the session detail until the current turn settles to Done.
async fn wait_turn_done(cli: &reqwest::Client, sb: &Sandbox, detail_url: &str) {
    wait_for(
        "session turn to reach Done",
        Duration::from_secs(25),
        &sb.path.clone(),
        {
            let cli = cli.clone();
            let url = detail_url.to_string();
            move || {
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
                    (v["status_slug"].as_str() == Some("done")).then_some(())
                })
            }
        },
    )
    .await;
}

/// POST a 0-turn placeholder session bound to `project_id`; returns the
/// encoded session key.
async fn create_project_placeholder(
    cli: &reqwest::Client,
    sb: &Sandbox,
    project_id: &str,
    tag: &str,
) -> String {
    let (status, body) = post_json(
        cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "agent": "claude", "project_id": project_id }),
    )
    .await
    .unwrap_or_else(|e| panic!("create placeholder {tag}: {e}"));
    assert_eq!(status, 201, "placeholder {tag}: {body}");
    body["key"].as_str().expect("key").to_string()
}

/// GET a URL, return (status, json body). Err on transport failure.
async fn get_json_status(
    cli: &reqwest::Client,
    url: &str,
) -> Result<(u16, serde_json::Value), String> {
    let resp = cli
        .get(url)
        .send()
        .await
        .map_err(|e| format!("GET {url}: {e}"))?;
    let status = resp.status().as_u16();
    let json = resp
        .json()
        .await
        .map_err(|e| format!("body of {url}: {e}"))?;
    Ok((status, json))
}

// ── fix-webui-streaming-liveness 6.1/6.2/6.3：流式活性与瘦 summary ─────────
/// One `turn.append` notification's **content** entry texts (prompt/tool
/// entries excluded) — the per-frame streaming unit the assertions count.
fn append_frame_texts(ev: &serde_json::Value) -> Vec<String> {
    ev["params"]["entries"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter(|e| e["kind"].as_str() == Some("content"))
                .filter_map(|e| e["content"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// own-sebas-agent：内置 `sebas` 槽位在单进程工作台内运行。旅程不装配任何 ACP
// 桩，改用 `sebas fake-provider` 作为 LLM 上游：起单进程工作台 → 经 BFF
// `POST /api/providers` 登记 anthropic provider（端点指 fake 的 addr）→ 建
// `agent = "sebas"` 会话。回合形状由 fake 内置规则驱动（带 tools 无
// tool_result → tool_use；有 → 终文本）。
// ---------------------------------------------------------------------------

/// 沙箱注入 provider 的 key（fake-provider journal 里看到的认证真值）。
const SEBAS_E2E_KEY: &str = "sk-sebas-e2e-injected";

/// 登记给内置内核的模型 id：**故意不是场景 id**（`test` / `test/*` 走上游
/// 场景表，会绕过内置工具环规则与 `--scenario` 剧本）。真端点行必须带模型面
/// （条目契约），因此登记一个上游视作未知 id 的模型——与旧「无模型面 → 兜底
/// 模型」的形状一致。
const SEBAS_E2E_MODEL: &str = "claude-sonnet-4-5";

/// 组装「内置 sebas 槽位 → fake-provider 上游」栈（单进程：工作台与 in-process
/// webui 同属一个 `sebas` child，无独立 webui 进程）。`scenario` 是可选
/// `(文件名, 剧本 JSON)`：`None` 走 fake 内置规则（带 tools 无 tool_result →
/// tool_use；有 → 终文本）。
///
/// 返回的 FakeUpstream / Child 由调用方绑定保活（`sb` 自带收尾清理）。
async fn spawn_sebas_fake_provider_stack(
    sub: &str,
    scenario: Option<(&str, serde_json::Value)>,
) -> (Sandbox, support::FakeUpstream, tokio::process::Child) {
    let sb = Sandbox::new("testsuite_e2e", sub);

    let scenario_path = scenario.map(|(name, body)| write_sebas_scenario(&sb, name, body));
    let fake = sb.spawn_fake_provider(scenario_path.as_deref()).await;
    let (core, _dashboard_port) = sb.spawn_core_inprocess_webui(&[]);
    wait_reachable(&http_client(), &sb).await;
    register_sebas_provider(&http_client(), &sb, &fake.base_url).await;
    (sb, fake, core)
}

/// BFF 建 provider（写入状态库）——内置内核的端点/密钥/模型面解析源。
///
/// 模型面登记 [`SEBAS_E2E_MODEL`]（**故意不是场景 id**）：fake-provider 对已知
/// 场景 id（`test`、`test/text`…）走场景应答，会绕过内置工具环规则与
/// `--scenario` 剧本；上游视作未知 id 时内置规则与剧本才生效——这是本套件多数
/// 旅程依赖的形状。带场景模型面的注册（含 UI 切换生效）由浏览器套件
/// `tasks.py` 的 native 装配覆盖。
async fn register_sebas_provider(cli: &reqwest::Client, sb: &Sandbox, base_url: &str) {
    let (status, body) = post_json(
        cli,
        &format!("{}/api/providers", sb.webui_url()),
        serde_json::json!({
            "name": "sebasup",
            "base_url": base_url,
            "api_key": SEBAS_E2E_KEY,
            "models": [SEBAS_E2E_MODEL],
        }),
    )
    .await
    .expect("create sebas provider via BFF");
    assert_eq!(status, 201, "provider create: {body}");
}

/// 写一份 fake-provider 剧本（JSON 顶层数组）到沙箱，返回路径。
fn write_sebas_scenario(
    sb: &Sandbox,
    name: &str,
    responses: serde_json::Value,
) -> std::path::PathBuf {
    let path = sb.path.join(name);
    std::fs::write(&path, responses.to_string()).expect("write fake-provider scenario");
    path
}

/// 组装「内置 sebas 槽位 → **进程内** fake provider」栈：只有单进程工作台，
/// **零假上游子进程、零端口、零凭据**。回合形状与
/// [`spawn_sebas_fake_provider_stack`] 的内置规则一致（未知模型 id：带 tools
/// 无 tool_result → tool_use；有 tool_result → 终文本），场景模型（`test/*`）
/// 同样可用——差别只在传输：请求不出网。
async fn spawn_sebas_fake_stack(sub: &str) -> (Sandbox, tokio::process::Child) {
    let sb = Sandbox::new("testsuite_e2e", sub);
    let (core, _dashboard_port) = sb.spawn_core_inprocess_webui(&[]);
    wait_reachable(&http_client(), &sb).await;
    register_sebas_fake_provider(&http_client(), &sb).await;
    (sb, core)
}

/// BFF 建**进程内 fake** provider（`base_url = "fake://"`）：无端点、无凭据。
///
/// 与 [`register_sebas_provider`] 同理**故意不登记模型面**：默认模型落
/// `fake-provider`（非场景 id），进程内 fake 因此走内置工具环规则，既有旅程
/// 的形状不变。
async fn register_sebas_fake_provider(cli: &reqwest::Client, sb: &Sandbox) {
    let (status, body) = post_json(
        cli,
        &format!("{}/api/providers", sb.webui_url()),
        serde_json::json!({ "name": "sebasup", "base_url": "fake://" }),
    )
    .await
    .expect("create in-process fake provider via BFF");
    assert_eq!(status, 201, "fake provider create: {body}");
}

/// 连 `/ws` 并等核心通道订阅上线（`session.resync` 即信号；4s 未到说明订阅
/// 已在前置检查期间上线，与既有 claude drip 用例同款容忍）。
async fn ws_subscribe(sb: &Sandbox) -> WsStream {
    let mut ws = ws_connect(&sb.webui_url()).await;
    let _ = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let ev = next_ws_frame(&mut ws).await;
            if ev["method"] == "session.resync" {
                break;
            }
        }
    })
    .await;
    ws
}

/// 一条 native/pi 回合在用户面留下的痕迹。
#[derive(Default, Debug)]
struct NativeTurnTrace {
    /// 转录条目（element_type, content）依到达顺序。
    entries: Vec<(String, String)>,
    /// 携带条目的 `turn.append` 帧数（增量呈现/滴流的证据）。
    frames: usize,
}

impl NativeTurnTrace {
    /// 用户面正文（条目内容原样拼接——正文按 delta 逐条落账，
    /// 分块粒度是实现细节，拼接后才是操作者看到的一整段）。
    fn joined(&self) -> String {
        self.entries.iter().map(|(_, c)| c.as_str()).collect()
    }
}

/// 读会话详情的转录条目（element_type, content）。
async fn fetch_session_entries(cli: &reqwest::Client, url: &str) -> Option<Vec<(String, String)>> {
    let v = cli
        .get(url)
        .send()
        .await
        .ok()?
        .json::<serde_json::Value>()
        .await
        .ok()?;
    Some(
        v["entries"]
            .as_array()?
            .iter()
            .map(|e| {
                (
                    e["element_type"].as_str().unwrap_or("markdown").to_string(),
                    e["content"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect(),
    )
}

/// 轮询会话详情直到转录里出现含 `needle` 的条目并返回全部条目。
///
/// cancel / error 的 `⚠` 尾随行落在「🗒 turn summary」**之后**（内核先发
/// 回合摘要、会话任务再发错误事件），收尾标记不能作为等待条件。
async fn wait_entry_containing(
    cli: &reqwest::Client,
    sb: &Sandbox,
    key: &str,
    needle: &str,
) -> Vec<(String, String)> {
    let url = format!("{}/api/sessions/{key}", sb.webui_url());
    wait_for(
        "native session entry to appear",
        Duration::from_secs(30),
        &sb.path.clone(),
        {
            let cli = cli.clone();
            let needle = needle.to_string();
            move || {
                let cli = cli.clone();
                let url = url.clone();
                let needle = needle.clone();
                Box::pin(async move {
                    let entries = fetch_session_entries(&cli, &url).await?;
                    entries
                        .iter()
                        .any(|(_, c)| c.contains(&needle))
                        .then_some(entries)
                })
            }
        },
    )
    .await
}

/// 帧是否属于目标会话（`key` = 建会话返回的编码键，形如 `feishu%00agent-xxxx`）。
///
/// `turn.append` / `session.updated` 的 `session_id` 就是编码键；而
/// `permission.requested` 的 `session_id` 是 ChannelKey 的 **JSON 文本**
/// （`"{\"channel\":\"feishu\",\"reference\":\"agent-xxxx\"}"`，`PermissionNotice`
/// 原样透出）——按 reference 尾段对齐两种形状。
fn frame_targets_session(ev: &serde_json::Value, key: &str) -> bool {
    let sid = &ev["params"]["session_id"];
    if sid.as_str() == Some(key) {
        return true;
    }
    let reference = sid
        .as_str()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|inner| inner["reference"].as_str().map(str::to_string))
        .or_else(|| sid["reference"].as_str().map(str::to_string));
    reference.is_some_and(|reference| key.ends_with(&reference))
}

/// 驱动一个**内置 `sebas` 槽位**回合到收尾：读与
/// `key` 相关的 WS 帧，收下 `turn.append` 的转录条目；回合边界不是内核的
/// 「🗒 turn summary」（pi 路径不产该条目），而是相位帧的**终态**
/// （`session.updated`/`session.created` 的 `status_slug ∈ {done, failed,
/// dormant}` 且 `turn_engaged != true`）。
///
/// `armed` 守卫：终态帧只在「本回合已开轮」（见到任一 `turn.append` 或
/// `turn_engaged=true` 的相位帧）后才被接受——上一回合的滞留终态帧不得提前
/// 收尾本回合（与 rearm 用例的陈旧帧容忍同源）。
///
/// 收尾后**短排空**：pi 路径的相位帧（`session.updated`）与正文 `turn.append`
/// 走两条独立广播，终态帧可能先于本回合最后一批正文帧到达（150ms 泵 flush +
/// 250ms 合并窗）。见到终态帧后再读一小段（≤1.2s 静默窗口）把本回合的尾巴
/// 收齐，避免「已 done 但正文未到」的假空转录。
async fn drive_sebas_turn(ws: &mut WsStream, key: &str, timeout: Duration) -> NativeTurnTrace {
    let mut trace = NativeTurnTrace::default();
    let mut armed = false;
    let mut settled = false;
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let read_deadline = if settled {
            // 排空窗口：静默 1.2s 即认为本回合尾巴收齐。
            (tokio::time::Instant::now() + Duration::from_millis(1200)).min(deadline)
        } else {
            deadline
        };
        let ev = match tokio::time::timeout_at(read_deadline, next_ws_frame(ws)).await {
            Ok(ev) => ev,
            Err(_) => {
                if settled {
                    return trace;
                }
                panic!("timed out driving pi turn for {key}");
            }
        };
        if !frame_targets_session(&ev, key) {
            continue;
        }
        let method = ev["method"].as_str().unwrap_or_default();
        if method == "turn.append" {
            armed = true;
            if let Some(entries) = ev["params"]["entries"].as_array() {
                let content: Vec<_> = entries
                    .iter()
                    .filter(|e| e["kind"].as_str() == Some("content"))
                    .collect();
                if !content.is_empty() {
                    trace.frames += 1;
                }
                for e in content {
                    let element_type = e["element_type"].as_str().unwrap_or("markdown").to_string();
                    let c = e["content"].as_str().unwrap_or_default().to_string();
                    trace.entries.push((element_type, c));
                }
            }
            continue;
        }
        if method == "session.created" || method == "session.updated" {
            if ev["params"]["turn_engaged"].as_bool() == Some(true) {
                armed = true;
            }
            let slug = ev["params"]["status_slug"].as_str().unwrap_or("");
            if armed && matches!(slug, "done" | "failed" | "dormant") {
                settled = true;
            }
        }
    }
}

/// `POST /api/sessions/{key}/message`（提交一条后续消息）。
async fn sebas_send_message(cli: &reqwest::Client, sb: &Sandbox, key: &str, text: &str) {
    let (status, body) = post_json(
        cli,
        &format!("{}/api/sessions/{key}/message", sb.webui_url()),
        serde_json::json!({ "message": text }),
    )
    .await
    .expect("pi send message");
    assert_eq!(status, 200, "follow-up must be accepted: {body}");
}

/// 建一个内置 `sebas` 槽位会话（`agent = "sebas"`），可选随创建选定场景模型。
/// 返回会话 key。
async fn sebas_create_session(
    cli: &reqwest::Client,
    sb: &Sandbox,
    project_id: &str,
    prompt: &str,
    model: Option<&str>,
) -> String {
    let mut body = serde_json::json!({
        "project_id": project_id,
        "prompt": prompt,
        "agent": "sebas",
    });
    if let Some(m) = model {
        body["model"] = serde_json::Value::String(m.to_string());
    }
    let (status, resp) = post_json(cli, &format!("{}/api/sessions", sb.webui_url()), body)
        .await
        .expect("create built-in sebas session");
    assert_eq!(status, 201, "native spawn must not be rejected: {resp}");
    let key = resp["key"].as_str().expect("session key").to_string();
    // own-sebas-agent 5.2：内置 `sebas` 槽位的会话走 native 派发通道
    // （`feishu%00agent-…`），不再是早期的 `web-` 形态。
    assert!(
        key.starts_with("feishu%00agent-"),
        "the built-in sebas slot runs under the native channel key: {key}"
    );
    key
}

// ---------------------------------------------------------------------------
// fix-webui-qa-defects-round5 的进程级回归（round5 tasks 1.x / 3.x 的真进程
// 一层）：内嵌复合后端（`sebas core --webui`，DualSessionBackend = acp 桥 +
// native）与 detached 两进程形态下的 pending 管理面可达 + 类型化拒绝透传
// （1.1/1.2），以及 label 写入的实时广播与行投影（3.1）。路由层 fake 已钉
// 拒绝映射（sebas-webui api.rs）、引擎层已钉 label 发布
// （sebas-dispatch approval_restore_identity_test）、复合转发已钉
// （src/agent_backend.rs dual_pending_management_routes_by_key）；这里补
// 「真 core 进程 + 真 HTTP/WS 面」的证据。浏览器级 GUI 旅程（重命名对话框、
// rail 行名免刷新）由 testsuite-webui / 主 agent GUI 回归承担。
// ---------------------------------------------------------------------------
/// 在 `/ws` 帧流里等目标会话携带目标 `label` 的下一条 `session.updated`
/// （跳过无关帧与 label 未变化的**回水帧**：resync 护栏放行后，建会话/回合
/// 收敛期间的相位帧仍会在读帧前排队，它们 label 恒为写入前的旧值，必须跳过
/// 直到目标写入的帧到达；单帧 15s 超时由 [`next_ws_frame`] 兜底，循环上限防
/// 无限流）。
async fn wait_session_updated_with_label(
    ws: &mut WsStream,
    key: &str,
    label: Option<&str>,
) -> serde_json::Value {
    for _ in 0..100 {
        let frame = next_ws_frame(ws).await;
        let method = frame["method"].as_str().unwrap_or_default();
        let sid = frame["params"]["session_id"].as_str().unwrap_or_default();
        let label_matches = match label {
            Some(expected) => frame["params"]["label"].as_str() == Some(expected),
            None => frame["params"]["label"].is_null(),
        };
        if method == "session.updated" && sid == key && label_matches {
            return frame;
        }
    }
    panic!("no session.updated frame for {key} with label {label:?} arrived");
}

/// `GET /api/sessions` 里目标会话的行投影（rail 行名重取的数据源）。
async fn listed_row(cli: &reqwest::Client, sb: &Sandbox, key: &str) -> serde_json::Value {
    let (_status, list) = get_json_status(cli, &format!("{}/api/sessions", sb.webui_url()))
        .await
        .expect("session list");
    list["recent_sessions"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|r| r["encoded_key"].as_str() == Some(key))
        .cloned()
        .unwrap_or_else(|| panic!("the session must be listed: {list}"))
}

/// 忙中把两条提交排进待执行队列（首回合 streaming 期间），返回
/// (detail_url, 先提交的 id, 后提交的 id)。首回合用「stream」场景
/// （5 帧 × 250ms，与 turn_queue_timing 同款节奏且可应答 watchdog 探测），
/// 内容帧落地后忙中提交确定性入队。
async fn queue_two_submissions(
    cli: &reqwest::Client,
    base: &str,
    project_id: &str,
    hint: &std::path::Path,
) -> (String, u64, u64) {
    let (status, body) = post_json(
        cli,
        &format!("{base}/api/sessions"),
        serde_json::json!({
            "project_id": project_id,
            "prompt": "stream",
            "agent": "claude"
        }),
    )
    .await
    .expect("create session");
    assert_eq!(status, 201, "create session: {body}");
    let key = body["key"].as_str().expect("key").to_string();
    let detail_url = format!("{base}/api/sessions/{key}");

    // 等首个 agent 内容帧落地（WORKING 真在跑）再提交——只认 kind=content
    // （seed 的 prompt 条目在 SEED 阶段就进 transcript，等非空会提前放行）。
    let content_cli = cli.clone();
    let content_url = detail_url.clone();
    let _content_hint = hint.to_path_buf();
    wait_for(
        "first turn content to stream",
        Duration::from_secs(40),
        hint,
        move || {
            let cli = content_cli.clone();
            let url = content_url.clone();
            Box::pin(async move {
                let v = cli
                    .get(&url)
                    .send()
                    .await
                    .ok()?
                    .json::<serde_json::Value>()
                    .await
                    .ok()?;
                let streamed = v["entries"]
                    .as_array()
                    .is_some_and(|b| b.iter().any(|e| e["kind"].as_str() == Some("content")));
                streamed.then_some(())
            })
        },
    )
    .await;

    for (tag, text) in [("b", "queued-round5-b"), ("c", "queued-round5-c")] {
        let (status, body) = post_json(
            cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": text }),
        )
        .await
        .unwrap_or_else(|e| panic!("submit {tag}: {e}"));
        assert_eq!(
            status, 200,
            "busy-time submission {tag} must be accepted: {body}"
        );
    }

    // 两条都已在 pending 里（seed 同步落账；条目开始消费前有 ≈1s 窗口）。
    let poll_cli = cli.clone();
    let poll_url = detail_url.clone();
    let detail = wait_for(
        "both submissions to ride in pending",
        Duration::from_secs(8),
        hint,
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
                let n = v["pending"].as_array().map(Vec::len)?;
                (n == 2).then_some(v)
            })
        },
    )
    .await;
    let pending = detail["pending"].as_array().expect("pending list");
    let id_of = |text: &str| {
        pending
            .iter()
            .find(|p| p["text"].as_str() == Some(text))
            .unwrap_or_else(|| panic!("{text} must be in pending: {pending:?}"))["id"]
            .as_u64()
            .expect("pending id")
    };
    (
        detail_url,
        id_of("queued-round5-b"),
        id_of("queued-round5-c"),
    )
}

// ---------------------------------------------------------------------------
// （fix-webui-qa-defects-round5 1.2 收口；断言按 6.1/3c review 的 wire 现状
// 校准）busy 会话的待执行管理面经裸 core 复合后端 + 真 HTTP 路径验证：
// 重排合法生效（200）、已投递 id 的 remove 得 AlreadyStarted 409；上层
// 「unknown 404 / out_of_range 400」已随 embedded-shape 测试覆盖；
// PriorityConflict 的 409 映射在 wire 优先入口缺位下由 api.rs 的
// FakeBackend 缝隙单测钉住。错误文案绝不在某层被「不可用」笼统顶替。
//
// 真实复现路径：核心通道端状态层 PendingOpError → InProcessBackend 透传
// → DualSessionBackend.route() → api.rs PendingReason → StatusCode。
// ---------------------------------------------------------------------------
/// 在 stream 场景下把三条**普通**提交排进 busy 会话的待执行栈，返回
/// (detail_url, 三条 id)。「busy 会话带待执行栈」且不需要优先项的场景
/// （如复合后端按 key 路由的对照面）从这里拿——全部普通项，id 精确匹配
/// 文本，没有 /btw 前缀干扰。
async fn queue_three_pending(
    cli: &reqwest::Client,
    base: &str,
    project_id: &str,
    hint: &std::path::Path,
) -> (String, u64, u64, u64) {
    let (status, body) = post_json(
        cli,
        &format!("{base}/api/sessions"),
        serde_json::json!({
            "project_id": project_id,
            "prompt": "stream",
            "agent": "claude"
        }),
    )
    .await
    .expect("create session");
    assert_eq!(status, 201, "create session: {body}");
    let key = body["key"].as_str().expect("key").to_string();
    let detail_url = format!("{base}/api/sessions/{key}");

    // 等首个 agent 内容帧落地（WORKING 真在跑）。
    let content_cli = cli.clone();
    let content_url = detail_url.clone();
    let content_hint = hint.to_path_buf();
    wait_for(
        "first turn content to stream",
        Duration::from_secs(40),
        &content_hint,
        move || {
            let cli = content_cli.clone();
            let url = content_url.clone();
            Box::pin(async move {
                let v = cli
                    .get(&url)
                    .send()
                    .await
                    .ok()?
                    .json::<serde_json::Value>()
                    .await
                    .ok()?;
                let streamed = v["entries"]
                    .as_array()
                    .is_some_and(|b| b.iter().any(|e| e["kind"].as_str() == Some("content")));
                streamed.then_some(())
            })
        },
    )
    .await;

    // 三条普通提交入栈（会话在飞 → 全部 pending）。
    for (tag, text) in [
        ("b", "queued-round5-b"),
        ("c", "queued-round5-c"),
        ("p", "queued-round5-p"),
    ] {
        let (status, body) = post_json(
            cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": text }),
        )
        .await
        .unwrap_or_else(|e| panic!("submit {tag}: {e}"));
        assert_eq!(
            status, 200,
            "busy-time submission {tag} must be accepted: {body}"
        );
    }

    // 三条都在 pending。
    let poll_cli = cli.clone();
    let poll_url = detail_url.clone();
    let detail = wait_for(
        "three submissions to ride in pending",
        Duration::from_secs(8),
        hint,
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
                let n = v["pending"].as_array().map(Vec::len)?;
                (n == 3).then_some(v)
            })
        },
    )
    .await;
    let pending = detail["pending"].as_array().expect("pending list");
    let id_of = |text: &str| {
        pending
            .iter()
            .find(|p| p["text"].as_str() == Some(text))
            .unwrap_or_else(|| panic!("{text} must be in pending: {pending:?}"))["id"]
            .as_u64()
            .expect("pending id")
    };
    (
        detail_url,
        id_of("queued-round5-b"),
        id_of("queued-round5-c"),
        id_of("queued-round5-p"),
    )
}

/// 轮询直到某进程日志同时出现全部给定片段（posture 告警在启动早期落盘，
/// reachable 之后理应已在——wait_for 只是给慢机器留余量）。
async fn wait_log_contains(what: &str, log: &Path, needles: &[&str]) {
    let log = log.to_path_buf();
    let log_hint = log.clone();
    let needles: Vec<String> = needles.iter().map(|s| (*s).to_string()).collect();
    wait_for(what, Duration::from_secs(20), &log_hint, move || {
        let log = log.clone();
        let needles = needles.clone();
        Box::pin(async move {
            let text = std::fs::read_to_string(&log).ok()?;
            needles
                .iter()
                .all(|n| text.contains(n.as_str()))
                .then_some(())
        })
    })
    .await;
}

// ── close-acceptance-blind-spots 盲区 4：重启 spawning 收敛（组 3）──
/// 在 core 启动前，往状态库（projects.db 的 session_map 表）播种一条
/// 0-turn 占位行（web 通道）：恢复后即 spawning 相位会话——事故里
/// 「spawning 相位被持久化后进程退出」的盘面形态。persist-session-map：
/// 恢复源是状态库，不再是 dispatch 状态文件。`project_dir` 指向沙箱内已
/// 存在的 work 目录（无项目归属的 web 行会被恢复直接丢弃；**规范化**
/// 路径——沙箱在深 checkout 下以短符号链接使用，服务端的 workspace-root
/// 越界检查按规范化形态比对）。
fn seed_spawning_placeholder(sb: &Sandbox, reference: &str, kind: &str) {
    use sebas_db::schema::open_and_sync;
    use sebas_models::session_map::SessionMapRow;
    let work = sb.path.join("work");
    // 存储形与产品落库同一规范（sebas_webui::fs::canonicalize_plain）。不能
    // 用 forward_slash(canonicalize(...))：Windows 上 canonicalize 产出
    // `\\?\` verbatim 形，forward_slash 把它改写成 `//?/D:/…` 直写 DB——
    // 会话面按「已 canonical 存储值」与 workspace root 做逐分量前缀比较时
    // 恒假，detail 被误判越界 400（restore 旅程在 Windows 上失败的第二个
    // linux-first 假设；Linux 上 canonicalize 本就是普通形，行为不变）。
    let canonical = sebas_webui::fs::canonicalize_plain(&work)
        .unwrap_or_else(|_| support::forward_slash(&work));
    let projects_db = sb.path.join("projects.db");
    let conn = open_and_sync(&projects_db, sebas::sebas_state::repo::PROJECTS_TABLES)
        .expect("open sandbox projects.db for seeding")
        .0;
    let row = SessionMapRow {
        chat_id: "web".into(),
        thread_id: Some(reference.to_string()),
        session_id: String::new(),
        last_active_unix: 1_758_000_000,
        project_dir: Some(canonical),
        acp_session_id: None,
        current_model: None,
        pending_kind: Some(kind.to_string()),
        pending_model: None,
        pending_mode: None,
        desired_mode: "ask".into(),
        label: None,
        prompt_preview: None,
        awaiting_first_prompt: true,
        task_id: None,
    };
    row.save(&conn).expect("seed session_map row");
}

/// `GET /api/sessions` 里按 reference 找行，返回该行（None = 尚未列出）。
async fn listed_row_by_reference(
    cli: &reqwest::Client,
    list_url: &str,
    reference: &str,
) -> Option<serde_json::Value> {
    let (_status, list) = get_json_status(cli, list_url).await.ok()?;
    list["recent_sessions"]
        .as_array()?
        .iter()
        .find(|r| r["reference"].as_str() == Some(reference))
        .cloned()
}

// ══ single-state-dir：一个状态目录钉住全部状态落点（进程级核验）══
//
// 对照 openspec/changes/single-state-dir/specs/ 三个增量里此前只有单元级
// 或一次性人工验收（任务 8.3 等价执行）的场景，把机械断言固化成进程级 e2e：
//
// - cli-service「one variable relocates every state file」+「no state write
//   escapes the derived directory」：完整 core 旅程（健康、项目注册、
//   provider put、ACP 桩回合、SIGTERM 优雅退出）后断言每个状态产物
//   都在钉住的目录内、fake 主目录（HOME 钉进沙箱）下无 `.sebas`、退休名
//   `sebas.db` 无处出现；
// - state-store「bounded configuration is separated from growing user
//   data」：providers 行物理落在 settings.db、projects 行物理落在
//   projects.db，且两库各自只装自己域的表（拆库的证据不止解析函数）；
// - cli-service「the retired database variable has no effect」：导出
//   `SEBAS_STATE_DB` 后分层库照常从状态目录解析，启动日志点名提示、退休
//   路径从不被创建；
// - state-store「Environment override relocates the database」：逐库覆盖
//   只搬走那一个库，其余照常在状态目录内。
/// 沙箱内全部普通文件（递归，排序后返回相对路径字符串）。
fn state_dir_walk(dir: &std::path::Path) -> Vec<String> {
    fn walk(dir: &std::path::Path, prefix: &str, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = format!("{prefix}{name}");
            if e.path().is_dir() {
                walk(&e.path(), &format!("{rel}/"), out);
            } else {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort();
    out
}

/// 只读打开一个 SQLite 库并对 `sqlite_master` 计数指定表。
fn state_dir_table_count(db: &std::path::Path, tables: &[&str]) -> usize {
    let conn =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap_or_else(|e| panic!("open {}: {e}", db.display()));
    let mut hits = 0;
    for t in tables {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?1",
                [t],
                |r| r.get(0),
            )
            .unwrap_or_else(|e| panic!("sqlite_master probe {t} in {}: {e}", db.display()));
        hits += usize::try_from(n).unwrap();
    }
    hits
}

/// 等会话回合到 Done，返回会话详情（轮询 /api/sessions/{key}）。
async fn state_dir_wait_done(cli: &reqwest::Client, sb: &Sandbox, key: &str) -> serde_json::Value {
    let url = format!("{}/api/sessions/{key}", sb.webui_url());
    let hint = sb.path.clone();
    wait_for(
        "session turn to reach Done",
        Duration::from_secs(30),
        &hint,
        move || {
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
                (v["status_slug"].as_str() == Some("done")).then_some(v)
            })
        },
    )
    .await
}

mod session_lifecycle {
    use super::*;

    /// fix-webui-qa-round6 2.1（project-session-actions「crash 重生后行名仍取首条
    /// prompt」）：ACP 桩会话首条 prompt=hello → 发 `crash`（子进程中途崩死、
    /// 映射退役）→ 再发 `hi`（重生续聊）——行名的 prompt_preview 必须始终是首条
    /// "hello"，绝不漂向崩溃回合或重生回合的 prompt。回归钉：首条锚定是死代码、
    /// 行名实走 user_prompt 回退（crash 后被改写为崩溃回合 prompt，QA-1 实锤）
    /// 在这里当场爆。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn row_name_stays_anchored_to_the_first_prompt_across_crash_respawn() {
        let sb = Sandbox::new("testsuite_e2e", "row-name-crash-respawn");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "hello", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 首轮落定：行名预览 = 首条 prompt。
        wait_turn_done(&cli, &sb, &detail_url).await;
        let row_of = {
            let cli = cli.clone();
            let url = format!("{}/api/sessions", sb.webui_url());
            let key = key.clone();
            move || {
                let cli = cli.clone();
                let url = url.clone();
                let key = key.clone();
                Box::pin(async move {
                    let v = cli
                        .get(&url)
                        .send()
                        .await
                        .ok()?
                        .json::<serde_json::Value>()
                        .await
                        .ok()?;
                    v["recent_sessions"]
                        .as_array()?
                        .iter()
                        .find(|r| r["encoded_key"].as_str() == Some(key.as_str()))
                        .cloned()
                })
            }
        };
        let row = wait_for(
            "first-prompt preview to appear on the row",
            Duration::from_secs(15),
            &sb.path,
            {
                let row_of = row_of.clone();
                move || {
                    let row_of = row_of.clone();
                    Box::pin(async move {
                        row_of()
                            .await
                            .and_then(|r| r["prompt_preview"].as_str().map(str::to_string))
                    })
                }
            },
        )
        .await;
        assert_eq!(row, "hello", "the row is named by the first prompt");

        // 中途崩死：`crash` 触发词让桩出一帧后 exit(1)——终态错误 → 映射退役。
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "crash" }),
        )
        .await
        .expect("send crash");
        assert_eq!(st, 200, "crash accepted: {b}");
        wait_entry_containing(&cli, &sb, &key, "boom").await;
        // 终态错误收尾（退役）落定：行离开在飞态（failed/dormant 均为终态呈现）。
        wait_for(
            "crashed session to leave the engaged state",
            Duration::from_secs(20),
            &sb.path,
            {
                let row_of = row_of.clone();
                move || {
                    let row_of = row_of.clone();
                    Box::pin(async move {
                        row_of().await.and_then(|r| {
                            let slug = r["status_slug"].as_str()?.to_string();
                            matches!(slug.as_str(), "failed" | "dormant" | "done").then_some(())
                        })
                    })
                }
            },
        )
        .await;

        // 崩溃后行名仍锚定首条（绝不漂成 "crash"）。
        let row = wait_for(
            "row preview to stay anchored after the crash",
            Duration::from_secs(15),
            &sb.path,
            {
                let row_of = row_of.clone();
                move || {
                    let row_of = row_of.clone();
                    Box::pin(async move {
                        row_of()
                            .await
                            .and_then(|r| r["prompt_preview"].as_str().map(str::to_string))
                    })
                }
            },
        )
        .await;
        assert_eq!(
            row, "hello",
            "the crash turn's prompt must never become the row name"
        );

        // 重生续聊：下一条消息拉起子进程，回合照常完成。
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hi" }),
        )
        .await
        .expect("send hi after respawn");
        assert_eq!(st, 200, "respawn message accepted: {b}");
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 重生后行名仍是首条 "hello"（也绝不漂成 "hi"）。
        let row = row_of().await.expect("row after respawn");
        assert_eq!(
            row["prompt_preview"].as_str(),
            Some("hello"),
            "the row name must stay anchored to the first prompt across the respawn: {row}"
        );
    }
    /// Full session round-trip over the webui HTTP surface: create (ACP) →
    /// core channel → ACP stub turn → Done with the stub's reply visible.
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn session_round_trip_via_webui_http() {
        let sb = Sandbox::new("testsuite_e2e", "round-trip");
        // own-sebas-agent 5.2：默认答复改为固定文本，断言口径与旧桩
        // 的 "hello world" 逐字对齐（stub 的缺省答复是 `echo:<session_id>`）。
        sb.append_acp_args(&["--default-reply", "hello world"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "hello", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"]
            .as_str()
            .expect("key in create response")
            .to_string();
        assert!(!key.is_empty());

        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let hint = sb.path.clone();
        let detail = wait_for(
            "session turn to reach Done",
            Duration::from_secs(25),
            &hint,
            move || {
                let cli = cli.clone();
                let url = detail_url.clone();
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
            },
        )
        .await;

        let transcript = detail["entries"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|b| b["content"].as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        assert!(
            transcript.contains("hello") && transcript.contains("world"),
            "turn transcript must carry the stub's reply, got: {transcript:?}"
        );
    }

    // ---- session-parallel-liveness-and-unread-polish 1.2：双会话并行 spawn ----
    /// Two 0-turn placeholder sessions spawn concurrently: while the first
    /// session's child is mid-handshake (ACP stub `--delay-init-ms 2500`),
    /// the second session's spawn instruction SHALL NOT queue behind the first
    /// handshake. The ordering that proves it: B (instant "hello" turn) finishes
    /// BEFORE A (800ms "stream" turn after an identical handshake) — serialized
    /// spawn flips the order (B's handshake only starts after A activates).
    ///
    /// Fix basis: `dispatch_out_without_feishu` spawns a dedicated task per
    /// WebSpawn (`src/dispatch.rs`, design D1 candidate A). Before the fix this
    /// journey takes ≥ 2 handshakes serialised; after it the two handshakes
    /// overlap.
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn two_sessions_spawn_and_turn_concurrently() {
        let sb = Sandbox::new("testsuite_e2e", "parallel-spawn");
        // Stretch the handshake so the two spawn instructions measurably overlap:
        // every stub child answers initialize only after 2.5s.
        sb.append_acp_args(&["--delay-init-ms", "2500"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // Two first messages back-to-back: both sessions enter the spawn window.
        let project_id = scene_project_id(&cli, &sb).await;
        let (status_a, body_a) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "stream", "agent": "claude" }),
    )
    .await
    .expect("create session A");
        assert_eq!(status_a, 201, "create A: {body_a}");
        let key_a = body_a["key"].as_str().expect("key A").to_string();

        let project_id = scene_project_id(&cli, &sb).await;
        let (status_b, body_b) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "hello", "agent": "claude" }),
    )
    .await
    .expect("create session B");
        assert_eq!(status_b, 201, "create B: {body_b}");
        let key_b = body_b["key"].as_str().expect("key B").to_string();

        // B 完成时（hello 回合零等待）A 必须**还没**完成（stream 含 800ms 拖
        // 尾）。串行 spawn 下 B 的握手要等 A 激活 → B done ≈ 5s > A done ≈ 3.3s；
        // 并行 spawn 下两握手重叠 → B done ≈ 2.6s < A done ≈ 3.3s。
        async fn fetch_detail(cli: &reqwest::Client, url: &str) -> Option<serde_json::Value> {
            cli.get(url).send().await.ok()?.json().await.ok()
        }
        fn is_done(v: &serde_json::Value) -> bool {
            v["status_slug"].as_str() == Some("done")
                || v["status"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("done"))
        }

        let url_a = format!("{}/api/sessions/{key_a}", sb.webui_url());
        let url_b = format!("{}/api/sessions/{key_b}", sb.webui_url());
        let hint = sb.path.clone();
        let b_done_before_a = wait_for(
            "B finishes its turn while A is still working",
            Duration::from_secs(20),
            &hint,
            {
                let cli = cli.clone();
                let url_a = url_a.clone();
                let url_b = url_b.clone();
                move || {
                    let cli = cli.clone();
                    let url_a = url_a.clone();
                    let url_b = url_b.clone();
                    Box::pin(async move {
                        let b = fetch_detail(&cli, &url_b).await?;
                        if !is_done(&b) {
                            return None;
                        }
                        let a = fetch_detail(&cli, &url_a).await?;
                        // B done 且 A 未 done = 两会话确实并行活着。
                        (!is_done(&a)).then_some(true)
                    })
                }
            },
        )
        .await;
        assert!(
            b_done_before_a,
            "B (instant hello turn) must finish before A (2.5s handshake + 800ms \
         stream); B only finishing after A means the second spawn waited for \
         the first session — `core.log` in the kept sandbox dir has the \
         dispatch timeline"
        );

        // B 完成后 A 也必须顺利完成自己的回合（两个活子进程都走到了 done）。
        let hint = sb.path.clone();
        let a_done = wait_for(
            "A finishes its stream turn",
            Duration::from_secs(20),
            &hint,
            {
                let cli = cli.clone();
                let url_a = url_a.clone();
                move || {
                    let cli = cli.clone();
                    let url_a = url_a.clone();
                    Box::pin(async move { fetch_detail(&cli, &url_a).await.filter(is_done) })
                }
            },
        )
        .await;
        assert!(is_done(&a_done), "A must complete its stream turn too");
    }

    // ---- workbench-interaction-polish 6.1：cancel 链路（BFF → core channel）----
    /// Cancel 链路的类型化拒绝：未知 key 404；已知但空闲（无在飞 turn）的会话
    /// 409——「无事可取消」不再伪造成功。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn cancel_typed_rejections_over_webui_http() {
        let sb = Sandbox::new("testsuite_e2e", "cancel-reject");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 未知 key → 404 typed rejection。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/web%00ghost/cancel", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("cancel unknown");
        assert_eq!(status, 404, "unknown key must 404: {body}");

        // 已知会话、无在飞 turn（首个 turn 已收敛）→ 409 空闲。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "hello", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_for(
            "session turn to reach Done",
            Duration::from_secs(25),
            &sb.path.clone(),
            || {
                let cli = cli.clone();
                let url = detail_url.clone();
                Box::pin(async move {
                    let v = cli
                        .get(&url)
                        .send()
                        .await
                        .ok()?
                        .json::<serde_json::Value>()
                        .await
                        .ok()?;
                    (v["status_slug"].as_str() == Some("done")).then_some(v)
                })
            },
        )
        .await;

        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/cancel", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("cancel idle");
        assert_eq!(status, 409, "idle session must 409: {body}");
        assert!(
            body["error"].as_str().unwrap_or("").contains("空闲"),
            "{body}"
        );

        // 会话不受拒绝影响：仍然可继续对话（补一条消息也收敛）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello" }),
        )
        .await
        .expect("follow-up after idle cancel");
        assert_eq!(status, 200, "{body}");
    }

    /// 真实中断路径（受 stub 限制如实标注）：ACP 桩在飞回合收到
    /// `session/cancel` 通知后停止后续帧、以 `StopReason::Cancelled` 收尾，
    /// 会话存活、下一条 prompt 仍能开轮。这里验证 cancel 链路端到端打通——
    /// 200、turn 离开 working、会话可继续——「真模型的中断体验」另需真实
    /// 凭据，沙箱只能证到桩级（AGENTS.md 诚实边界）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn cancel_interrupts_in_flight_turn_over_webui_http() {
        let sb = Sandbox::new("testsuite_e2e", "cancel-interrupt");
        // 每个 turn 在飞 ≈2s（5 帧 × 250ms + slow-ms 800），给取消留窗口。
        sb.slow_fake_agent(800);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "stream", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "{body}");
        let key = body["key"].as_str().expect("key").to_string();

        // 等 turn 开轮（WORKING）再取消。
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_for(
            "session turn to reach Working",
            Duration::from_secs(25),
            &sb.path.clone(),
            || {
                let cli = cli.clone();
                let url = detail_url.clone();
                Box::pin(async move {
                    let v = cli
                        .get(&url)
                        .send()
                        .await
                        .ok()?
                        .json::<serde_json::Value>()
                        .await
                        .ok()?;
                    (v["status_slug"].as_str() == Some("working")).then_some(v)
                })
            },
        )
        .await;

        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/cancel", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("cancel in-flight");
        assert_eq!(status, 200, "cancel must be accepted: {body}");
        assert_eq!(body["status"].as_str(), Some("cancelled"), "{body}");

        // turn 离开 working；会话保留且可继续（child 退出后驱动 respawn）。
        wait_for(
            "session turn to leave Working",
            Duration::from_secs(25),
            &sb.path.clone(),
            || {
                let cli = cli.clone();
                let url = detail_url.clone();
                Box::pin(async move {
                    let v = cli
                        .get(&url)
                        .send()
                        .await
                        .ok()?
                        .json::<serde_json::Value>()
                        .await
                        .ok()?;
                    (v["status_slug"].as_str() != Some("working")).then_some(v)
                })
            },
        )
        .await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello" }),
        )
        .await
        .expect("follow-up after cancel");
        assert_eq!(status, 200, "session survives a cancel: {body}");
    }

    /// workbench-live-conversation-flow 3.1/7.1：聚焦即拉起的进程级旅程。
    ///
    /// 0-turn 占位（无 prompt）→ `POST /api/sessions/{key}/activate` 一次 =
    /// `started`（无 prompt 拉起子进程，占位离开 starting 态且没有任何回合）
    /// → 再 activate = `already-running`（幂等，无重复 spawn）。模型芯片的
    /// 数据源（fakeacp 的 configOptions）由沙箱冒烟覆盖——专用 claude 驱动
    /// 不报 configOptions，这里不断言模型表。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn activate_placeholder_spawns_without_prompt() {
        let sb = Sandbox::new("testsuite_e2e", "activate-placeholder");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 0-turn 占位：创建请求不带 prompt。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id.clone(), "agent": "claude" }),
        )
        .await
        .expect("create placeholder");
        assert_eq!(status, 201, "create placeholder: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let activate_url = format!("{}/api/sessions/{key}/activate", sb.webui_url());

        // 第一次激活 = started（无 prompt 拉起）。
        let (status, body) = post_json(&cli, &activate_url, serde_json::json!({}))
            .await
            .expect("activate #1");
        assert_eq!(status, 200, "activate #1: {body}");
        assert_eq!(body["status"], "started", "activate #1: {body}");

        // 子进程拉起后离开 starting 态（无 prompt、无回合——0-turn 占位保持）。
        let detail = wait_for(
            "placeholder to leave starting after activate",
            Duration::from_secs(25),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        (v["status_slug"].as_str() != Some("starting")).then_some(v)
                    })
                }
            },
        )
        .await;
        assert_eq!(
            detail["entries"].as_array().map(Vec::len),
            Some(0),
            "activation must not run a turn: {detail}"
        );

        // 幂等：第二次激活 = already-running（无第二次 spawn）。
        let (status, body) = post_json(&cli, &activate_url, serde_json::json!({}))
            .await
            .expect("activate #2");
        assert_eq!(status, 200, "activate #2: {body}");
        assert_eq!(body["status"], "already-running", "activate #2: {body}");
    }

    /// 聚焦拉起与首个提交撞在 spawn 窗口：消息先被暂存，激活后必须按正常
    /// 首条消息路径落成 transcript prompt（并完成回合），不得被静默吞掉
    /// 或直接灌给执行体（sebas-8gtb / 聚焦拉起竞态回归）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn a_message_staged_during_focus_activation_still_lands_its_prompt() {
        let sb = Sandbox::new("testsuite_e2e", "activate-staged-message");
        sb.append_acp_args(&["--delay-init-ms", "1500", "--default-reply", "hello world"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let key = create_project_placeholder(&cli, &sb, &project_id, "staged").await;

        // 聚焦拉起先发；子进程握手被拖慢到 1.5s，紧随其后的消息必落暂存窗。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/activate", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("activate placeholder");
        assert_eq!(status, 200, "activate: {body}");
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello" }),
        )
        .await
        .expect("message into the spawning session");
        assert_eq!(status, 200, "message: {body}");

        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after staged activation");
        let entries = detail["entries"].as_array().expect("entries");
        assert!(
            entries
                .iter()
                .any(|e| e["kind"] == "prompt" && e["content"] == "hello"),
            "staged submission must land as a prompt entry: {detail}"
        );
        assert!(
            entries.iter().any(|e| {
                e["content"]
                    .as_str()
                    .is_some_and(|c| c.contains("hello world"))
            }),
            "the activated turn must complete with the agent reply: {detail}"
        );
    }

    /// fix-webui-qa-defects 3.3（session-lifecycle「idle placeholder is never
    /// stall-settled」的进程级回归）：0-turn 占位经聚焦拉起（activate：无 prompt
    /// spawn、握手 lazy seed 出 SEED 卡、transcript 恒空——QA 幽灵回合的实体）
    /// 后闲置超过配置调小的 `turn_stall_timeout`（3s）——
    /// 1) detail 无任何 error 条目：占位不构成在飞回合，看门狗绝不注入合成
    ///    「回合停滞被强制收尾」；
    /// 2) 状态可写：首条消息照常开轮并完成完整回合；完成后再次越过阈值，
    ///    transcript 依旧无合成错误（看门狗不误伤已收回合）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn idle_placeholder_never_stall_settles_and_stays_writable() {
        let sb = Sandbox::new("testsuite_e2e", "placeholder-idle-stall");
        sb.set_turn_stall_timeout(3);
        // own-sebas-agent 5.2：固定答复文本，与下方 "hello"/"world" 断言同源。
        sb.append_acp_args(&["--default-reply", "hello world"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 0-turn 占位（创建请求不带 prompt）→ 聚焦拉起（activate #1 = started）。
        let project_id = scene_project_id(&cli, &sb).await;
        let key = create_project_placeholder(&cli, &sb, &project_id, "idle-stall").await;
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let activate_url = format!("{}/api/sessions/{key}/activate", sb.webui_url());
        let (status, body) = post_json(&cli, &activate_url, serde_json::json!({}))
            .await
            .expect("activate placeholder");
        assert_eq!(status, 200, "activate placeholder: {body}");
        assert_eq!(body["status"], "started", "activate placeholder: {body}");

        // 子进程拉起后离开 starting 态（0-turn 占位：无 prompt、零条目）。
        let hint = sb.path.clone();
        wait_for(
            "placeholder to leave starting after activate",
            Duration::from_secs(25),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        (v["status_slug"].as_str() != Some("starting")).then_some(v)
                    })
                }
            },
        )
        .await;

        // 闲置超过阈值（3s 配置，8s 观察窗）：detail 保持干净——零 error 条目、
        // 无「回合停滞」合成文案（占位幽灵回合的进程级反证）。
        tokio::time::sleep(Duration::from_secs(8)).await;
        let (status, v) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after the idle window");
        assert_eq!(status, 200, "detail after the idle window: {v}");
        let entries = v["entries"].as_array().cloned().unwrap_or_default();
        assert!(
            entries
                .iter()
                .all(|e| e["element_type"].as_str() != Some("error")),
            "an idle 0-turn placeholder must never carry a synthetic error entry: {entries:?}"
        );

        // 状态可写：首条消息照常开轮并完成完整回合（占位豁免绝不外溢到真实
        // 回合——看门狗对它照常计时，回合正常完成即不受影响）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "first real message" }),
        )
        .await
        .expect("message the idle placeholder");
        assert_eq!(
            status, 200,
            "the idle placeholder must stay writable: {body}"
        );
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 完成后再次越过阈值：看门狗不误伤已收回合，transcript 仍无合成错误，
        // 且真实回合的事实（操作者 prompt + ACP 桩回复）完整在场。
        tokio::time::sleep(Duration::from_secs(6)).await;
        let (_status, v) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after the post-done window");
        let entries = v["entries"].as_array().cloned().unwrap_or_default();
        assert!(
            entries
                .iter()
                .all(|e| e["element_type"].as_str() != Some("error")),
            "a completed turn must not gain a synthetic error after the timeout: {entries:?}"
        );
        let transcript = entries
            .iter()
            .filter_map(|e| e["content"].as_str())
            .collect::<Vec<_>>()
            .join("");
        assert!(
            transcript.contains("first real message")
                && transcript.contains("hello")
                && transcript.contains("world"),
            "the real turn's prompt and reply must be intact: {transcript:?}"
        );
    }

    /// 重启不留僵尸 spawning（重投激活分支，close-acceptance-blind-spots 3.2）：
    /// 状态库（session_map 表）里播一个 spawning 相位（0-turn 占位）的会话条目 → 起 core
    /// → 恢复路径重投 spawn 指令（design D2 重投优先）→ 该会话离开 spawning 相位，
    /// 以创建时记住的 agent（ACP 桩）完成 fresh spawn 激活 → active。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn restarted_spawning_session_redispatches_and_activates() {
        let sb = Sandbox::new("testsuite_e2e", "restore-spawning-settle");
        const REF: &str = "restore-spawn-seed";
        seed_spawning_placeholder(&sb, REF, "claude");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let list_url = format!("{}/api/sessions", sb.webui_url());
        let hint = sb.path.clone();
        // 恢复落定：该会话不再停留 spawning——重投激活后是 active（ACP 桩
        // 握手确定性成功；若重投失败也会落 spawn-failed，同样不是 spawning，
        // 但在本沙箱形态下那属于环境性失败）。
        let settled = wait_for(
            "the seeded spawning row to settle off spawning",
            Duration::from_secs(30),
            &hint,
            {
                let cli = cli.clone();
                let list_url = list_url.clone();
                let reference = REF.to_string();
                move || {
                    let cli = cli.clone();
                    let list_url = list_url.clone();
                    let reference = reference.clone();
                    Box::pin(async move {
                        let row = listed_row_by_reference(&cli, &list_url, &reference).await?;
                        let status = row["status"].as_str()?;
                        (status != "spawning").then_some(status.to_string())
                    })
                }
            },
        )
        .await;
        assert_eq!(settled, "active", "重投 spawn 指令应经 ACP 桩激活为 active");

        // 行上身份保留：agent 仍是恢复记录里绑定的 claude，且已有真实路由 id。
        let row = listed_row_by_reference(&cli, &list_url, REF)
            .await
            .expect("seeded row stays listed");
        assert_eq!(row["agent_kind"].as_str(), Some("claude"));
        assert!(row["session_id"].as_str().is_some_and(|s| !s.is_empty()));
    }

    /// 重投失败的失败分支（close-acceptance-blind-spots 3.2）：占位记录绑定的
    /// agent 配置不存在（ghost-agent）→ spawn 指令重投失败 → 会话投影追加合成
    /// 错误条目（spawn failed + 点名原因）且状态落 spawn-failed 非 spawning 终态。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn restarted_spawning_session_failed_redispatch_lands_synthetic_error() {
        let sb = Sandbox::new("testsuite_e2e", "restore-spawning-fail");
        const REF: &str = "restore-spawn-ghost";
        seed_spawning_placeholder(&sb, REF, "ghost-agent");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 失败分支收敛：spawn-failed 终态 + 如实的失败原因（unknown agent kind）。
        let list_url = format!("{}/api/sessions", sb.webui_url());
        let hint = sb.path.clone();
        wait_for(
            "the failed redispatch to land on spawn-failed",
            Duration::from_secs(30),
            &hint,
            {
                let cli = cli.clone();
                let list_url = list_url.clone();
                let reference = REF.to_string();
                move || {
                    let cli = cli.clone();
                    let list_url = list_url.clone();
                    let reference = reference.clone();
                    Box::pin(async move {
                        let row = listed_row_by_reference(&cli, &list_url, &reference).await?;
                        let failed = row["status"].as_str() == Some("spawn-failed");
                        let reason_named = row["spawn_failure_reason"]
                            .as_str()
                            .is_some_and(|r| r.contains("ghost-agent"));
                        (failed && reason_named).then_some(row)
                    })
                }
            },
        )
        .await;

        // 合成错误条目随投影可见（detail 按 encoded_key 取回）。
        let row = listed_row_by_reference(&cli, &list_url, REF)
            .await
            .expect("seeded row stays listed");
        let encoded = row["encoded_key"]
            .as_str()
            .expect("row carries its encoded key")
            .to_string();
        let detail_url = format!("{}/api/sessions/{encoded}", sb.webui_url());
        wait_for(
            "the synthetic error entry to surface in the projection",
            Duration::from_secs(15),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let errored = v["entries"].as_array().is_some_and(|entries| {
                            entries.iter().any(|e| {
                                e["element_type"].as_str() == Some("error")
                                    && e["content"]
                                        .as_str()
                                        .is_some_and(|c| c.contains("spawn failed"))
                            })
                        });
                        errored.then_some(())
                    })
                }
            },
        )
        .await;
    }
}

mod router_and_provider {
    use super::*;

    /// fake-provider-upstream 3.1：`spawn_fake_provider` helper 冒烟——spawn →
    /// 拨号 200 → journal 落一条 → 拆卸后端口释放。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn fake_provider_spawn_helper_smoke() {
        let sb = Sandbox::new("testsuite_e2e", "fake-provider-helper");
        let cli = http_client();
        let mut fake = sb.spawn_fake_provider(None).await;
        assert!(fake.port > 0, "probed random port must be non-zero");
        assert!(
            fake.base_url.starts_with("http://127.0.0.1:"),
            "loopback base url: {}",
            fake.base_url
        );

        let (status, body) = post_json(
            &cli,
            &format!("{}/v1/messages", fake.base_url),
            serde_json::json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]}),
        )
        .await
        .expect("dial fake provider");
        assert_eq!(status, 200, "fake /v1/messages: {body}");
        assert_eq!(body["content"][0]["text"], FAKE_PLAIN_TEXT);
        assert_eq!(
            read_jsonl(&fake.journal).len(),
            1,
            "one dial → exactly one journal line"
        );

        // 拆卸（等价 SandboxDir Drop 的进程收割）：端口必须释放。
        fake.child.kill().await.expect("kill fake provider");
        let _ = fake.child.wait().await;
        let addr: std::net::SocketAddr = format!("127.0.0.1:{}", fake.port).parse().expect("addr");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            match tokio::net::TcpListener::bind(addr).await {
                Ok(_) => break,
                Err(_) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => panic!("port {} not released after teardown: {e}", fake.port),
            }
        }
    }

    /// fake-provider-upstream 3.5：agent-loop journey（零 token）。
    ///
    /// 真 claude-code 作 ACP 执行体、模型请求打到本地 fake 上游：消息 →
    /// own-sebas-agent 5.2：agent 工具环旅程改由**内置 `sebas` 内核**承载——
    /// 会话跑在 core 进程内，模型请求打到 `sebas fake-provider` 的
    /// `test/tool-use` 场景模型（零凭据、零真实外呼）：首轮 tool_use →
    /// 工具执行 → 次轮请求带 tool_result → 场景模型的终文本收尾。沙箱里没有
    /// claude/pi 驱动，也没有任何真实上游。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn agent_loop_journey_sebas_over_fake_upstream() {
        const TOOL_FINAL_TEXT: &str = "test provider: tool loop complete.";

        let (sb, fake, _core) = spawn_sebas_fake_provider_stack("agent-loop", None).await;
        let cli = http_client();
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": "Use the Bash tool once, then report what happened.",
                "agent": "sebas",
                "model": "test/tool-use",
                "mode": "allow",
            }),
        )
        .await
        .expect("create sebas session");
        assert_eq!(status, 201, "session create: {body}");
        let key = body["key"].as_str().expect("session key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        let entries = fetch_session_entries(&cli, &detail_url)
            .await
            .expect("session entries");
        let transcript: String = entries.iter().map(|(_, c)| c.as_str()).collect();
        assert!(
            transcript.contains(TOOL_FINAL_TEXT),
            "the turn must carry the scenario model's final text, got: {transcript:?}"
        );
        assert!(
            transcript.contains("📖 **bash**") && transcript.contains("✓ **bash**"),
            "tool execution trace must be visible in the turn: {transcript:?}"
        );

        // 内核工具环确实闭合：带工具表的回合 ≥2 —— 首轮无 tool_result（场景
        // 模型要求 tool_use），次轮带 tool_result（场景模型给终文本）。
        let journal = read_jsonl(&fake.journal);
        let loop_turns: Vec<&serde_json::Value> = journal
            .iter()
            .filter(|l| l["body"]["tools"].as_array().is_some_and(|t| !t.is_empty()))
            .collect();
        assert!(
            loop_turns.len() >= 2,
            "tool loop needs ≥2 tool-carrying upstream turns, got {journal:?}"
        );
        let has_tool_result = |l: &serde_json::Value| {
            l["body"]["messages"].as_array().is_some_and(|msgs| {
                msgs.iter().any(|m| {
                    m["content"].as_array().is_some_and(|blocks| {
                        blocks
                            .iter()
                            .any(|b| b["type"].as_str() == Some("tool_result"))
                    })
                })
            })
        };
        assert!(
            !has_tool_result(loop_turns[0]),
            "the first tool-carrying turn has no tool_result yet: {}",
            loop_turns[0]
        );
        let last = loop_turns.last().expect("non-empty loop turns");
        assert!(
            has_tool_result(last),
            "the closing turn must carry a tool_result: {last}"
        );
    }

    // own-sebas-agent 5.2：`env_posture_warn_names_inherited_anthropic_vars`
    // 已随 env posture 检测退役（产品不再有 claude/pi 驱动，也不再有 provider
    // env 注入面）。启动日志不会出现任何 `env posture` 告警，正例无从断言。

    /// spec 场景「全覆盖时保持安静」的进程级反例：不继承任何被检变量时，core
    /// 与 webui 的启动日志都不得出现 env posture 告警。七个被检变量显式置空
    /// （空值 = 未继承），避免跑套件的 shell 恰好导出真实 `ANTHROPIC_*` 污染断言。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn env_posture_stays_silent_without_inherited_vars() {
        let sb = Sandbox::new("testsuite_e2e", "env-posture-silent");
        let cli = http_client();
        let blanks: &[(&str, &str)] = &[
            ("ANTHROPIC_BASE_URL", ""),
            ("ANTHROPIC_AUTH_TOKEN", ""),
            ("ANTHROPIC_MODEL", ""),
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", ""),
            ("ANTHROPIC_DEFAULT_SONNET_MODEL", ""),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", ""),
            ("ANTHROPIC_SMALL_FAST_MODEL", ""),
        ];
        let _core = sb.spawn_core_extra(blanks);
        wait_reachable(&cli, &sb).await;

        // posture 检测在启动早期执行；reachable 蕴含两边启动日志早已落盘。
        {
            let who = "core";
            let log = &sb.core_log;
            let text = std::fs::read_to_string(log).unwrap_or_default();
            assert!(
                !text.contains("env posture"),
                "{who} 启动日志不得出现 env posture 告警（无继承必须静默）:\n{text}"
            );
        }
    }

    // ── extend-test-model-scenarios 3.1/3.2/3.9/3.13：场景模型驱动的工作台旅程 ──

    // own-sebas-agent 5.2：`test_model_scenario_journey_with_real_claude_code`
    // 随 `claude` 驱动退役（配置解析不再接受它，也没有 claude-code 二进制面）。
    // 场景模型的 ACP 侧投影仍由 `scenario_projection` 的 stub 旅程覆盖；内核侧
    // 由 `agent_loop_journey_sebas_over_fake_upstream` 覆盖。

    /// 3.1（+3.9 ②③/操作面全路径、3.13 用量断言）：**内核专属**工具环旅程——
    /// 首轮 tool_use（bash）→ 策略门控（destructive → Ask）→ 工作台用户面弹
    /// 审查卡 → 操作者 allow_once → 工具真的执行 → 次轮请求带 tool_result →
    /// 终文本收尾；同场景重跑断言形状可重复；核对 usage_local.db 的确定性用量行。
    ///
    /// **（make-pi-the-builtin-agent 5.5）退役为 skip——内核专属覆盖。**
    /// 内置 `native` 槽位已改指 pi driver，pi **无权限系统**（spec `pi-agent`
    /// 「pi has no permission system」）：审批卡/策略门控（Ask/Deny 升级）在 pi
    /// 会话上不存在，本旅程的审查卡与策略落账断言无法经内置槽位承载。内核
    /// legacy 会话只保留 resume/续聊读路径（design D5），**进程级无 seed 通路**
    /// （裸 core 无飞书 dispatch 路径；`EnsureMessage` 对 `agent-*` key 落
    /// `UnknownSession`）——故不能在此进程级套件里改经 legacy 内核会话承载。
    /// 等效覆盖仍由：①`tests/feishu_native_webui_test.rs`（进程内驱动内核桥的
    /// 真实工具环 + 审查卡回填）；②本文件的 ACP 审批环
    /// （`permission_loop_*`、`parallel_scenario_parks_each_approval_*`——同一
    /// 「泊车→读模型→逐卡决策→工具结果」意图，走 ACP 面）。**不静默删除**：
    /// 保留旅程意图与退役理由，运行时打印 skip 并返回。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn test_model_tool_loop_runs_with_permission_and_records_usage() {
        eprintln!(
            "[skip] test_model_tool_loop_runs_with_permission_and_records_usage: \
             内核专属工具环/审批卡旅程——内置 native 槽位改指 pi（无权限系统）后\
             无进程级内核 seed 通路承载；等效覆盖见 feishu_native_webui_test.rs\
             （进程内内核桥）与 ACP 审批环（permission_loop_*）。\
             内核 legacy resume 读路径保留（design D5）。"
        );
    }

    /// 3.2：`test/tools-parallel` 一回合发出**全部**已声明工具的 tool_use——
    /// 策略门控只对 bash（Ask）与 web_fetch/web_search（Network Off → Deny +
    /// 升级审查）出卡；每张卡一个独立 request_id，逐一决策后回合推进到终文本。
    ///
    /// **（make-pi-the-builtin-agent 5.5）退役为 skip——内核专属覆盖。**
    /// 同 `test_model_tool_loop_runs_with_permission_and_records_usage`：pi 无
    /// 权限系统，策略门控/并行审查卡无法经内置槽位承载；进程级无内核 seed 通路。
    /// 等效覆盖见 ACP 的
    /// `parallel_scenario_parks_each_approval_and_settles_the_turn`（两个并行
    /// hook_callback 各自独立泊车、独立 request_id、逐卡决策）。**不静默删除**。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn test_model_parallel_tool_permissions_are_independent() {
        eprintln!(
            "[skip] test_model_parallel_tool_permissions_are_independent: \
             内核专属并行审批卡旅程——内置 native 槽位改指 pi（无权限系统）后\
             无进程级内核 seed 通路承载；等效覆盖见 ACP 的\
             parallel_scenario_parks_each_approval_and_settles_the_turn。\
             内核 legacy resume 读路径保留（design D5）。"
        );
    }
}

mod channel_and_supervision {
    use super::*;

    /// 单进程生命周期如实可见（spec「核心重启期间可达性翻转」）：杀掉工作台
    /// → HTTP 面连接被拒 → 同一沙箱配置重新拉起 → `/health` 恢复 ok，且既有
    /// 会话与转录仍可查询。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn reachability_flips_across_core_restart() {
        let sb = Sandbox::new("testsuite_e2e", "restart");
        let cli = http_client();
        let mut core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 先落一个完整回合，让「既有会话与转录」有内容可查。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "hello", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("session key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 停止窗口：进程退出后 HTTP 面连接被拒（不是 200、不是 503）。
        core.kill().await.expect("kill workbench");
        let _ = core.wait().await;
        wait_for(
            "workbench HTTP surface to become unreachable",
            Duration::from_secs(20),
            &sb.path,
            {
                let cli = cli.clone();
                let url = format!("{}/health", sb.webui_url());
                move || {
                    let cli = cli.clone();
                    let url = url.clone();
                    Box::pin(async move { cli.get(&url).send().await.is_err().then_some(()) })
                }
            },
        )
        .await;

        // 恢复：同一沙箱配置重新拉起，/health ok 且既有会话可查。
        let _core2 = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let detail: serde_json::Value = cli
            .get(&detail_url)
            .send()
            .await
            .expect("detail after restart")
            .json()
            .await
            .expect("detail json");
        assert!(
            detail["status_slug"].as_str().is_some(),
            "existing session must stay queryable after the restart: {detail}"
        );
    }

    /// persist-session-map 核心收益的**进程级**旅程（session-lifecycle「Unclean
    /// exit keeps the mapping」+ state-store「Session map survives unclean
    /// exit」）：会话经 HTTP 创建并对客户端可见（回合完成 = 每次变更已按变更
    /// 落库），core 随即被 SIGKILL——**无任何关停路径参与**——重启后映射完整。
    /// 分两段各自断言：杀后先直读 projects.db 钉「提交即持久」（SIGKILL 下库中
    /// 已有该行），再重启 core 钉「恢复正确」（同一会话身份 + desired_mode 原
    /// 样、恢复条目 Dormant、无独立映射文件）。旧实现（关停 dump）下同一旅程
    /// 在杀后段即失败：库中无行、重启后会话消失。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn sigkill_committed_session_map_survives_restart() {
        let sb = Sandbox::new("testsuite_e2e", "sigkill-session-map");
        let cli = http_client();
        let mut core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 1) 建会话（请求 mode = edit；桩不广告 mode，引擎如实回滚到 ask——见
        //    下方断言；ACP 桩完成一回合）。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": "hello",
                "agent": "claude",
                "mode": "edit",
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {resp}");
        let encoded = resp["key"]
            .as_str()
            .expect("encoded session key")
            .to_string();
        let detail_url = format!("{}/api/sessions/{encoded}", sb.webui_url());
        let hint = sb.path.clone();
        let done = wait_for(
            "the session turn to reach done (mapping observable = committed)",
            Duration::from_secs(30),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let slug = v["status_slug"].as_str()?;
                        (slug == "done").then_some(v)
                    })
                }
            },
        )
        .await;
        let reference = done["reference"]
            .as_str()
            .expect("raw reference")
            .to_string();
        let session_id_before = done["session_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .expect("active session carries a routing id")
            .to_string();
        // 创建期请求的 mode 经 `session/set_mode` 应用；桩不广告任何 mode → 驱动
        // 如实拒绝，引擎写失败回执并把 desired 回滚到缺省 ask（不声称生效）。
        // 轮询到回滚落地再取快照值：杀后库里的值必须等于杀前快照对外报告的值
        // ——这才是「提交即持久」。
        let settled = wait_for(
            "the refused create-time mode switch to roll desired back to ask",
            Duration::from_secs(15),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        (v["desired_mode"].as_str()? == "ask").then_some(v)
                    })
                }
            },
        )
        .await;
        let desired_before = settled["desired_mode"]
            .as_str()
            .expect("detail reports desired mode")
            .to_string();

        // 2) SIGKILL：非优雅退出，不经任何关停路径。
        core.kill().await.expect("SIGKILL core");

        // 3) 杀后直读状态库：已提交行就在 projects.db（提交即持久，不靠关停），
        //    且独立映射文件从未被创建。
        {
            use sebas_db::schema::open_and_sync;
            let projects_db = sb.path.join("projects.db");
            let mut conn = open_and_sync(&projects_db, sebas::sebas_state::repo::PROJECTS_TABLES)
                .expect("reopen sandbox projects.db")
                .0;
            let rows = sebas_models::session_map::load_session_map(&mut conn)
                .expect("load session_map after SIGKILL");
            let row = rows
                .iter()
                .find(|r| r.thread_id.as_deref() == Some(reference.as_str()))
                .expect("committed mapping row survives the unclean exit on disk");
            assert_eq!(
                row.session_id, session_id_before,
                "session identity durable"
            );
            assert_eq!(row.desired_mode, desired_before, "desired mode durable");
        }
        assert!(
            !sb.path.join("sessions.json").exists(),
            "no separate session-map file may exist across an unclean exit"
        );

        // 4) 重启 core：会话仍列出，detail 可达，身份与 desired_mode 不回退，
        //    恢复条目按 session-lifecycle 落 Dormant。
        let _core2 = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let restored = wait_for(
            "the killed session to be listed again after restart",
            Duration::from_secs(30),
            &hint,
            {
                let cli = cli.clone();
                let list_url = format!("{}/api/sessions", sb.webui_url());
                let reference = reference.clone();
                move || {
                    let cli = cli.clone();
                    let list_url = list_url.clone();
                    let reference = reference.clone();
                    Box::pin(
                        async move { listed_row_by_reference(&cli, &list_url, &reference).await },
                    )
                }
            },
        )
        .await;
        assert_eq!(
            restored["session_id"].as_str(),
            Some(session_id_before.as_str()),
            "restored mapping keeps the committed session identity"
        );
        let detail = cli
            .get(&detail_url)
            .send()
            .await
            .expect("detail after restart")
            .json::<serde_json::Value>()
            .await
            .expect("detail json");
        assert_eq!(
            detail["desired_mode"].as_str(),
            Some(desired_before.as_str()),
            "desired mode survives the unclean exit"
        );
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("dormant"),
            "restored entries become Dormant (lazy respawn)"
        );
    }
}

mod pending_and_queue {
    use super::*;

    /// workbench-turn-queue 2.3/5.2 + workbench-conversation-view BREAKING 更新：
    /// 忙中提交的进程级时序与丢弃记账。ACP 桩经 `--slow-ms` 在内容帧与
    /// result 之间停留——WORKING 窗口确定性的长：
    /// 1. 忙中 POST message → 200 且 payload.pending 可见该提交（disposition
    ///    turn），条目序列里在跑回合的 prompt 不变（提交没有切开在跑输出，
    ///    也没有提前进 transcript——`kind="prompt"` 的最后一条仍是首提交）；
    /// 2. 在跑回合结束后排队回合自动开轮：条目序列出现排队提交的 prompt 条目；
    /// 3. close 带队列的会话 → 响应 `discarded_pending` 点名丢弃条数，会话移除。
    /// （「输出不被切开」的结构性保证由引擎级单测
    /// tests/continue_session_test.rs 断言；本用例证可观察面。）
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn turn_queue_timing_and_dropped_accounting() {
        let sb = Sandbox::new("testsuite_e2e", "turn-queue");
        // 慢档只取 400ms：driver 的 watchdog 每秒探测、1.5s 内须应答——更大的
        // 同步 sleep 会让 ACP 桩无法应答驱动探针而被判挂起（会话被终结）。
        // 提交面用 "stream" 场景：5 帧 × 250ms 停顿，turn_active 窗口 ≈1.6s，
        // 且帧间 stdin 可读（watchdog 探测可被应答）。
        sb.slow_fake_agent(400);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 创建会话（首 prompt "stream" 触发流式场景）→ 等 WORKING 可见。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "stream", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let hint = sb.path.clone();
        // 只认 agent 内容帧（kind=content）：seed 的 prompt 条目在卡片 SEED
        // 阶段就进 transcript——只等非空会在「开轮前」放行，忙中提交就会开
        // 新轮而不是排队（turn-queue 既有探测的边界收窄，fix-pending-queue-
        // liveness 1.1 复用同一文件时顺带钉住）。
        //
        // 单进程装配里回合边界比 core 通道时代更短（`stream` 场景是 5 帧后
        // 800ms 收尾）：用 25ms 的紧轮询压缩「内容已见 → 提交」的窗口，
        // 避免 250ms 通用节拍在并行负载下把忙中窗口整个睡过去。
        let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
        loop {
            let streamed = match cli.get(&detail_url).send().await {
                Ok(resp) => match resp.json::<serde_json::Value>().await {
                    Ok(v) => v["entries"]
                        .as_array()
                        .is_some_and(|b| b.iter().any(|e| e["kind"].as_str() == Some("content"))),
                    Err(_) => false,
                },
                Err(_) => false,
            };
            if streamed {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timeout waiting for first turn content to stream; logs at {}",
                sb.path.display()
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // 忙中提交 → 接受且入队：pending 携带该提交；条目序列里最后一条
        // prompt 仍是首提交（排队提交未开轮、绝不提前进 transcript）。
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "queued while busy" }),
        )
        .await
        .expect("submit while busy");
        assert_eq!(status, 200, "busy-time submission must be accepted: {resp}");
        let mid = cli
            .get(&detail_url)
            .send()
            .await
            .expect("detail mid-turn")
            .json::<serde_json::Value>()
            .await
            .expect("detail json");
        let pending = mid["pending"].as_array().expect("pending list mid-turn");
        assert_eq!(
            pending.len(),
            1,
            "the busy-time submission rides in pending: {mid}"
        );
        assert_eq!(pending[0]["text"], "queued while busy");
        assert_eq!(pending[0]["disposition"], "turn");
        let prompts: Vec<&str> = mid["entries"]
            .as_array()
            .expect("entries mid-turn")
            .iter()
            .filter(|e| e["kind"].as_str() == Some("prompt"))
            .filter_map(|e| e["content"].as_str())
            .collect();
        assert_eq!(
            prompts.last().copied(),
            Some("stream"),
            "the running turn must be untouched by the submission: {mid}"
        );
        assert!(
            !prompts.contains(&"queued while busy"),
            "a queued submission must not appear as a started turn: {prompts:?}"
        );

        // 排队回合自动开轮并完成：条目序列出现排队提交的 prompt 条目。
        wait_for(
            "queued turn to run and settle",
            Duration::from_secs(60),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let queued_started = v["entries"].as_array().is_some_and(|entries| {
                            entries.iter().any(|e| {
                                e["kind"].as_str() == Some("prompt")
                                    && e["content"].as_str() == Some("queued while busy")
                            })
                        });
                        let done = queued_started && v["status_slug"].as_str() == Some("done");
                        done.then_some(v)
                    })
                }
            },
        )
        .await;

        // 时序断言：turn-1 的全部输出条目必须完整地排在 turn-2 输出之前——
        // 忙中提交绝不切开在跑回合的输出（可观察面证据；结构性保证由
        // tests/continue_session_test.rs 的引擎级单测承载）。
        let final_detail = cli
            .get(&detail_url)
            .send()
            .await
            .expect("final detail")
            .json::<serde_json::Value>()
            .await
            .expect("final json");
        let contents: Vec<String> = final_detail["entries"]
            .as_array()
            .expect("entries array")
            .iter()
            .filter_map(|b| b["content"].as_str().map(str::to_string))
            .collect();
        let last_chunk = contents
            .iter()
            .rposition(|c| c.contains("chunk"))
            .expect("turn-1 streamed chunks");
        // own-sebas-agent 5.2：stub 的默认答复是 `echo:<session_id>`，以
        // `echo:` 标记识别 turn-2 输出。
        let first_reply = contents
            .iter()
            .position(|c| c.contains("echo:"))
            .expect("turn-2 reply");
        assert!(
            last_chunk < first_reply,
            "turn-2 output must not interleave turn-1 output: {contents:?}"
        );

        // close 记账：再造一个带队列的会话并关闭 → discarded_pending: 1。
        // 用 "stall" 场景（一帧内容后子进程对 ACP 永久沉默、回合不收尾）：
        // WORKING 窗口无限长，close 的丢弃记账不再与回合收尾/排队 drain 竞速
        // （"stream" 的 800ms 窗口是既有的计时边沿，曾在并行负载下偶发把
        // discarded 记成 0）。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "stall", "agent": "claude" }),
    )
    .await
    .expect("create second session");
        assert_eq!(status, 201, "{body}");
        let key2 = body["key"].as_str().expect("key").to_string();
        let detail2 = format!("{}/api/sessions/{key2}", sb.webui_url());
        wait_for(
            "second session turn to be in flight",
            Duration::from_secs(25),
            &hint,
            {
                let cli = cli.clone();
                let url = detail2.clone();
                move || {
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
                        // 与 submit_turn 的 in-flight 判定同谓词：状态 working
                        // 时提交才确定性入队（prompt-only 会开新轮——seed 的
                        // prompt 条目在卡片 SEED 阶段就进 transcript）。
                        let working = v["status_slug"].as_str() == Some("working");
                        let content_seen = v["entries"].as_array().is_some_and(|b| {
                            b.iter().any(|e| e["kind"].as_str() == Some("content"))
                        });
                        (working && content_seen).then_some(v)
                    })
                }
            },
        )
        .await;
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions/{key2}/message", sb.webui_url()),
            serde_json::json!({ "message": "will be dropped" }),
        )
        .await
        .expect("queue for close");
        assert_eq!(status, 200, "{resp}");
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions/{key2}/close", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("close");
        assert_eq!(status, 200, "close: {resp}");
        assert_eq!(
            resp["discarded_pending"].as_u64(),
            Some(1),
            "close must name the dropped submission count: {resp}"
        );
    }

    /// （round5 1.1/1.2，core-session-channel「Session drive methods」内嵌场景）
    /// 裸 core 内嵌 WebUI（`sebas core --webui`，复合后端 = acp 桥承载会话）下，
    /// 排队提交的重排/移除必须到达承载子后端并成功，类型化拒绝原样透传
    /// （unknown 404 / out_of_range 400），错误文案绝不自称「核心不可达」。
    /// 修复前三个管理调用全部落复合层 trait 默认实现恒 503、文案谎报可达性。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn pending_management_reaches_the_host_backend_in_embedded_shape() {
        let sb = Sandbox::new("testsuite_e2e", "embedded-pending");
        sb.slow_fake_agent(400);
        let cli = http_client();
        let (_core, dashboard) = sb.spawn_core_inprocess_webui(&[]);
        let base = format!("http://127.0.0.1:{dashboard}");
        let hint = sb.path.clone();

        // 内嵌形态的 dashboard 端口是旗标指定的 probed 端口（≠ sb.webui_port）。
        let health_cli = cli.clone();
        let health_url = base.clone();
        let health_hint = hint.clone();
        wait_for(
            "in-process webui health",
            Duration::from_secs(30),
            &health_hint,
            move || {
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
            },
        )
        .await;

        // 项目注册走 dashboard 面（workspace root 已钉在沙箱目录，注册必定界内）。
        let (pstatus, pbody) = post_json(
            &cli,
            &format!("{base}/api/projects"),
            serde_json::json!({ "path": support::forward_slash(&sb.path) }),
        )
        .await
        .expect("register scene project");
        assert_eq!(pstatus, 201, "register scene project: {pbody}");
        let project_id = pbody["id"].as_str().expect("project id").to_string();

        let (detail_url, id_b, id_c) = queue_two_submissions(&cli, &base, &project_id, &hint).await;

        // 重排：queued-c 移到队首 → 200 且响应携带重排后的全量队列
        // （修复前：复合层缺转发恒 503「操作不可用: 此后端不承载待执行队列」，
        // 且旧文案自称「核心不可达」）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/pending/{id_c}/move"),
            serde_json::json!({ "to_index": 0 }),
        )
        .await
        .expect("move queued-c");
        assert_eq!(status, 200, "move must reach the acp bridge: {body}");
        assert_eq!(body["status"], "moved", "{body}");
        let moved = body["pending"].as_array().expect("pending after move");
        assert_eq!(
            moved[0]["text"], "queued-round5-c",
            "moved entry must lead: {body}"
        );
        assert_eq!(moved[1]["text"], "queued-round5-b", "{body}");

        // 移除：queued-b 出队 → 200，剩余队列只含 queued-c。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/pending/{id_b}/remove"),
            serde_json::json!({}),
        )
        .await
        .expect("remove queued-b");
        assert_eq!(status, 200, "remove must reach the acp bridge: {body}");
        assert_eq!(body["status"], "removed", "{body}");
        let left = body["pending"].as_array().expect("pending after remove");
        assert_eq!(left.len(), 1, "{body}");
        assert_eq!(left[0]["text"], "queued-round5-c", "{body}");

        // 类型化拒绝透传：unknown id → 404（文案点名「不存在」，绝不 5xx、
        // 绝不自称不可达）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/pending/9999/remove"),
            serde_json::json!({}),
        )
        .await
        .expect("remove unknown id");
        assert_eq!(status, 404, "unknown id must pass through typed: {body}");
        let message = body["error"].as_str().unwrap_or_default();
        assert!(message.contains("待执行提交不存在"), "{body}");
        assert!(!message.contains("核心不可达"), "{body}");

        // 越界重排 → 400（目标位置越界），同样诚实。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/pending/{id_c}/move"),
            serde_json::json!({ "to_index": 9 }),
        )
        .await
        .expect("move out of range");
        assert_eq!(status, 400, "out-of-range must pass through typed: {body}");
        let message = body["error"].as_str().unwrap_or_default();
        assert!(message.contains("目标位置越界"), "{body}");
        assert!(!message.contains("核心不可达"), "{body}");

        // 全程 core 可达——以上失败没有一条可以伪装成「不可达」。
        let (_status, summary) = get_json_status(&cli, &format!("{base}/api/summary"))
            .await
            .expect("summary");
        assert_eq!(
            summary["reachability"]["ok"], true,
            "the core was reachable the whole time: {summary}"
        );
    }

    /// （round5 3.1，project-session-actions「label writes through any path
    /// update the row live」）被接受的 label 写入必须作为会话更新事件到达已
    /// 连接的客户端（rail 行名免刷新重取的触发器）——detached 形态下写入走
    /// 核心通道、事件经同一通道折返 /ws。列表行投影的 label 字段（重取的读源）
    /// 同步断言：设置与清空各走一轮。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn label_write_reaches_clients_as_session_update_without_reload() {
        let sb = Sandbox::new("testsuite_e2e", "label-liveness");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        // 先连 /ws 再写 label：帧必须在既有连接上到达（免刷新的证据本体）。
        let mut ws = ws_connect(&sb.webui_url()).await;
        // webui 启动会与 core 的 socket bind 竞速——首个流式订阅尝试可能失败、
        // 经 1s 退避后才连上（claude_turn_streams 同款护栏）：`session.resync`
        // 随每次订阅快照到达，等到它才说明 forwarder 已订阅、后续变更必达；
        // 若 4s 内没等到（forwarder 在本连接订阅前就已连上，resync 已被广播
        // 消费），订阅同样已就绪，继续即可。
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let ev = next_ws_frame(&mut ws).await;
                if ev["method"] == "session.resync" {
                    break;
                }
            }
        })
        .await;

        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": "hello",
                "agent": "claude"
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // API 路径写入（rail 对话框与它共用同一 label API）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/label"),
            serde_json::json!({ "label": "发布清单会话" }),
        )
        .await
        .expect("set label");
        assert_eq!(status, 200, "set label: {body}");

        // 更新帧到达：相位帧（session_id + 四相位键）。round5 6.3 起载荷扩展
        // `label`（操作者命名随帧如实下发）——rail 的行名重取收窄直接消费该键
        // （帧 label ≠ 行已知 label 才调度），断键即静默失活，必须在 wire 上钉住。
        let frame = wait_session_updated_with_label(&mut ws, &key, Some("发布清单会话")).await;
        let params = &frame["params"];
        assert!(params["status_slug"].is_string(), "phase frame: {frame}");
        assert!(params["turn_engaged"].is_boolean(), "phase frame: {frame}");
        assert!(params["msg_count"].is_number(), "phase frame: {frame}");
        assert!(params["pending"].is_array(), "phase frame: {frame}");

        // 行投影（rail 重取的读源）已携带新 label。
        let row = listed_row(&cli, &sb, &key).await;
        assert_eq!(
            row["label"], "发布清单会话",
            "the accepted label must be on the row: {row}"
        );

        // 清空（API 置 null）同样广播 + 行投影回退。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/label"),
            serde_json::json!({ "label": null }),
        )
        .await
        .expect("clear label");
        assert_eq!(status, 200, "clear label: {body}");
        let frame = wait_session_updated_with_label(&mut ws, &key, None).await;
        assert!(
            frame["params"]["label"].is_null(),
            "the cleared label must ride the frame as null (never a stale value): {frame}"
        );
        let row = listed_row(&cli, &sb, &key).await;
        assert!(
            row["label"].is_null(),
            "the cleared label must leave the row: {row}"
        );
    }

    /// （fix-webui-qa-defects-round5 1.2；断言按 6.1/3c review 的 wire 现状校准）
    /// 裸 core 复合后端下的待执行管理面：
    ///
    /// - **重排诚实行为 (200)**：wire 上尚无优先提交入口（web_send_message →
    ///   submit_turn 恒 priority=false，/btw 的优先位只在 feishu 入站生效），
    ///   队列全普通项——move c → 0 是合法重排，得 200 且顺序生效。
    ///   PriorityConflict 的 409 映射由 api.rs 的 FakeBackend 缝隙单测钉住；
    ///   优先项 wire 入口落地后，本腿改回「越过优先项 must 409」。
    /// - **AlreadyStarted (409)**：等 c/b/p 依序投递完（id_p 离开 pending）→
    ///   用陈旧的 p id 重试 remove → 状态层 delivered 集合里命中 →
    ///   AlreadyStarted → 409。
    ///
    /// 错误文案点名原因（该提交已开始执行）且绝不出现「核心不可达」
    /// 「操作不可用」等其它 5xx/4xx 顶替。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn pending_management_passes_typed_rejections_through_composite_409() {
        let sb = Sandbox::new("testsuite_e2e", "embedded-pending-409");
        sb.slow_fake_agent(400);
        let cli = http_client();
        let (_core, dashboard) = sb.spawn_core_inprocess_webui(&[]);
        let base = format!("http://127.0.0.1:{dashboard}");
        let hint = sb.path.clone();

        // 内嵌形态 dashboard 等就绪。
        let health_cli = cli.clone();
        let health_url = base.clone();
        let health_hint = hint.clone();
        wait_for(
            "in-process webui health",
            Duration::from_secs(30),
            &health_hint,
            move || {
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
                        .unwrap_or(false)
                        .then_some(())
                })
            },
        )
        .await;

        // 注册项目（workspace root = 沙箱目录，注册必定界内）。
        let (pstatus, pbody) = post_json(
            &cli,
            &format!("{base}/api/projects"),
            serde_json::json!({ "path": support::forward_slash(&sb.path) }),
        )
        .await
        .expect("register scene project");
        assert_eq!(pstatus, 201, "register scene project: {pbody}");
        let project_id = pbody["id"].as_str().expect("project id").to_string();

        // 三条普通入栈（wire 上无优先提交入口，见段落注释）。
        let (detail_url, _id_b, id_c, id_p) =
            queue_three_pending(&cli, &base, &project_id, &hint).await;

        // ── 重排诚实行为 → 200：队列全普通项，move c → 0 合法且顺序生效。──
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/pending/{id_c}/move"),
            serde_json::json!({ "to_index": 0 }),
        )
        .await
        .expect("move c to front");
        assert_eq!(
            status, 200,
            "reordering plain submissions must succeed on the wire, got {body}"
        );
        let (_, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after move");
        let order: Vec<String> = detail["pending"]
            .as_array()
            .expect("pending list")
            .iter()
            .map(|p| p["text"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            order,
            ["queued-round5-c", "queued-round5-b", "queued-round5-p"],
            "move to front must take effect: {order:?}"
        );

        // ── AlreadyStarted → 409：p 以普通项身份依序投递。轮询直到 id_p 离开
        // pending（= 已 pop 投递），保留陈旧 id 重试 remove：delivered 集合命中
        // → AlreadyStarted → 409。文案诚实性断言落在本错误腿上。
        {
            let poll_cli = cli.clone();
            let poll_url = detail_url.clone();
            wait_for(
                "p to be delivered (leaves pending)",
                Duration::from_secs(60),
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
                        let delivered = v["pending"]
                            .as_array()?
                            .iter()
                            .all(|p| p["id"].as_u64() != Some(id_p));
                        delivered.then_some(())
                    })
                },
            )
            .await;
        }
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/pending/{id_p}/remove"),
            serde_json::json!({}),
        )
        .await
        .expect("remove already-started id");
        assert_eq!(
            status, 409,
            "removing a delivered id must 409 (AlreadyStarted), got {body}"
        );
        let message = body["error"].as_str().unwrap_or_default();
        assert!(
            message.contains("该提交已开始执行"),
            "AlreadyStarted message must name the cause: {message}"
        );
        assert!(!message.contains("核心不可达"), "{message}");
        assert!(!message.contains("操作不可用"), "{message}");

        // 全程 core 可达——以上两类失败没有一条可以伪装成「不可达」。
        let (_status, summary) = get_json_status(&cli, &format!("{base}/api/summary"))
            .await
            .expect("summary");
        assert_eq!(
            summary["reachability"]["ok"], true,
            "the core was reachable the whole time: {summary}"
        );
    }

    /// （fix-webui-qa-defects-round5 1.3，core-session-channel 末段：错误文案
    /// 不再自称「核心不可达」）复合后端路由缺位的诚实失败 = HTTP 503 + 文案
    /// 「操作不可用: 此后端不承载待执行队列」——直接打不归 webui 路由的会话：
    /// 该键对应的 channel 后端无队列 / 该 channel 走 native 侧（不路由到 acp
    /// 桥）。这里通过在 feishu channel 上不存在会话的 known-format key 命中
    /// native 侧不可用分支（route() 路由到 NativeAgentBackend → trait 默认
    /// Unavailable），文字契约由 api.rs 透传。
    ///
    /// 不创建 feishu 会话（feishu 通道默认 disabled，避免与既有沙箱冲突）；
    /// 只断言调用契约与文案形态——这与 1.2 表格里 FakeBackend 注入 Unavailable
    /// 的接口层单测是同形但反向验证：真实 InProcessBackend/NativeAgentBackend
    /// 路径里走出来的错误文本也得是「操作不可用」而非「核心不可达」。
    /// 键必须是 `agent-` 形引用（is_native 谓词），否则落 ACP 桥得 404 Unknown。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn pending_management_unavailable_uses_honest_cause_text() {
        let sb = Sandbox::new("testsuite_e2e", "embedded-pending-unavailable");
        sb.slow_fake_agent(400);
        let cli = http_client();
        let (_core, dashboard) = sb.spawn_core_inprocess_webui(&[]);
        let base = format!("http://127.0.0.1:{dashboard}");
        let hint = sb.path.clone();

        let health_cli = cli.clone();
        let health_url = base.clone();
        let health_hint = hint.clone();
        wait_for(
            "in-process webui health",
            Duration::from_secs(30),
            &health_hint,
            move || {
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
                        .unwrap_or(false)
                        .then_some(())
                })
            },
        )
        .await;

        // 注册项目（让 create 不撞 scope 边界）。
        let (pstatus, pbody) = post_json(
            &cli,
            &format!("{base}/api/projects"),
            serde_json::json!({ "path": support::forward_slash(&sb.path) }),
        )
        .await
        .expect("register scene project");
        assert_eq!(pstatus, 201, "register scene project: {pbody}");
        let project_id = pbody["id"].as_str().expect("project id").to_string();

        // web channel 创建会话（走 acp 桥）→ 三条普通提交入栈，作为「acp 侧
        // 队列照常可用」的对照面（本用例不需要优先项）。
        let (detail_url, _id_b, _id_c, _id_p) =
            queue_three_pending(&cli, &base, &project_id, &hint).await;

        // 用合法编码 key 但绕开 webui 路由：直接对 feishu channel 编码键（沙箱
        // feishu disabled，route() 落到 NativeAgentBackend）。round8 2.2 起 native
        // 侧承载影子队列，pending/remove/move 对**未知会话**是类型化 UnknownSession
        // （404「会话不存在」，与 ACP 面同词表）——不再是 trait 默认的 503
        // 「此后端不承载待执行队列」（round5 时代的期望；本轮 D5 裁决以现行
        // 契约为准，503 面由 session_backend 单测的 FakeBackend 承载）。
        //
        // 编码约定：「channel%00reference」；is_native（src/agent_backend.rs）
        // 只认 feishu + `agent-` 前缀才路由 native 侧——引用缺前缀会落 ACP 桥
        // （round5 6.1 修的键形状），故取一个不存在的 `agent-` 形 feishu 引用。
        let feishu_encoded = "feishu%00agent-round5-native-pending";
        for (op, suffix) in [("remove", "/remove"), ("move", "/move")] {
            let url = format!("{base}/api/sessions/{feishu_encoded}/pending/1{suffix}");
            let body = if op == "move" {
                serde_json::json!({ "to_index": 0 })
            } else {
                serde_json::json!({})
            };
            let (status, body) = post_json(&cli, &url, body)
                .await
                .unwrap_or_else(|e| panic!("{op} feishu channel: {e}"));
            assert_eq!(
                status, 404,
                "{op} on a native key with no live session must be a typed UnknownSession, got {body}"
            );
            let message = body["error"].as_str().unwrap_or_default();
            assert!(
                message.contains("会话不存在"),
                "{op} message must be the typed unknown-session rejection: {message}"
            );
            assert!(
                !message.contains("核心不可达"),
                "{op} message must NOT pretend the core is unreachable: {message}"
            );
        }

        // 同一会话 web channel 路径上仍然 200（控制：复合后端按 key 路由成功）。
        let (_status, summary) = get_json_status(&cli, &format!("{base}/api/summary"))
            .await
            .expect("summary");
        assert_eq!(
            summary["reachability"]["ok"], true,
            "the core was reachable the whole time: {summary}"
        );
        let (_status, list) = get_json_status(&cli, &format!("{base}/api/sessions"))
            .await
            .expect("session list");
        let in_list = list["recent_sessions"]
            .as_array()
            .expect("rows")
            .iter()
            .any(|r| {
                r["encoded_key"].as_str() == Some(detail_url.rsplit('/').next().unwrap_or(""))
            });
        assert!(
            in_list,
            "the queued session must still be reachable by webui list"
        );
    }
}

mod mode_and_model {
    use super::*;

    // own-sebas-agent 5.2：`mode_threads_to_agent_argv` 随 `claude` 驱动的
    // `--permission-mode` argv 面退役（唯一的 ACP 驱动是通用实现，模式经
    // 控制面送达内核/会话，不写子进程 argv）。内置 `sebas` 槽位的中途切换由
    // `mode_mid_session_switch` 以内核行为断言；ACP 侧的模式词汇校验由
    // `POST /api/sessions` 的 400 分支承担。

    /// （add-agent-mode-selection；own-sebas-agent 5.2 重指内核）中途切换：
    /// 内置 `sebas` 会话首回合完成后 POST /api/sessions/{key}/mode=allow——
    /// 快照的 desired/effective 同步为 allow（内核策略门即时生效，无需
    /// respawn）。行为级对照：allow 之后同一会话里的破坏面工具回合**不再泊车**
    /// （ask 档同剧本会停在审批等待），直跑完成且审批读模型为空。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn mode_mid_session_switch() {
        let scenario = serde_json::json!([
            { "kind": "text", "text": "first turn done" },
            { "kind": "tool_use", "tool": "bash", "input": { "command": "mkdir -p .sebas-probe" } },
            { "kind": "text", "text": "gated run done" }
        ]);
        let (sb, _fake, _core) =
            spawn_sebas_fake_provider_stack("mode-switch", Some(("mode.json", scenario))).await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let key = sebas_create_session(&cli, &sb, &project_id, "first turn", None).await;
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 首回合：剧本的纯文本条目 → Done（会话活的证据）。
        let first = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        assert!(
            first.joined().contains("first turn done"),
            "the first turn must complete: {}",
            first.joined()
        );

        // 切到 allow：控制面接受，快照两列同步。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/mode", sb.webui_url()),
            serde_json::json!({ "mode": "allow" }),
        )
        .await
        .expect("switch mode");
        assert_eq!(status, 200, "mode switch: {body}");
        wait_for(
            "snapshot reflects effective mode",
            Duration::from_secs(10),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let ok = v["desired_mode"].as_str() == Some("allow")
                            && v["effective_mode"].as_str() == Some("allow");
                        ok.then_some(())
                    })
                }
            },
        )
        .await;

        // 次回合：破坏面工具（mkdir 不在只读启发式表里）在 allow 档直跑。
        sebas_send_message(&cli, &sb, &key, "second turn").await;
        let second = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        let joined = second.joined();
        assert!(
            joined.contains("📖 **bash**") && joined.contains("✓ **bash**"),
            "allow mode must run the gated tool: {joined}"
        );
        assert!(
            joined.contains("gated run done"),
            "the turn must close on the scripted text: {joined}"
        );
        let approvals: serde_json::Value = cli
            .get(format!("{}/api/sessions/{key}/approvals", sb.webui_url()))
            .send()
            .await
            .expect("approvals after the gated turn")
            .json()
            .await
            .expect("approvals json");
        assert_eq!(
            approvals["approvals"].as_array().map(|a| a.len()),
            Some(0),
            "allow mode must leave no parked approval: {approvals}"
        );
    }

    /// （sebas-san / sebas-da14）通用 ACP agent 的会话模式——stub 广告
    /// `--mode-options ask,edit`：
    /// 1. 切到已广告的 `edit`：请求真的到达 wire（journal 的 `session/set_mode`）、
    ///    快照 desired 落位、转录出现成功回执（`permission_mode_result` ok=true）；
    /// 2. 切到**未广告**的 `auto`：不碰 wire（无 `session/set_mode` 行）、转录
    ///    出现失败回执（`ok=false` + driver 如实原因点名它广告的 id）、desired
    ///    回滚到切换前的 `edit`（下拉复位，意图与执行体事实不再静默分叉）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn acp_mode_switch_applies_advertised_mode_and_reports_refusal() {
        let sb = Sandbox::new("testsuite_e2e", "acp-mode-switch");
        let journal = sb.path.join("fake-acp-agent-journal.jsonl");
        sb.append_acp_args(&[
            "--mode-options",
            "ask,edit",
            "--journal",
            &support::forward_slash(&journal),
        ]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        async fn wait_desired(cli: &reqwest::Client, sb: &Sandbox, url: &str, want: &str) {
            wait_for(
                "snapshot desired_mode",
                Duration::from_secs(10),
                &sb.path.clone(),
                {
                    let cli = cli.clone();
                    let url = url.to_string();
                    let want = want.to_string();
                    move || {
                        let cli = cli.clone();
                        let url = url.clone();
                        let want = want.clone();
                        Box::pin(async move {
                            let v = cli
                                .get(&url)
                                .send()
                                .await
                                .ok()?
                                .json::<serde_json::Value>()
                                .await
                                .ok()?;
                            (v["desired_mode"].as_str() == Some(want.as_str())).then_some(())
                        })
                    }
                },
            )
            .await;
        }

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "hello", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 1) 已广告的 mode：wire 上真的发了 session/set_mode。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/mode", sb.webui_url()),
            serde_json::json!({ "mode": "edit" }),
        )
        .await
        .expect("switch mode");
        assert_eq!(status, 200, "mode switch: {body}");
        wait_for(
            "session/set_mode to reach the stub (journal)",
            Duration::from_secs(25),
            &sb.path.clone(),
            {
                let journal = journal.clone();
                move || {
                    let journal = journal.clone();
                    Box::pin(async move {
                        read_jsonl(&journal)
                            .iter()
                            .any(|l| {
                                l["method"].as_str() == Some("session/set_mode")
                                    && l["mode_id"].as_str() == Some("edit")
                            })
                            .then_some(())
                    })
                }
            },
        )
        .await;
        let entries = wait_entry_containing(&cli, &sb, &key, "权限模式已切换").await;
        assert!(
            entries.iter().any(|(t, c)| t == "permission_mode_result"
                && c.contains("\"ok\":true")
                && c.contains("\"mode\":\"edit\"")),
            "成功切换必须写 ok=true 回执: {entries:?}"
        );
        wait_desired(&cli, &sb, &detail_url, "edit").await;

        // 2) 未广告的 mode：如实拒绝——零 wire 请求 + 失败回执 + desired 回滚。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/mode", sb.webui_url()),
            serde_json::json!({ "mode": "auto" }),
        )
        .await
        .expect("switch to an unadvertised mode");
        assert_eq!(status, 200, "控制面接受合法词（拒绝来自执行体）: {body}");
        let entries = wait_entry_containing(&cli, &sb, &key, "模式未变").await;
        assert!(
            entries.iter().any(|(t, c)| t == "permission_mode_result"
                && c.contains("\"ok\":false")
                && c.contains("\"mode\":\"auto\"")
                && c.contains("ask, edit")),
            "失败必须写回执并点名 agent 广告的 id: {entries:?}"
        );
        let lines = read_jsonl(&journal);
        assert!(
            !lines.iter().any(|l| l["method"].as_str() == Some("session/set_mode")
                && l["mode_id"].as_str() == Some("auto")),
            "未广告的 mode 不得上 wire: {lines:?}"
        );
        wait_desired(&cli, &sb, &detail_url, "edit").await;
    }

    /// session-slash-commands 5.2：命令广告与透传的进程级旅程（own-sebas-agent
    /// 5.2 改指通用 ACP 方言）。
    ///
    /// stub 带 `--commands "goal:<condition>,compact"`：
    /// 1. 广告的命令表经 `DriverEvent::AvailableCommands` → 引擎物化 → 会话
    ///    detail 的 `available_commands`（goal 带参数提示 + 说明、compact 裸命令）
    ///    ——面板的数据源在进程级可见；
    /// 2. `/goal some-condition`、`/compact` 两条提交 200 接受后**原样**到达
    ///    stub（journal 的 `session/prompt` 行断言原文，回合各收敛到 Done）。
    /// 前端「未广告命令拦截」是组件行为（vitest 已覆盖）——后端契约只有一条：
    /// 透传无损。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn slash_commands_advertise_and_reach_stub() {
        let sb = Sandbox::new("testsuite_e2e", "slash-commands");
        let journal = sb.path.join("fake-acp-agent-journal.jsonl");
        sb.append_acp_args(&[
            "--commands",
            "goal:<condition>,compact",
            "--journal",
            &support::forward_slash(&journal),
        ]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 1) 创建 acp（配置键 claude → 通用 ACP 驱动 + stub）会话。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "hello", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 2) 首回合 Done 且命令表已物化（空表不插键——键在场即非空）。
        let detail = wait_for(
            "session detail to advertise the stub command table",
            Duration::from_secs(25),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let done = v["status_slug"].as_str() == Some("done");
                        let advertised = v["available_commands"]
                            .as_array()
                            .is_some_and(|c| !c.is_empty());
                        (done && advertised).then_some(v)
                    })
                }
            },
        )
        .await;
        let commands = detail["available_commands"]
            .as_array()
            .expect("command table");
        let find = |name: &str| {
            commands
                .iter()
                .find(|c| c["name"].as_str() == Some(name))
                .unwrap_or_else(|| panic!("command {name} must be advertised: {commands:?}"))
        };
        let goal = find("goal");
        assert_eq!(
            goal["hint"], "<condition>",
            "ACP input.hint must map to the panel's param hint"
        );
        assert_eq!(
            goal["description"], "Mock command goal",
            "panel description must survive the chain"
        );
        let compact = find("compact");
        assert_eq!(
            compact["description"], "Mock command compact",
            "a bare command must be advertised too"
        );
        assert!(
            compact["hint"].is_null(),
            "a bare command carries no hint: {compact}"
        );

        // 3) `/goal some-condition`：200 接受 → journal 的 `session/prompt` 行
        //    原文到达 stub → 回合收敛。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "/goal some-condition" }),
        )
        .await
        .expect("send slash command");
        assert_eq!(status, 200, "slash submission must be accepted: {body}");
        wait_for(
            "slash command to reach the stub verbatim (journal session/prompt)",
            Duration::from_secs(25),
            &sb.path.clone(),
            {
                let journal = journal.clone();
                move || {
                    let journal = journal.clone();
                    Box::pin(async move {
                        let lines = read_jsonl(&journal);
                        lines
                            .iter()
                            .any(|l| {
                                l["method"].as_str() == Some("session/prompt")
                                    && l["prompt"].as_str() == Some("/goal some-condition")
                            })
                            .then_some(())
                    })
                }
            },
        )
        .await;
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 4) `/compact`：同款透传（universal built-in 不被任何一侧改写）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "/compact" }),
        )
        .await
        .expect("send /compact");
        assert_eq!(status, 200, "{body}");
        wait_for(
            "/compact to reach the stub verbatim (journal session/prompt)",
            Duration::from_secs(25),
            &sb.path.clone(),
            {
                let journal = journal.clone();
                move || {
                    let journal = journal.clone();
                    Box::pin(async move {
                        let lines = read_jsonl(&journal);
                        lines
                            .iter()
                            .any(|l| {
                                l["method"].as_str() == Some("session/prompt")
                                    && l["prompt"].as_str() == Some("/compact")
                            })
                            .then_some(())
                    })
                }
            },
        )
        .await;
        wait_turn_done(&cli, &sb, &detail_url).await;
    }

    // own-sebas-agent 5.2：`claude_model_surface_reaches_snapshot_and_switch_round_trips`
    // 与 `claude_slot_mapping_drives_session_menu_and_switch` 随 claude 驱动的
    // 「内置模型槽位表 / slot 映射」退役（产品不再有 claude 模型面，也没有
    // `--model` argv 与 slot 映射）。当前模型面 = agent 自报的 configOptions
    // （见 `test_model_switch_takes_effect_on_the_next_turn` 与
    // `fakeacp_model_rejection_settles_the_session_and_leaves_no_false_interrupt`）。

    /// 3.7（own-sebas-agent 5.2 改指通用 ACP 方言）：模型切换生效 journey——
    /// stub 经 `--model-options bad-model,ok-model` 自报模型面（初值 =
    /// configOptions 第一项 bad-model）。会话先完成一回合，经用户面
    /// `POST /api/sessions/{key}/model` 切到 ok-model：请求送达 wire
    /// （journal 的 `session/set_config_option`）、快照跟随；**下一回合**照样
    /// 完整收敛，且模型不回跳。全程零真实上游。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn test_model_switch_takes_effect_on_the_next_turn() {
        let sb = Sandbox::new("testsuite_e2e", "model-switch");
        let journal = sb.path.join("fake-acp-agent-journal.jsonl");
        sb.append_acp_args(&[
            "--model-options",
            "bad-model,ok-model",
            "--journal",
            &support::forward_slash(&journal),
        ]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "hello", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 切前：模型面 = stub 自报的两项，当前 = 第一项。
        let (_st, snapshot) = get_json_status(&cli, &detail_url)
            .await
            .expect("session snapshot");
        let models: Vec<String> = snapshot["available_models"]
            .as_array()
            .expect("available_models")
            .iter()
            .filter_map(|m| m.as_str().map(str::to_string))
            .collect();
        assert_eq!(
            models,
            vec!["bad-model".to_string(), "ok-model".to_string()],
            "the agent-reported model surface rides the snapshot: {snapshot}"
        );
        assert_eq!(
            snapshot["current_model"].as_str(),
            Some("bad-model"),
            "the initial model is the first config option: {snapshot}"
        );

        // 切换：请求送达 wire，快照跟随。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/model", sb.webui_url()),
            serde_json::json!({ "model_id": "ok-model" }),
        )
        .await
        .expect("switch model");
        assert_eq!(status, 200, "model switch: {body}");
        wait_for(
            "the switch to reach the wire and the snapshot",
            Duration::from_secs(15),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                let journal = journal.clone();
                move || {
                    let cli = cli.clone();
                    let url = url.clone();
                    let journal = journal.clone();
                    Box::pin(async move {
                        let wire_ok = read_jsonl(&journal).iter().any(|l| {
                            l["method"].as_str() == Some("session/set_config_option")
                                && l["value"].as_str() == Some("ok-model")
                        });
                        if !wire_ok {
                            return None;
                        }
                        let v = cli
                            .get(&url)
                            .send()
                            .await
                            .ok()?
                            .json::<serde_json::Value>()
                            .await
                            .ok()?;
                        (v["current_model"].as_str() == Some("ok-model")).then_some(v)
                    })
                }
            },
        )
        .await;

        // 切后：下一回合仍完整收敛（默认回显桩答复）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello again" }),
        )
        .await
        .expect("send follow-up");
        assert_eq!(status, 200, "follow-up must be accepted: {body}");
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 两回合的答复都在转录里（echo:<session_id> 各一条），且模型不回跳。
        let entries = fetch_session_entries(&cli, &detail_url)
            .await
            .expect("session entries");
        let transcript: String = entries.iter().map(|(_, c)| c.as_str()).collect();
        assert!(
            transcript.matches("echo:").count() >= 2,
            "both turns' replies survive in one transcript: {transcript}"
        );
        let (_st, after) = get_json_status(&cli, &detail_url)
            .await
            .expect("snapshot after the follow-up");
        assert_eq!(
            after["current_model"].as_str(),
            Some("ok-model"),
            "the switched model must not regress on the next turn: {after}"
        );
    }

    /// fix-webui-qa-round7 2.1（acp-model-selection「拒绝后回合不留挂起」+
    /// 「无虚假操作者中断条目」）的进程级 journey：fakeacp 会话先成功切到
    /// ok-model，再切被类型化拒绝的 bad-model。钉住的合同：
    /// 1) 拒绝以类型化错误条目如实上屏（带「模型未变」稳定标记）；
    /// 2) 拒绝落地后会话**远短于 600s** 回到终态（status=done）——拒绝即
    ///    终态边，不等停滞 watchdog；core 日志无「turn stalled」强收记录、
    ///    转录无「回合停滞被强制收尾」合成条目；
    /// 3) 被拒切换不改 current_model（仍 ok-model）；
    /// 4) 后续一条新消息正常开轮并完成（composer 恢复可提交的进程级等价）；
    /// 5) 全程转录无「回合被停止（操作者中断了本次回复）」条目——拒绝收尾
    ///    不是操作者中断，陈旧取消标记不得注入无关回合。
    ///
    /// 断言为何抓得住旧缺陷（DEF-02）：旧 pump 把带标记的非终态 Error 当流
    /// 式事件攒 debounce——任何在拒收窗口开放的回合相位会被 next_emoji 推进
    /// WORKING 且再无人收尾，只能等 600s watchdog 强收（合成「回合停滞」条
    /// 目 + TurnStalled 日志）。本用例的「拒绝后 ≤15s 终态 + 无强收痕迹 +
    /// 后续回合可开」三面在旧分类下必然红：回合要么滞留 working 到超时、
    /// 要么吃 watchdog 合成条目，两条断言各打一面。引擎级红绿由
    /// sebas-dispatch/tests/model_rejection_and_cancel_anchor_test.rs 与
    /// tests/pump_unit_test.rs 的注入半边承载（进程级时序无法确定性命中
    /// SEED 窗口——ACP 驱动命令通道串行化，拒绝总在在飞回合 Finished 之后
    /// 到达），此处钉端到端链路不回退。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn fakeacp_model_rejection_settles_the_session_and_leaves_no_false_interrupt() {
        let sb = Sandbox::new("testsuite_e2e", "fakeacp-model-reject");
        let cli = http_client();

        // 沙箱 config 追加 fakeacp agent（同 tasks.py 的 testsuite-webui 装配：
        // 广告 bad-model/ok-model、初始=第一个，对 bad-model 的
        // session/set_config_option 回类型化拒绝）。二进制与 sebas 同 target
        // 目录（CARGO_BIN_EXE 只对同包 bin 有效，与既有 fake agent 的推法一致）。
        let fake_acp_name = if cfg!(windows) {
            "fake-acp-agent.exe"
        } else {
            "fake-acp-agent"
        };
        let fake_acp =
            std::path::PathBuf::from(env!("CARGO_BIN_EXE_sebas")).with_file_name(fake_acp_name);
        assert!(
            fake_acp.exists(),
            "找不到 {}：先构建它——cargo build -p sebas-acp --bin fake-acp-agent",
            fake_acp.display()
        );
        let fakeacp_journal = sb.path.join("fakeacp-journal.jsonl");
        let fakeacp_section = format!(
            "\n[acp.agents.fakeacp]\ndriver = \"acp\"\ncommand = [\"{}\", \"--journal\", \"{}\", \"--model-options\", \"bad-model,ok-model\", \"--reject-model\", \"bad-model\"]\n",
            support::forward_slash(&fake_acp),
            support::forward_slash(&fakeacp_journal),
        );
        let config = std::fs::read_to_string(&sb.config_path)
            .unwrap_or_else(|e| panic!("read config {}: {e}", sb.config_path.display()));
        assert!(
            !config.contains("[acp.agents.fakeacp]"),
            "fakeacp section appended twice"
        );
        std::fs::write(&sb.config_path, format!("{config}{fakeacp_section}"))
            .unwrap_or_else(|e| panic!("write config {}: {e}", sb.config_path.display()));

        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 首回合开轮并完成（echo:<routing-id>），模型面随快照可达（初始 =
        // configOptions 第一项 bad-model）。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": "hello",
                "agent": "fakeacp"
            }),
        )
        .await
        .expect("create fakeacp session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 1) 成功切换：ok-model 送达 wire（journal）且快照跟随。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/model", sb.webui_url()),
            serde_json::json!({ "model_id": "ok-model" }),
        )
        .await
        .expect("switch to ok-model");
        assert_eq!(status, 200, "ok-model switch must be delivered: {body}");
        wait_for(
            "ok-model switch to reach the wire and the snapshot",
            Duration::from_secs(15),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                let journal = fakeacp_journal.clone();
                move || {
                    let cli = cli.clone();
                    let url = url.clone();
                    let journal = journal.clone();
                    Box::pin(async move {
                        let wire_ok = std::fs::read_to_string(&journal)
                            .map(|c| {
                                c.lines().any(|l| {
                                    l.contains("session/set_config_option")
                                        && l.contains("\"value\":\"ok-model\"")
                                })
                            })
                            .unwrap_or(false);
                        if !wire_ok {
                            return None;
                        }
                        let v = cli
                            .get(&url)
                            .send()
                            .await
                            .ok()?
                            .json::<serde_json::Value>()
                            .await
                            .ok()?;
                        (v["current_model"].as_str() == Some("ok-model")).then_some(v)
                    })
                }
            },
        )
        .await;

        // 2) 被拒切换：请求送达（journal 有 bad-model），类型化拒绝条目上屏，
        //    会话即时回终态、模型不变。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/model", sb.webui_url()),
            serde_json::json!({ "model_id": "bad-model" }),
        )
        .await
        .expect("switch to bad-model");
        assert_eq!(status, 200, "bad-model switch must be delivered: {body}");
        wait_for(
            "the bad-model switch to reach the wire",
            Duration::from_secs(15),
            &sb.path.clone(),
            {
                let journal = fakeacp_journal.clone();
                move || {
                    let journal = journal.clone();
                    Box::pin(async move {
                        std::fs::read_to_string(&journal)
                            .map(|c| {
                                c.lines().any(|l| {
                                    l.contains("session/set_config_option")
                                        && l.contains("\"value\":\"bad-model\"")
                                })
                            })
                            .unwrap_or(false)
                            .then_some(())
                    })
                }
            },
        )
        .await;
        let entries = wait_entry_containing(&cli, &sb, &key, "bad-model").await;
        let rejection = entries
            .iter()
            .find(|(kind, content)| {
                kind == "error" && content.contains("bad-model") && content.contains("模型未变")
            })
            .expect("typed rejection entry (error, names the model, carries the marker) must land")
            .1
            .clone();

        // 拒绝即终态：远短于 600s watchdog（15s 上限）回到 done，且模型未被
        // 被拒切换改动。
        let detail = wait_for(
            "the session to settle to done well under the 600s watchdog",
            Duration::from_secs(15),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        (v["status_slug"].as_str() == Some("done")).then_some(v)
                    })
                }
            },
        )
        .await;
        assert_eq!(
            detail["current_model"].as_str(),
            Some("ok-model"),
            "a rejected switch must not change the session's current model: {detail}"
        );

        // 3) 后续一条新消息正常开轮并完成（echo 第二次落账）——composer 恢复
        //    可提交的进程级等价。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "follow-up" }),
        )
        .await
        .expect("follow-up after rejection");
        assert_eq!(
            status, 200,
            "session must stay writable after rejection: {body}"
        );
        wait_turn_done(&cli, &sb, &detail_url).await;
        let entries = fetch_session_entries(&cli, &detail_url)
            .await
            .expect("entries after the follow-up turn");
        let echoes = entries.iter().filter(|(_, c)| c.contains("echo:")).count();
        assert!(
            echoes >= 2,
            "the follow-up turn must complete with its own echo (rejection entry: {rejection}); entries: {entries:?}"
        );

        // 4) 无虚假操作者中断、无 watchdog 强收痕迹：转录两个条目都不存在，
        //    core 日志无 turn stalled 记录。
        assert!(
            !entries
                .iter()
                .any(|(_, c)| c.contains("回合被停止") || c.contains("操作者中断")),
            "a model rejection must never surface as an operator interrupt: {entries:?}"
        );
        assert!(
            !entries
                .iter()
                .any(|(_, c)| c.contains("回合停滞被强制收尾")),
            "the stall watchdog must not be the closer here: {entries:?}"
        );
        let core_log = std::fs::read_to_string(&sb.core_log).unwrap_or_default();
        assert!(
            !core_log.contains("turn stalled"),
            "core log must not record a stall force-settle for this journey"
        );
    }
}

mod sandbox_and_state_dir {
    use super::*;

    /// add-workspace-root 4.3：workspace root 执法的进程级旅程——「注册后收紧根」
    /// 变体，Windows 可跑（重启工作台单进程，不依赖 unix 信号）。
    ///
    /// 工作台以 env 携带更窄的根重启（`SEBAS_WORKSPACE_ROOT` > `[workspace] root`），
    /// 会话与库留在原沙箱：注册过的项目就此成为「越界历史项目」。覆盖：
    /// 1) 注册越界 → 400「路径超出允许范围」，越界 + 不存在同文案（范围判定
    ///    先行于存在性，不借文案差异探测根外目录）；
    /// 2) 越界历史项目从 GET /api/projects 隐藏，branch 探测按不可达；
    /// 3) 绑定它的会话 detail / message / switch 400 拒绝，archive / close 放行
    ///    （围栏不锁垃圾）；
    /// 4) 全程 GET /api/summary 健康（沙箱没有被执法误伤）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn workspace_root_enforcement_after_tightening() {
        let mut sb = Sandbox::new("testsuite_e2e", "workspace-root");
        let cli = http_client();
        let mut core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 界内注册（沙箱 work 目录）+ 两个绑定它的 0-turn 占位会话。占位形态
        // 足够：执法看的是快照上的 project_dir，与有没有跑过 turn 无关。
        let work_dir = sb.path.join("work");
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": support::forward_slash(&work_dir) }),
        )
        .await
        .expect("register in-scope project");
        assert_eq!(status, 201, "in-scope register: {body}");
        let project_id = body["id"].as_str().expect("project id").to_string();

        let key_a = create_project_placeholder(&cli, &sb, &project_id, "a").await;
        let key_b = create_project_placeholder(&cli, &sb, &project_id, "b").await;

        // 收紧前 detail 可读——证明下面的 400 来自收紧，不是占位形态本身。
        let (status, detail_before) =
            get_json_status(&cli, &format!("{}/api/sessions/{key_a}", sb.webui_url()))
                .await
                .expect("detail before tightening");
        assert_eq!(
            status, 200,
            "detail must read fine while in scope: {detail_before}"
        );

        // 收紧根：以更窄的根重启工作台（新端口避免复绑等待），库与会话留在
        // 原沙箱，故重启后它们成为「越界历史项目」。
        core.kill().await.expect("kill workbench");
        let _ = core.wait().await;
        let scope = sb.path.join("scope");
        std::fs::create_dir_all(&scope).expect("mkdir scope");
        sb.webui_port = free_port();
        let scope_s = support::forward_slash(&scope);
        let _core = sb.spawn_core_extra(&[("SEBAS_WORKSPACE_ROOT", &scope_s)]);
        wait_reachable(&cli, &sb).await;

        // 1) 越界注册 400：界内已存在的 work 与「越界 + 不存在」的幽灵同文案。
        let (status, oob) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": support::forward_slash(&work_dir) }),
        )
        .await
        .expect("register out-of-scope existing");
        assert_eq!(status, 400, "out-of-scope register must 400: {oob}");
        let oob_msg = oob["error"].as_str().expect("error text").to_string();
        assert!(
            oob_msg.contains("路径超出允许范围"),
            "unexpected rejection text: {oob_msg}"
        );
        let ghost = sb.path.join("ghost-never-created");
        let (status, ghost_body) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": support::forward_slash(&ghost) }),
        )
        .await
        .expect("register out-of-scope nonexistent");
        assert_eq!(
            status, 400,
            "nonexistent out-of-scope must 400: {ghost_body}"
        );
        assert_eq!(
            ghost_body["error"], oob["error"],
            "越界 + 不存在必须同文案（范围先行于存在性）: {ghost_body} vs {oob}"
        );

        // 对照：界内注册照常成功——400 是执法，不是项目面坏了。
        let inside = scope.join("inside");
        std::fs::create_dir_all(&inside).expect("mkdir inside");
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": support::forward_slash(&inside) }),
        )
        .await
        .expect("register in-scope control");
        assert_eq!(status, 201, "in-scope register after tightening: {body}");
        let inside_id = body["id"].as_str().expect("control project id").to_string();

        // 2) 越界历史项目从列表隐藏；branch 探测按不可达。
        let projects = cli
            .get(format!("{}/api/projects", sb.webui_url()))
            .send()
            .await
            .expect("list projects")
            .json::<serde_json::Value>()
            .await
            .expect("projects json");
        let listed = projects.to_string();
        assert!(
            !listed.contains(&project_id),
            "越界历史项目必须从列表隐藏: {projects}"
        );
        assert!(
            listed.contains(&inside_id),
            "界内对照项目必须在列: {projects}"
        );
        let branch = cli
            .get(format!(
                "{}/api/projects/{project_id}/branch",
                sb.webui_url()
            ))
            .send()
            .await
            .expect("branch probe")
            .json::<serde_json::Value>()
            .await
            .expect("branch json");
        assert_eq!(
            branch["accessible"], false,
            "越界项目的 branch 探测必须按不可达: {branch}"
        );
        assert!(
            branch["branch"].is_null(),
            "越界项目不得泄漏分支名: {branch}"
        );

        // 3) 会话面：detail / message / switch 拒绝（同一文案），archive /
        //    close 放行（围栏不锁垃圾）。
        let out_of_scope = |what: &str, body: serde_json::Value| {
            assert!(
                body["error"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("项目目录超出允许范围"),
                "{what} must carry the typed rejection: {body}"
            );
        };
        let (status, body) =
            get_json_status(&cli, &format!("{}/api/sessions/{key_a}", sb.webui_url()))
                .await
                .expect("detail out-of-scope");
        assert_eq!(
            status, 400,
            "detail on out-of-scope session must 400: {body}"
        );
        out_of_scope("detail", body);
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key_a}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello" }),
        )
        .await
        .expect("message out-of-scope");
        assert_eq!(
            status, 400,
            "message on out-of-scope session must 400: {body}"
        );
        out_of_scope("message", body);
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key_a}/switch", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("switch out-of-scope");
        assert_eq!(
            status, 400,
            "switch on out-of-scope session must 400: {body}"
        );
        out_of_scope("switch", body);
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key_a}/archive", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("archive out-of-scope session");
        assert_eq!(status, 200, "archive must pass the fence: {body}");
        assert_eq!(body["status"], "archived", "{body}");
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key_b}/close", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("close out-of-scope session");
        assert_eq!(status, 200, "close must pass the fence: {body}");
        assert_eq!(body["status"], "closed", "{body}");

        // 4) 全程健康：执法没有伤到沙箱本身的可用面。
        let summary = cli
            .get(format!("{}/api/summary", sb.webui_url()))
            .send()
            .await
            .expect("summary")
            .json::<serde_json::Value>()
            .await
            .expect("summary json");
        assert_eq!(
            summary["reachability"]["ok"], true,
            "sandbox must stay healthy: {summary}"
        );
    }

    /// 单进程工作台的自有落点旅程（lean-workbench-phase1 D10 + testsuite-process-e2e
    /// 「沙箱全隔离」）：只钉正名 `SEBAS_HOME` / `HOME`，工作台免 `-c` 启动——
    /// config 缺省解析 `<SEBAS_HOME>/config.toml`（webui 端口来自该文件 = 配置已
    /// 加载）。跑一次完整旅程（注册项目 → ACP 桩回合 Done → 归档 →
    /// SIGTERM）后断言：
    /// 1. 三库与 archive.json 落在 home 内且域分离（settings/projects/usage_local）；
    /// 2. 无通道痕迹：`run/` 不存在、无 core.secret、无 services.json / nodes.json，
    ///    旧 `usage.db` 不被创建（D11：旧文件不读不写不建）；
    /// 3. fake 操作员主目录无痕（无 `.sebas/`），退休文件名不出现；
    /// 4. 正名钉法下启动日志无别名/退休变量告警（别名形态另行专测）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn sebas_home_journey_pins_every_file_location() {
        let sb = Sandbox::new("testsuite_e2e", "home");
        let cli = http_client();
        // 1) config 缺省解析：workbench 不带 `-c` / `--host` / `--port`。
        let mut core = sb.spawn_core_default_config();
        wait_reachable(&cli, &sb).await;

        // 2) 完整旅程：项目注册（projects.db）+ 会话回合（假 agent）+ 归档。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "hello", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("session key").to_string();
        let detail = state_dir_wait_done(&cli, &sb, &key).await;
        assert_eq!(detail["status_slug"], "done", "turn must complete");
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/archive", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("archive session");
        assert_eq!(status, 200, "archive: {body}");

        // 3) SIGTERM：优雅退出，进程结束、端口释放。
        #[cfg(unix)]
        {
            let pid = core.id().expect("workbench pid");
            let status = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status()
                .expect("spawn kill(1)");
            assert!(status.success(), "kill -TERM {pid} failed");
        }
        #[cfg(not(unix))]
        core.kill().await.expect("kill workbench");
        let _ = core.wait().await;

        // 4) 落点：三库 + archive 都在 home 根，域分离。
        let settings_db = sb.path.join("settings.db");
        let projects_db = sb.path.join("projects.db");
        let usage_local_db = sb.path.join("usage_local.db");
        let archive_json = sb.path.join("archive.json");
        for (path, what) in [
            (&settings_db, "settings.db"),
            (&projects_db, "projects.db"),
            (&usage_local_db, "usage_local.db"),
            (&archive_json, "archive.json"),
        ] {
            assert!(path.exists(), "{what} must derive into the sebas home");
        }
        assert_eq!(
            state_dir_table_count(&settings_db, &["providers", "model_aliases", "settings"]),
            3,
            "settings.db carries exactly the bounded configuration tables"
        );
        assert_eq!(
            state_dir_table_count(&settings_db, &["projects", "session_map"]),
            0,
            "settings.db must not carry any user-data tables"
        );
        assert_eq!(
            state_dir_table_count(&projects_db, &["projects", "session_map"]),
            2,
            "projects.db carries exactly the growing user-data tables"
        );
        assert_eq!(
            state_dir_table_count(&projects_db, &["providers", "model_aliases", "settings"]),
            0,
            "projects.db must not carry any configuration tables"
        );
        {
            let conn = rusqlite::Connection::open_with_flags(
                &projects_db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            let n: i64 = conn
                .query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))
                .unwrap();
            assert!(n >= 1, "project row must live in projects.db");
        }

        // 5) 无通道痕迹（spec 场景「沙箱内无通道痕迹」）+ 旧文件不建。
        assert!(
            !sb.path.join("run").exists(),
            "single-process workbench must create no run/ socket dir"
        );
        for retired in ["core.secret", "services.json", "nodes.json", "usage.db"] {
            assert!(
                !sb.path.join(retired).exists(),
                "phase-two file {retired} must never be created by the single-process workbench"
            );
        }
        // auth.db 只在 `[service.webui] auth = "rbac"` 时由 webui crate 建；本用例
        // 不配 auth，因此它仍不得出现。
        assert!(
            !sb.path.join("auth.db").exists(),
            "auth.db must not be created while no auth mode is configured"
        );

        // 6) 机械断言：状态不逃出钉住的 home。
        let files = state_dir_walk(&sb.path);
        assert!(
            files.iter().all(|f| !f.starts_with(".sebas/")),
            "no state may escape into a home-relative .sebas: {files:?}"
        );
        assert!(
            files
                .iter()
                .all(|f| !f.ends_with("/sebas.db") && f != "sebas.db"),
            "the retired single-DB file name must never appear: {files:?}"
        );
        assert!(
            files
                .iter()
                .all(|f| !f.ends_with("/projects.json") && f != "projects.json"),
            "the retired project-registry file must never be created: {files:?}"
        );

        // 7) 启动日志安静面：正名钉法下不得出现别名/退休变量告警。
        let core_log_text = std::fs::read_to_string(&sb.core_log).unwrap_or_default();
        assert!(
            !core_log_text.contains("SEBAS_STATE_DIR"),
            "canonical pin must not emit alias or retired-var warnings: {}",
            sb.core_log.display()
        );
    }

    /// cli-service「the legacy alias still works but warns」（unify-sebas-home
    /// 5.3）的进程级固化：**只钉旧名 `SEBAS_STATE_DIR`**（兼容别名）跑冒烟旅程
    /// ——解析与正名逐落点等价（冒烟全绿 = 行为等价的证据），启动日志点名
    /// `SEBAS_HOME` 为正名，且没有冲突告警（正名缺席 ≠ 冲突态）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn legacy_alias_state_dir_still_works_and_warns() {
        let mut sb = Sandbox::new("testsuite_e2e", "alias");
        sb.pin_home_via_legacy_alias();
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 冒烟：项目注册 + ACP 桩一回合 Done——别名下的解析与正名完全
        // 等价（路径解析共用同一映射表，SEBAS_STATE_DIR 只是 home 的别名来源）。
        let project_id = scene_project_id(&cli, &sb).await;
        let (s, resp) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "hello", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(s, 201, "create session under the legacy alias: {resp}");
        let key = resp["key"].as_str().expect("session key").to_string();
        let detail = state_dir_wait_done(&cli, &sb, &key).await;
        assert_eq!(detail["status_slug"], "done", "turn must complete");

        // 落点等价的实物证据：两库照常落在别名目录（= 沙箱目录）。
        assert!(
            sb.path.join("settings.db").exists(),
            "settings.db must resolve from the alias dir exactly as from SEBAS_HOME"
        );
        assert!(
            sb.path.join("projects.db").exists(),
            "projects.db must resolve from the alias dir exactly as from SEBAS_HOME"
        );

        // 启动 warn：core 的启动日志点名正名 SEBAS_HOME（run.rs 的别名检出）。
        let hint = sb.path.clone();
        let log = sb.core_log.clone();
        wait_for(
            "core logs the legacy-alias warning naming SEBAS_HOME",
            Duration::from_secs(10),
            &hint,
            move || {
                let log = log.clone();
                Box::pin(async move {
                    let text = std::fs::read_to_string(&log).ok()?;
                    (text.contains("SEBAS_STATE_DIR")
                        && text.contains("SEBAS_HOME")
                        && text.contains("旧名"))
                    .then_some(())
                })
            },
        )
        .await;
        // 且只是别名提示，不是冲突告警（正名缺席）。
        let core_log_text = std::fs::read_to_string(&sb.core_log).unwrap_or_default();
        assert!(
            !core_log_text.contains("同时设置"),
            "alias-only posture must not emit the both-set conflict warning"
        );
    }

    /// cli-service「the retired database variable has no effect」（任务 6.1 的
    /// 进程级固化）：导出 `SEBAS_STATE_DB` 启动 core——分层库照常从状态目录
    /// 解析并创建、退休路径从不被创建、启动日志对残留值给出点名提示。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn retired_state_db_var_is_warned_and_ignored() {
        let sb = Sandbox::new("testsuite_e2e", "retired-var");
        let retired_path = sb.path.join("sebas.db");
        let retired = retired_path.to_string_lossy().into_owned();
        let cli = http_client();
        let _core = sb.spawn_core_extra(&[("SEBAS_STATE_DB", &retired)]);
        wait_reachable(&cli, &sb).await;

        // 退休变量被点名提示（run.rs 的启动 warn）。
        let hint = sb.path.clone();
        let log = sb.core_log.clone();
        wait_for(
            "core logs the retired-variable warning",
            Duration::from_secs(10),
            &hint,
            move || {
                let log = log.clone();
                Box::pin(async move {
                    let text = std::fs::read_to_string(&log).ok()?;
                    (text.contains("SEBAS_STATE_DB") && text.contains("退休")).then_some(())
                })
            },
        )
        .await;

        // 退休路径从不被创建；分层库照常解析。
        assert!(
            !retired_path.exists(),
            "the retired variable's path must never be created: {}",
            retired_path.display()
        );
        assert!(
            sb.path.join("settings.db").exists(),
            "settings.db resolves from the state dir"
        );
        assert!(
            sb.path.join("projects.db").exists(),
            "projects.db resolves from the state dir"
        );
    }

    /// state-store「Environment override relocates the database」的进程级：
    /// `SEBAS_PROJECTS_DB` 只搬走 projects.db——项目注册的真实写入落在覆盖
    /// 路径上，派生路径不再建库，settings.db 与其余落点照常在状态目录内。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn projects_db_override_relocates_only_that_database() {
        let sb = Sandbox::new("testsuite_e2e", "projects-override");
        let elsewhere = sb.path.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("mkdir elsewhere");
        let override_path = elsewhere.join("proj.db");
        let override_str = override_path.to_string_lossy().into_owned();

        let cli = http_client();
        let mut core = sb.spawn_core_extra(&[("SEBAS_PROJECTS_DB", &override_str)]);
        wait_reachable(&cli, &sb).await;

        // 项目注册：经 core 通道写 projects 域——写的就是覆盖路径上的库。
        let project_id = scene_project_id(&cli, &sb).await;
        assert!(!project_id.is_empty(), "project registered");

        #[cfg(unix)]
        {
            let pid = core.id().expect("core pid");
            let status = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status()
                .expect("spawn kill(1)");
            assert!(status.success(), "kill -TERM {pid} failed");
        }
        #[cfg(not(unix))]
        core.kill().await.expect("kill core");
        let _ = core.wait().await;

        // 覆盖路径收到真实的库（projects 表里是刚注册的行）。
        assert!(
            override_path.exists(),
            "the override path owns the projects db"
        );
        {
            let conn = rusqlite::Connection::open_with_flags(
                &override_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            let n: i64 = conn
                .query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))
                .unwrap();
            assert!(n >= 1, "registered project must land in the relocated db");
        }
        // 派生路径不再建库；settings.db 照常在状态目录内。
        assert!(
            !sb.path.join("projects.db").exists(),
            "the derived projects.db must not be created when overridden"
        );
        assert!(
            sb.path.join("settings.db").exists(),
            "settings.db stays in the state dir"
        );
    }
}

mod streaming_and_transcript {
    use super::*;

    /// workbench-live-conversation-flow 2.1/7.1：回合内容实时流式的进程级
    /// 旅程——订阅 `/ws` 后提交一条消息，`turn.append` 帧（合并窗批帧，条目
    /// position 单调）必须在回合结束前/后到达，且内容覆盖操作员 prompt 与
    /// agent 回复。快照重取收敛由组件测试覆盖，这里只钉传输契约。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn turn_appends_stream_over_ws() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message;

        let sb = Sandbox::new("testsuite_e2e", "turn-append-ws");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 创建参数：首回合收敛后（ACP 桩默认回 `echo:<session_id>`）再订阅。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "stream me", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();

        // 先订阅（快照帧先行），再提交第二条消息——帧在提交之后到达证明是
        // 推送而非轮询假象。
        let ws_url = sb.webui_url().replace("http://", "ws://") + "/ws";
        let (mut ws, _resp) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .expect("ws connect");
        // 排干订阅快照帧。
        let _ = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;

        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "second turn please" }),
        )
        .await
        .expect("send message");
        assert_eq!(status, 200, "send: {body}");

        // 收 8 秒帧：必须出现 turn.append，且条目含 prompt 与 agent 内容。
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        let mut prompt_seen = false;
        let mut agent_seen = false;
        while tokio::time::Instant::now() < deadline {
            let frame = match tokio::time::timeout(Duration::from_secs(2), ws.next()).await {
                Ok(Some(Ok(Message::Text(text)))) => text,
                Ok(Some(Ok(_))) => continue,
                Ok(Some(Err(e))) => panic!("ws read failed: {e}"),
                Ok(None) => panic!("ws closed early"),
                Err(_) => break, // 2s 无帧：回合内容已全部到齐（或超时判负）
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&frame) else {
                continue;
            };
            if v["method"] != "turn.append" {
                continue;
            }
            let entries = v["params"]["entries"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for e in &entries {
                let kind = e["kind"].as_str().unwrap_or("");
                let content = e["content"].as_str().unwrap_or("");
                if kind == "prompt" && content.contains("second turn please") {
                    prompt_seen = true;
                }
                if kind == "content"
                    && !content.is_empty()
                    && e["position"].as_u64().unwrap_or(0) > 1
                {
                    agent_seen = true;
                }
            }
            if prompt_seen && agent_seen {
                break;
            }
        }
        assert!(prompt_seen, "prompt entry must stream over ws");
        assert!(agent_seen, "agent content must stream over ws");
        let _ = ws.close(None).await;
    }

    /// fix-pending-queue-liveness 1.1/4.1：停滞看门狗自愈。
    ///
    /// ACP 桩的 `stall` 场景：首帧内容让卡片 FSM 进 WORKING（回合确实在
    /// 跑），随后子进程**活着但对 ACP 完全沉默**（liveness 探测照常应答——驱动
    /// 的 hang 升级链因此不触发）。这是「队列前进 100% 依赖终态事件」的结构性
    /// 缺陷的进程级复现：忙中提交入队后，旧引擎永不 drain。
    ///
    /// 修复后：`[dispatch] turn_stall_timeout = 2` 的看门狗在阈值后强制收尾
    /// 停滞回合（SEED/WORKING → DONE）、drain 队头，队列自愈前进；core.log 留
    /// 有点名会话与释放条目数的 warn（TurnStalled 通知事实，前端据此弹分级
    /// 通知——呈现链路由 webui api/ws 单测钉住）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn stalled_turn_force_settles_and_the_queue_self_heals() {
        let sb = Sandbox::new("testsuite_e2e", "turn-stall");
        sb.set_turn_stall_timeout(2);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 创建会话（"stall" → 一帧内容后子进程沉默）→ 等首帧内容上屏。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "stall", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let hint = sb.path.clone();
        wait_for(
            "first turn content to stream",
            Duration::from_secs(40),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let streamed = v["entries"].as_array().is_some_and(|b| !b.is_empty());
                        streamed.then_some(v)
                    })
                }
            },
        )
        .await;

        // 忙中提交 → 入队；且引擎事实 turn_engaged=true 随 payload 下发
        // （提交控件的排队/停止形态数据源）。
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "queued while stalled" }),
        )
        .await
        .expect("submit while stalled");
        assert_eq!(status, 200, "busy-time submission must be accepted: {resp}");
        let mid: serde_json::Value = cli
            .get(&detail_url)
            .send()
            .await
            .expect("detail mid-stall")
            .json()
            .await
            .expect("detail json");
        assert_eq!(
            mid["turn_engaged"], true,
            "a stalled-but-engaged turn must report turn_engaged: {mid}"
        );
        assert_eq!(
            mid["pending"].as_array().map(|p| p.len()),
            Some(1),
            "the submission rides in pending behind the stalled turn: {mid}"
        );

        // 看门狗收尾 + 队列自愈：queued 提交开轮（prompt 进 transcript、
        // pending 清空），transcript 就地点名收尾原因。
        wait_for(
            "watchdog to settle the stalled turn and start the queued one",
            Duration::from_secs(45),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let drained = v["pending"].as_array().map(|p| p.is_empty()) == Some(true);
                        let queued_started = v["entries"].as_array().is_some_and(|entries| {
                            entries.iter().any(|e| {
                                e["kind"].as_str() == Some("prompt")
                                    && e["content"].as_str() == Some("queued while stalled")
                            })
                        });
                        let explained = v["entries"].as_array().is_some_and(|entries| {
                            entries.iter().any(|e| {
                                e["element_type"].as_str() == Some("error")
                                    && e["content"]
                                        .as_str()
                                        .is_some_and(|c| c.contains("回合停滞被强制收尾"))
                            })
                        });
                        (drained && queued_started && explained).then_some(v)
                    })
                }
            },
        )
        .await;

        // 通知事实可达：core.log 的 warn 点名会话与释放条目数（TurnStalled
        // 事件的发射点）。
        wait_for(
            "core.log to carry the stall warning",
            Duration::from_secs(10),
            &hint,
            {
                let log = sb.core_log.clone();
                move || {
                    let log = log.clone();
                    Box::pin(async move {
                        let text = std::fs::read_to_string(&log).ok()?;
                        text.contains("turn stalled").then_some(())
                    })
                }
            },
        )
        .await;
    }

    /// fix-pending-queue-liveness 1.1（泊车豁免半边）：泊在权限请求上的回合
    /// **不计时**——超过 `turn_stall_timeout` 后看门狗不得收尾，排队提交保持
    /// 入栈（等的是操作者的批复，不是引擎的假设）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn parked_permission_does_not_trip_the_stall_guard() {
        let sb = Sandbox::new("testsuite_e2e", "turn-stall-parked");
        sb.set_turn_stall_timeout(2);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // "perm" → Bash 工具调用被 PreToolUse 审批泊住（等 hook 决定）。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "perm", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let hint = sb.path.clone();

        // 忙中提交（泊车中 turn 在飞）→ 入队。
        wait_for(
            "permission prompt to park the turn (tool entry visible)",
            Duration::from_secs(40),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let tool_seen = v["entries"].as_array().is_some_and(|entries| {
                            entries
                                .iter()
                                .any(|e| e["element_type"].as_str() == Some("tool"))
                        });
                        tool_seen.then_some(v)
                    })
                }
            },
        )
        .await;
        let (status, resp) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "queued behind the permission" }),
        )
        .await
        .expect("submit while parked");
        assert_eq!(
            status, 200,
            "parked-time submission must be accepted: {resp}"
        );

        // 静置越过阈值（2s ×3 + 扫描间隔余量）：看门狗不得收尾。
        tokio::time::sleep(Duration::from_secs(9)).await;
        let after: serde_json::Value = cli
            .get(&detail_url)
            .send()
            .await
            .expect("detail after the window")
            .json()
            .await
            .expect("detail json");
        assert_eq!(
            after["pending"].as_array().map(|p| p.len()),
            Some(1),
            "the guard must not fire while a permission is parked: {after}"
        );
        assert!(
            !after["status_slug"].as_str().is_some_and(|s| s == "done"),
            "the parked turn must stay in flight: {after}"
        );
        let log = std::fs::read_to_string(&sb.core_log).unwrap_or_default();
        assert!(
            !log.contains("turn stalled"),
            "no stall warning may be logged for a parked session"
        );
    }

    /// 单审批回合的 HTTP 驱动（lean-workbench-phase1 5.2：原
    /// `*_over_core_channel` 旅程改走 webui 审批面）：等首个泊车审批 →
    /// `POST /api/permissions/{rid}/answer` → 等回合静定，返回会话 detail。
    async fn drive_single_perm_turn(
        cli: &reqwest::Client,
        sb: &Sandbox,
        key: &str,
        decision: &str,
    ) -> serde_json::Value {
        let approvals_url = format!("{}/api/sessions/{key}/approvals", sb.webui_url());
        let notice = wait_for(
            "parked permission approval",
            Duration::from_secs(40),
            &sb.path,
            {
                let cli = cli.clone();
                let url = approvals_url.clone();
                move || {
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
                        v["approvals"].as_array()?.iter().find_map(|a| {
                            a["request_id"]
                                .as_str()
                                .filter(|r| !r.is_empty())
                                .map(|_| a.clone())
                        })
                    })
                }
            },
        )
        .await;
        let request_id = notice["request_id"]
            .as_str()
            .expect("request_id")
            .to_string();
        let (status, body) = post_json(
            cli,
            &format!("{}/api/permissions/{request_id}/answer", sb.webui_url()),
            serde_json::json!({ "decision": { "decision": decision } }),
        )
        .await
        .unwrap_or_else(|e| panic!("answer parked approval {request_id}: {e}"));
        assert_eq!(status, 200, "answer {request_id} must be delivered: {body}");
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(cli, sb, &detail_url).await;
        let (_status, detail) = get_json_status(cli, &detail_url)
            .await
            .expect("session detail");
        detail
    }

    /// allow_once：只放行本次，回合完成且 transcript 记录执行痕迹。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn permission_loop_allow_once() {
        let sb = Sandbox::new("testsuite_e2e", "perm-loop-allow");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "perm", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();

        let detail = drive_single_perm_turn(&cli, &sb, &key, "allow_once").await;
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("done"),
            "the allowed turn must settle Done: {detail}"
        );
        let entries = detail["entries"].as_array().cloned().unwrap_or_default();
        assert!(
            entries.iter().any(|e| e["content"]
                .as_str()
                .is_some_and(|c| c.contains("perm done"))),
            "allow_once must record the executed tool result: {entries:?}"
        );
    }

    /// deny：回合完成且 transcript 记录拒绝语义——fail-closed 的应答半边。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn permission_loop_deny() {
        let sb = Sandbox::new("testsuite_e2e", "perm-loop-deny");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "perm", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();

        let detail = drive_single_perm_turn(&cli, &sb, &key, "deny").await;
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("done"),
            "a denied turn must still settle Done: {detail}"
        );
        let entries = detail["entries"].as_array().cloned().unwrap_or_default();
        assert!(
            entries.iter().any(|e| e["content"]
                .as_str()
                .is_some_and(|c| c.contains("denied by fake"))),
            "deny must record the fail-closed tool result: {entries:?}"
        );
    }

    /// allow_session（own-sebas-agent 5.2 改指内核）：放行本次 + **会话内精确
    /// 签名**吸收——同回合里同签名的第二次工具调用不再泊车（内核不切 auto
    /// 模式，模式仍是 ask）。剧本一场两调用：恰好一次泊车、一次
    /// `🛡 bash policy: allowed_session`、两条 `✓ bash` 执行结果，回合完成且
    /// 审批读模型为空。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn permission_loop_allow_session_absorbs_the_signature() {
        let scenario = serde_json::json!([
            { "kind": "tool_use", "tool": "bash", "input": { "command": "mkdir -p .sebas-probe" } },
            { "kind": "tool_use", "tool": "bash", "input": { "command": "mkdir -p .sebas-probe" } },
            { "kind": "text", "text": "loop done" }
        ]);
        let (sb, _fake, _core) =
            spawn_sebas_fake_provider_stack("perm-loop-session", Some(("perm.json", scenario)))
                .await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let key = sebas_create_session(&cli, &sb, &project_id, "run the tool twice", None).await;
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 第一次破坏面调用泊车：经 webui 审批面答 allow_session。
        let approvals_url = format!("{}/api/sessions/{key}/approvals", sb.webui_url());
        let notice = wait_for(
            "parked kernel permission approval",
            Duration::from_secs(40),
            &sb.path,
            {
                let cli = cli.clone();
                let url = approvals_url.clone();
                move || {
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
                        v["approvals"].as_array()?.first().cloned()
                    })
                }
            },
        )
        .await;
        let request_id = notice["request_id"]
            .as_str()
            .expect("request_id")
            .to_string();
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/permissions/{request_id}/answer", sb.webui_url()),
            serde_json::json!({ "decision": { "decision": "allow_session" } }),
        )
        .await
        .expect("answer parked approval");
        assert_eq!(status, 200, "answer must be delivered: {body}");

        // 同一回合继续：第二次同签名调用被会话 allowlist 吸收，回合完成。
        let trace = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        let joined = trace.joined();
        assert!(
            joined.contains("loop done"),
            "the turn must close on the scripted text: {joined}"
        );

        let entries = fetch_session_entries(&cli, &detail_url)
            .await
            .expect("session entries");
        let transcript: String = entries.iter().map(|(_, c)| c.as_str()).collect();
        assert_eq!(
            transcript
                .matches("🛡 **bash** policy: allowed_session")
                .count(),
            1,
            "exactly one signature absorption is recorded: {transcript}"
        );
        assert_eq!(
            transcript.matches("✓ **bash**").count(),
            2,
            "both calls (the answered one and the absorbed one) must execute: {transcript}"
        );

        // 审批读模型清空；内核的 allow_session 不切模式（仍是 ask）。
        let approvals: serde_json::Value = cli
            .get(&approvals_url)
            .send()
            .await
            .expect("approvals after the turn")
            .json()
            .await
            .expect("approvals json");
        assert_eq!(
            approvals["approvals"].as_array().map(|a| a.len()),
            Some(0),
            "allow_session must leave no parked approval: {approvals}"
        );
        let (_st, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("session detail");
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("done"),
            "the turn must settle done: {detail}"
        );
        assert_eq!(
            detail["desired_mode"].as_str(),
            Some("ask"),
            "allow_session absorbs the signature; it does not switch the mode: {detail}"
        );
    }

    /// fix-webui-streaming-liveness 6.1：claude 会话流式 e2e（回合进行中分多次帧
    /// 到达，非一次整块）。ACP 桩 "drip" 场景按 `--delta-gap-ms` 间隔发 3 个
    /// partial-stream 文本块——每个都落在独立的 core-channel 合并窗（250ms）里，
    /// webui WS 因此收到**多帧**；首帧到达时刻的 HTTP 快照证明内容在回合内可见
    /// （状态仍 working），最终 transcript 与帧序列对账一致且**逐字各一次**——
    /// partial 流 + 完整帧不产生重复（driver 1.3 的进程级证据）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn claude_turn_streams_multiple_frames_to_the_webui() {
        let sb = Sandbox::new("testsuite_e2e", "claude-drip");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 先连 WS，再建会话：订阅先于一切落账，首帧起不漏。webui 启动会与
        // core 的 socket bind 竞速——首个流式订阅尝试可能失败、经 1s 退避后才
        // 连上；`session.resync` 随每次订阅快照到达，等到它（或短超时内没等到
        // = 订阅已在前置检查期间上线，不会再来）再创建会话。
        let mut ws: WsStream = ws_connect(&sb.webui_url()).await;
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let ev = next_ws_frame(&mut ws).await;
                if ev["method"] == "session.resync" {
                    break;
                }
            }
        })
        .await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "drip", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 回合收尾由 HTTP 轮询判定（claude kind 收尾无 transcript 标记帧）。
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<serde_json::Value>();
        let poll_cli = cli.clone();
        let poll_url = detail_url.clone();
        tokio::spawn(async move {
            loop {
                if let Ok(v) = poll_cli.get(&poll_url).send().await
                    && let Ok(j) = v.json::<serde_json::Value>().await
                    && j["status_slug"].as_str() == Some("done")
                {
                    let _ = done_tx.send(j);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });

        // 读帧：记录每个 turn.append 的 content 帧内容；首帧到达即抓一份 HTTP
        // 快照（回合必须仍在飞、transcript 已有首块）。
        let mut frames: Vec<Vec<String>> = Vec::new();
        let mut mid_turn: Option<serde_json::Value> = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    panic!("timed out waiting for the drip turn; frames so far: {frames:?}")
                }
                done = &mut done_rx => {
                    let done = done.expect("done watcher alive");
                    assert_eq!(
                        done["status_slug"].as_str(),
                        Some("done"),
                        "turn must end Done: {done}"
                    );
                    break;
                }
                ev = next_ws_frame(&mut ws) => {
                    let ev = ev;
                    if ev["method"] == "turn.append"
                        && ev["params"]["session_id"] == key.as_str()
                    {
                        let texts = append_frame_texts(&ev);
                        if !texts.is_empty() {
                            if mid_turn.is_none() {
                                let snap: serde_json::Value = cli
                                    .get(&detail_url)
                                    .send()
                                    .await
                                    .expect("mid-turn detail")
                                    .json()
                                    .await
                                    .expect("mid-turn json");
                                assert_eq!(
                                    snap["status_slug"].as_str(), Some("working"),
                                    "the first streamed frame must arrive while the turn is in flight: {snap}"
                                );
                                let streamed: String = snap["entries"]
                                    .as_array()
                                    .map(|b| {
                                        b.iter()
                                            .filter(|e| e["kind"].as_str() == Some("content"))
                                            .filter_map(|e| e["content"].as_str())
                                            .collect::<Vec<_>>()
                                            .join("")
                                    })
                                    .unwrap_or_default();
                                assert!(
                                    streamed.contains("drip0"),
                                    "the first chunk must already be visible mid-turn: {streamed:?}"
                                );
                                mid_turn = Some(snap);
                            }
                            frames.push(texts);
                        }
                    }
                }
            }
        }

        // 收尾竞速窗口：最后一个 content 帧可能与 done 信号同时就绪（250ms 合
        // 并窗的冲刷略迟于状态翻转），短暂排水补齐「逐字各一次」的对账——多帧
        // 断言只用 done 之前到达的帧，不受此处影响。
        let drain_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while let Ok(ev) = tokio::time::timeout_at(drain_deadline, next_ws_frame(&mut ws)).await {
            if ev["method"] == "turn.append" && ev["params"]["session_id"] == key.as_str() {
                let texts = append_frame_texts(&ev);
                if !texts.is_empty() {
                    frames.push(texts);
                }
            }
        }

        // 核心断言：**多帧**、且每帧只是回合的一部分——不是一次整块。
        assert!(
            frames.len() >= 2,
            "the turn must stream as multiple turn.append frames, got {frames:?}"
        );
        let all: String = frames.concat().concat();
        assert_eq!(
            all, "drip0 drip1 drip2 ",
            "frames must carry the partial-stream chunks in order, each exactly once: {frames:?}"
        );

        // 快照面对账：transcript = prompt + 3 个内容条目（不多不少——完整
        // assistant 帧的文本块被 driver 跳过，无重复）。
        let detail: serde_json::Value = cli
            .get(&detail_url)
            .send()
            .await
            .expect("final detail")
            .json()
            .await
            .expect("final json");
        let entries = detail["entries"].as_array().expect("entries");
        let contents: Vec<&str> = entries
            .iter()
            .filter_map(|e| e["content"].as_str())
            .collect();
        assert_eq!(
            contents,
            vec!["drip", "drip0 ", "drip1 ", "drip2 "],
            "transcript must reconcile with the streamed frames, no duplication: {contents:?}"
        );
    }

    /// add-conversation-streaming-journey（进程级补测，后端侧活性）：`--delta-gap-ms`
    /// 让桩的文本 delta **按墙钟时间散开**发出，driver → core channel → webui 逐帧
    /// 转推，因此 webui `/ws` 上 `turn.append` 的**到达时刻**随时间散开，而非收尾
    /// 一次性整块。这是浏览器 DOM 用例（`conversation-streaming.spec.ts`）的后端侧
    /// 互补：浏览器侧证「增量正文在回合中已上屏」，此处证「帧本身就是随时间到的」，
    /// 与前端渲染管线无关。
    ///
    /// 判别力/余量：`drip` 触发词的缺省段间静默是 400ms；本用例把 `--delta-gap-ms`
    /// 调到 700ms，断言首/末增量帧的到达差 ≥ 0.5s——背靠背会塌进同一 250ms 合并窗
    /// （到达差 ≈0），故该阈值足以区分「随时间散开」与「一次整块」。阈值不追硬边界：
    /// 700ms 间隔正常给出 ~1.4s，即便合并窗被负载拖到吃掉一整个 gap 仍有 ~0.7s；
    /// 「flag 生效 vs 缺省 400ms」的更锐判别由姊妹用例
    /// `claude_delta_gap_spaces_the_default_scenario_deltas` 的整帧计数承担
    /// （默认场景 N=0 时两段必然并成一帧）。帧间静默 700ms 仍小于 driver 控制探针
    /// 的 1.5s 应答预算（`sebas-acp/src/claude/driver.rs` 的 `timeout(1500ms, probe)`），
    /// 回合须照常收敛 Done——这也是增量 spec「间隔落在挂起探测预算内」的进程级证据。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn claude_delta_gap_spreads_ws_frame_arrivals_over_time() {
        let sb = Sandbox::new("testsuite_e2e", "delta-gap-spread");
        // 桩的段间静默 700ms（缺省 0 = 背靠背；drip 触发词缺省 400ms）。
        sb.append_acp_args(&["--delta-gap-ms", "700"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 同既有 drip 用例：先订阅、等 `session.resync`（订阅上线的信号）再建会话。
        let mut ws: WsStream = ws_connect(&sb.webui_url()).await;
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let ev = next_ws_frame(&mut ws).await;
                if ev["method"] == "session.resync" {
                    break;
                }
            }
        })
        .await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "drip", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 状态收敛由 HTTP 轮询判定（与既有 drip 用例同款：claude kind 收尾无
        // transcript 标记帧）。
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<serde_json::Value>();
        let poll_cli = cli.clone();
        let poll_url = detail_url.clone();
        tokio::spawn(async move {
            loop {
                if let Ok(v) = poll_cli.get(&poll_url).send().await
                    && let Ok(j) = v.json::<serde_json::Value>().await
                    && j["status_slug"].as_str() == Some("done")
                {
                    let _ = done_tx.send(j);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });

        // 记录每个 content `turn.append` 帧的**到达时刻**与文本。
        let mut arrivals: Vec<(tokio::time::Instant, Vec<String>)> = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    panic!("timed out waiting for the delta-gap turn; arrivals so far: {arrivals:?}")
                }
                done = &mut done_rx => {
                    let done = done.expect("done watcher alive");
                    assert_eq!(
                        done["status_slug"].as_str(),
                        Some("done"),
                        "turn must end Done even with 700ms frame silence: {done}"
                    );
                    break;
                }
                ev = next_ws_frame(&mut ws) => {
                    if ev["method"] == "turn.append" && ev["params"]["session_id"] == key.as_str() {
                        let texts = append_frame_texts(&ev);
                        if !texts.is_empty() {
                            arrivals.push((tokio::time::Instant::now(), texts));
                        }
                    }
                }
            }
        }

        // 收尾竞速窗口：最后一个 content 帧可能与 done 同时就绪（250ms 合并窗的
        // 冲刷略迟于状态翻转），短暂排水补齐内容对账。
        let drain_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while let Ok(ev) = tokio::time::timeout_at(drain_deadline, next_ws_frame(&mut ws)).await {
            if ev["method"] == "turn.append" && ev["params"]["session_id"] == key.as_str() {
                let texts = append_frame_texts(&ev);
                if !texts.is_empty() {
                    arrivals.push((tokio::time::Instant::now(), texts));
                }
            }
        }

        // 内容对账：3 段正文、按序、逐字各一次（与既有 drip 用例同款）。
        let all: String = arrivals
            .iter()
            .flat_map(|(_, texts)| texts.iter().cloned())
            .collect();
        assert_eq!(
            all, "drip0 drip1 drip2 ",
            "chunks must arrive in order, each exactly once: {arrivals:?}"
        );
        assert!(
            arrivals.len() >= 2,
            "the turn must arrive as multiple frames: {arrivals:?}"
        );

        // 时间散开（本用例的核心断言）：首末 content 帧的**到达差** ≥ 500ms——帧是
        // 随时间到的，不是收尾一次整块（背靠背会塌进同一 250ms 合并窗，到差≈0）。
        // 阈值刻意留足余量：700ms 间隔下正常 ~1.4s；即便合并窗被负载拖到吃掉一整
        // 个 gap（首两段并成一帧），仍有 ~0.7s。**不追硬边界**——「flag 生效 vs
        // 缺省 400ms」的判别由下面默认场景用例的整帧计数承担（N=0 必然并成一帧）。
        let first = arrivals.first().expect("at least one arrival").0;
        let last = arrivals.last().expect("at least one arrival").0;
        let spread = last.duration_since(first);
        assert!(
            spread >= Duration::from_millis(500),
            "chunk arrivals must spread over time with --delta-gap-ms 700 (>=0.5s first->last), got {spread:?}: {arrivals:?}"
        );
        let _ = ws.close(None).await;
    }

    /// add-conversation-streaming-journey（进程级补测，own-sebas-agent 5.2 改指
    /// 通用 ACP 方言）：`--delta-gap-ms` 的作用面是 stub 的滴流剧本（`drip`
    /// 触发词：`drip0 `、`drip1 `、`drip2 ` 三段，段间取 flag）。本用例置
    /// 900ms，断言三段正文以**三个分开的帧**、相隔 ≥ 700ms 到达——这是 argv
    /// 到桩、再经整条后端链路可见的进程级时序证据（桩单测只覆盖 stdout 帧序）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn claude_delta_gap_spaces_the_drip_scenario_deltas() {
        let sb = Sandbox::new("testsuite_e2e", "delta-gap-drip");
        sb.append_acp_args(&["--delta-gap-ms", "900"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let mut ws: WsStream = ws_connect(&sb.webui_url()).await;
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let ev = next_ws_frame(&mut ws).await;
                if ev["method"] == "session.resync" {
                    break;
                }
            }
        })
        .await;

        // "drip" 是滴流触发词 → 三段正文按 --delta-gap-ms 分帧发出。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "drip", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<serde_json::Value>();
        let poll_cli = cli.clone();
        let poll_url = detail_url.clone();
        tokio::spawn(async move {
            loop {
                if let Ok(v) = poll_cli.get(&poll_url).send().await
                    && let Ok(j) = v.json::<serde_json::Value>().await
                    && j["status_slug"].as_str() == Some("done")
                {
                    let _ = done_tx.send(j);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });

        let mut arrivals: Vec<(tokio::time::Instant, Vec<String>)> = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    panic!("timed out waiting for the drip turn; arrivals so far: {arrivals:?}")
                }
                done = &mut done_rx => {
                    let done = done.expect("done watcher alive");
                    assert_eq!(done["status_slug"].as_str(), Some("done"), "turn must end Done: {done}");
                    break;
                }
                ev = next_ws_frame(&mut ws) => {
                    if ev["method"] == "turn.append" && ev["params"]["session_id"] == key.as_str() {
                        let texts = append_frame_texts(&ev);
                        if !texts.is_empty() {
                            arrivals.push((tokio::time::Instant::now(), texts));
                        }
                    }
                }
            }
        }

        let drain_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while let Ok(ev) = tokio::time::timeout_at(drain_deadline, next_ws_frame(&mut ws)).await {
            if ev["method"] == "turn.append" && ev["params"]["session_id"] == key.as_str() {
                let texts = append_frame_texts(&ev);
                if !texts.is_empty() {
                    arrivals.push((tokio::time::Instant::now(), texts));
                }
            }
        }

        let all: String = arrivals
            .iter()
            .flat_map(|(_, texts)| texts.iter().cloned())
            .collect();
        assert_eq!(
            all, "drip0 drip1 drip2 ",
            "drip chunks must be intact, in order, each once: {arrivals:?}"
        );
        assert!(
            arrivals.len() >= 3,
            "with --delta-gap-ms 900 the three drip chunks must land in separate frames (0 = back-to-back coalesced): {arrivals:?}"
        );
        let spread = arrivals
            .last()
            .expect("arrivals")
            .0
            .duration_since(arrivals.first().expect("arrivals").0);
        assert!(
            spread >= Duration::from_millis(700),
            "the drip chunks must be temporally separated by the gap flag, got {spread:?}: {arrivals:?}"
        );
        let _ = ws.close(None).await;
    }

    /// fix-webui-streaming-liveness 6.2（embed-pi-agent-runtime 6.3 迁移）：
    /// 内置 `sebas` 槽位会话的正文经 webui WS 增量送达，且在相位帧 done **之前**
    /// 就已有 turn.append 正文帧（不是收尾一次性整块）。进程内 fake 保持单帧
    /// delta 形状，故本旅程只钉「先正文后收尾」的次序与转录对账；多帧/时间
    /// 间隔的字节级滴流能力随 fake-pi 桩退役（见 verification/REPORT.md）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn native_turn_streams_deltas_to_the_webui() {
        use sebas_provider::fake_provider::FINAL_TEXT;

        let (sb, _core) = spawn_sebas_fake_stack("native-drip").await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let key = sebas_create_session(&cli, &sb, &project_id, "hi", None).await;
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        let mut frames: Vec<Vec<String>> = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let mut settled = false;
        loop {
            let read_deadline = if settled {
                (tokio::time::Instant::now() + Duration::from_millis(1200)).min(deadline)
            } else {
                deadline
            };
            let ev = match tokio::time::timeout_at(read_deadline, next_ws_frame(&mut ws)).await {
                Ok(ev) => ev,
                Err(_) => {
                    assert!(settled, "timed out waiting for the pi turn to settle");
                    break;
                }
            };
            if !frame_targets_session(&ev, &key) {
                continue;
            }
            let method = ev["method"].as_str().unwrap_or_default();
            if method == "session.updated"
                && ev["params"]["status_slug"].as_str() == Some("done")
                && ev["params"]["turn_engaged"].as_bool() != Some(true)
            {
                // 相位帧与 turn.append 走两条独立广播：收尾后再排空 1.2s。
                settled = true;
                continue;
            }
            if method != "turn.append" {
                continue;
            }
            let texts = append_frame_texts(&ev);
            if !texts.is_empty() {
                frames.push(texts);
            }
        }

        // 正文帧在收尾帧之前到达（流式，不是只在 done 后补一块）。
        assert!(
            !frames.is_empty(),
            "the answer must reach the webui as turn.append frames"
        );
        let all: String = frames.concat().concat();
        assert!(
            all.contains(FINAL_TEXT),
            "the streamed text carries the deterministic final text: {frames:?}"
        );

        // 快照面对账：transcript 与帧序列一致（各一次）。
        let detail: serde_json::Value = cli
            .get(&detail_url)
            .send()
            .await
            .expect("final detail")
            .json()
            .await
            .expect("final json");
        // 内核在回合末尾追加 `🗒 turn summary — …` 元信息条目（不是模型输出）；
        // 精确相等前按条目边界剔除它，其余正文仍逐字对账。
        let transcript: String = detail["entries"]
            .as_array()
            .map(|b| {
                b.iter()
                    .filter(|e| e["kind"].as_str() == Some("content"))
                    .filter(|e| e["element_type"].as_str() == Some("markdown"))
                    .filter_map(|e| e["content"].as_str())
                    .filter(|c| !c.starts_with("🗒 turn summary"))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        assert_eq!(
            transcript, FINAL_TEXT,
            "the markdown transcript reconciles with the streamed final text: {transcript:?}"
        );
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("done"),
            "the turn must settle done: {detail}"
        );
    }

    /// fix-webui-streaming-liveness 6.3（HTTP 级钉住的两条）：大会话（1200 条
    /// transcript）下 `GET /api/summary` 恒为 KB 级（<100KB）且不内嵌 entries，
    /// 响应体积不随流式条目数线性增长（流式中途与收尾后两次采样同为 KB 级）；
    /// 正文只走 detail 游标路径——`entries_after=<cursor>` 只回尾部条目。
    /// （headless Chrome 的 long-task 采样不在 HTTP 断言能力内，另行执行。）
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn summary_stays_small_while_transcript_is_large() {
        let sb = Sandbox::new("testsuite_e2e", "summary-flood");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "flood", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let summary_url = format!("{}/api/summary", sb.webui_url());
        let hint = sb.path.clone();

        async fn summary_size(cli: &reqwest::Client, url: &str) -> (usize, serde_json::Value) {
            let resp = cli.get(url).send().await.expect("summary");
            let bytes = resp.bytes().await.expect("summary body");
            let size = bytes.len();
            let v = serde_json::from_slice(&bytes).expect("summary json");
            (size, v)
        }

        // 回合收尾：1200 条全部落账。1200 个 back-to-back 的 delta 在几秒内跑完
        // ——「working + 已有 content」的采样窗可能比 wait_for 的轮询间隔还短，
        // 所以这里的判据只看条目数（done 同样满足），不与状态位竞速。
        wait_for(
            "flood turn to land 1201 entries",
            Duration::from_secs(90),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let n = v["entries"].as_array().map(|b| b.len()).unwrap_or(0);
                        (n >= 1201).then_some(v)
                    })
                }
            },
        )
        .await;

        // 收尾后采样：summary 体积与条目数无关（1200 条仍 <100KB）。
        let (final_size, final_summary) = summary_size(&cli, &summary_url).await;
        assert!(
            final_size < 100 * 1024,
            "post-turn summary must stay <100KB with 1200 entries, got {final_size} bytes"
        );
        assert_eq!(
            final_summary["active_session_key"].as_str(),
            Some(key.as_str()),
            "summary must still name the focused session"
        );
        assert!(
            final_summary["active_session"].get("entries").is_none(),
            "summary must not embed the transcript (D3 split)"
        );

        // 正文只走 detail：全量 ≥1200 条；游标增量只回尾部（响应有界）。
        let full: serde_json::Value = cli
            .get(&detail_url)
            .send()
            .await
            .expect("full detail")
            .json()
            .await
            .expect("full json");
        let entries = full["entries"].as_array().expect("entries");
        assert!(
            entries.len() >= 1200,
            "the flood turn must land >=1200 entries, got {}",
            entries.len()
        );
        let cursor = entries.len() as u64 - 300;
        let tail: serde_json::Value = cli
            .get(format!("{detail_url}?entries_after={cursor}"))
            .send()
            .await
            .expect("cursor detail")
            .json()
            .await
            .expect("cursor json");
        let tail_entries = tail["entries"].as_array().expect("tail entries");
        assert_eq!(
            tail_entries.len() as u64,
            entries.len() as u64 - 1 - cursor,
            "the cursor fetch must return exactly the entries after the cursor"
        );
        assert_eq!(
            tail_entries[0]["position"].as_u64(),
            Some(cursor + 1),
            "cursor fetch starts strictly after the cursor"
        );
        assert_eq!(
            tail_entries.last().unwrap()["position"].as_u64(),
            Some(entries.len() as u64 - 1),
        );
    }

    /// fix-webui-realtime-state 6.1（进程级）：实时状态的两条服务端事实。
    ///
    /// - **审批相位**：泊车审批经 `permission.requested` 帧下发的同时，
    ///   `GET /api/sessions` 行的相位即 `waiting`——rail 的等待徽标 /
    ///   相位文案与 composer 的提交门读的是同一份服务端事实（浏览器侧的
    ///   「推送翻转 → 同帧收敛」由 `testsuite-webui` 的 realtime-resync.spec
    ///   承担）。
    /// - **增量刷新**：等待相位下的刷新只走 `entries_after=<cursor>`，响应
    ///   只含游标之后的条目——重同步与刷新都不重取整份转录（长转录的响应
    ///   有界性由 `summary_stays_small_while_transcript_is_large` 钉住）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn parked_gate_surfaces_waiting_and_refreshes_incrementally() {
        let sb = Sandbox::new("testsuite_e2e", "realtime-state");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id.clone(),
                "prompt": "hello",
                "agent": "claude",
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let list_url = format!("{}/api/sessions", sb.webui_url());
        let hint = sb.path.clone();
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 基线的游标：已落账条目的最高位置。
        let full: serde_json::Value = cli
            .get(&detail_url)
            .send()
            .await
            .expect("detail")
            .json()
            .await
            .expect("detail json");
        let cursor = full["entries"]
            .as_array()
            .and_then(|entries| entries.last())
            .and_then(|entry| entry["position"].as_u64())
            .expect("the first turn must land entries");

        // 单审批剧本：帧必须先到，行相位随后（同一份状态投影）。
        let mut ws = ws_subscribe(&sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": "perm" }),
        )
        .await
        .expect("send perm");
        assert!((200..300).contains(&status), "send perm: {status} {body}");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut saw_permission = false;
        while tokio::time::Instant::now() < deadline {
            let ev = match tokio::time::timeout_at(deadline, next_ws_frame(&mut ws)).await {
                Ok(ev) => ev,
                Err(_) => break,
            };
            if ev["method"] == "permission.requested" && frame_targets_session(&ev, &key) {
                saw_permission = true;
                break;
            }
        }
        assert!(
            saw_permission,
            "the parked gate must ride a permission.requested frame for the session"
        );

        wait_for(
            "the session row to surface the parked gate as waiting",
            Duration::from_secs(20),
            &hint,
            {
                let cli = cli.clone();
                let url = list_url.clone();
                let key = key.clone();
                move || {
                    let cli = cli.clone();
                    let url = url.clone();
                    let key = key.clone();
                    Box::pin(async move {
                        let (_status, list) = get_json_status(&cli, &url).await.ok()?;
                        let row = list["recent_sessions"]
                            .as_array()?
                            .iter()
                            .find(|row| row["encoded_key"].as_str() == Some(key.as_str()))?;
                        (row["status_slug"].as_str() == Some("waiting")).then_some(row.clone())
                    })
                }
            },
        )
        .await;

        let row = listed_row(&cli, &sb, &key).await;
        assert_eq!(
            row["status_slug"].as_str(),
            Some("waiting"),
            "the rail row must report the parked gate: {row}"
        );
        assert!(
            row.get("msg_count").and_then(|v| v.as_u64()).is_some(),
            "the rail row must carry the unread badge source: {row}"
        );

        // 等待相位下的增量刷新：只取游标之后的条目，不重取整份转录。
        let tail: serde_json::Value = cli
            .get(format!("{detail_url}?entries_after={cursor}"))
            .send()
            .await
            .expect("cursor detail")
            .json()
            .await
            .expect("cursor json");
        let tail_entries = tail["entries"].as_array().expect("tail entries");
        assert!(
            !tail_entries.is_empty(),
            "the parked turn appends its prompt entry after the cursor"
        );
        assert!(
            tail_entries.iter().all(|entry| {
                entry["position"].as_u64().is_some_and(|position| position > cursor)
            }),
            "an incremental refresh returns only entries after the cursor: {tail_entries:?}"
        );
    }

    // ---------------------------------------------------------------------------
    // fix-webui-qa-defects 2.4 的进程级回归（本 change
    // fix-webui-approval-restore-and-session-identity 7.2 遗留债）：归档 → 恢复 →
    // rail 可见、转写完整、History 清空——纯 HTTP 面钉同一契约（浏览器级旅程由
    // testsuite-webui 的 archive-restore.spec / archive-identity.spec 承担）。
    // ---------------------------------------------------------------------------
    /// 归档恢复全契约：完整回合 → 归档（活动列表退场、条目带全量转写快照 +
    /// agent 身份）→ 恢复（行重建回原项目、转写完整、History 清空、可继续对话、
    /// 身份原样带回）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn archive_restore_rebuilds_row_transcript_and_clears_history() {
        let sb = Sandbox::new("testsuite_e2e", "archive-restore");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 完整回合先落地：归档快照与恢复重建都必须带走它。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id.clone(),
                "prompt": "archive-me",
                "agent": "claude"
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, before) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail before archive");
        let entries_before = before["entries"].as_array().expect("entries").len();
        assert!(entries_before > 0, "the turn must have landed: {before}");

        // 归档：行退出活动列表；条目携带全量转写快照 + 归档时刻的身份
        // （本 change 3.1：agent_kind 随 SessionInfo 落档）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/archive", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("archive");
        assert_eq!(status, 200, "archive: {body}");
        assert_eq!(body["status"], "archived", "{body}");

        let (_, list) = get_json_status(&cli, &format!("{}/api/sessions", sb.webui_url()))
            .await
            .expect("session list after archive");
        assert!(
            list["recent_sessions"].as_array().is_none_or(|rows| rows
                .iter()
                .all(|r| r["encoded_key"].as_str() != Some(key.as_str()))),
            "the archived session must leave the active list: {list}"
        );

        let (_, archive) = get_json_status(&cli, &format!("{}/api/archive", sb.webui_url()))
            .await
            .expect("archive list after archive");
        let entries = archive["archived_sessions"].as_array().expect("entries");
        assert_eq!(
            entries.len(),
            1,
            "History holds exactly the new entry: {archive}"
        );
        let entry = &entries[0];
        // axum percent-decodes path params, so the entry stores the RAW key
        // (literal NUL) while the create response carries the encoded form.
        let raw_key = key.replace("%00", "\u{0}");
        assert_eq!(
            entry["session_key"].as_str(),
            Some(raw_key.as_str()),
            "{entry}"
        );
        assert_eq!(
            entry["transcript"].as_array().map(Vec::len),
            Some(entries_before),
            "the snapshot must carry the full transcript: {entry}"
        );
        assert_eq!(
            entry["agent_kind"].as_str(),
            Some("claude"),
            "the entry must carry the agent identity: {entry}"
        );

        // 恢复：行重建回原项目（rail 可见）、转写完整、History 清空。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/restore", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("restore");
        assert_eq!(status, 200, "restore: {body}");
        assert_eq!(body["status"], "restored", "{body}");

        let (_, list) = get_json_status(&cli, &format!("{}/api/sessions", sb.webui_url()))
            .await
            .expect("session list after restore");
        let row = list["recent_sessions"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|r| r["encoded_key"].as_str() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("the rebuilt session must be listed again: {list}"));
        assert_eq!(
            row["project_id"].as_str(),
            Some(project_id.as_str()),
            "the row must be back under its original project: {row}"
        );

        let (_status, after) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after restore");
        assert_eq!(
            after["entries"].as_array().map(Vec::len),
            Some(entries_before),
            "the rebuilt session must expose the SAME transcript: {after}"
        );
        // （3.2）身份随恢复链路原样带回。
        assert_eq!(
            after["agent_kind"].as_str(),
            Some("claude"),
            "the restored session must keep its agent identity: {after}"
        );

        let (_, archive) = get_json_status(&cli, &format!("{}/api/archive", sb.webui_url()))
            .await
            .expect("archive list after restore");
        assert!(
            archive["archived_sessions"]
                .as_array()
                .is_none_or(|rows| rows.is_empty()),
            "History must be cleared after a successful restore: {archive}"
        );

        // 可写：恢复后的会话照常对话（Resume 路径完成完整回合）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "still here" }),
        )
        .await
        .expect("message after restore");
        assert_eq!(status, 200, "the restored session must be writable: {body}");
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, grown) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after follow-up");
        assert!(
            grown["entries"].as_array().expect("entries").len() > entries_before,
            "the follow-up must append on top of the restored transcript: {grown}"
        );
    }

    // ---------------------------------------------------------------------------
    // fix-webui-qa-defects-round4 的进程级回归：升级击杀保留会话（1.2/1.3）、
    // 接收回执阶段可取消（2.3/2.4）、归档恢复命名来源保留（3.1）。单元/路由层
    // 契约已由 sebas-dispatch / sebas-webui 各自的测试钉住；这里补「真 core 子
    // 进程 + ACP 桩驱动」一层的 API 面证据。浏览器级 GUI 旅程由
    // testsuite-webui 承担（review 阶段单独执行，不在本套件）。
    // ---------------------------------------------------------------------------
    /// （round4 1.2/1.3；own-sebas-agent 5.2 改写成 ACP 时代的**子进程中途
    /// 死亡**）session-lifecycle「Terminal error teardown」+ acp-driver「a
    /// session that dies without an explicit kill surfaces exactly one
    /// Error{terminal:true}」的进程级证据：stub 的 `stall` 剧本先出一帧
    /// `stalling...` 后沉默（进程仍健康），测试侧随后 SIGKILL 该子进程——
    /// 回合以 terminal Error 收尾（**不**经停滞看门狗），会话退役成 dormant。
    /// 必须：列表含行（dormant，行名仍锚首条 prompt）、详情 200 且末回合是
    /// 携带死因的错误条目、死亡前的产物保留可回看、排队提交经
    /// `session.pending_dropped` 逐条如实上报后清空、全程无 `session.removed`，
    /// 且没有合成「回合停滞被强制收尾」条目（收尾原因是子进程死亡）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn child_death_mid_turn_keeps_the_session_on_the_api_surface() {
        /// PIDs whose parent is `parent` (parsed from /proc/<pid>/stat).
        fn children_of(parent: u32) -> Vec<u32> {
            let mut out = Vec::new();
            let Ok(entries) = std::fs::read_dir("/proc") else {
                return out;
            };
            for entry in entries.flatten() {
                let Some(pid) = entry
                    .file_name()
                    .to_str()
                    .and_then(|s| s.parse::<u32>().ok())
                else {
                    continue;
                };
                let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                    continue;
                };
                // `pid (comm) state ppid ...` — comm may contain spaces/parens.
                let Some((_, rest)) = stat.rsplit_once(')') else {
                    continue;
                };
                let mut fields = rest.split_whitespace();
                let _state = fields.next();
                if fields.next().and_then(|s| s.parse::<u32>().ok()) == Some(parent) {
                    out.push(pid);
                }
            }
            out
        }

        /// The stub ACP child of `core_pid` (cmdline names fake-acp-agent).
        fn acp_child_of(core_pid: u32) -> Option<u32> {
            children_of(core_pid).into_iter().find(|pid| {
                std::fs::read(format!("/proc/{pid}/cmdline"))
                    .map(|raw| String::from_utf8_lossy(&raw).contains("fake-acp-agent"))
                    .unwrap_or(false)
            })
        }

        let sb = Sandbox::new("testsuite_e2e", "child-death");
        let cli = http_client();
        let core = sb.spawn_core();
        let core_pid = core.id().expect("core pid");
        wait_reachable(&cli, &sb).await;

        // 先落一个完整回合：死亡前的产出必须保留（spec「the operator can see
        // what happened and what was produced before」）。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": "hello",
                "agent": "claude"
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, before) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail before the stall");
        let entries_before = before["entries"].as_array().expect("entries").len();
        assert!(
            entries_before > 0,
            "the first turn must have landed: {before}"
        );

        // stall 提交：stub 出一帧 `stalling...` 后对回合完全沉默（进程仍活着）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": "stall" }),
        )
        .await
        .expect("stall message");
        assert_eq!(status, 200, "stall message: {body}");
        wait_for(
            "the stalled turn to be in flight with its first frame",
            Duration::from_secs(30),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let working = v["status_slug"].as_str() == Some("working");
                        let framed = v["entries"].as_array().is_some_and(|entries| {
                            entries
                                .iter()
                                .any(|e| e["content"].as_str() == Some("stalling..."))
                        });
                        (working && framed).then_some(())
                    })
                }
            },
        )
        .await;

        // WS 先连上再排队提交：pending_dropped 帧 = not-executed 上报的进程级
        // 证据（上报发生在退役之前，同一连接 wire 保序）。
        let mut ws: WsStream = ws_connect(&sb.webui_url()).await;
        let ws_task = tokio::spawn(async move {
            use futures_util::StreamExt;
            async fn read_frame(
                ws: &mut WsStream,
                deadline: tokio::time::Instant,
            ) -> Option<serde_json::Value> {
                loop {
                    let msg = tokio::time::timeout_at(deadline, ws.next())
                        .await
                        .ok()??
                        .ok()?;
                    match msg {
                        tokio_tungstenite::tungstenite::Message::Text(text) => {
                            return serde_json::from_str::<serde_json::Value>(&text).ok();
                        }
                        _ => continue,
                    }
                }
            }
            let mut dropped_frame = None;
            let mut removed_frame = None;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            loop {
                // pending_dropped 之后再排 5s：给（不该出现的）session.removed
                // 留出到达窗口，然后收尾。
                let step = if dropped_frame.is_some() {
                    tokio::time::Instant::now() + Duration::from_secs(5)
                } else {
                    deadline
                };
                match read_frame(&mut ws, step).await {
                    Some(ev) => {
                        let method = ev["method"].as_str().unwrap_or_default().to_string();
                        if method == "session.removed" {
                            removed_frame = Some(ev);
                            break;
                        }
                        if method == "session.pending_dropped" {
                            dropped_frame = Some(ev);
                        }
                    }
                    None => break,
                }
            }
            (dropped_frame, removed_frame)
        });

        // 死亡前排队第二条提交：接收回执相位 = 在飞 → 必须入队（200），且在
        // 详情 pending 里可见。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": "queued while stalled" }),
        )
        .await
        .expect("queue during the stall");
        assert_eq!(
            status, 200,
            "a submission during the stall must be accepted: {body}"
        );
        wait_for(
            "the queued submission to show up in the detail pending view",
            Duration::from_secs(10),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        (v["pending"].as_array()?.len() == 1).then_some(())
                    })
                }
            },
        )
        .await;

        // 子进程中途死亡：SIGKILL 该 ACP 子进程（无优雅路径参与）。驱动必须以
        // terminal Error 收尾，而不是等停滞看门狗。
        let child = wait_for(
            "the ACP child process to be discoverable",
            Duration::from_secs(15),
            &sb.path.clone(),
            move || Box::pin(async move { acp_child_of(core_pid) }),
        )
        .await;
        let killed = std::process::Command::new("kill")
            .arg("-KILL")
            .arg(child.to_string())
            .status()
            .expect("run kill");
        assert!(killed.success(), "SIGKILL of the ACP child must succeed");

        // terminal Error 退役：行转 dormant（修复前：整行消失）。
        wait_for(
            "the child death to retire the row to dormant",
            Duration::from_secs(60),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        (v["status"].as_str() == Some("dormant")).then_some(())
                    })
                }
            },
        )
        .await;

        // 列表仍含该行（dormant 态），行名保留首 prompt 预览。
        let (_status, list) = get_json_status(&cli, &format!("{}/api/sessions", sb.webui_url()))
            .await
            .expect("session list after the death");
        let row = list["recent_sessions"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|r| r["encoded_key"].as_str() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("the dead session must stay listed: {list}"));
        assert_eq!(
            row["status"], "dormant",
            "the retired row reports dormant: {row}"
        );
        assert_eq!(
            row["prompt_preview"], "hello",
            "the row name must survive teardown anchored to the first prompt: {row}"
        );

        // 详情 200：死亡前产物保留 + stall 的 prompt/首帧 + terminal 错误条目
        // 收尾；pending 已随退役清空。
        let (status, after) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after the death");
        assert_eq!(status, 200, "the retired session must stay retrievable");
        let entries = after["entries"].as_array().expect("entries");
        assert!(
            entries.len() >= entries_before + 2,
            "pre-death transcript + the stall prompt + the error entry must all be there: {after}"
        );
        assert!(
            entries[..entries_before]
                .iter()
                .any(|e| e["kind"].as_str() == Some("prompt")),
            "the pre-death turn must remain browsable: {after}"
        );
        let last = entries.last().expect("non-empty after the death");
        assert_eq!(
            last["element_type"], "error",
            "the dead turn must be finalized with a visible error entry: {after}"
        );
        assert!(
            last["content"]
                .as_str()
                .is_some_and(|c| c.contains("SIGKILL") && c.contains("exited")),
            "the death cause must ride the error entry: {last:?}"
        );
        assert!(
            !after["entries"].as_array().is_some_and(|entries| {
                entries.iter().any(|e| {
                    e["content"]
                        .as_str()
                        .is_some_and(|c| c.contains("回合停滞被强制收尾"))
                })
            }),
            "the child death must be finalized by the terminal error, not the stall watchdog: {after}"
        );
        assert!(
            after["pending"].as_array().is_some_and(Vec::is_empty),
            "the released queue must be empty on the retired row: {after}"
        );

        // WS 证据：pending_dropped 携带被释放提交原文；且无 session.removed
        // （记录移除不得被广播——Removed 只属于操作者显式 close）。
        let (dropped_frame, removed_frame) = ws_task.await.expect("ws task alive");
        let dropped_frame =
            dropped_frame.expect("pending_dropped must be announced: the drop is never silent");
        assert_eq!(
            dropped_frame["params"]["session_id"],
            key.as_str(),
            "{dropped_frame}"
        );
        assert_eq!(
            dropped_frame["params"]["dropped"][0]["text"], "queued while stalled",
            "the queued submission must be reported as not executed: {dropped_frame}"
        );
        assert!(
            removed_frame.is_none(),
            "a session.removed frame must NOT be broadcast for a terminal teardown: {removed_frame:?}"
        );

        // 收尾原因不是停滞后看门狗：core.log 没有强收记录。
        let core_log = std::fs::read_to_string(&sb.core_log).unwrap_or_default();
        assert!(
            !core_log.contains("turn stalled"),
            "the death must not be finalized by the stall watchdog: {}",
            sb.core_log.display()
        );

        // 「下一消息 fresh spawn」：对退役记录再发一条消息——Dormant→resume
        // 路径孵化全新会话并完成完整回合（保留记录 ≠ 不能再说话）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": "hello again" }),
        )
        .await
        .expect("follow-up after the death");
        assert_eq!(
            status, 200,
            "the retired record must stay messageable (fresh spawn): {body}"
        );
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, grown) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after the follow-up");
        assert!(
            grown["entries"].as_array().expect("entries").len() > entries.len(),
            "the fresh turn must append on top of the preserved transcript: {grown}"
        );
    }

    /// （round4 2.3/2.4，agent-workbench「accepted receipt without agent output
    /// offers stop」的引擎半边进程级旅程）提交被接受、agent 首帧未落的接收回执
    /// 相位里，取消必须可达成（修复前该相位 interrupt 被 409 Idle 顶回，操作员
    /// 在 600s 看门狗兜底前无自助手段）：cancel 200 → 回合以「回合被停止」错误
    /// 条目收尾（驱动按既有取消语义重生子进程，会话保持 active）→ 会话仍可
    /// 继续对话。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn receipt_phase_cancel_stops_the_turn_and_the_session_stays_talkative() {
        let sb = Sandbox::new("testsuite_e2e", "receipt-cancel");
        let cli = http_client();
        // 默认 5 分钟 hang 阈值：取消必须远早于阶梯，可靠复现「回执窗口内的
        // 自助停止」。
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id.clone(),
                "prompt": "hello",
                "agent": "claude"
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // hang 提交：提交已接受、fake 永不出帧 → 接收回执相位在 API 面可见
        // （turn_engaged=true 且最新转录条目仍是操作员提交）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": "hang" }),
        )
        .await
        .expect("hang message");
        assert_eq!(status, 200, "hang message: {body}");
        wait_for(
            "the receipt phase to show on the API face",
            Duration::from_secs(15),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let entries = v["entries"].as_array()?;
                        let last = entries.last()?;
                        let receipt = v.get("turn_engaged").and_then(serde_json::Value::as_bool)
                            == Some(true)
                            && last["kind"].as_str() == Some("prompt")
                            && last["content"].as_str() == Some("hang");
                        receipt.then_some(())
                    })
                }
            },
        )
        .await;

        // 停止：该相位必须可取消（修复前 409 Idle）。
        let resp = cli
            .post(format!("{detail_url}/cancel"))
            .send()
            .await
            .expect("cancel during the receipt phase");
        let status = resp.status().as_u16();
        let body: serde_json::Value = resp.json().await.expect("cancel body");
        assert_eq!(
            status, 200,
            "the accepted-receipt phase must be cancellable, not 409: {body}"
        );
        assert_eq!(body["status"], "cancelled", "{body}");

        // 回合收尾：fake 被 interrupt 以错误结果退场 → 驱动按既有取消语义重生
        // 子进程并发布 Finished——回合以「回合被停止」错误条目收尾，会话保持
        // active（respawn 的活子进程，不是终态拆除）。
        wait_for(
            "the cancelled turn to settle with its stop entry",
            Duration::from_secs(30),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let settled = v["status_slug"].as_str() == Some("done")
                            && v.get("turn_engaged").is_none();
                        settled.then_some(())
                    })
                }
            },
        )
        .await;
        let (_status, settled) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after cancel");
        // （fix-webui-qa-round12 5.2，D5 裁决）session-lifecycle spec「取消最终
        // 生效并留痕：the transcript shows the turn was stopped」——呈现形态是
        // 中性 notice（round8 7.3：操作者停止不是失败，error 红泡语义废除），
        // 不再要求 error 条目。
        assert!(
            settled["entries"]
                .as_array()
                .expect("entries")
                .iter()
                .any(|e| e["element_type"].as_str() == Some("notice")
                    && e["content"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("回合已取消")),
            "the stopped turn must leave a visible stop notice: {settled}"
        );

        // 会话仍可对话：下一条消息孵化全新会话并完成完整回合（「下一消息
        // fresh spawn」的可观察语义不变）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": "hello again" }),
        )
        .await
        .expect("follow-up after cancel");
        assert_eq!(status, 200, "the session must stay talkative: {body}");
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, grown) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail after the follow-up");
        assert!(
            grown["entries"].as_array().expect("entries").len()
                > settled["entries"].as_array().expect("entries").len(),
            "the follow-up turn must append on top of the preserved transcript: {grown}"
        );
    }

    /// （round4 3.1，project-session-actions「restore preserves the row name」）
    /// 归档→恢复 API 面：命名来源（操作者 label + 首 prompt 预览）随归档快照
    /// 落档、随恢复迁回——恢复后的行两个来源与归档前逐一相同，不退化为短 id。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn archive_restore_preserves_the_row_naming_sources() {
        let sb = Sandbox::new("testsuite_e2e", "restore-naming");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id.clone(),
                "prompt": "run the release checklist",
                "agent": "claude"
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 给会话设一个操作者 label：两个命名来源同时在场（label 第一顺位、
        // preview 第二顺位），恢复后都必须原样回来。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/label"),
            serde_json::json!({ "label": "发布清单会话" }),
        )
        .await
        .expect("set label");
        assert_eq!(status, 200, "set label: {body}");

        // 归档前行命名面：preview 来自首条消息、label 来自操作者。
        let row_field = |list: &serde_json::Value, field: &str| {
            list["recent_sessions"]
                .as_array()
                .expect("rows")
                .iter()
                .find(|r| r["encoded_key"].as_str() == Some(key.as_str()))
                .unwrap_or_else(|| panic!("the session must be listed: {list}"))[field]
                .clone()
        };
        let (_status, list) = get_json_status(&cli, &format!("{}/api/sessions", sb.webui_url()))
            .await
            .expect("session list before archive");
        assert_eq!(
            row_field(&list, "prompt_preview"),
            "run the release checklist",
            "the first prompt must name the row before archival: {list}"
        );
        assert_eq!(
            row_field(&list, "label"),
            "发布清单会话",
            "the operator label must be on the row before archival: {list}"
        );

        // 归档：条目携带两个命名来源（迁移载体）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/archive"),
            serde_json::json!({}),
        )
        .await
        .expect("archive");
        assert_eq!(status, 200, "archive: {body}");
        let (_, archive) = get_json_status(&cli, &format!("{}/api/archive", sb.webui_url()))
            .await
            .expect("archive list");
        let entry = &archive["archived_sessions"].as_array().expect("entries")[0];
        assert_eq!(
            entry["prompt_preview"].as_str(),
            Some("run the release checklist"),
            "the snapshot must carry the first-prompt preview: {entry}"
        );
        assert_eq!(
            entry["operator_label"].as_str(),
            Some("发布清单会话"),
            "the snapshot must carry the operator label: {entry}"
        );

        // 恢复：两个命名来源迁回映射——行与归档前同名，绝不退化短 id。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/restore"),
            serde_json::json!({}),
        )
        .await
        .expect("restore");
        assert_eq!(status, 200, "restore: {body}");
        let (_status, list) = get_json_status(&cli, &format!("{}/api/sessions", sb.webui_url()))
            .await
            .expect("session list after restore");
        assert_eq!(
            row_field(&list, "label"),
            "发布清单会话",
            "the operator label must survive the restore: {list}"
        );
        assert_eq!(
            row_field(&list, "prompt_preview"),
            "run the release checklist",
            "the first-prompt preview must survive the restore: {list}"
        );
        assert_eq!(
            row_field(&list, "status"),
            "dormant",
            "the restored row is a dormant record: {list}"
        );

        // 恢复后的会话照常可写（顺带钉住恢复行的 detail 可达性）。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/message"),
            serde_json::json!({ "message": "still named" }),
        )
        .await
        .expect("message after restore");
        assert_eq!(status, 200, "the restored session must be writable: {body}");
        wait_turn_done(&cli, &sb, &detail_url).await;
    }

    // ── extend-test-model-scenarios 3.3/3.4/3.5/3.6/3.8：呈现与流式旅程 ─────

    /// 3.3（embed-pi-agent-runtime 6.3 迁移）：工具环与终文本的呈现形状都进
    /// 转录，块序保持（工具过程 → 终文本），两回合共存不覆盖。
    ///
    /// fake 上游不支持 thinking 块（AnthropicMessage 无该内容形态），故原
    /// `scenario/thinking` 的 thinking 呈现面在本迁移中**未覆盖**（见
    /// verification/REPORT.md）；本旅程改为钉住 fake 内置规则可驱动的
    /// tool_use → tool_result → 终文本序列。**pi 无权限系统**，工具直跑。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn native_tool_and_final_blocks_reach_the_transcript() {
        use sebas_provider::fake_provider::FINAL_TEXT;

        let (sb, _core) = spawn_sebas_fake_stack("test-model-thinking").await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        let key = sebas_create_session(&cli, &sb, &project_id, "think about it", None).await;

        // ── 首回合：tool_use → 工具结果 → 终文本，块序保持 ──
        let trace = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        let joined = trace.joined();
        for needle in ["📖 **", "✓ **", FINAL_TEXT] {
            assert!(
                joined.contains(needle),
                "the tool loop misses {needle:?}: {joined}"
            );
        }
        let tool_at = joined.find("✓ **").expect("tool result");
        let final_at = joined.find(FINAL_TEXT).expect("final text");
        assert!(
            tool_at < final_at,
            "block order must be preserved (tool → final text): {joined}"
        );

        // ── 次回合：历史已含 tool_result → 直接终文本；两回合共存 ──
        sebas_send_message(&cli, &sb, &key, "mix it").await;
        let next = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        assert!(
            next.joined().contains(FINAL_TEXT),
            "the follow-up turn converges on the final text: {}",
            next.joined()
        );
        let entries =
            fetch_session_entries(&cli, &format!("{}/api/sessions/{key}", sb.webui_url()))
                .await
                .expect("session entries");
        let transcript: String = entries.iter().map(|(_, c)| c.as_str()).collect();
        assert!(
            transcript.contains("✓ **") && transcript.matches(FINAL_TEXT).count() >= 2,
            "both turns' presentations survive in one transcript: {transcript}"
        );
    }

    /// 3.4（own-sebas-agent 5.2 改指内核）：上游返回空 assistant 消息时，内核
    /// **不重试**（单次模型调用），回合正常收尾并补域层零输出 notice——空应答
    /// 绝不当正文上屏。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn native_empty_upstream_answer_surfaces_the_zero_output_notice() {
        let (sb, _core) = spawn_sebas_fake_stack("test-model-empty").await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        let key =
            sebas_create_session(&cli, &sb, &project_id, "say nothing", Some("test/empty")).await;
        let trace = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;

        // 零输出回合：恰好一条域层零输出 notice，且没有被伪造成正文。
        let notices: Vec<&String> = trace
            .entries
            .iter()
            .filter(|(t, _)| t == "notice")
            .map(|(_, c)| c)
            .collect();
        assert_eq!(
            notices.len(),
            1,
            "a zero-output turn projects exactly one notice: {:?}",
            trace.entries
        );
        assert!(
            notices[0].contains("回合已结束且无输出"),
            "the zero-output notice carries the domain wording: {}",
            notices[0]
        );
        assert!(
            !trace.joined().contains("I'm test provider"),
            "an empty answer must not be fabricated into text: {}",
            trace.joined()
        );

        // 单次模型调用即收尾（不重试）：回合摘要如实记 1 model calls。
        let entries =
            fetch_session_entries(&cli, &format!("{}/api/sessions/{key}", sb.webui_url()))
                .await
                .expect("session entries");
        assert!(
            entries
                .iter()
                .any(|(_, c)| c.contains("🗒 turn summary — 1 model calls")),
            "the kernel does not retry an empty upstream answer: {entries:?}"
        );
        let detail: serde_json::Value = cli
            .get(format!("{}/api/sessions/{key}", sb.webui_url()))
            .send()
            .await
            .expect("session detail")
            .json()
            .await
            .expect("detail json");
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("done"),
            "the empty turn settles done: {detail}"
        );
    }

    /// 3.6（embed-pi-agent-runtime 6.3 迁移）：回合中途经用户面取消 → 取消
    /// 如实呈现、回合收尾，会话此后仍能发起并跑完新回合。
    ///
    /// fake 上游无滴流能力（单帧 delta），原 `scenario/long` 的「多帧增量到达 +
    /// 拼接一致」面**未覆盖**（见 verification/REPORT.md）。本旅程改由剧本
    /// 驱动一次长工具调用（`bash sleep 30`）撑开可取消窗口，再经
    /// `POST .../cancel` 截断；第二回合由剧本的终文本条目完成。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn native_turn_cancel_mid_tool_settles_and_the_session_stays_usable() {
        use sebas_provider::fake_provider::FINAL_TEXT;

        let scenario = serde_json::json!([
            {
                "kind": "tool_use",
                "tool": "bash",
                "input": { "command": "sleep 30" }
            },
            {
                "kind": "text",
                "text": FINAL_TEXT
            }
        ]);
        let (sb, _fake, _core) =
            spawn_sebas_fake_provider_stack("test-model-long", Some(("long.json", scenario))).await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        let key = sebas_create_session(&cli, &sb, &project_id, "cancel me mid-stream", None).await;

        // 等工具过程上屏（回合确实在飞）再取消。
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let ev = tokio::time::timeout_at(deadline, next_ws_frame(&mut ws))
                .await
                .expect("ws frame before cancel");
            if ev["method"] == "turn.append"
                && frame_targets_session(&ev, &key)
                && append_frame_texts(&ev).iter().any(|t| t.contains("📖 **"))
            {
                break;
            }
        }
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/cancel", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("cancel over the operator surface");
        assert_eq!(status, 200, "in-flight cancel must be accepted: {body}");

        // 取消如实呈现：pi 的 abort → agent_settled(aborted=true) → Finished，
        // 引擎落中性 notice「回合已取消…」（与 ACP 面同文案）。
        let entries = wait_entry_containing(&cli, &sb, &key, "回合已取消").await;
        assert!(
            entries
                .iter()
                .any(|(t, c)| t == "notice" && c.contains("回合已取消")),
            "the operator surface reports the cancellation honestly: {entries:?}"
        );

        // 会话此后仍可发起并跑完新回合（剧本第二条：确定性终文本）。
        sebas_send_message(&cli, &sb, &key, "run it again").await;
        let after = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        assert!(
            after.joined().contains(FINAL_TEXT),
            "the session stays usable after the cancel: {}",
            after.joined()
        );
    }

    /// 3.8（own-sebas-agent 5.2 改指内核）：上游 5xx 的失败如实呈现——内核把
    /// `test/error` 的场景错误落成一条 `⚠ HTTP 500 …` markdown 条目（不是
    /// `element_type = "error"`：内置执行体的可见错误文案统一走 `⚠` 正文），
    /// 回合按失败终态收尾且**不重试**（单次模型调用）。会话留可在工作台，其
    /// 后仍能完成一次正常回合；用量面读 core 本地账本（失败行 status=500 且
    /// error 文案在场）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn test_model_error_surfaces_and_the_session_stays_workable() {
        let (sb, _fake, _core) = spawn_sebas_fake_provider_stack(
            "test-model-error",
            Some(("error.json", serde_json::json!([{ "status": 500 }]))),
        )
        .await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        let key = sebas_create_session(&cli, &sb, &project_id, "fail please", None).await;

        let _failed = drive_sebas_turn(&mut ws, &key, Duration::from_secs(45)).await;
        let entries = wait_entry_containing(&cli, &sb, &key, "HTTP 500").await;
        let report = entries
            .iter()
            .map(|(_, c)| c.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        // 失败不伪装成功：没有正文回显，也没有场景模型的正常答复文案。
        assert!(
            !report.contains("no tools requested") && !report.contains("tool loop complete"),
            "a failed turn must not fabricate an answer: {report}"
        );
        assert!(
            entries
                .iter()
                .any(|(t, c)| t == "markdown" && c.starts_with("⚠ ") && c.contains("HTTP 500")),
            "the upstream failure is reported as a visible error line: {entries:?}"
        );
        assert!(
            report.contains("api_error"),
            "the upstream error body is preserved: {report}"
        );
        // 不重试：回合摘要只记 1 次模型调用。
        assert!(
            entries
                .iter()
                .any(|(_, c)| c.contains("🗒 turn summary — 1 model calls")),
            "the kernel must not retry the failed model call: {entries:?}"
        );
        let detail: serde_json::Value = cli
            .get(format!("{}/api/sessions/{key}", sb.webui_url()))
            .send()
            .await
            .expect("session detail")
            .json()
            .await
            .expect("detail json");
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("failed"),
            "the failed turn settles failed: {detail}"
        );

        // 非终局错误：同一会话仍能完成一次正常回合（可用性）。
        sebas_send_message(&cli, &sb, &key, "recovered").await;
        let recovered = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        assert!(
            recovered.joined().contains("📖 **") || recovered.joined().contains("✓ **"),
            "a normal turn completes after the failure: {}",
            recovered.joined()
        );

        // 用量面：失败也如实入账（status 500 + 错误文案）——内核回合落 core
        // 本地账本（`usage_local.db`，不经 router）。
        let rows = read_local_usage_rows(&sb.path.join("usage_local.db"));
        let failed_rows: Vec<_> = rows.iter().filter(|r| r.status == 500).collect();
        assert!(
            !failed_rows.is_empty(),
            "the failed turn is recorded in the local ledger: {rows:?}"
        );
        assert!(
            failed_rows
                .last()
                .expect("row")
                .error
                .as_deref()
                .is_some_and(|e| e.contains("HTTP 500")),
            "the recorded failure carries its cause: {failed_rows:?}"
        );
    }

    /// own-sebas-agent 5e 补修：**终态**上游错误（401 鉴权失败）不再拆掉内置
    /// 会话——失败条目留在转录里，行仍在列表且呈 dormant，详情可取，全程没有
    /// `session.removed`；provider 可用后同一 key 继续完成新回合。
    ///
    /// 旧行为（本 change 前的 native pump）：`AE::Error{terminal:true}` 直接
    /// `drop_persisted` + 广播 Removed，会话与转录一起从列表和状态库消失。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn terminal_upstream_error_keeps_the_built_in_session_browsable() {
        // 剧本：首条上游请求注入 401（`LlmErrorKind::Authentication`，
        // terminal = true）。之后剧本耗尽，回落 fake-provider 内置规则。
        let (sb, _fake, _core) = spawn_sebas_fake_provider_stack(
            "terminal-teardown",
            Some((
                "error401.json",
                serde_json::json!([{ "kind": "error", "status": 401 }]),
            )),
        )
        .await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        // 第二路订阅：`drive_sebas_turn` 会跳过（吞掉）无关帧，Removed 的缺席
        // 需要独立见证者。该连接必须**持续被轮询**（WS 服务端 ping 超时会
        // 断开闲置 socket），故放在后台任务里读，收尾时 abort。
        let mut watcher = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        let key = sebas_create_session(&cli, &sb, &project_id, "fail with 401", None).await;
        let removed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let watch_removed = removed.clone();
        let watch_key = key.clone();
        let watchdog = tokio::spawn(async move {
            use futures_util::StreamExt;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
            loop {
                match tokio::time::timeout_at(deadline, watcher.next()).await {
                    Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text)))) => {
                        if let Ok(ev) = serde_json::from_str::<serde_json::Value>(&text)
                            && ev["method"] == "session.removed"
                            && frame_targets_session(&ev, &watch_key)
                        {
                            watch_removed.lock().unwrap().push(ev);
                        }
                    }
                    Ok(Some(Ok(_))) => {}
                    Ok(Some(Err(_))) | Ok(None) | Err(_) => break,
                }
            }
        });

        let _failed = drive_sebas_turn(&mut ws, &key, Duration::from_secs(45)).await;

        // 失败条目点名原因（内置体错误文案约定：⚠ markdown 正文）。
        let entries = wait_entry_containing(&cli, &sb, &key, "HTTP 401").await;
        assert!(
            entries
                .iter()
                .any(|(t, c)| t == "markdown" && c.starts_with("⚠ ") && c.contains("HTTP 401")),
            "the terminal upstream failure is a visible error line: {entries:?}"
        );

        // 账本面：终态失败的回合也必须记一行（local-usage-capture：失败的回合
        // 也计请求）。拆除发生在 summary 帧之后——账本行、回合摘录与 usage
        // 累计都先落定。
        let usage_db = sb.path.join("usage_local.db");
        let landed = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if read_local_usage_rows(&usage_db)
                    .iter()
                    .any(|r| r.status == 500)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(
            landed.is_ok(),
            "the terminal turn must still record a usage row: {:?}",
            read_local_usage_rows(&usage_db)
        );

        // 会话仍在列表、详情 200，且呈 dormant（不冒充 active/queued）。
        let row = listed_row(&cli, &sb, &key).await;
        assert_eq!(
            row["status_slug"].as_str(),
            Some("dormant"),
            "a terminal upstream error leaves the row dormant: {row}"
        );
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let (status, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("session detail");
        assert_eq!(
            status, 200,
            "the detail must stay retrievable after a terminal error: {detail}"
        );
        assert_eq!(detail["status_slug"].as_str(), Some("dormant"));

        // 拆除面：不得广播 `session.removed`。拆除帧与失败/相位帧同一时刻
        // 发出——给见证者一个短窗口读完，再停掉它。
        tokio::time::sleep(Duration::from_millis(500)).await;
        watchdog.abort();
        let removed = removed.lock().unwrap().clone();
        assert!(
            removed.is_empty(),
            "a terminal upstream error must not broadcast session.removed: {removed:?}"
        );

        // provider 可用后同一会话继续：首条消息重建内核，回合照常完成。
        sebas_send_message(&cli, &sb, &key, "recovered").await;
        let recovered = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        assert!(
            recovered.joined().contains("📖 **") || recovered.joined().contains("✓ **"),
            "a normal turn completes on the same session after the terminal error: {}",
            recovered.joined()
        );
        // 同一会话身份：行仍在，且已离开 dormant。
        let row = listed_row(&cli, &sb, &key).await;
        assert_ne!(
            row["status_slug"].as_str(),
            Some("dormant"),
            "the follow-up turn reactivates the same session: {row}"
        );
    }

    // ── fix-webui-qa-round11 1.3 + 3.1：native 生命周期真值与回合终点通知
    //    数据面的进程级回归（断言只吃用户面：HTTP 行投影 + WS 相位帧）──

    /// 读 WS 帧直到目标会话的**相位帧**（`session.created` / `session.updated`
    /// 同形五键），返回该帧；turn.append / permission.* / resync 等无关帧跳过。
    async fn next_phase_frame(ws: &mut WsStream, key: &str) -> serde_json::Value {
        loop {
            let ev = next_ws_frame(ws).await;
            let method = ev["method"].as_str().unwrap_or_default();
            if (method == "session.created" || method == "session.updated")
                && frame_targets_session(&ev, key)
            {
                return ev;
            }
        }
    }

    /// GET /api/sessions 里目标会话的行投影（无则 None，配 wait_for 用）。
    async fn session_row(cli: &reqwest::Client, url: &str, key: &str) -> Option<serde_json::Value> {
        let v = cli
            .get(url)
            .send()
            .await
            .ok()?
            .json::<serde_json::Value>()
            .await
            .ok()?;
        v["recent_sessions"]
            .as_array()?
            .iter()
            .find(|r| r["encoded_key"].as_str() == Some(key))
            .cloned()
    }

    /// 1.3（验收合同 specs/session-lifecycle「Native-backed sessions report
    /// lifecycle truth」，embed-pi-agent-runtime 6.3 迁移）：native 会话生命
    /// 周期在用户面推进——开轮相位帧 working 且 turn_engaged 真（rail 点与
    /// composer 停止钮的数据源）、收尾呈 done 且复位在飞真值、活跃/休眠计数
    /// 与同页行状态机械一致、标题取首条消息。
    ///
    /// embedded pi 无子进程生命周期：原「pi 进程崩溃 → dormant」失败终态路径
    /// 退役（panic 在会话线程内被隔离成回合错误，不拖垮会话/进程）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn native_session_lifecycle_advances_working_done_on_the_operator_surface() {
        let (sb, _core) = spawn_sebas_fake_stack("test-model-native-lifecycle").await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let prompt = "lifecycle probe: first message names the session";

        let key = sebas_create_session(&cli, &sb, &project_id, prompt, None).await;
        let sessions_url = format!("{}/api/sessions", sb.webui_url());

        let mut saw_working = false;
        let settle = loop {
            let ev = tokio::time::timeout(Duration::from_secs(60), next_phase_frame(&mut ws, &key))
                .await
                .expect("timed out waiting for the settle frame");
            let slug = ev["params"]["status_slug"].as_str().unwrap_or("");
            let engaged = ev["params"]["turn_engaged"].as_bool();
            if slug == "working" {
                saw_working = true;
                assert_eq!(
                    engaged,
                    Some(true),
                    "the in-flight truth rides the working frame: {ev}"
                );
                assert_eq!(
                    ev["params"]["prompt_preview"].as_str(),
                    Some(prompt),
                    "the first message names the session on the wire: {ev}"
                );
            }
            if engaged == Some(false) && matches!(slug, "done" | "failed" | "dormant") {
                break ev;
            }
        };
        assert!(
            saw_working,
            "the turn must announce working before settling"
        );
        assert_eq!(
            settle["params"]["status_slug"].as_str(),
            Some("done"),
            "the turn settles to done on the wire: {settle}"
        );

        // 收尾后的行投影与计数：done + 在飞复位；计数与同页行状态机械一致。
        let listed = cli
            .get(&sessions_url)
            .send()
            .await
            .expect("sessions list")
            .json::<serde_json::Value>()
            .await
            .expect("list json");
        let rows = listed["recent_sessions"].as_array().expect("rows");
        let count_of = |slug: &str| {
            rows.iter()
                .filter(|r| r["status"].as_str() == Some(slug))
                .count() as u64
        };
        assert_eq!(
            listed["active_count"].as_u64(),
            Some(count_of("active")),
            "the active counter agrees with the per-session rows: {listed}"
        );
        assert_eq!(
            listed["dormant_count"].as_u64(),
            Some(count_of("dormant")),
            "the dormant counter agrees with the per-session rows: {listed}"
        );
        assert_eq!(
            listed["spawning_count"].as_u64(),
            Some(count_of("spawning")),
            "{listed}"
        );
        assert_eq!(
            listed["active_count"].as_u64(),
            Some(1),
            "the sandbox holds exactly this one alive pi session: {listed}"
        );
        assert_eq!(listed["dormant_count"].as_u64(), Some(0), "{listed}");
        let row = session_row(&cli, &sessions_url, &key)
            .await
            .expect("row present");
        assert_eq!(row["status_slug"].as_str(), Some("done"), "{row}");
        assert_ne!(
            row["turn_engaged"].as_bool(),
            Some(true),
            "the settled row must not carry the in-flight truth: {row}"
        );
        assert_eq!(
            row["prompt_preview"].as_str(),
            Some(prompt),
            "the title anchor survives the turn: {row}"
        );
    }

    /// 3.1 数据面合同（embed-pi-agent-runtime 6.3 迁移）：**后续回合**开轮
    /// 必须把 turn_engaged=true 重新广播（ACP 面 `emit_turn_card` 开轮即
    /// publish_updated 的同款契约）。回合终点通知依赖 true→false 迁移——首回合
    /// 由 session.created/首个 working 帧武装，第 2+ 回合若缺武装帧，客户端记录的
    /// 占用停在 false，收尾帧不再构成迁移 → 非聚焦会话的完成通知漏发。
    ///
    /// 内置 `sebas` 槽位在工作台进程内运行，上游为进程内 fake provider 的内置规则。
    /// 断言意图保持：每回合都能观察到 working（turn_engaged=true）→ done
    /// （turn_engaged=false）的迁移。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn native_turn_start_reannounces_turn_engaged_for_subsequent_turns() {
        let (sb, _core) = spawn_sebas_fake_stack("test-model-native-rearm").await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        // 首回合：spawn 帧序列武装 engaged=true，收尾帧解除。
        let key = sebas_create_session(&cli, &sb, &project_id, "turn one", None).await;
        let armed_frame = loop {
            let ev = next_phase_frame(&mut ws, &key).await;
            if ev["params"]["turn_engaged"].as_bool() == Some(true)
                && ev["params"]["status_slug"].as_str() == Some("working")
            {
                break ev;
            }
        };
        assert_eq!(
            armed_frame["params"]["status_slug"].as_str(),
            Some("working"),
            "the first turn is armed: {armed_frame}"
        );
        let first_settle = loop {
            let ev = next_phase_frame(&mut ws, &key).await;
            if ev["params"]["turn_engaged"].as_bool() == Some(false) {
                break ev;
            }
        };
        assert_eq!(
            first_settle["params"]["status_slug"].as_str(),
            Some("done"),
            "{first_settle}"
        );

        // 第 2、3 回合（空闲直投）：开轮武装帧必须重新出现，且先于收尾帧。
        for turn in ["turn two", "turn three"] {
            sebas_send_message(&cli, &sb, &key, turn).await;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
            let mut rearmed = false;
            let settle = loop {
                let ev = tokio::time::timeout(
                    deadline - tokio::time::Instant::now(),
                    next_phase_frame(&mut ws, &key),
                )
                .await
                .expect("timed out waiting for the settle frame");
                match ev["params"]["turn_engaged"].as_bool() {
                    Some(true) => rearmed = true,
                    // re-arm 之前的 false 是上一回合滞留的陈旧收尾帧：通道 FIFO
                    // 保证本回合的 re-arm 先于本回合收尾，故 skip、不判收尾。
                    Some(false) if rearmed => break ev,
                    Some(false) => {}
                    _ => {}
                }
            };
            assert_eq!(
                settle["params"]["status_slug"].as_str(),
                Some("done"),
                "{turn} settles done: {settle}"
            );
            assert!(
                rearmed,
                "{turn}（空闲直投开轮）缺 turn_engaged=true 武装相位帧——\
                 回合完成通知依赖 true→false 迁移，缺帧即第 2+ 回合的终点\
                 对非聚焦通知层不可达（ACP emit_turn_card 开轮即 publish_updated，\
                 pi 槽位必须同契约）"
            );
        }
    }
}

mod scenario_projection {
    use super::*;

    // ── close-acceptance-blind-spots 1.3：ACP 桩全行为 mock 的进程级 e2e ──
    //
    // 场景用例即桩的验收（design Risks）：桩的 wire 行为由真实 core+webui 子进程
    // 反向断言，桩坏了套件红、不静默假绿。全部走一次性沙箱，零真模型调用。
    /// spec 场景「工具环场景」（close-acceptance-blind-spots 1.3）：tool-loop
    /// 桩发出 tool_use → 泊车审批由**测试侧**经 webui HTTP 应答 allow_once →
    /// tool_result → 环后正文 → Done。投影按 position 单调读出
    /// 「tool_use（📖 Bash）→ 工具执行（✓ Bash）→ 后续正文」三段序列；
    /// journal 逐行点名所用场景（design D4）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn tool_loop_scenario_projects_tool_use_execution_and_post_tool_text() {
        let sb = Sandbox::new("testsuite_e2e", "fake-tool-loop");
        let journal = sb.path.join("fake-acp-agent-journal.jsonl");
        sb.append_acp_args(&[
            "--scenario",
            "tool-loop",
            "--journal",
            &support::forward_slash(&journal),
        ]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "run the loop", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 工具环的「测试侧」半边：等泊车审批出现在读模型，应答 allow_once。
        let hint = sb.path.clone();
        let request_id = wait_for(
            "parked tool-loop approval",
            Duration::from_secs(30),
            &hint,
            {
                let cli = cli.clone();
                let url = format!("{}/api/sessions/{key}/approvals", sb.webui_url());
                move || {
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
                        let approvals = v["approvals"].as_array()?;
                        let first = approvals.first()?;
                        Some(first["request_id"].as_str()?.to_string())
                    })
                }
            },
        )
        .await;
        // wire 契约（session_backend.rs + frontend client.ts 562-571）：内嵌标签
        // 枚举再套一层 `decision` 键——`{decision: {decision: "allow_once"}}`。
        let (ans_status, ans_body) = post_json(
            &cli,
            &format!("{}/api/permissions/{}/answer", sb.webui_url(), request_id),
            serde_json::json!({ "decision": { "decision": "allow_once" } }),
        )
        .await
        .expect("answer parked approval");
        assert_eq!(ans_status, 200, "answer must be delivered: {ans_body}");

        wait_turn_done(&cli, &sb, &detail_url).await;

        // 投影序列：tool_use（📖 Bash + 参数）→ 工具执行（✓ Bash + loop done）
        // → 环后正文，条目顺序单调。
        let (_status, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("session detail");
        let entries = detail["entries"].as_array().cloned().unwrap_or_default();
        let tool_start = entries
            .iter()
            .position(|e| {
                e["element_type"].as_str() == Some("tool")
                    && e["content"]
                        .as_str()
                        .is_some_and(|c| c.contains("📖 **Bash**") && c.contains("echo loop"))
            })
            .expect("tool_use entry (📖 Bash) must be in the projection");
        let tool_end = entries
            .iter()
            .position(|e| {
                e["element_type"].as_str() == Some("tool")
                    && e["content"]
                        .as_str()
                        .is_some_and(|c| c.contains("✓ **Bash**") && c.contains("loop done"))
            })
            .expect("tool execution entry (✓ Bash + loop done) must follow");
        let post_text = entries
            .iter()
            .position(|e| {
                e["element_type"].as_str() == Some("markdown")
                    && e["content"].as_str() == Some("tool loop finished")
            })
            .expect("post-tool text entry must close the loop");
        assert!(
            tool_start < tool_end && tool_end < post_text,
            "projection must read tool_use → execution → post-tool text in order"
        );

        // 桩侧的 ACP wire 契约（journal 为据，own-sebas-agent 5.2 的方言）：
        // 一次 `session/request_permission`（id = `toolu_loop-<n>`，点名 Bash 与
        // `echo loop`）、一次 allow 决定、一条 `loop done` 工具结果，以及操作者
        // prompt 原文。
        let lines = read_jsonl(&journal);
        assert!(
            !lines.is_empty(),
            "stub journal must have lines: {}",
            journal.display()
        );
        let perm = lines
            .iter()
            .find(|l| l["method"].as_str() == Some("session/request_permission"))
            .unwrap_or_else(|| panic!("a permission request must be journaled: {lines:?}"));
        let req_id = perm["request_id"]
            .as_str()
            .expect("journal request_id")
            .to_string();
        assert!(
            req_id.starts_with("toolu_loop-"),
            "the tool-loop id follows the ACP session-unique contract: {perm}"
        );
        assert_eq!(perm["tool_name"].as_str(), Some("Bash"), "{perm}");
        assert_eq!(
            perm["args"]["command"].as_str(),
            Some("echo loop"),
            "{perm}"
        );
        let decision = lines
            .iter()
            .find(|l| {
                l["method"].as_str() == Some("permission_decision")
                    && l["request_id"].as_str() == Some(req_id.as_str())
            })
            .unwrap_or_else(|| panic!("the decision must be journaled: {lines:?}"));
        assert_eq!(decision["decision"].as_str(), Some("allow"), "{decision}");
        let result = lines
            .iter()
            .find(|l| {
                l["method"].as_str() == Some("tool_result")
                    && l["tool_call_id"].as_str() == Some(req_id.as_str())
            })
            .unwrap_or_else(|| panic!("the tool result must be journaled: {lines:?}"));
        assert_eq!(result["status"].as_str(), Some("completed"), "{result}");
        assert_eq!(result["text"].as_str(), Some("loop done"), "{result}");
        assert!(
            lines.iter().any(|l| {
                l["method"].as_str() == Some("session/prompt")
                    && l["prompt"].as_str() == Some("run the loop")
            }),
            "the operator prompt rides the journal verbatim: {lines:?}"
        );
    }

    /// spec 场景「空响应场景」前半句（close-acceptance-blind-spots 1.3）：empty
    /// 桩正常结束回合、零输出——回合 Done 且投影无任何正文条目（只有操作者
    /// prompt）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn empty_scenario_projects_zero_output_notice() {
        let sb = Sandbox::new("testsuite_e2e", "fake-empty");
        sb.append_acp_args(&["--scenario", "empty"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "say nothing", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        wait_turn_done(&cli, &sb, &detail_url).await;

        let (_status, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("session detail");
        let entries = detail["entries"].as_array().cloned().unwrap_or_default();
        let notices: Vec<_> = entries
            .iter()
            .filter(|e| {
                e["kind"].as_str() == Some("content")
                    && e["element_type"].as_str() == Some("notice")
            })
            .collect();
        assert_eq!(
            notices.len(),
            1,
            "a zero-output turn must project exactly one synthetic notice entry: {notices:?}"
        );
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("done"),
            "the empty turn must still end Done: {detail}"
        );
    }

    /// 慢响应触发停滞自愈（close-acceptance-blind-spots 1.3）：slow 桩先静默
    /// `--delay-ms` 毫秒（静默期照常应答驱动探针——活着但对引擎沉默），delay
    /// 大于 `[dispatch] turn_stall_timeout` 时看门狗强制收尾：投影出现「回合停滞
    /// 被强制收尾」error 条目、会话到 Done，core.log 留 TurnStalled warn。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn slow_scenario_delay_trips_the_stall_watchdog() {
        let sb = Sandbox::new("testsuite_e2e", "fake-slow-stall");
        sb.set_turn_stall_timeout(2);
        sb.append_acp_args(&["--scenario", "slow", "--delay-ms", "9000"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "take your time", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let hint = sb.path.clone();

        // 看门狗收尾：transcript 就地点名收尾原因，会话终态 Done。
        wait_for(
            "watchdog to settle the slow turn",
            Duration::from_secs(30),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let settled = v["entries"].as_array().is_some_and(|entries| {
                            entries.iter().any(|e| {
                                e["element_type"].as_str() == Some("error")
                                    && e["content"]
                                        .as_str()
                                        .is_some_and(|c| c.contains("回合停滞被强制收尾"))
                            })
                        });
                        let done = v["status_slug"].as_str() == Some("done");
                        (settled && done).then_some(v)
                    })
                }
            },
        )
        .await;

        // 通知事实可达：core.log 的 TurnStalled warn（与 stalled_turn 用例同源）。
        wait_log_contains(
            "core.log to carry the stall warning",
            &sb.core_log,
            &["turn stalled"],
        )
        .await;
    }

    /// 错误响应场景（close-acceptance-blind-spots 1.3；own-sebas-agent 5.2 改指
    /// 内核 + `test/error`）：上游 5xx 在转录里如实呈现为一条可见失败行
    /// （`⚠ HTTP 500 …`，保留 `api_error` 正文），回合落终态 failed，绝不静默。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn error_scenario_projects_an_error_entry() {
        let (sb, _core) = spawn_sebas_fake_stack("test-model-error-projection").await;
        let cli = http_client();
        let mut ws = ws_subscribe(&sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        let key =
            sebas_create_session(&cli, &sb, &project_id, "explode please", Some("test/error"))
                .await;
        let _turn = drive_sebas_turn(&mut ws, &key, Duration::from_secs(45)).await;

        let entries = wait_entry_containing(&cli, &sb, &key, "HTTP 500").await;
        let report = entries
            .iter()
            .map(|(_, c)| c.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            entries
                .iter()
                .any(|(t, c)| t == "markdown" && c.starts_with("⚠ ") && c.contains("HTTP 500")),
            "the upstream error must land as a visible failure line: {entries:?}"
        );
        assert!(
            report.contains("api_error"),
            "the upstream error body is preserved: {report}"
        );
        let detail: serde_json::Value = cli
            .get(format!("{}/api/sessions/{key}", sb.webui_url()))
            .send()
            .await
            .expect("session detail")
            .json()
            .await
            .expect("detail json");
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("failed"),
            "the failed turn settles failed: {detail}"
        );
    }

    /// 场景参数错误路径（close-acceptance-blind-spots 1.4 的进程级半边）：未知
    /// `--scenario` 值在桩解析期 exit(2)——子进程秒退，driver/manager 以终态
    /// 错误如实上报（投影 error 条目、会话 failed），绝不停在「握手成功后永远
    /// 沉默」的假绿形态。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn unknown_scenario_arg_fails_the_turn_loudly() {
        let sb = Sandbox::new("testsuite_e2e", "fake-unknown-scenario");
        sb.append_acp_args(&["--scenario", "no-such-scenario"]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id.clone(), "prompt": "hello", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        let hint = sb.path.clone();

        wait_for(
            "the dead-stub turn to surface a terminal error",
            Duration::from_secs(45),
            &hint,
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        let errored = v["entries"].as_array().is_some_and(|entries| {
                            entries
                                .iter()
                                .any(|e| e["element_type"].as_str() == Some("error"))
                        });
                        let failed = v["status_slug"].as_str() == Some("failed");
                        (errored && failed).then_some(v)
                    })
                }
            },
        )
        .await;
    }

    // ── add-acp-stream-approval-journeys：ACP 桩 `parallel` 剧本的进程级旅程 ──
    //
    // 「并行审批」的驱动侧契约（桩的 wire 形态 + 驱动的泊车/决策路由）。全程经
    // webui 用户面（HTTP API：创建会话 / 读泊车审批 / 应答决定）驱动，不读内核
    // 内部状态；子进程是 ACP 桩（fake-acp-agent），零真实上游外呼。
    //
    // 桩的 `parallel` 剧本在同一条 `session/prompt` 应答里**连续**发两个
    // `session/request_permission`（`tc-par-<n>` / `tc-par-<n+1>`），驱动因此
    // 同时泊两条、同一读模型快照同时列出两条；决定按 request_id/tool_call_id
    // 路由，与应答次序无关——`parallel_scenario_reverse_order_answers_route_to_their_own_tool`
    // 据此把「倒序应答各归其位」钉进进程级。本组用例断言「两个 request_id
    // 各自独立泊车与决策、推进、终态正确」。

    /// 驱动一个 `parallel` 回合：按 `decisions`（工具名 → 决定）逐一「等新泊车 →
    /// 应答」。工具名匹配（而非泊车次序）保证即使 SDK 未来放开并发、或两条回调
    /// 的调度顺序反转，每个决定仍路由到正确的工具上。
    async fn drive_parallel_turn(
        cli: &reqwest::Client,
        sb: &Sandbox,
        key: &str,
        decisions: &[(&str, &str)],
    ) -> (Vec<serde_json::Value>, serde_json::Value) {
        let mut seen: Vec<String> = Vec::new();
        let mut notices: Vec<serde_json::Value> = Vec::new();
        for i in 0..decisions.len() {
            let url = format!("{}/api/sessions/{key}/approvals", sb.webui_url());
            let seen_snapshot = seen.clone();
            let notice = wait_for(
                &format!("parked parallel approval #{}", i + 1),
                Duration::from_secs(30),
                &sb.path,
                {
                    let cli = cli.clone();
                    let url = url.clone();
                    move || {
                        let cli = cli.clone();
                        let url = url.clone();
                        let seen = seen_snapshot.clone();
                        Box::pin(async move {
                            let v = cli
                                .get(&url)
                                .send()
                                .await
                                .ok()?
                                .json::<serde_json::Value>()
                                .await
                                .ok()?;
                            let approvals = v["approvals"].as_array()?;
                            approvals
                                .iter()
                                .find(|a| {
                                    let rid = a["request_id"].as_str().unwrap_or("");
                                    !rid.is_empty() && !seen.iter().any(|s| s == rid)
                                })
                                .cloned()
                        })
                    }
                },
            )
            .await;
            let request_id = notice["request_id"]
                .as_str()
                .expect("request_id")
                .to_string();
            let tool_name = notice["tool_name"].as_str().unwrap_or("").to_string();
            let (_, decision) = decisions
                .iter()
                .find(|(tool, _)| *tool == tool_name)
                .unwrap_or_else(|| panic!("no decision for parked tool {tool_name}: {notice}"));
            let (status, body) = post_json(
                cli,
                &format!("{}/api/permissions/{request_id}/answer", sb.webui_url()),
                serde_json::json!({ "decision": { "decision": decision } }),
            )
            .await
            .unwrap_or_else(|e| panic!("answer parked approval {request_id}: {e}"));
            assert_eq!(status, 200, "answer {request_id} must be delivered: {body}");
            seen.push(request_id);
            notices.push(notice);
        }
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(cli, sb, &detail_url).await;
        let (_status, detail) = get_json_status(cli, &detail_url)
            .await
            .expect("session detail");
        (notices, detail)
    }

    /// 转录形状（id/时间戳除外）：`kind|element_type|content|title` 的有序序列 +
    /// 终态 slug。确定性复核（2.2）以它为两跑的比对口径。
    async fn parallel_turn_shape(
        cli: &reqwest::Client,
        sb: &Sandbox,
        project_id: &str,
        tag: &str,
    ) -> (Vec<String>, String) {
        let (status, body) = post_json(
        cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id, "prompt": "parallel", "agent": "claude" }),
    )
    .await
    .unwrap_or_else(|e| panic!("create {tag}: {e}"));
        assert_eq!(status, 201, "create {tag}: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let (_notices, detail) = drive_parallel_turn(
            cli,
            sb,
            &key,
            &[("Bash", "allow_once"), ("Read", "allow_once")],
        )
        .await;
        let shape = detail["entries"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|e| {
                format!(
                    "{}|{}|{}|{}",
                    e["kind"].as_str().unwrap_or(""),
                    e["element_type"].as_str().unwrap_or(""),
                    e["content"].as_str().unwrap_or(""),
                    e["title"].as_str().unwrap_or("")
                )
            })
            .collect();
        (
            shape,
            detail["status_slug"].as_str().unwrap_or("").to_string(),
        )
    }

    /// add-acp-stream-approval-journeys 2.1（spec「并行权限环 journey 全绿」；
    /// own-sebas-agent 5.2 改指通用 ACP 方言）：`parallel` 触发词会话提交一
    /// 回合——stub 在一个回合里连发两个工具调用与两条
    /// `session/request_permission`，驱动侧两个审批请求各自独立泊车（两个
    /// 不同 request_id，各自点名自己的工具与参数）、经 webui 读模型逐一应答后
    /// 回合推进至 Done，两条工具结果如实呈现。journal 单独钉死桩侧的 wire
    /// 契约：两条 `session/request_permission` 行在**任何
    /// `permission_decision` 回来之前**就已写完（第二个发出时第一个仍待批）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn parallel_scenario_parks_each_approval_and_settles_the_turn() {
        let sb = Sandbox::new("testsuite_e2e", "fake-parallel");
        let journal = sb.path.join("fake-acp-agent-journal.jsonl");
        sb.append_acp_args(&["--journal", &support::forward_slash(&journal)]);
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id, "prompt": "parallel", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();

        let (notices, detail) = drive_parallel_turn(
            &cli,
            &sb,
            &key,
            &[("Bash", "allow_once"), ("Read", "allow_once")],
        )
        .await;

        // 两个审批请求各自独立泊车：两个不同 request_id，各自点名自己的工具/参数。
        assert_eq!(notices.len(), 2, "both approvals must park: {notices:?}");
        let ids: Vec<&str> = notices
            .iter()
            .filter_map(|n| n["request_id"].as_str())
            .collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1], "each request must carry its own request_id");
        let by_tool = |tool: &str| {
            notices
                .iter()
                .find(|n| n["tool_name"] == tool)
                .unwrap_or_else(|| panic!("no parked {tool}: {notices:?}"))
        };
        assert_eq!(by_tool("Bash")["args"]["command"], "echo first");
        assert_eq!(
            by_tool("Read")["args"]["file_path"],
            "/tmp/fake-parallel.txt"
        );

        // 转录：两条工具结果如实呈现，各自与自己的工具配对。
        let entries = detail["entries"].as_array().cloned().unwrap_or_default();
        let has_tool_result = |tool: &str, result: &str| {
            entries.iter().any(|e| {
                e["element_type"].as_str() == Some("tool")
                    && e["content"]
                        .as_str()
                        .is_some_and(|c| c.contains(&format!("✓ **{tool}**")) && c.contains(result))
            })
        };
        assert!(
            has_tool_result("Bash", "Bash ok"),
            "Bash result: {entries:?}"
        );
        assert!(
            has_tool_result("Read", "Read ok"),
            "Read result: {entries:?}"
        );
        assert!(
            entries.iter().any(|e| {
                e["element_type"].as_str() == Some("markdown")
                    && e["content"].as_str() == Some("parallel tools finished")
            }),
            "post-loop text must close the turn: {entries:?}"
        );
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("done"),
            "turn must settle Done: {detail}"
        );

        // 桩的 wire 契约（journal 为据）：两条 `session/request_permission`
        // 行先写完（并发在飞），随后才是两条 `permission_decision`。
        let lines = read_jsonl(&journal);
        assert!(
            !lines.is_empty(),
            "stub journal must have lines: {}",
            journal.display()
        );
        let perm_idx: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l["method"].as_str() == Some("session/request_permission"))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(
            perm_idx.len(),
            2,
            "exactly two permission requests: {lines:?}"
        );
        let first_decision = lines
            .iter()
            .position(|l| l["method"].as_str() == Some("permission_decision"))
            .expect("a decision must be journaled");
        assert!(
            perm_idx[1] < first_decision,
            "the second request must be on the wire while the first is still undecided: {lines:?}"
        );
        let perm_ids: Vec<&str> = lines
            .iter()
            .filter(|l| l["method"].as_str() == Some("session/request_permission"))
            .filter_map(|l| l["request_id"].as_str())
            .collect();
        assert_ne!(
            perm_ids[0], perm_ids[1],
            "the two requests need distinct session-unique ids"
        );
        assert!(
            perm_ids.iter().all(|i| i.starts_with("tc-par-")),
            "parallel ids follow the ACP session-unique contract: {perm_ids:?}"
        );
        let perm_tools: Vec<&str> = lines
            .iter()
            .filter(|l| l["method"].as_str() == Some("session/request_permission"))
            .filter_map(|l| l["tool_name"].as_str())
            .collect();
        assert!(
            perm_tools.contains(&"Bash") && perm_tools.contains(&"Read"),
            "each request names its own tool: {perm_tools:?}"
        );
        let perm_args: Vec<&serde_json::Value> = lines
            .iter()
            .filter(|l| l["method"].as_str() == Some("session/request_permission"))
            .map(|l| &l["args"])
            .collect();
        assert!(
            perm_args
                .iter()
                .any(|a| a["command"].as_str() == Some("echo first"))
                && perm_args
                    .iter()
                    .any(|a| a["file_path"].as_str() == Some("/tmp/fake-parallel.txt")),
            "each request carries its own args: {perm_args:?}"
        );
        let decisions: Vec<&str> = lines
            .iter()
            .filter(|l| l["method"].as_str() == Some("permission_decision"))
            .filter_map(|l| l["decision"].as_str())
            .collect();
        assert_eq!(
            decisions,
            vec!["allow", "allow"],
            "both decisions are journaled as allow: {lines:?}"
        );
        let results: Vec<(&str, &str)> = lines
            .iter()
            .filter(|l| l["method"].as_str() == Some("tool_result"))
            .filter_map(|l| {
                Some((
                    l["tool_call_id"].as_str()?,
                    l["text"].as_str().unwrap_or_default(),
                ))
            })
            .collect();
        assert_eq!(results.len(), 2, "two tool results: {lines:?}");
        assert!(
            results.iter().any(|(_, text)| *text == "Bash ok")
                && results.iter().any(|(_, text)| *text == "Read ok"),
            "each tool result belongs to its own tool: {results:?}"
        );

        // 零真实上游外呼：回合由桩驱动（沙箱里没有 router/上游）；journal 里
        // 记到了 `parallel` 触发词这一操作者输入。
        assert!(
            lines.iter().any(|l| {
                l["method"].as_str() == Some("session/prompt")
                    && l["prompt"].as_str() == Some("parallel")
            }),
            "the `parallel` trigger word must be recorded in the journal: {lines:?}"
        );
    }

    /// add-acp-stream-approval-journeys 1.2（spec「决定组合逐请求生效」）：
    /// allow/allow、allow/deny、deny/deny 三种组合下，每个 tool_use 的 tool_result
    /// 与其自身收到的决定一致、互不影响；deny 不阻止另一工具的执行与回合收尾。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn parallel_scenario_decision_combinations_map_to_their_own_tool() {
        let sb = Sandbox::new("testsuite_e2e", "fake-parallel-decisions");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        for (combo, (bash_decision, read_decision)) in [
            ("allow/allow", ("allow_once", "allow_once")),
            ("allow/deny", ("allow_once", "deny")),
            ("deny/deny", ("deny", "deny")),
        ] {
            let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "parallel", "agent": "claude" }),
        )
        .await
        .unwrap_or_else(|e| panic!("create session ({combo}): {e}"));
            assert_eq!(status, 201, "create session ({combo}): {body}");
            let key = body["key"].as_str().expect("key").to_string();

            let (notices, detail) = drive_parallel_turn(
                &cli,
                &sb,
                &key,
                &[("Bash", bash_decision), ("Read", read_decision)],
            )
            .await;
            assert_eq!(notices.len(), 2, "{combo}: both tools must park");
            assert_eq!(
                detail["status_slug"].as_str(),
                Some("done"),
                "{combo}: the turn must still settle after a deny"
            );

            let entries = detail["entries"].as_array().cloned().unwrap_or_default();
            let tool_result = |tool: &str| -> String {
                entries
                    .iter()
                    .filter(|e| e["element_type"].as_str() == Some("tool"))
                    .filter_map(|e| e["content"].as_str())
                    .find(|c| c.starts_with(&format!("✓ **{tool}**")))
                    .unwrap_or_else(|| panic!("{combo}: no tool_result for {tool}: {entries:?}"))
                    .to_string()
            };
            let want_bash = if bash_decision == "allow_once" {
                "Bash ok"
            } else {
                "denied by fake"
            };
            let want_read = if read_decision == "allow_once" {
                "Read ok"
            } else {
                "denied by fake"
            };
            let bash_entry = tool_result("Bash");
            let read_entry = tool_result("Read");
            assert!(
                bash_entry.contains(want_bash),
                "{combo}: Bash result must follow Bash's own decision: {bash_entry}"
            );
            assert!(
                read_entry.contains(want_read),
                "{combo}: Read result must follow Read's own decision: {read_entry}"
            );
            // deny 不阻止另一工具的执行，也不阻止回合收尾（环后正文在场）。
            assert!(
                entries
                    .iter()
                    .any(|e| e["content"].as_str() == Some("parallel tools finished")),
                "{combo}: a deny must not stop the other tool or the turn close: {entries:?}"
            );
        }
    }

    /// add-acp-stream-approval-journeys 2.2（spec「重复执行旅程断言转录形状与终态
    /// 一致」）：同一 journey 在同一沙箱内跑两次（各自独立会话），除 id/时间戳外
    /// 转录形状与终态 slug 必须逐条一致——并发泊车/乱序决定的实现若有非确定性
    /// 抖动（条目顺序、重复/丢段），这里当场爆。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn parallel_scenario_transcript_shape_is_deterministic_across_runs() {
        let sb = Sandbox::new("testsuite_e2e", "fake-parallel-determinism");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        let (first, first_slug) = parallel_turn_shape(&cli, &sb, &project_id, "first run").await;
        let (second, second_slug) = parallel_turn_shape(&cli, &sb, &project_id, "second run").await;
        assert_eq!(first_slug, "done", "first run must settle Done");
        assert_eq!(second_slug, "done", "second run must settle Done");
        assert!(!first.is_empty(), "the transcript shape must not be empty");
        assert_eq!(
            first, second,
            "the same parallel journey must produce an identical transcript shape (ids/timestamps aside)"
        );
    }

    /// fix-parallel-approval-routing：并行泊车**同一快照共存** + **倒序应答**各归
    /// 其位。既有 journey（`drive_parallel_turn`）按读模型枚举序逐一应答——「同一
    /// 读模型快照同时列出两条」「先答枚举序靠后的」从未在进程级钉过；vendor D-C5
    /// 补丁放开并发 hook 后两条同时在飞是常态，倒序应答正是原始缺陷（按待批队列
    /// 序隐式配对）的最小复现形态。前端乱序合并/显示序由浏览器套件与单测守护，
    /// 本用例钉的是 webui 应答端点 → core → dispatch → hook 回填的全链路由：
    /// 每个决定只认 request_id，与应答顺序无关。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn parallel_scenario_reverse_order_answers_route_to_their_own_tool() {
        let sb = Sandbox::new("testsuite_e2e", "fake-parallel-reverse");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
        &cli,
        &format!("{}/api/sessions", sb.webui_url()),
        serde_json::json!({ "project_id": project_id, "prompt": "parallel", "agent": "claude" }),
    )
    .await
    .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();

        // 两条**同时**泊车：读模型的一个快照里同时列出（乱序决策的先决条件——
        // 旧 journey 逐一找「未见过的」一条，从未断言共存）。
        let approvals_url = format!("{}/api/sessions/{key}/approvals", sb.webui_url());
        let both = wait_for(
            "both parallel approvals parked in one snapshot",
            Duration::from_secs(30),
            &sb.path,
            {
                let cli = cli.clone();
                let approvals_url = approvals_url.clone();
                move || {
                    let cli = cli.clone();
                    let approvals_url = approvals_url.clone();
                    Box::pin(async move {
                        let v = cli
                            .get(&approvals_url)
                            .send()
                            .await
                            .ok()?
                            .json::<serde_json::Value>()
                            .await
                            .ok()?;
                        let approvals = v["approvals"].as_array()?;
                        (approvals.len() == 2).then(|| approvals.clone())
                    })
                }
            },
        )
        .await;
        assert_eq!(
            both.len(),
            2,
            "both approvals must be listed together: {both:?}"
        );
        let ids: Vec<&str> = both
            .iter()
            .map(|n| n["request_id"].as_str().unwrap_or(""))
            .collect();
        assert_ne!(ids[0], ids[1], "each request carries its own request_id");
        // 读模型枚举序 = request_id 字典序（与前端显示序同一键，倒序应答的参照）。
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(
            ids, sorted,
            "the read model enumerates by request_id lexicographic: {both:?}"
        );
        let by_tool = |tool: &str| {
            both.iter()
                .find(|n| n["tool_name"] == tool)
                .unwrap_or_else(|| panic!("no parked {tool}: {both:?}"))
        };
        assert_eq!(by_tool("Bash")["args"]["command"], "echo first");
        assert_eq!(
            by_tool("Read")["args"]["file_path"],
            "/tmp/fake-parallel.txt"
        );
        let bash_id = by_tool("Bash")["request_id"]
            .as_str()
            .expect("bash request_id")
            .to_string();
        let read_id = by_tool("Read")["request_id"]
            .as_str()
            .expect("read request_id")
            .to_string();

        // 倒序应答：先答枚举序靠后的（Read → deny），再答靠前的（Bash → allow）。
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/permissions/{read_id}/answer", sb.webui_url()),
            serde_json::json!({ "decision": { "decision": "deny" } }),
        )
        .await
        .unwrap_or_else(|e| panic!("answer {read_id}: {e}"));
        assert_eq!(st, 200, "deny {read_id} must be delivered: {b}");
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/permissions/{bash_id}/answer", sb.webui_url()),
            serde_json::json!({ "decision": { "decision": "allow_once" } }),
        )
        .await
        .unwrap_or_else(|e| panic!("answer {bash_id}: {e}"));
        assert_eq!(st, 200, "allow {bash_id} must be delivered: {b}");

        // 回合收敛，结果各归其位：Bash 被执行（自己的 allow），Read 被拒（自己的
        // deny）——互换（按队列序配对的原始缺陷）在这里当场爆。
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("session detail");
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("done"),
            "turn must settle after the reversed answers: {detail}"
        );
        let entries = detail["entries"].as_array().cloned().unwrap_or_default();
        let tool_result = |tool: &str| -> String {
            entries
                .iter()
                .filter(|e| e["element_type"].as_str() == Some("tool"))
                .filter_map(|e| e["content"].as_str())
                .find(|c| c.starts_with(&format!("✓ **{tool}**")))
                .unwrap_or_else(|| panic!("no tool_result for {tool}: {entries:?}"))
                .to_string()
        };
        let bash_entry = tool_result("Bash");
        let read_entry = tool_result("Read");
        assert!(
            bash_entry.contains("Bash ok"),
            "Bash must follow ITS OWN allow despite the reversed answer order: {bash_entry}"
        );
        assert!(
            read_entry.contains("denied by fake"),
            "Read must follow ITS OWN deny despite the reversed answer order: {read_entry}"
        );
        assert!(
            entries
                .iter()
                .any(|e| e["content"].as_str() == Some("parallel tools finished")),
            "the reversed answer order must not stop the turn close: {entries:?}"
        );
    }

    /// fix-webui-qa-round6 1.1（permission-flow「每一轮工具环的审批请求都到达审批
    /// 面」/「第二轮审批不丢（进程级）」）：同一 ACP 会话两轮 `perm`——
    /// 首轮经读模型应答 allow_once 落定后，第二轮 `perm` 的待批**必须**再次出现
    /// 在 approvals 读模型并可用同一面应答。回归钉：审批注册在「上一轮已有决策」
    /// 后失效（第二轮 hook_callback 不再登记、读模型空表、回合永久 Waiting 仅
    /// cancel 可解困）在这里当场爆。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn second_turn_permission_request_still_parks_and_is_decidable() {
        let sb = Sandbox::new("testsuite_e2e", "fake-perm-second-turn");
        let journal = sb.path.join("fake-acp-agent-journal.jsonl");
        sb.append_acp_args(&["--journal", &support::forward_slash(&journal)]);
        let cli = http_client();
        let _core = sb.spawn_core_extra(&[("RUST_LOG", "debug")]);
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "perm", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let approvals_url = format!("{}/api/sessions/{key}/approvals", sb.webui_url());
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 读模型行的取数器（review 补口）：待批行必须携带**完整语义**——
        // request_id 之外还有 tool_name 与 args，审批卡的面就是从这行渲染的；
        // 只断言 id 会让「行退化成裸 id」这类回归漏网。
        let parked_row_of = {
            let cli = cli.clone();
            let approvals_url = approvals_url.clone();
            move || {
                let cli = cli.clone();
                let approvals_url = approvals_url.clone();
                Box::pin(async move {
                    let v = cli
                        .get(&approvals_url)
                        .send()
                        .await
                        .ok()?
                        .json::<serde_json::Value>()
                        .await
                        .ok()?;
                    let approvals = v["approvals"].as_array()?;
                    // 恰一条：已决的首轮请求不得以任何形态残留读模型
                    // （墓碑留在决策侧，读模型只列**当前泊车**）。
                    (approvals.len() == 1).then(|| approvals[0].clone())
                })
            }
        };
        let assert_perm_row = |row: &serde_json::Value, turn: usize| {
            assert_eq!(
                row["tool_name"].as_str(),
                Some("Bash"),
                "turn {turn}: read-model row must name the gated tool: {row}"
            );
            let args = row["args"].to_string();
            assert!(
                args.contains("rm -rf"),
                "turn {turn}: read-model row must carry the gated call's args: {row}"
            );
        };

        // 首轮：待批出现 → allow_once → 回合落定（既有合同，照常工作）。
        let first_row = wait_for(
            "first perm approval parked",
            Duration::from_secs(30),
            &sb.path,
            {
                let parked_row_of = parked_row_of.clone();
                move || {
                    let parked_row_of = parked_row_of.clone();
                    Box::pin(async move { parked_row_of().await })
                }
            },
        )
        .await;
        let first_id = first_row["request_id"]
            .as_str()
            .expect("first request_id")
            .to_string();
        assert_perm_row(&first_row, 1);
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/permissions/{}/answer", sb.webui_url(), first_id),
            serde_json::json!({ "decision": { "decision": "allow_once" } }),
        )
        .await
        .expect("answer first approval");
        assert_eq!(st, 200, "first answer delivered: {b}");
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 第二轮：同会话再发一次 `perm`。待批必须再次出现在读模型——这是本
        // journey 的核心断言（修复前：返回空数组，回合停在 Waiting）。
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "perm" }),
        )
        .await
        .expect("send second perm");
        assert_eq!(st, 200, "second perm accepted: {b}");

        let second_row = wait_for(
            "second perm approval parked",
            Duration::from_secs(30),
            &sb.path,
            {
                let parked_row_of = parked_row_of.clone();
                let first_id = first_id.clone();
                move || {
                    let parked_row_of = parked_row_of.clone();
                    let first_id = first_id.clone();
                    Box::pin(async move {
                        let row = parked_row_of().await?;
                        // fix-webui-qa-round6 1.2：第二轮的 request_id 必须是**新的
                        // 一个**。ACP 契约要求 tool_call_id 在会话内唯一（stub 自
                        // 3f42eb1 起按会话内单调序号发 `tc-<n>`），同 key 撞已决
                        // 墓碑的旧缺陷在此当场爆。
                        let id = row["request_id"].as_str()?;
                        (id != first_id).then_some(row)
                    })
                }
            },
        )
        .await;
        let second_id = second_row["request_id"]
            .as_str()
            .expect("second request_id")
            .to_string();
        assert_perm_row(&second_row, 2);

        // 泊车可观察面的另一半（spec：read model + rail waiting badge）：第二轮
        // 等待期间，会话行的状态词必须是 waiting（rail 行首圆点 + 「等待」徽标
        // 都由它驱动）——「泊车了但看起来在跑/已完成」同为 violation。
        let rows_url = format!("{}/api/sessions", sb.webui_url());
        let parked_slug = wait_for(
            "parked second turn to project the waiting slug",
            Duration::from_secs(15),
            &sb.path,
            {
                let cli = cli.clone();
                let rows_url = rows_url.clone();
                let key = key.clone();
                move || {
                    let cli = cli.clone();
                    let rows_url = rows_url.clone();
                    let key = key.clone();
                    Box::pin(async move {
                        let v = cli
                            .get(&rows_url)
                            .send()
                            .await
                            .ok()?
                            .json::<serde_json::Value>()
                            .await
                            .ok()?;
                        v["recent_sessions"]
                        .as_array()?
                        .iter()
                        .find(|r| r["encoded_key"].as_str() == Some(key.as_str()))?
                        ["status_slug"]
                        .as_str()
                        .map(str::to_string)
                    })
                }
            },
        )
        .await;
        assert_eq!(
            parked_slug, "waiting",
            "a parked approval turn must be observable as waiting on the rail row"
        );

        // 同一面可决策：allow_once → 泊住的 hook 复活 → 回合落定 + 环后正文。
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/permissions/{}/answer", sb.webui_url(), second_id),
            serde_json::json!({ "decision": { "decision": "allow_once" } }),
        )
        .await
        .expect("answer second approval");
        assert_eq!(st, 200, "second answer delivered: {b}");
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("session detail");
        let entries = detail["entries"].as_array().cloned().unwrap_or_default();
        let perm_done = entries
            .iter()
            .filter(|e| e["element_type"].as_str() == Some("tool"))
            .filter_map(|e| e["content"].as_str())
            .filter(|c| c.contains("✓ **Bash**"))
            .count();
        assert!(
            perm_done >= 2,
            "both perm turns must have executed their tool after their own allow: {entries:?}"
        );
    }

    /// 直读沙箱 projects.db 里某会话的 checkpoint 行（杀前屏障与快照内容断言的
    /// 数据源）。**只读连接**：core 的单写 actor 在权，`open_and_sync` 的版本键
    /// 写入会撞「database is locked」；表已由 core 建好，纯 SELECT 无需同步。
    fn checkpoint_row_of(
        db: &std::path::Path,
        session_id: &str,
    ) -> Option<sebas_models::checkpoint::SessionCheckpointRow> {
        use sebas_db::record::Record;
        let conn =
            rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap_or_else(|e| panic!("open sandbox projects.db read-only: {e}"));
        let mut stmt = conn
            .prepare_cached(&format!(
                "SELECT {} FROM session_checkpoints WHERE session_id = ?1",
                sebas_models::checkpoint::SessionCheckpointRow::COLUMNS.join(", ")
            ))
            .expect("prepare checkpoint select");
        stmt.query_row([session_id], |row| {
            sebas_models::checkpoint::SessionCheckpointRow::from_row(row)
        })
        .ok()
    }

    /// fix-webui-qa-round9 1.4（session-transcript-durability，进程级）：ACP
    /// `perm` 泊车审批中**强杀** core（无任何优雅退出路径参与——support 的树杀
    /// 包装：Windows `taskkill /T /F`、unix SIGKILL 进程组，子进程随树同死）→
    /// 按原参数重启 → 三面状态自 checkpoint 回放：转录恢复、会话级 usage 如实
    /// 保持「未上报」（通用 ACP 无 token 上报，null 绝不以 0 冒充）、待批审批
    /// 在读模型恢复呈现且可决定、决定送达（core.log 留痕行出现 + 泊车登记解除）。
    ///
    /// 已知语义按实际断言（截断诚实，不为「走完回合」伪造前提）：原回合的
    /// tool_result 因 ACP 子进程已死不可达——决定被接受并留痕，但转录**不**
    /// 出现 `perm done` / `denied by fake`；回合的最终归场（停滞收尾 / 人工
    /// 关闭）不在本用例预算内。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn parked_approval_transcript_and_usage_survive_a_hard_kill_restart() {
        let sb = Sandbox::new("testsuite_e2e", "perm-hard-kill-restart");
        let cli = http_client();
        let core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;

        // 1) 首轮 "hello" 完整走完。通用 ACP 不上报 token 用量：快照 usage
        //    是 null（「未上报」），重启后回放也保持这一语义。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({ "project_id": project_id, "prompt": "hello", "agent": "claude" }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_, done) = get_json_status(&cli, &detail_url)
            .await
            .expect("detail before the kill");
        let session_id = done["session_id"]
            .as_str()
            .expect("active session carries a routing id (= checkpoint row key)")
            .to_string();
        assert!(
            done["usage"].is_null(),
            "a generic ACP turn reports no usage (未上报, never 0): {done}"
        );

        // 2) 第二轮 "perm"：泊车出现在审批读模型（完整语义行）。
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "perm" }),
        )
        .await
        .expect("send perm");
        assert_eq!(st, 200, "perm accepted: {b}");
        let approvals_url = format!("{}/api/sessions/{key}/approvals", sb.webui_url());
        let approvals_of = {
            let cli = cli.clone();
            let approvals_url = approvals_url.clone();
            move || {
                let cli = cli.clone();
                let approvals_url = approvals_url.clone();
                Box::pin(async move {
                    let v = cli
                        .get(&approvals_url)
                        .send()
                        .await
                        .ok()?
                        .json::<serde_json::Value>()
                        .await
                        .ok()?;
                    v["approvals"].as_array().cloned()
                })
            }
        };
        let parked = wait_for(
            "perm approval parked before the kill",
            Duration::from_secs(30),
            &sb.path,
            {
                let approvals_of = approvals_of.clone();
                move || {
                    let approvals_of = approvals_of.clone();
                    Box::pin(async move {
                        let approvals = approvals_of().await?;
                        (approvals.len() == 1).then(|| approvals[0].clone())
                    })
                }
            },
        )
        .await;
        let request_id = parked["request_id"]
            .as_str()
            .expect("parked request_id")
            .to_string();
        assert_eq!(parked["tool_name"].as_str(), Some("Bash"), "{parked}");

        // 3) 杀前屏障：泊车进入的事件驱动 checkpoint 已**提交**进 projects.db，
        //    且快照携带泊车登记与转录。强杀没有优雅路径——行不在就杀，恢复
        //    断言全靠运气，这里钉死顺序。行内容原样留存：重启后的恢复断言以
        //    「回放 == 行」为契约（usage 投影按行的 usage_reported 门控推导，
        //    不钉死具体数值——见下方已知语义备注）。
        let projects_db = sb.path.join("projects.db");
        let checkpoint = wait_for(
            "the parked session's checkpoint row to commit before the kill",
            Duration::from_secs(15),
            &sb.path,
            {
                let projects_db = projects_db.clone();
                let session_id = session_id.clone();
                let request_id = request_id.clone();
                move || {
                    let projects_db = projects_db.clone();
                    let session_id = session_id.clone();
                    let request_id = request_id.clone();
                    Box::pin(async move {
                        let row = checkpoint_row_of(&projects_db, &session_id)?;
                        (row.parked_json.contains(&request_id) && !row.transcript_json.is_empty())
                            .then_some(row)
                    })
                }
            },
        )
        .await;
        // 已知语义（实现者注明 + 本次实测核实）：每轮开轮 emit_turn_card 会重置
        // 卡态（usage_total/usage_reported 归零），第二轮泊车中的即时 checkpoint
        // 如实记录「未上报」——首轮已上报的 {100,10} 不在快照里。重启后恢复以
        // 行为准（未上报 → detail usage null），本用例按此实际语义断言；
        // 「usage 非未上报」跨轮保留是上报的缺口，见 review 报告。
        let expect_usage_reported = checkpoint.usage_reported;

        // 4) 强杀 core（ACP 桩子进程随树同死——tool_result 从此不可达）。
        let pid = core.id().expect("core pid");
        support::kill_tree(pid);

        // 5) 按原参数重启（同 config、同 env 装配）。
        let _core2 = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 6) 回放留痕：重启后的 core.log 出现完成行（restored=1：恰好该会话）。
        wait_log_contains(
            "checkpoint replay completion line in the restarted core log",
            &sb.core_log,
            &["session checkpoint 回放完成", "restored=1"],
        )
        .await;

        // 7) 转录 + usage 恢复：detail 带首轮完整往返；usage 投影与 checkpoint
        //    行一致（已上报 → {in,out}；未上报 → null，「不以 0 冒充」）。
        let expected_usage = if expect_usage_reported {
            serde_json::json!({
                "total_input": checkpoint.usage_in,
                "total_output": checkpoint.usage_out,
            })
        } else {
            serde_json::Value::Null
        };
        let restored = wait_for(
            "transcript and usage to replay from the checkpoint",
            Duration::from_secs(30),
            &sb.path,
            {
                let cli = cli.clone();
                let detail_url = detail_url.clone();
                move || {
                    let cli = cli.clone();
                    let detail_url = detail_url.clone();
                    let expected_usage = expected_usage.clone();
                    Box::pin(async move {
                        let v = cli
                            .get(&detail_url)
                            .send()
                            .await
                            .ok()?
                            .json::<serde_json::Value>()
                            .await
                            .ok()?;
                        let text = v["entries"]
                            .as_array()?
                            .iter()
                            .filter_map(|e| e["content"].as_str())
                            .collect::<Vec<_>>()
                            .join("");
                        let usage = &v["usage"];
                        // own-sebas-agent 5.2：stub 的默认答复是 `echo:<session_id>`。
                        (text.contains("hello")
                            && text.contains("echo:")
                            && *usage == expected_usage)
                            .then_some(v)
                    })
                }
            },
        )
        .await;
        assert_eq!(
            restored["status_slug"].as_str(),
            Some("dormant"),
            "restored session is Dormant (no ACP child revival): {restored}"
        );

        // 8) 待批审批恢复呈现：同一 request_id 重新列在读模型（完整语义行，
        //    审查卡的面即数据源）。
        let restored_row = wait_for(
            "the replayed approval to re-enter the read model",
            Duration::from_secs(20),
            &sb.path,
            {
                let approvals_of = approvals_of.clone();
                let request_id = request_id.clone();
                move || {
                    let approvals_of = approvals_of.clone();
                    let request_id = request_id.clone();
                    Box::pin(async move {
                        approvals_of()
                            .await?
                            .into_iter()
                            .find(|row| row["request_id"].as_str() == Some(request_id.as_str()))
                    })
                }
            },
        )
        .await;
        assert_eq!(restored_row["tool_name"].as_str(), Some("Bash"));
        assert_eq!(
            restored_row["args"]["command"].as_str(),
            Some("rm -rf /"),
            "replayed row must carry the gated call's args: {restored_row}"
        );

        // 9) 决定送达：deny → 200；core.log 留痕行（request_id + 决定 + 会话）；
        //    泊车登记解除（读模型清空）。
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/permissions/{request_id}/answer", sb.webui_url()),
            serde_json::json!({ "decision": { "decision": "deny" } }),
        )
        .await
        .expect("answer the restored approval");
        assert_eq!(st, 200, "restored approval must be decidable: {b}");
        wait_log_contains(
            "core answer trace line for the replayed request",
            &sb.core_log,
            &[
                "approval answer accepted (acp)",
                &request_id,
                "decision=Deny",
            ],
        )
        .await;
        wait_for(
            "parked registration to clear after the answer",
            Duration::from_secs(15),
            &sb.path,
            {
                let approvals_of = approvals_of.clone();
                let request_id = request_id.clone();
                move || {
                    let approvals_of = approvals_of.clone();
                    let request_id = request_id.clone();
                    Box::pin(async move {
                        approvals_of()
                            .await?
                            .iter()
                            .all(|row| row["request_id"].as_str() != Some(request_id.as_str()))
                            .then_some(())
                    })
                }
            },
        )
        .await;

        // 10) 截断诚实：原回合的 tool_result 不出现——决定已被接受并留痕，
        //     但 ACP 子进程已死，执行体永远收不到批复（已知语义，按实断言）。
        let entries_len_before = {
            let (_st, after) = get_json_status(&cli, &detail_url)
                .await
                .expect("detail after the answer");
            let text = after["entries"]
                .as_array()
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|e| e["content"].as_str())
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default();
            assert!(
                !text.contains("perm done") && !text.contains("denied by fake"),
                "the dead child's tool_result must not be faked into the transcript: {text:?}"
            );
            after["entries"].as_array().map(|e| e.len()).unwrap_or(0)
        };

        // 11) 会话可继续对话（spec「checkpoint 截断诚实呈现」末段）：决定后
        //     再发一条消息，Dormant 恢复行走激活路径拉起新子进程，新回合
        //     正常完成（转录继续追加，不依赖旧子进程的 tool_result）。
        let (st, b) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "hello" }),
        )
        .await
        .expect("send follow-up message");
        assert_eq!(st, 200, "follow-up accepted: {b}");
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_st, final_detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("final detail");
        let entries_after = final_detail["entries"]
            .as_array()
            .map(|e| e.len())
            .unwrap_or(0);
        assert!(
            entries_after > entries_len_before,
            "the follow-up turn must append transcript entries: before={entries_len_before} after={entries_after}"
        );
    }
}

// ── add-agent-settings-and-session-titles：agent 目录 journey（5.2）──────────
//
// 「UI 添加 agent → 立即建会话 → ACP 桩完成一回合」的进程级旅程。
// 本 change 阶段只交付测试代码（进程级环境由 testsuite-e2e 装配，跑通验收
// 留待后续阶段）：
//
// 1. config `[acp.agents.claude]` 种子导入 → GET /api/agents 立即列出
//    （catalog 无 driver 泄漏，native 恒在）；同 id 再 create → 409（store 赢）。
// 2. POST /api/agents 新建 store-only agent（fake-acp-agent 桩）→ 免重启立即
//    可见且探测 reachable。
// 3. 立即以它建会话（带 prompt）→ spawn 动态解析 → ACP 桩完成一回合。
// 4. DELETE 后：catalog 消失；再用它建会话 → spawn-failed（typed
//    unknown-agent，拒绝原因点名 id），已建会话不受影响。
mod agent_catalog {
    use super::*;

    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn ui_added_agent_spawns_without_restart_and_completes_a_turn() {
        let sb = Sandbox::new("testsuite_e2e", "agent-catalog-journey");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let project_id = scene_project_id(&cli, &sb).await;
        let agents_url = format!("{}/api/agents", sb.webui_url());

        // 1) 种子导入：config 条目已在 catalog（core 启动时导入 agents 表）。
        let (status, body) = get_json_status(&cli, &agents_url)
            .await
            .expect("GET /api/agents");
        assert_eq!(status, 200, "{body}");
        let ids: Vec<String> = body["agents"]
            .as_array()
            .expect("agents array")
            .iter()
            .filter_map(|a| a["id"].as_str().map(str::to_string))
            .collect();
        assert!(
            ids.iter().any(|i| i == "sebas"),
            "native is always present: {body}"
        );
        assert!(
            ids.iter().any(|i| i == "claude"),
            "config seed already listed: {body}"
        );
        let raw = body.to_string();
        assert!(
            !raw.contains("\"driver\""),
            "catalog must not leak driver: {raw}"
        );

        // 同 id 再 create → 409（store 赢：种子行已受 Settings 管辖）。
        let (status, body) = post_json(
            &cli,
            &agents_url,
            serde_json::json!({"id": "claude", "driver": "acp", "path": "claude"}),
        )
        .await
        .expect("duplicate create");
        assert_eq!(status, 409, "store wins on the same id: {body}");

        // 2) UI（BFF）添加 store-only agent：fake-acp-agent 桩。
        let fake = forward_slash(&support::fake_acp_agent_bin());
        let (status, body) = post_json(
            &cli,
            &agents_url,
            serde_json::json!({
                "id": "stub",
                "driver": "acp",
                "path": fake,
                "display": "Stub Agent",
            }),
        )
        .await
        .expect("create store-only agent");
        assert_eq!(status, 201, "create agent: {body}");

        // 免重启立即可见且探测 reachable（stub 随 cargo build 产出）。
        let hint = sb.path.clone();
        let listed = wait_for(
            "the store-only agent to appear reachable in the catalog",
            Duration::from_secs(15),
            &hint,
            {
                let cli = cli.clone();
                let url = agents_url.clone();
                move || {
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
                        v["agents"]
                            .as_array()?
                            .iter()
                            .find(|a| a["id"] == "stub" && a["reachable"] == true)
                            .cloned()
                    })
                }
            },
        )
        .await;
        assert_eq!(listed["display"], "Stub Agent", "{listed}");
        // （fix-webui-qa-round2 2.4，M-A4+D-A4）store 行富化面：catalog 行按
        // id 带上 launch 定义回填键与**未兜底**的原始 display（编辑表单回填
        // 面；键缺省 = 未设置）。stub 创建时未带 work_dir/sessions_dir →
        // 缺键；display 显式设置 → display_raw 必须在（display 兜底 id 的
        // catalog 基形无法区分「显式 = id」与「从未设置」，D-A4 根因）。
        assert_eq!(
            listed["display_raw"], "Stub Agent",
            "the raw display rides the catalog row for edit prefill: {listed}"
        );
        assert!(
            listed.get("work_dir").is_none() && listed.get("sessions_dir").is_none(),
            "unset launch fields stay absent (键缺省 = 未设置): {listed}"
        );

        // config 种子的 claude 行（own-sebas-agent 6.2：`[acp.agents.claude]`
        // 的 `command = [fake-acp-agent]`）：富化面同样生效——driver 与
        // argv[0]（path）可被编辑表单回填；argv 剩余项（空）也随行透传。
        let (_status, catalog) = get_json_status(&cli, &agents_url).await.expect("catalog");
        let claude_row = catalog["agents"]
            .as_array()
            .and_then(|a| a.iter().find(|a| a["id"] == "claude").cloned())
            .expect("config seed claude row");
        assert_eq!(
            claude_row["driver_raw"], "acp",
            "the seeded claude row reports its driver: {claude_row}"
        );
        assert_eq!(
            claude_row["path_raw"],
            fake.as_str(),
            "the seeded command's argv[0] rides the row as path_raw: {claude_row}"
        );
        assert!(
            claude_row.get("sessions_dir").is_none(),
            "the ACP-era seed carries no claude sessions_dir fallback: {claude_row}"
        );
        // native 是内置保留 id（无 store 行）：不得被富化出 launch 键。
        let native_row = catalog["agents"]
            .as_array()
            .and_then(|a| a.iter().find(|a| a["id"] == "sebas").cloned())
            .expect("native row");
        assert!(
            native_row.get("sessions_dir").is_none() && native_row.get("display_raw").is_none(),
            "native must not grow launch backfill keys: {native_row}"
        );

        // 3) 立即建会话：store-only agent 完成一回合（spawn 动态解析）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "prompt": "hello",
                "agent": "stub",
                "project_id": project_id,
            }),
        )
        .await
        .expect("create session with the store-only agent");
        assert_eq!(status, 201, "store-only agent spawns: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 4) 删除：catalog 消失；未知 id 的建会话在 spawn 处 typed 拒绝
        // （spawn-failed 相位 + 原因点名 id），已建会话（上面那轮）不受影响。
        let resp = cli
            .delete(format!("{agents_url}/stub"))
            .send()
            .await
            .expect("delete agent");
        assert_eq!(resp.status().as_u16(), 200, "delete agent");
        let (_status, body) = get_json_status(&cli, &agents_url)
            .await
            .expect("catalog after delete");
        assert!(
            !body.to_string().contains("\"stub\""),
            "deleted agent leaves the catalog: {body}"
        );

        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "prompt": "anyone there?",
                "agent": "stub",
                "project_id": project_id,
            }),
        )
        .await
        .expect("create session with the deleted agent");
        assert_eq!(
            status, 201,
            "the row is created; the rejection rides the transcript: {body}"
        );
        let key2 = body["key"].as_str().expect("key").to_string();
        let detail2 = format!("{}/api/sessions/{key2}", sb.webui_url());
        let hint = sb.path.clone();
        wait_for(
            "the unknown-agent spawn to settle as failed naming the id",
            Duration::from_secs(20),
            &hint,
            {
                let cli = cli.clone();
                let url = detail2.clone();
                move || {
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
                        // wire 契约（models.rs SessionStatus::derive）：SpawnFailed
                        // 相位的 detail slug 是 "failed"，typed 拒绝的原因原文在
                        // spawn_failure_reason——那里必须点名 id。
                        (v["status_slug"].as_str() == Some("failed")
                            && v["spawn_failure_reason"]
                                .as_str()
                                .is_some_and(|r| r.contains("stub")))
                        .then_some(())
                    })
                }
            },
        )
        .await;

        // 已建会话（第 3 步）保持 done，不受目录变更影响。
        let (status, v) = get_json_status(&cli, &detail_url)
            .await
            .expect("earlier session detail");
        assert_eq!(status, 200);
        assert_eq!(
            v["status_slug"].as_str(),
            Some("done"),
            "earlier session unaffected: {v}"
        );
    }

    /// 8.2 沙箱真实升级路径演练（进程级固化）：带 `[acp.agents.claude]` 的
    /// 旧 config + 含既有会话的**旧形态状态目录**（settings.db 尚无 agents
    /// 表）重启一次——种子导入、旧会话可达、Settings（API 面）可改三者同场
    /// 验证。GUI 手测（Settings 分区可视化编辑）由主 agent 承担。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn restart_with_legacy_state_dir_reseeds_agents_and_keeps_sessions() {
        let sb = Sandbox::new("testsuite_e2e", "agent-upgrade-restart");
        let cli = http_client();
        let mut core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 升级前：正常使用中——一个已完成回合的既有会话。
        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": "legacy turn",
                "agent": "claude"
            }),
        )
        .await
        .expect("create legacy session");
        assert_eq!(status, 201, "create legacy session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        wait_turn_done(&cli, &sb, &format!("{}/api/sessions/{key}", sb.webui_url())).await;

        // 优雅停机（SIGTERM：状态落盘 + socket 摘除——重启路径的前提）。
        // Windows 无 SIGTERM/kill：走进程句柄强杀（test-only 容器进程，优雅
        // 语义由 unix 侧钉住——与文件内既有 cfg(unix) 守卫同一取舍）。
        #[cfg(unix)]
        {
            let pid = core.id().expect("core pid");
            let status = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status()
                .expect("spawn kill(1)");
            assert!(status.success(), "kill -TERM {pid} failed");
        }
        #[cfg(not(unix))]
        {
            core.kill().await.expect("kill core on windows");
        }
        core.wait().await.expect("core exits gracefully");

        // 把 settings.db 退回**旧形态**：agents 表不存在（本 change 之前的
        // 状态目录升级瞬间就是这张表缺失的样子）。启动 diff-sync 应原地把表
        // 补回来，既有数据不受影响。
        let settings_db = sb.path.join("settings.db");
        let conn = sebas_db::conn::open(&settings_db).expect("open settings.db");
        conn.execute("DROP TABLE agents", [])
            .expect("drop agents table");
        drop(conn);

        // 升级启动：旧 config（[acp.agents.claude] 原样在场）+ 旧状态目录。
        let _core2 = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        // 1) 种子导入：claude 行回来了（agent=claude 的既有会话因此仍可解析）。
        let (status, body) = get_json_status(&cli, &format!("{}/api/agents", sb.webui_url()))
            .await
            .expect("catalog after upgrade restart");
        assert_eq!(status, 200, "{body}");
        let find = |v: &serde_json::Value, id: &str| {
            v["agents"]
                .as_array()
                .expect("agents array")
                .iter()
                .find(|a| a["id"].as_str() == Some(id))
                .cloned()
                .unwrap_or_else(|| panic!("{id} must be listed: {v}"))
        };
        let claude = find(&body, "claude");
        assert_eq!(
            claude["reachable"], true,
            "seeded claude must probe: {claude}"
        );
        assert!(
            find(&body, "sebas").is_object(),
            "native survives the restart: {body}"
        );

        // 2) 旧会话可达：重启后仍在列表（persisted session map）、详情可读、
        // 归档前那回合的转写还在。注：preview 命名不随普通重启保留（row 的
        // prompt_preview 只由归档恢复/行迁移链路回填，live 来源是内存卡态
        // ——既有行为，与本 change 无关；label/auto-title 走持久化写入，
        // 重启保留）。
        let (_, list) = get_json_status(&cli, &format!("{}/api/sessions", sb.webui_url()))
            .await
            .expect("session list after restart");
        let row = list["recent_sessions"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|r| r["encoded_key"].as_str() == Some(key.as_str()))
            .cloned()
            .unwrap_or_else(|| panic!("the legacy session must survive the restart: {list}"));
        assert_eq!(row["status_slug"].as_str(), Some("dormant"), "{row}");
        assert_eq!(row["agent_kind"].as_str(), Some("claude"), "{row}");
        let (status, detail) =
            get_json_status(&cli, &format!("{}/api/sessions/{key}", sb.webui_url()))
                .await
                .expect("legacy session detail after restart");
        assert_eq!(status, 200, "{detail}");
        assert_eq!(
            detail["agent_kind"].as_str(),
            Some("claude"),
            "identity survives the restart: {detail}"
        );
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("dormant"),
            "the restored mapping is dormant (livable on demand): {detail}"
        );

        // 3) Settings 可改（API 面）：改名即时反映到 catalog，store 是权威。
        let (status, body) = {
            let resp = cli
                .put(format!("{}/api/agents/claude", sb.webui_url()))
                .json(&serde_json::json!({ "display": "CLI Claude (edited)" }))
                .send()
                .await
                .expect("PUT /api/agents/claude");
            let status = resp.status().as_u16();
            (
                status,
                resp.json::<serde_json::Value>().await.unwrap_or_default(),
            )
        };
        assert_eq!(status, 200, "edit after upgrade: {body}");
        let (_, body) = get_json_status(&cli, &format!("{}/api/agents", sb.webui_url()))
            .await
            .expect("catalog after edit");
        assert_eq!(
            find(&body, "claude")["display"].as_str(),
            Some("CLI Claude (edited)"),
            "the edit must be live in the catalog: {body}"
        );

        // 编辑后的目录免重启可 spawn：以同 id 建会话照常完成一回合。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": "post-upgrade turn",
                "agent": "claude"
            }),
        )
        .await
        .expect("create post-upgrade session");
        assert_eq!(status, 201, "{body}");
        let key2 = body["key"].as_str().expect("key").to_string();
        wait_turn_done(
            &cli,
            &sb,
            &format!("{}/api/sessions/{key2}", sb.webui_url()),
        )
        .await;
    }

    /// fix-webui-qa-round14 4.8（D-4-4）：存量启动 path 以 `path_raw` 走完
    /// 「config 种子 / store 行 → agents 表 → catalog 富化 → wire」全程——
    /// 编辑表单切「启动定义」到 claude 形态时 path 预填以存量值（不得被
    /// 硬编码 `claude` 覆盖）的**数据源**。纯函数与 handler 级各有一层单测
    /// （api.rs enrichment tests / agent_kinds_test.rs）；这里钉进程级：
    /// config 种子的 claude 行与 UI 建的 store 行都带 `path_raw`，无显式
    /// path 的 store 行不带键。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn catalog_wire_carries_stored_paths_as_path_raw() {
        let sb = Sandbox::new("testsuite_e2e", "agent-path-raw");
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let agents_url = format!("{}/api/agents", sb.webui_url());
        let fake = forward_slash(&support::fake_acp_agent_bin());

        // 1) config 种子行（Sandbox 模板的 `[acp.agents.claude]`，`command`
        //    的 argv[0] 即存储 path）：启动导入 agents 表后，path 原样随
        //    catalog 行下发。
        let (status, body) = get_json_status(&cli, &agents_url).await.expect("catalog");
        assert_eq!(status, 200, "{body}");
        let claude = body["agents"]
            .as_array()
            .and_then(|a| a.iter().find(|a| a["id"] == "claude").cloned())
            .expect("config seed claude row");
        assert_eq!(
            claude["path_raw"], fake,
            "config-seeded path must ride the catalog as path_raw: {claude}"
        );

        // 2a) UI 建 store 行（带显式 path）→ path_raw 在场。
        let (status, body) = post_json(
            &cli,
            &agents_url,
            serde_json::json!({"id": "stub-path", "driver": "acp", "path": fake}),
        )
        .await
        .expect("create agent with path");
        assert_eq!(status, 201, "{body}");

        // 2b) 无 path 的 ACP 行是 typed 400：驱动形态只剩 ACP，argv[0] 就是
        //     command 与磁盘上的可执行体——空 path 无法 spawn，写入面按
        //     「put:」业务拒绝点名缺失字段（不是 500，也不是静默落行）。
        let (status, body) = post_json(
            &cli,
            &agents_url,
            serde_json::json!({"id": "plain-no-path", "driver": "acp"}),
        )
        .await
        .expect("create agent without path");
        assert_eq!(
            status, 400,
            "a pathless acp agent is a typed rejection: {body}"
        );
        let cause = body["error"].as_str().unwrap_or_default();
        assert!(
            cause.contains("path") && cause.contains("acp"),
            "the rejection must name the missing field and the driver: {body}"
        );
        assert!(
            cause.contains("argv[0]"),
            "the rejection must point at the command vocabulary: {body}"
        );

        let hint = sb.path.clone();
        let catalog = wait_for(
            "the new store row to appear in the catalog",
            Duration::from_secs(15),
            &hint,
            {
                let cli = cli.clone();
                let url = agents_url.clone();
                move || {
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
                        let ids: Vec<&str> = v["agents"]
                            .as_array()?
                            .iter()
                            .filter_map(|a| a["id"].as_str())
                            .collect();
                        ids.contains(&"stub-path").then_some(v)
                    })
                }
            },
        )
        .await;
        let row = |id: &str| {
            catalog["agents"]
                .as_array()
                .and_then(|a| a.iter().find(|a| a["id"] == id).cloned())
                .unwrap_or_else(|| panic!("{id} must be listed: {catalog}"))
        };
        assert_eq!(
            row("stub-path")["path_raw"],
            fake,
            "stored path must ride the catalog row: {}",
            row("stub-path")
        );
        assert!(
            !catalog.to_string().contains("plain-no-path"),
            "the rejected pathless row must not be stored: {catalog}"
        );
    }
}

// ── add-agent-settings-and-session-titles：会话自动标题 journey（6.3）────────
//
// 「首回合零延迟、标题就绪后列表行原地更新；归档→恢复后标题仍在」的进程级
// 证据。标题上游是本地 one-shot stub（anthropic 形状、可调延迟、NDJSON
// journal 记下出站请求）——core 侧 auto_title 模块 reqwest 直连 provider 的
// base_url，不经 router、不碰真实上游。
//
// 聚焦头部的可视化原地更新（dashboard 渲染层）由 testsuite-webui / 主 agent
// GUI 回归承担；这里钉的是 wire 半边：行投影（rail 重取读源）与
// session.updated 帧（免刷新触发器）。
//
// default provider/model 经状态目录的 legacy `defaults.json` 一次性导入 seeding
// （src/sebas_state/defaults_import.rs：首启导入 `default_selection`）——HTTP
// 面没有 defaults 写端点，这条 seeding 通道正是给首次启动用的。
mod auto_title {
    use super::*;

    /// 标题 stub 返回的多行原文（清洗后应为单行「标题一线 标题二线」）。
    const STUB_TITLE_RAW: &str = "  标题一线\n标题二线  ";
    /// 清洗后的期望标题（换行折叠 + trim；≤40 codepoints）。
    const EXPECTED_TITLE: &str = "标题一线 标题二线";

    /// 沙箱 + 标题上游 + provider 装配。spawn 前写 defaults.json（状态目录
    /// 的首启一次性导入通道：default provider = titlep / title-model）；起
    /// core/webui 后经 BFF 建 provider（base_url 指向本地 stub）。
    /// stub 的应答被**闩住**（release 文件出现才放行）——「标题在途」窗口由
    /// 测试确定性控制。core/webui 句柄由调用方持有（kill_on_drop）。
    async fn sandbox_with_title_provider(
        sub: &str,
        title_text: &str,
    ) -> (Sandbox, reqwest::Client, tokio::process::Child) {
        let sb = Sandbox::new("testsuite_e2e", sub);
        std::fs::write(
            sb.path.join("defaults.json"),
            r#"{"provider": "titlep", "model": "title-model"}"#,
        )
        .expect("write defaults.json");
        let journal = sb.path.join("title-journal.jsonl");
        let release = sb.path.join("title-release");
        let port = spawn_title_stub_upstream(title_text, release, journal).await;
        let cli = http_client();
        let core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/providers", sb.webui_url()),
            serde_json::json!({
                "name": "titlep",
                "base_url": format!("http://127.0.0.1:{port}"),
                "api_key": "sk-title-stub",
                "models": ["title-model"],
            }),
        )
        .await
        .expect("create title provider");
        assert_eq!(status, 201, "create title provider: {body}");
        (sb, cli, core)
    }

    /// 出站标题调用的 journal 行（断言模型/prompt/凭据/路径用）。
    fn title_journal_lines(journal: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(journal)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    }

    /// 6.3 主旅程：标题生成不拖慢首回合（回合先 Done、行还在 preview 命名）；
    /// 标题就绪后行投影与 session.updated 帧携带标题（免刷新更新的事件源）；
    /// 出站调用用了 default selection（模型/凭据/anthropic 路径/标题 prompt）；
    /// 归档→恢复后标题仍在（命名不退化为短 id）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn auto_title_arrives_after_the_turn_and_survives_archive_restore() {
        let (sb, cli, _core) = sandbox_with_title_provider("title-main", STUB_TITLE_RAW).await;
        let release = sb.path.join("title-release");
        let journal = sb.path.join("title-journal.jsonl");

        // defaults.json 已被首启导入：default selection 经 BFF 只读面如实可见。
        let (_, defaults) =
            get_json_status(&cli, &format!("{}/api/provider-defaults", sb.webui_url()))
                .await
                .expect("provider defaults");
        assert_eq!(defaults["default_provider"], "titlep", "{defaults}");
        assert_eq!(defaults["default_model"], "title-model", "{defaults}");

        // 先连 /ws 再建会话：标题帧必须在既有连接上到达（免刷新的事件本体）。
        let mut ws = ws_connect(&sb.webui_url()).await;
        let _ = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let ev = next_ws_frame(&mut ws).await;
                if ev["method"] == "session.resync" {
                    break;
                }
            }
        })
        .await;

        let project_id = scene_project_id(&cli, &sb).await;
        let prompt = "帮我把这段量子计算的文章总结成三句话";
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": prompt,
                "agent": "claude"
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "create session: {body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 首回合零延迟：标题调用先出站（journal 落行），而回合**不受它牵制**
        // ——标题应答仍被闩住（在途）时，转写里已经出现回合内容、行还在
        // preview 命名。标题调用绝不阻塞回合路径。
        let hint = sb.path.clone();
        let journal_for_wait = journal.clone();
        wait_for(
            "the outbound title call to land in the journal",
            Duration::from_secs(10),
            &hint,
            {
                let journal = journal_for_wait.clone();
                move || {
                    let lines = title_journal_lines(&journal);
                    Box::pin(async move { (lines.len() == 1).then_some(()) })
                }
            },
        )
        .await;
        let content_cli = cli.clone();
        let content_url = detail_url.clone();
        wait_for(
            "first turn content to stream while the title answer is still held",
            Duration::from_secs(15),
            &hint,
            {
                let cli = content_cli.clone();
                let url = content_url.clone();
                move || {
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
                        let streamed = v["entries"].as_array().is_some_and(|b| {
                            b.iter().any(|e| e["kind"].as_str() == Some("content"))
                        });
                        streamed.then_some(())
                    })
                }
            },
        )
        .await;
        let row = listed_row(&cli, &sb, &key).await;
        assert!(
            row["label"].is_null(),
            "the row must still be preview-named while the title is in flight: {row}"
        );
        assert_eq!(row["prompt_preview"].as_str(), Some(prompt), "{row}");

        // 放行标题应答：回合收敛（Done）且行投影（rail 重取的读源）与
        // session.updated 帧（免刷新触发器）先后携带清洗后的标题。
        std::fs::write(&release, b"release").expect("release the title answer");
        wait_turn_done(&cli, &sb, &detail_url).await;
        let list_url = format!("{}/api/sessions", sb.webui_url());
        let key_for_poll = key.clone();
        wait_for(
            "the row to carry the auto title",
            Duration::from_secs(20),
            &hint,
            {
                let cli = cli.clone();
                let list_url = list_url.clone();
                let key = key_for_poll.clone();
                move || {
                    let cli = cli.clone();
                    let list_url = list_url.clone();
                    let key = key.clone();
                    Box::pin(async move {
                        let v = cli
                            .get(&list_url)
                            .send()
                            .await
                            .ok()?
                            .json::<serde_json::Value>()
                            .await
                            .ok()?;
                        let row = v["recent_sessions"]
                            .as_array()?
                            .iter()
                            .find(|r| r["encoded_key"].as_str() == Some(key.as_str()))?
                            .clone();
                        (row["label"].as_str() == Some(EXPECTED_TITLE)).then_some(())
                    })
                }
            },
        )
        .await;
        let frame = wait_session_updated_with_label(&mut ws, &key, Some(EXPECTED_TITLE)).await;
        assert!(
            frame["params"]["status_slug"].is_string(),
            "the title rides a full phase frame: {frame}"
        );

        // 出站调用如实来自 default selection：anthropic 路径 + 模型 + 凭据 +
        // 标题 prompt（内嵌首条消息原文）。恰好一次。
        let lines = title_journal_lines(&journal);
        assert_eq!(lines.len(), 1, "exactly one title call: {lines:?}");
        let line = &lines[0];
        assert!(
            line.contains("POST /v1/messages"),
            "anthropic slot first: {line}"
        );
        assert!(line.contains(r#""model":"title-model""#), "{line}");
        assert!(line.contains("x-api-key: sk-title-stub"), "{line}");
        assert!(line.contains("生成一个简短标题"), "{line}");
        assert!(line.contains(prompt), "{line}");

        // 归档→恢复：标题（存于 label）随快照落档、随恢复迁回，行命名不退化。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/archive"),
            serde_json::json!({}),
        )
        .await
        .expect("archive");
        assert_eq!(status, 200, "archive: {body}");
        let (_, archive) = get_json_status(&cli, &format!("{}/api/archive", sb.webui_url()))
            .await
            .expect("archive list");
        let entry = &archive["archived_sessions"].as_array().expect("entries")[0];
        assert_eq!(
            entry["operator_label"].as_str(),
            Some(EXPECTED_TITLE),
            "the auto title must ride the archive snapshot: {entry}"
        );
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/restore"),
            serde_json::json!({}),
        )
        .await
        .expect("restore");
        assert_eq!(status, 200, "restore: {body}");
        let row = listed_row(&cli, &sb, &key).await;
        assert_eq!(
            row["label"].as_str(),
            Some(EXPECTED_TITLE),
            "the title must survive archive→restore: {row}"
        );
    }

    /// spec「no default provider falls back silently」：零 provider/零默认
    /// 配置下首条消息照常完成回合，行命名留在 preview，无任何错误上报。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn auto_title_without_default_provider_stays_silent() {
        let sb = Sandbox::new("testsuite_e2e", "auto-title-silent");
        // 无 defaults.json、无 provider：标题链路在 default_selection 处静默
        // 短路（不发请求）。
        let cli = http_client();
        let _core = sb.spawn_core();
        wait_reachable(&cli, &sb).await;

        let project_id = scene_project_id(&cli, &sb).await;
        let prompt = "没有默认供应商也要照常命名";
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": prompt,
                "agent": "claude"
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "{body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 静默回退：回合无恙、行命名 = preview（title 链路未写 label）。
        let (status, detail) = get_json_status(&cli, &detail_url).await.expect("detail");
        assert_eq!(status, 200);
        assert_eq!(detail["status_slug"].as_str(), Some("done"), "{detail}");
        let row = listed_row(&cli, &sb, &key).await;
        assert!(row["label"].is_null(), "no title may appear: {row}");
        assert_eq!(row["prompt_preview"].as_str(), Some(prompt), "{row}");
    }

    /// spec「operator label survives the late title」：操作员在标题到达前
    /// 改名 → 晚到的标题被丢弃，操作员命名原样保留（标题调用本身照常发生
    /// ——丢弃发生在写回点）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn operator_label_set_before_the_late_title_wins() {
        let (sb, cli, _core) = sandbox_with_title_provider("title-label", STUB_TITLE_RAW).await;
        let release = sb.path.join("title-release");
        let journal = sb.path.join("title-journal.jsonl");

        let project_id = scene_project_id(&cli, &sb).await;
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "project_id": project_id,
                "prompt": "标题还没来我先命名",
                "agent": "claude"
            }),
        )
        .await
        .expect("create session");
        assert_eq!(status, 201, "{body}");
        let key = body["key"].as_str().expect("key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 标题在途（应答被闩住）时写入操作员 label。
        let (status, body) = post_json(
            &cli,
            &format!("{detail_url}/label"),
            serde_json::json!({ "label": "操作员命名" }),
        )
        .await
        .expect("set operator label");
        assert_eq!(status, 200, "set label: {body}");

        // 标题调用已出站（journal 落行）。
        let hint = sb.path.clone();
        wait_for(
            "the outbound title call to land in the journal",
            Duration::from_secs(10),
            &hint,
            {
                let journal = journal.clone();
                move || {
                    let lines = title_journal_lines(&journal);
                    Box::pin(async move { (lines.len() == 1).then_some(()) })
                }
            },
        )
        .await;

        // 放行晚到的标题：写回点复检 label 非空 → 标题被丢弃。回合随后照常
        // 收敛（标题链路不拖慢它）。
        std::fs::write(&release, b"release").expect("release the title answer");
        wait_turn_done(&cli, &sb, &detail_url).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let row = listed_row(&cli, &sb, &key).await;
        assert_eq!(
            row["label"].as_str(),
            Some("操作员命名"),
            "the operator label must survive the late title: {row}"
        );
    }
}

// ── add-agent-auto-install：一键安装 agent 的进程级旅程（task 4.1）───────────
//
// 旅程 = 沙箱（`SEBAS_HOME` 钉一次性目录，安装前缀派生进沙箱）+ PATH 垫
// **fake npm**（design D7：绝不真拨 registry）→ `POST /api/agents/install`
// → 断言响应 installed/path/version/agent_created → `GET /api/agents` 出现
// 新行且可达 → fake npm 的 argv 日志证明真实 npm 未被触发。
//
// fake npm 与 `sebas-webui/src/agent_install.rs` 单测里的脚本同剧本（unix sh，
// 记录 argv + 按剧本往 `$4/bin` 落假 bin）；这里**垫进 webui 子进程的 PATH**
// （e2e 是真实进程，不走显式路径注入），故脚本必须同时诚实应答
// `npm --version`（handler 步骤 3 的在场探测）。
mod agent_auto_install {
    use super::*;

    /// 写一个 fake `npm`（unix sh 脚本）：剧本与日志路径烘焙进脚本。返回脚本
    /// 路径；调用方把它的目录前置进 webui 子进程的 PATH。
    #[cfg(unix)]
    fn fake_npm(dir: &Path, mode: &str, version: &str, log: &Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("npm");
        let body = format!(
            r#"#!/bin/sh
printf '%s\n' "$@" >> "{log}"
# npm 在场探测（handler 先跑 `npm --version`）：任何剧本都要诚实应答。
if [ "$1" = "--version" ]; then
  echo "{version}"
  exit 0
fi
case "{mode}" in
  ok)
    # argv: install --global --prefix <prefix> <package>
    prefix="$4"
    pkg="$5"
    case "$pkg" in
      "@anthropic-ai/claude-code") name=claude ;;
      "opencode-ai") name=opencode ;;
      "@earendil-works/pi-coding-agent") name=pi ;;
      *) name=pkg ;;
    esac
    mkdir -p "$prefix/bin"
    printf '#!/bin/sh\necho {version}\n' > "$prefix/bin/$name"
    chmod +x "$prefix/bin/$name"
    exit 0
    ;;
  fail)
    echo "npm ERR! network unreachable" >&2
    exit 7
    ;;
esac
exit 0
"#,
            log = log.display(),
            mode = mode,
            version = version,
        );
        std::fs::write(&script, body).expect("write fake npm");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake npm");
        script
    }

    /// PATH 垫法：fake npm 目录前置 + 工作台进程继承的 PATH 兜底
    /// （脚本内 mkdir/chmod 仍需解析）。结果作 `spawn_core_extra` 的 PATH env。
    #[cfg(unix)]
    fn padded_path(npm_dir: &Path) -> String {
        let real = std::env::var("PATH").unwrap_or_default();
        format!("{}:{real}", forward_slash(npm_dir))
    }

    fn catalog_row<'a>(catalog: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
        catalog["agents"]
            .as_array()
            .unwrap_or_else(|| panic!("agents array missing: {catalog}"))
            .iter()
            .find(|a| a["id"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("agent '{id}' must be listed: {catalog}"))
    }

    /// task 4.1 主旅程：一键安装 opencode → 私有前缀 bin 就位、目录新行可达、
    /// 新建会话对话框可选（catalog 有该行即可选）、真实 npm 全程未被触发。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn one_click_install_seeds_a_reachable_agent_without_touching_real_npm() {
        let sb = Sandbox::new("testsuite_e2e", "agent-auto-install");
        let npm_dir = sb.path.join("fake-npm");
        std::fs::create_dir_all(&npm_dir).expect("mkdir fake-npm");
        let argv_log = sb.path.join("fake-npm-argv.log");
        let _script = fake_npm(&npm_dir, "ok", "9.9.9", &argv_log);
        let path_env = padded_path(&npm_dir);

        let cli = http_client();
        let _core = sb.spawn_core_extra(&[("PATH", path_env.as_str())]);
        // PATH 垫进工作台进程 env：handler 的 npm 探测与安装都走它。
        wait_reachable(&cli, &sb).await;
        let agents_url = format!("{}/api/agents", sb.webui_url());

        // 安装前：opencode 尚不在目录（沙箱 config 只种子了 claude）。
        let (_, before) = get_json_status(&cli, &agents_url).await.expect("catalog");
        assert!(
            !before["agents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["id"] == "opencode"),
            "opencode must be absent before the install: {before}"
        );

        // 一键安装（真实 HTTP，未带 Origin = CLI/curl 同源放行）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/agents/install", sb.webui_url()),
            serde_json::json!({ "recipe": "opencode" }),
        )
        .await
        .expect("POST /api/agents/install");
        assert_eq!(status, 200, "install response: {body}");
        assert_eq!(body["installed"], true, "{body}");
        assert_eq!(body["agent_created"], true, "no prior definition: {body}");
        assert_eq!(body["version"], "9.9.9", "{body}");

        // 落点在 sebas home 下的私有前缀（沙箱内）。
        let expected_bin = sb
            .path
            .join("agent-tools")
            .join("opencode")
            .join("bin")
            .join("opencode");
        assert_eq!(
            body["path"].as_str(),
            Some(expected_bin.to_string_lossy().as_ref()),
            "response carries the private-prefix bin absolute path: {body}"
        );
        assert!(
            expected_bin.starts_with(&sb.path),
            "installed bin lives under the sandbox home: {expected_bin:?}"
        );
        assert!(
            expected_bin.is_file(),
            "fake npm wrote the bin: {expected_bin:?}"
        );

        // fake npm 的 argv 日志 = 「真实 npm 未被触发」的进程级证据。
        let argv: Vec<String> = std::fs::read_to_string(&argv_log)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        assert!(
            argv.iter().any(|a| a == "install"),
            "fake npm ran install: {argv:?}"
        );
        assert!(
            argv.iter()
                .any(|a| a == &forward_slash(&sb.path.join("agent-tools").join("opencode"))),
            "prefix rides argv inside the sandbox: {argv:?}"
        );
        assert!(
            argv.iter().any(|a| a == "opencode-ai"),
            "the official package name rides argv: {argv:?}"
        );

        // 目录联动：新行出现且可达，path 指私有 bin——新建会话对话框无需重启
        // 即可选用（对话框的数据源正是该目录）。
        let hint = sb.path.clone();
        let listed = wait_for(
            "the freshly installed opencode row to appear reachable",
            Duration::from_secs(15),
            &hint,
            {
                let cli = cli.clone();
                let url = agents_url.clone();
                let bin = expected_bin.to_string_lossy().to_string();
                move || {
                    let cli = cli.clone();
                    let url = url.clone();
                    let bin = bin.clone();
                    Box::pin(async move {
                        let v = cli
                            .get(&url)
                            .send()
                            .await
                            .ok()?
                            .json::<serde_json::Value>()
                            .await
                            .ok()?;
                        let row = v["agents"]
                            .as_array()?
                            .iter()
                            .find(|a| a["id"] == "opencode" && a["reachable"] == true)?
                            .clone();
                        (row["path_raw"].as_str() == Some(bin.as_str())).then_some(row)
                    })
                }
            },
        )
        .await;
        assert_eq!(listed["version"], "9.9.9", "{listed}");
        assert_eq!(listed["args"], serde_json::json!(["acp"]), "{listed}");

        // 重复安装即升级（design D6）：重写假 bin 版本后再装一次——成功、无
        // 冲突，agent_created=false（该 id 已有定义，不覆盖），目录版本刷新。
        let _script2 = fake_npm(&npm_dir, "ok", "10.0.0", &argv_log);
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/agents/install", sb.webui_url()),
            serde_json::json!({ "recipe": "opencode" }),
        )
        .await
        .expect("reinstall opencode");
        assert_eq!(status, 200, "reinstall is not a 409: {body}");
        assert_eq!(body["installed"], true, "{body}");
        assert_eq!(
            body["agent_created"], false,
            "existing definition untouched: {body}"
        );
        assert_eq!(body["version"], "10.0.0", "{body}");
        let (_, catalog) = get_json_status(&cli, &agents_url).await.expect("catalog");
        assert_eq!(
            catalog_row(&catalog, "opencode")["version"],
            "10.0.0",
            "the catalog reflects the upgraded probe: {catalog}"
        );

        // 已退役配方（own-sebas-agent 5.5）：`claude` / `pi` 的安装配方从
        // 封闭表移除——驱动形态只剩 ACP，一键装 Claude Code 的行既无 argv
        // 语义也无人消费。请求按未知 recipe typed 400，且沙箱里已被 config
        // 种子导入的 `claude` 行保持原样（退役不等于改写存量定义）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/agents/install", sb.webui_url()),
            serde_json::json!({ "recipe": "claude" }),
        )
        .await
        .expect("install a retired recipe");
        assert_eq!(
            status, 400,
            "a retired recipe is a typed rejection, not an install: {body}"
        );
        assert!(
            body["error"]
                .as_str()
                .is_some_and(|e| e.contains("已退役") && e.contains("claude")),
            "the rejection names the retired recipe: {body}"
        );
        let (_, catalog) = get_json_status(&cli, &agents_url).await.expect("catalog");
        // 原 config 种子行（fake-acp-agent path）保持不动。
        let claude_row = catalog_row(&catalog, "claude");
        let fake = forward_slash(&support::fake_acp_agent_bin());
        assert_eq!(
            claude_row["path_raw"], fake,
            "the seeded claude path is not overwritten by the retired install: {claude_row}"
        );
    }

    /// spec「npm 缺失诚实报错」的进程级半边：PATH 里没有 npm → typed 400 +
    /// Node.js 指引，目录零变化、私有前缀未创建。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn install_without_npm_is_a_typed_400_and_leaves_no_trace() {
        let sb = Sandbox::new("testsuite_e2e", "agent-auto-install-nonpm");
        // 垫一个**非空但无 npm** 的目录作 PATH：工作台的 npm 探测必然失败。
        let empty_dir = sb.path.join("empty-bin");
        std::fs::create_dir_all(&empty_dir).expect("mkdir empty-bin");
        let path_env = support::forward_slash(&empty_dir);
        let cli = http_client();
        let _core = sb.spawn_core_extra(&[("PATH", path_env.as_str())]);
        wait_reachable(&cli, &sb).await;

        let (status, body) = post_json(
            &cli,
            &format!("{}/api/agents/install", sb.webui_url()),
            serde_json::json!({ "recipe": "opencode" }),
        )
        .await
        .expect("POST /api/agents/install");
        assert_eq!(status, 400, "npm missing is a typed 400: {body}");
        let err = body["error"].as_str().unwrap_or_default();
        assert!(err.contains("npm"), "{err}");
        assert!(err.contains("Node.js"), "minimal guidance: {err}");
        assert!(
            !sb.path.join("agent-tools").exists(),
            "no private prefix is created when npm is missing"
        );
    }
}

// ── embed-pi-agent-runtime 6.3 / own-sebas-agent 5.2：内置 `sebas` 槽位 ───────
// ─────────────────────────────────────────────────────────────────────────────
//
// 内置槽位执行体是**进程内内核**（slug `sebas`，恒在、只读词表），不依赖
// 外部 agent 二进制或 Node。本组用 `sebas fake-provider` 作 LLM 上游（内置
// agent-loop 确定性规则），经 BFF 登记 provider 接线——无需真实凭据即可确定性
// 复现。单进程装配下 in-process webui 恒随工作台进程，catalog 的 `sebas` 行
// 可达性直接来自同一进程的 execution_bodies。
mod builtin_sebas_agent {
    use super::*;

    /// 从 core 日志等 in-process webui 健康。
    async fn wait_dashboard_health(cli: &reqwest::Client, url: &str, hint: &Path) {
        let cli = cli.clone();
        let url = url.to_string();
        let hint = hint.to_path_buf();
        wait_for(
            "in-process webui health",
            Duration::from_secs(30),
            &hint,
            move || {
                let cli = cli.clone();
                let url = url.clone();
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
            },
        )
        .await;
    }

    /// 等 `sebas` 行出现在 catalog 且 `reachable` 符合期望，返回该行。
    async fn wait_sebas_row(
        cli: &reqwest::Client,
        url: &str,
        hint: &Path,
        reachable: bool,
    ) -> serde_json::Value {
        let cli = cli.clone();
        let url = url.to_string();
        let hint = hint.to_path_buf();
        wait_for(
            "the built-in sebas row to reach the expected availability",
            Duration::from_secs(25),
            &hint,
            move || {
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
                    v["agents"]
                        .as_array()?
                        .iter()
                        .find(|a| a["id"] == "sebas" && a["reachable"] == reachable)
                        .cloned()
                })
            },
        )
        .await
    }

    /// **未配置任何 provider** 的沙箱 → `sebas` 行 reachable=false，cause 指
    /// 配置面（「设置 → 模型」），不提安装/二进制/env 变量（进程内内核无需
    /// 安装，也不读内核专用的 env 凭据）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn sebas_slot_is_unavailable_without_a_provider() {
        let sb = Sandbox::new("testsuite_e2e", "builtin-sebas-absent");
        let cli = http_client();
        let (_core, dashboard_port) = sb.spawn_core_inprocess_webui(&[]);
        let dashboard = format!("http://127.0.0.1:{dashboard_port}");
        wait_dashboard_health(&cli, &dashboard, &sb.path).await;

        let agents_url = format!("{dashboard}/api/agents");
        let row = wait_sebas_row(&cli, &agents_url, &sb.path, false).await;
        assert_eq!(row["display"], "sebas", "{row}");
        let cause = row["cause"].as_str().unwrap_or_default();
        assert!(
            cause.contains("provider") && cause.contains("设置 → 模型"),
            "the cause must point at the provider configuration surface: {row}"
        );
        assert!(
            !cause.contains("安装") && !cause.contains("可执行"),
            "the in-process kernel never asks for an install: {row}"
        );
        assert!(
            !cause.contains("SEBAS_AGENT_PROVIDER_API_KEY")
                && !cause.contains("SEBAS_AGENT_ROUTER_URL"),
            "the cause must not name the retired kernel env vars: {row}"
        );
    }

    /// `/api/summary` 里内置 `sebas` 执行体的可用性。
    async fn sebas_body_ok(cli: &reqwest::Client, sb: &Sandbox) -> bool {
        let (status, summary) = get_json_status(cli, &format!("{}/api/summary", sb.webui_url()))
            .await
            .expect("summary");
        assert_eq!(status, 200, "summary: {summary}");
        summary["execution_bodies"]
            .as_array()
            .and_then(|bodies| {
                bodies
                    .iter()
                    .find(|b| b["name"].as_str() == Some("sebas"))
                    .map(|b| b["ok"].as_bool().unwrap_or(false))
            })
            .unwrap_or_else(|| panic!("no sebas execution body: {summary}"))
    }

    /// 进程内 fake provider（`base_url = "fake://"`）：**零子进程、零端口、零凭据**
    /// 也能让内置 `sebas` 槽位可达并跑完一整回合——沙箱里自始至终只有工作台
    /// 一个进程。断言可达性翻转、探测面的场景清单、场景模型应答与本地用量
    /// 入账（全链路的每一段都被触达）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn fake_provider_row_needs_no_process_and_completes_a_turn() {
        let sb = Sandbox::new("testsuite_e2e", "fake-provider-inprocess");
        let cli = http_client();
        let (_core, _dashboard_port) = sb.spawn_core_inprocess_webui(&[]);
        wait_reachable(&cli, &sb).await;

        assert!(
            !sebas_body_ok(&cli, &sb).await,
            "空注册表下 sebas 槽位不可达"
        );

        register_sebas_fake_provider(&cli, &sb).await;
        assert!(
            sebas_body_ok(&cli, &sb).await,
            "登记 fake provider 后立即可达（无需重启）"
        );

        // 探测面：fake 行没有上游端点，探测直接给场景模型清单（零网络）。
        let probe = cli
            .post(format!("{}/api/providers/sebasup/probe", sb.webui_url()))
            .send()
            .await
            .expect("probe fake provider");
        assert_eq!(
            probe.status().as_u16(),
            200,
            "fake 探测不得因无 base URL 被拒"
        );
        let probe: serde_json::Value = probe.json().await.expect("probe json");
        let probed: Vec<&str> = probe["models"]
            .as_array()
            .map(|m| m.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert!(
            probed.contains(&"test/text") && probed.contains(&"test/error"),
            "探测面给的是场景模型清单: {probed:?}"
        );

        // 整回合：场景模型的确定性应答经内核落到转录。
        let project_id = scene_project_id(&cli, &sb).await;
        let mut ws = ws_subscribe(&sb).await;
        let key =
            sebas_create_session(&cli, &sb, &project_id, "hello fake", Some("test/text")).await;
        let trace = drive_sebas_turn(&mut ws, &key, Duration::from_secs(60)).await;
        let joined = trace.joined();
        assert!(
            joined.contains("I'm test provider") && joined.contains("hello fake"),
            "场景模型的回显应答必须落到转录: {joined}"
        );

        // 用量面：内核回合如实入本地账本（不经 router）。
        let ledger = sb.path.join("usage_local.db");
        let hint = sb.path.clone();
        let rows = wait_for(
            "the fake turn to reach the local usage ledger",
            Duration::from_secs(20),
            &hint,
            {
                let ledger = ledger.clone();
                move || {
                    let ledger = ledger.clone();
                    Box::pin(async move {
                        let rows = read_local_usage_rows(&ledger);
                        (!rows.is_empty()).then_some(rows)
                    })
                }
            },
        )
        .await;
        let last = rows.last().expect("row");
        assert_eq!(last.model.as_deref(), Some("test/text"), "{rows:?}");
        assert_eq!(last.status, 200, "成功回合入账: {rows:?}");

        // 结构性证据：从未起过任何 fake 上游子进程（无日志、无 journal）。
        assert!(
            !sb.path.join("fake-provider.log").exists()
                && !sb.path.join("fake-provider-journal.jsonl").exists(),
            "进程内 fake 不得拉起假上游子进程"
        );
    }

    /// model 级激活：HTTP provider 行（端点指向**无人监听**的端口）上把模型名
    /// 写成 `fake/text` → 回合进程内应答。真拨号必然失败，回合成功即证明没有
    /// 出网；同一行上的普通模型仍如实拨号（此处必然失败）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn fake_model_prefix_answers_without_dialing_the_endpoint() {
        let sb = Sandbox::new("testsuite_e2e", "fake-model-prefix");
        let cli = http_client();
        let (_core, _dashboard_port) = sb.spawn_core_inprocess_webui(&[]);
        wait_reachable(&cli, &sb).await;

        // 端点指向一个刚释放的端口——没有任何进程在听。
        let dead = support::free_port();
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/providers", sb.webui_url()),
            serde_json::json!({
                "name": "deadup",
                "base_url": format!("http://127.0.0.1:{dead}"),
                "api_key": "sk-dead-endpoint",
                "models": ["real-model"],
            }),
        )
        .await
        .expect("create dead-endpoint provider");
        assert_eq!(status, 201, "provider create: {body}");

        let project_id = scene_project_id(&cli, &sb).await;
        let mut ws = ws_subscribe(&sb).await;

        // `fake/text` → 进程内应答（端点不可达也成功）。
        let fake_key =
            sebas_create_session(&cli, &sb, &project_id, "hello fake", Some("fake/text")).await;
        let trace = drive_sebas_turn(&mut ws, &fake_key, Duration::from_secs(60)).await;
        assert!(
            trace.joined().contains("I'm test provider"),
            "fake/* 模型必须进程内应答: {}",
            trace.joined()
        );

        // 普通模型 → 照常出网，端点无人监听，如实失败。
        let dial_key =
            sebas_create_session(&cli, &sb, &project_id, "dial me", Some("real-model")).await;
        let _ = drive_sebas_turn(&mut ws, &dial_key, Duration::from_secs(60)).await;
        let detail: serde_json::Value = cli
            .get(format!("{}/api/sessions/{dial_key}", sb.webui_url()))
            .send()
            .await
            .expect("session detail")
            .json()
            .await
            .expect("detail json");
        assert_eq!(
            detail["status_slug"].as_str(),
            Some("failed"),
            "普通模型必须真的去拨号并如实失败: {detail}"
        );
    }

    /// 内置 `sebas` 内核的会话级模型切换（进程级证据）：fake provider 行带
    /// 两个场景模型 → 建会话跑一回合 → `POST /api/sessions/{key}/model` 切
    /// 模型 → `current_model` 跟随、转录落 `model_change` 回执，且下一回合
    /// 确实按新模型应答（`test/thinking` 带 thinking 块）。
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn builtin_kernel_model_switch_applies_and_leaves_a_receipt() {
        let sb = Sandbox::new("testsuite_e2e", "sebas-model-switch");
        let cli = http_client();
        let (_core, _dashboard_port) = sb.spawn_core_inprocess_webui(&[]);
        wait_reachable(&cli, &sb).await;

        let (status, body) = post_json(
            &cli,
            &format!("{}/api/providers", sb.webui_url()),
            serde_json::json!({
                "name": "sebasup",
                "base_url": "fake://",
                "models": ["test/text", "test/thinking"],
            }),
        )
        .await
        .expect("create fake provider with a model surface");
        assert_eq!(status, 201, "fake provider create: {body}");

        let project_id = scene_project_id(&cli, &sb).await;
        let key =
            sebas_create_session(&cli, &sb, &project_id, "first turn", Some("test/text")).await;
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        // 切前：current_model 是创建时选定的模型。
        let (_status, before) = get_json_status(&cli, &detail_url)
            .await
            .expect("snapshot before the switch");
        assert_eq!(
            before["current_model"].as_str(),
            Some("test/text"),
            "{before}"
        );

        // 切换：200；快照 current_model 跟随。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/model", sb.webui_url()),
            serde_json::json!({ "model_id": "test/thinking" }),
        )
        .await
        .expect("switch model");
        assert_eq!(status, 200, "model switch: {body}");
        let after = wait_for(
            "the switched model to reach the snapshot",
            Duration::from_secs(15),
            &sb.path.clone(),
            {
                let cli = cli.clone();
                let url = detail_url.clone();
                move || {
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
                        (v["current_model"].as_str() == Some("test/thinking")).then_some(v)
                    })
                }
            },
        )
        .await;

        // 回执：`model_change` 一等契约条目（from → to）。
        let receipt = after["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .find(|entry| entry["element_type"].as_str() == Some("model_change"))
            .unwrap_or_else(|| panic!("model_change receipt must land: {after}"));
        let payload: serde_json::Value =
            serde_json::from_str(receipt["content"].as_str().expect("receipt content"))
                .expect("receipt payload is JSON");
        assert_eq!(payload["from"].as_str(), Some("test/text"), "{payload}");
        assert_eq!(payload["to"].as_str(), Some("test/thinking"), "{payload}");

        // 下一回合按新模型应答，且模型不回跳。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/message", sb.webui_url()),
            serde_json::json!({ "message": "second turn" }),
        )
        .await
        .expect("follow-up");
        assert_eq!(status, 200, "follow-up must be accepted: {body}");
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (_status, settled) = get_json_status(&cli, &detail_url)
            .await
            .expect("snapshot after the follow-up");
        let entries = settled["entries"].as_array().expect("entries");
        assert!(
            entries
                .iter()
                .any(|entry| entry["element_type"].as_str() == Some("thinking")),
            "新模型的 thinking 块必须落到转录: {entries:?}"
        );
        assert_eq!(
            settled["current_model"].as_str(),
            Some("test/thinking"),
            "切换后的模型不得回跳: {settled}"
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// agent-task-center 10.1：任务中心进程级旅程
//
// 真实 core + 独立 webui 进程 + 真实 `bd`（≥ 1.3.4）+ ACP 桩：
// 项目注册 → 任务面板首访（惰性 `bd init`）→ 建任务 → 人认领 → 从任务开
// 会话（`task_id` 透传）→ ACP 桩回合正常完成 → 关闭会话触发引擎终态
// 联动（任务自动进评审）→ reviewer 关闭 → 任务落 done 区。
//
// 隔离红线（11.3）：`bd init` 会**向上发现祖先 `.beads`**——沙箱根在仓库
// 内（`target/tests/...`），直接在该目录 init 会命中操作员真实的 sebas 仓库
// 库（更糟：后续每条 `bd -C` 都写进真实库）。本旅程因此把项目目录放到
// /tmp 的一次性目录（`sebas-task-center-e2e-*`），并把 core/webui 的
// `SEBAS_WORKSPACE_ROOT` 一并指过去；`SEBAS_HOME`/`HOME` 仍由沙箱钉住，
// bd 的全局状态（`~/.beads`、`~/.config/bd`、`~/.dolt`）不出沙箱。
//
// restore-webui-auth 6.2：本模块的旅程跑在 **auth 未配置**（`off`）形态，
// 断言「无调用者身份 ⇒ 看板不做身份裁决」：claim / close 照常成功、`bd`
// 的 actor 回落沙箱钉的 `BEADS_ACTOR`、`/api/auth/me` 如实报 `off`、rbac
// 专用面 `/api/users` 不注册。rbac 形态的 actor 与评审闸另有进程级旅程
// [`task_center_rbac_journey`]（沙箱写 `auth = "rbac"` + env 引导 root +
// 登录 cookie）以及 fixture 级用例（`crates/sebas-webui/tests/
// task_center_api_test.rs` 的 6 条 rbac 契约，已在默认门禁内）。
// ═══════════════════════════════════════════════════════════════════════════
mod task_center {
    use super::*;

    /// `bd` 可执行文件：`SEBAS_BD_BIN` 显式覆盖优先，否则 `PATH` 上的 `bd`。
    pub(super) fn bd_bin() -> std::path::PathBuf {
        std::env::var_os(sebas_webui::beads_client::BD_BIN_ENV)
            .map(std::path::PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| "bd".into())
    }

    pub(super) fn bd_available() -> bool {
        std::process::Command::new(bd_bin())
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    /// 在 `/tmp` 下开一个一次性根目录（任务中心项目 + workspace root 的
    /// 共同祖先）。不用 `Sandbox` 自带的 `target/tests` 路径：那在仓库内，
    /// `bd init` 会向上撞到操作员的真实 `.beads`（见模块头）。
    pub(super) fn task_center_root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("sebas-task-center-e2e-")
            .tempdir()
            .expect("create task-center root")
    }

    /// 依次读 WebSocket 帧，直到满足谓词（`session.resync` 等无关键跳过）。
    async fn ws_wait_frame(
        ws: &mut WsStream,
        what: &str,
        pred: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        for _ in 0..40 {
            let frame = next_ws_frame(ws).await;
            if pred(&frame) {
                return frame;
            }
        }
        panic!("timed out waiting for ws frame: {what}");
    }

    /// 轮询 `GET /api/projects/{id}/tasks/{task_id}` 直到谓词成立。
    async fn wait_task(
        cli: &reqwest::Client,
        sb: &Sandbox,
        task_url: &str,
        what: &str,
        pred: impl Fn(&serde_json::Value) -> bool + Send + Sync + 'static,
    ) -> serde_json::Value {
        let cli = cli.clone();
        let url = task_url.to_string();
        let hint = sb.path.clone();
        let pred = std::sync::Arc::new(pred);
        wait_for(what, Duration::from_secs(30), &hint, move || {
            let cli = cli.clone();
            let url = url.clone();
            let pred = pred.clone();
            Box::pin(async move {
                let v = cli
                    .get(&url)
                    .send()
                    .await
                    .ok()?
                    .json::<serde_json::Value>()
                    .await
                    .ok()?;
                pred(&v).then_some(v)
            })
        })
        .await
    }

    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn task_center_lifecycle_journey() {
        if !bd_available() {
            panic!(
                "任务中心 e2e 需要 bd >= 1.3.4：把 {} 指向可执行文件或加入 PATH",
                sebas_webui::beads_client::BD_BIN_ENV
            );
        }
        let sb = Sandbox::new("testsuite_e2e", "task-center");
        // 项目目录与 workspace root 落在仓库之外的 /tmp 一次性目录（bd 的
        // 祖先 `.beads` 发现不得命中操作员真实库）。
        let root = task_center_root();
        let project_dir = root.path().join("task-project");
        std::fs::create_dir_all(&project_dir).expect("mkdir task project");
        let project_path = forward_slash(&project_dir);
        let root_path = forward_slash(root.path());

        let cli = http_client();
        // 人 = `alice`（bd 默认 actor 经 BEADS_ACTOR 钉定，claim 的
        // assignee 断言才有确定性——沙箱不继承宿主 USER 的偶然值）。
        let extra: Vec<(&str, &str)> = vec![
            ("SEBAS_WORKSPACE_ROOT", &root_path),
            ("BEADS_ACTOR", "alice"),
        ];
        let _core = sb.spawn_core_extra(&extra);
        support::wait_reachable(&cli, &sb).await;

        // 0) auth 未配置：任务中心旅程跑在「无调用者身份」形态——`/api/auth/me`
        //    恒 200 且如实报 `off` / 未认证 / 无用户名与角色；rbac 专用面
        //    `/api/users` 不注册（404，而不是被登录门拦成 401）。看板的
        //    claim / close 因此不做任何身份裁决（下面 5 / 10 步照常成功）。
        let (status, me) = get_json_status(&cli, &format!("{}/api/auth/me", sb.webui_url()))
            .await
            .expect("auth me");
        assert_eq!(status, 200, "auth/me 恒 200: {me}");
        assert_eq!(me["mode"], "off", "沙箱未配 auth: {me}");
        assert_eq!(me["authenticated"], false, "{me}");
        assert!(me["username"].is_null(), "off 模式无用户名: {me}");
        assert!(me["role"].is_null(), "off 模式无角色: {me}");
        let users_status = cli
            .get(format!("{}/api/users", sb.webui_url()))
            .send()
            .await
            .expect("GET /api/users")
            .status()
            .as_u16();
        assert_eq!(users_status, 404, "off 模式不注册 /api/users");

        // 1) 项目注册（workspace root 内的新目录）。
        let (status, project) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": project_path }),
        )
        .await
        .expect("register task project");
        assert_eq!(status, 201, "register project: {project}");
        let project_id = project["id"].as_str().expect("project id").to_string();
        let tasks_url = format!("{}/api/projects/{project_id}/tasks", sb.webui_url());

        // 2) 看板订阅（进程级：webui 进程内的 per-project 泵 + WS 桥）。
        let mut ws = ws_connect(&sb.webui_url()).await;
        {
            use futures_util::SinkExt;
            ws.send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({
                    "id": 1,
                    "method": "tasks.watch",
                    "params": { "project_id": project_id },
                })
                .to_string(),
            ))
            .await
            .expect("send tasks.watch");
        }
        let reply = ws_wait_frame(&mut ws, "tasks.watch reply", |frame| frame["id"] == 1).await;
        assert_eq!(
            reply["result"]["status"], "watching",
            "tasks.watch reply: {reply}"
        );

        // 3) 任务面板首访：惰性 `bd init` + 空列表。
        let (status, body) = get_json_status(&cli, &tasks_url).await.expect("list tasks");
        assert_eq!(status, 200, "first task panel visit: {body}");
        assert_eq!(body["tasks"], serde_json::json!([]), "fresh board: {body}");
        assert!(
            project_dir.join(".beads").is_dir(),
            "首次访问必须在项目目录内跑 bd init（.beads/ 的落点）"
        );

        // 4) 建任务（reviewer 元数据落 beads issue）。
        let (status, created) = post_json(
            &cli,
            &tasks_url,
            serde_json::json!({
                "title": "Ship the task center",
                "description": "进程级 e2e 旅程",
                "reviewer": "claude",
            }),
        )
        .await
        .expect("create task");
        assert_eq!(status, 201, "create task: {created}");
        let task_id = created["id"].as_str().expect("task id").to_string();
        assert_eq!(created["status"], "open");
        assert_eq!(created["metadata"]["reviewer"], "claude");

        // 5) 人认领（beads 原子 claim → in_progress + assignee）。
        let (status, claimed) = post_json(
            &cli,
            &format!("{tasks_url}/{task_id}/claim"),
            serde_json::json!({}),
        )
        .await
        .expect("claim task");
        assert_eq!(status, 200, "claim: {claimed}");
        assert_eq!(claimed["status"], "in_progress");
        assert_eq!(claimed["assignee"], "alice", "claim records the actor");

        // 6) WS 推送：`task_updated` 携带完整 issue 快照（无回查）。订阅早于
        //    建任务，泵从 seq 0 起放——先到达的是 create 事件，这里等认领
        //    那条（同一任务的 in_progress 快照）。
        let event = ws_wait_frame(&mut ws, "task_updated (claim)", |frame| {
            frame["method"] == "task_updated"
                && frame["params"]["issue"]["id"] == task_id.as_str()
                && frame["params"]["issue"]["status"] == "in_progress"
        })
        .await;
        assert_eq!(event["params"]["project_id"], project_id.as_str());
        assert_eq!(event["params"]["issue"]["assignee"], "alice");

        // 7) 从任务开一轮会话（`task_id` 透传到 session_map）。
        let (status, session) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "prompt": "hello",
                "agent": "claude",
                "project_id": project_id,
                "task_id": task_id,
            }),
        )
        .await
        .expect("create session from task");
        assert_eq!(status, 201, "create session: {session}");
        let key = session["key"].as_str().expect("session key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());

        // 8) ACP 桩回合正常完成；会话详情回显 task_id（9.1 回链数据源）。
        wait_turn_done(&cli, &sb, &detail_url).await;
        let (status, detail) = get_json_status(&cli, &detail_url)
            .await
            .expect("session detail");
        assert_eq!(status, 200);
        assert_eq!(
            detail["task_id"],
            task_id.as_str(),
            "task_id round-trips: {detail}"
        );

        // 9) 关闭会话（终态 Closed + 正常完成回合）→ 引擎 hook 加 in-review。
        let (status, closed_session) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/close", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("close session");
        assert_eq!(status, 200, "close session: {closed_session}");

        let task_url = format!("{tasks_url}/{task_id}");
        let reviewed = wait_task(
            &cli,
            &sb,
            &task_url,
            "task auto-advances to in-review",
            |v| {
                v["labels"]
                    .as_array()
                    .is_some_and(|labels| labels.iter().any(|label| label == "in-review"))
            },
        )
        .await;
        assert_eq!(
            reviewed["status"], "in_progress",
            "in-review 是 label 而非 status: {reviewed}"
        );

        // 10) reviewer 关闭（人是放行档）→ closed，看板归 done 区。
        let (status, closed) = post_json(
            &cli,
            &format!("{tasks_url}/{task_id}/close"),
            serde_json::json!({ "reason": "reviewed" }),
        )
        .await
        .expect("close task");
        assert_eq!(status, 200, "close task: {closed}");
        assert_eq!(closed["status"], "closed");
        assert_eq!(closed["close_reason"], "reviewed");

        let (status, board) = get_json_status(&cli, &tasks_url)
            .await
            .expect("board after close");
        assert_eq!(status, 200);
        let rows = board["tasks"].as_array().expect("task list");
        let row = rows
            .iter()
            .find(|task| task["id"] == task_id.as_str())
            .expect("closed task still on the board (done region)");
        assert_eq!(row["status"], "closed", "done region row: {row}");

        {
            use futures_util::SinkExt;
            let _ = ws
                .send(tokio_tungstenite::tungstenite::Message::Close(None))
                .await;
        }
    }

    /// 内置 `sebas` 会话推进任务（sebas-9wyq）：默认执行体上「从任务开会话 →
    /// 回合正常完成 → 操作者关闭」必须把任务推进到 `in-review`——此前只有
    /// ACP 引擎路径会调用终态钩子，内置会话关闭永远不动任务。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn builtin_kernel_task_session_advances_to_in_review() {
        if !bd_available() {
            panic!(
                "任务中心 e2e 需要 bd >= 1.3.4：把 {} 指向可执行文件或加入 PATH",
                sebas_webui::beads_client::BD_BIN_ENV
            );
        }
        let sb = Sandbox::new("testsuite_e2e", "task-center-builtin");
        let root = task_center_root();
        let project_dir = root.path().join("builtin-task-project");
        std::fs::create_dir_all(&project_dir).expect("mkdir builtin task project");
        let project_path = forward_slash(&project_dir);
        let root_path = forward_slash(root.path());
        let extra: Vec<(&str, &str)> = vec![
            ("SEBAS_WORKSPACE_ROOT", &root_path),
            ("BEADS_ACTOR", "alice"),
        ];
        let cli = http_client();
        let _core = sb.spawn_core_extra(&extra);
        support::wait_reachable(&cli, &sb).await;

        // 内置内核可达：进程内 fake provider，模型面选纯正文场景模型
        // （`test/text`）——不触发工具审批，回合正常完成。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/providers", sb.webui_url()),
            serde_json::json!({
                "name": "sebasup",
                "base_url": "fake://",
                "models": ["test/text"],
            }),
        )
        .await
        .expect("register in-process fake provider");
        assert_eq!(status, 201, "fake provider create: {body}");

        let (status, project) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": project_path }),
        )
        .await
        .expect("register builtin task project");
        assert_eq!(status, 201, "register project: {project}");
        let project_id = project["id"].as_str().expect("project id").to_string();
        let tasks_url = format!("{}/api/projects/{project_id}/tasks", sb.webui_url());

        // 任务面板首访（惰性 bd init），再建任务。
        let (status, board) = get_json_status(&cli, &tasks_url)
            .await
            .expect("first task panel visit");
        assert_eq!(status, 200, "task board init: {board}");
        let (status, created) = post_json(
            &cli,
            &tasks_url,
            serde_json::json!({ "title": "Built-in kernel task" }),
        )
        .await
        .expect("create task");
        assert_eq!(status, 201, "create task: {created}");
        let task_id = created["id"].as_str().expect("task id").to_string();
        // 人认领 → in_progress（任务推进的合法前提；in-review 是 label）。
        let (status, claimed) = post_json(
            &cli,
            &format!("{tasks_url}/{task_id}/claim"),
            serde_json::json!({}),
        )
        .await
        .expect("claim task");
        assert_eq!(status, 200, "claim task: {claimed}");
        assert_eq!(claimed["status"], "in_progress");

        // 任务 → 内置 sebas 会话（默认执行体）。
        let (status, session) = post_json(
            &cli,
            &format!("{}/api/sessions", sb.webui_url()),
            serde_json::json!({
                "prompt": "hello",
                "agent": "sebas",
                "model": "test/text",
                "project_id": project_id,
                "task_id": task_id,
            }),
        )
        .await
        .expect("create builtin session from task");
        assert_eq!(status, 201, "create builtin session: {session}");
        let key = session["key"].as_str().expect("session key").to_string();
        let detail_url = format!("{}/api/sessions/{key}", sb.webui_url());
        wait_turn_done(&cli, &sb, &detail_url).await;

        let (status, closed) = post_json(
            &cli,
            &format!("{}/api/sessions/{key}/close", sb.webui_url()),
            serde_json::json!({}),
        )
        .await
        .expect("close builtin session");
        assert_eq!(status, 200, "close session: {closed}");

        let task_url = format!("{tasks_url}/{task_id}");
        let reviewed = wait_task(
            &cli,
            &sb,
            &task_url,
            "builtin session close advances the task to in-review",
            |v| {
                v["labels"]
                    .as_array()
                    .is_some_and(|labels| labels.iter().any(|label| label == "in-review"))
            },
        )
        .await;
        assert_eq!(
            reviewed["status"], "in_progress",
            "in-review 是 label 而非 status: {reviewed}"
        );
    }

    /// 11.1 总开关完整性：`task_center_enabled = false` 时**每一个**任务面
    /// 端点（10 个 HTTP + WS `tasks.watch` 订阅）都 503 并点名配置键——不是
    /// 只挡列表入口。项目注册面（`/api/projects`）不属于任务面，照常 201。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn task_center_disabled_gates_every_endpoint() {
        let sb = Sandbox::new("testsuite_e2e", "task-center-disabled");
        // 沙箱模板缺省不写该键（= 默认 true）；spawn 前在 [service.webui]
        // 段内追加显式关闭，单进程工作台读到 false。
        let config = std::fs::read_to_string(&sb.config_path).expect("read sandbox config");
        let port_line = format!("port = {}", sb.webui_port);
        let patched = config.replace(
            &port_line,
            &format!("{port_line}\ntask_center_enabled = false"),
        );
        assert_ne!(patched, config, "[service.webui] 段应含 port 行");
        std::fs::write(&sb.config_path, patched).expect("write sandbox config");

        let project_dir = sb.path.join("gated-project");
        std::fs::create_dir_all(&project_dir).expect("mkdir gated project");
        let project_path = forward_slash(&project_dir);

        let cli = http_client();
        let _core = sb.spawn_core_extra(&[]);
        support::wait_reachable(&cli, &sb).await;

        // 项目注册面不受任务开关影响（它不属于任务面）。
        let (status, project) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": project_path }),
        )
        .await
        .expect("register gated project");
        assert_eq!(status, 201, "项目注册面应照常可用: {project}");

        let project_id = project["id"].as_str().expect("project id").to_string();
        let tasks_url = format!("{}/api/projects/{project_id}/tasks", sb.webui_url());
        let task_url = format!("{tasks_url}/tsk-gated");
        let key = "task_center_enabled";

        let pinned = |label: &str, status: u16, body: &serde_json::Value| {
            assert_eq!(status, 503, "{label} 必须 503: {body}");
            assert!(
                body["error"].as_str().unwrap_or_default().contains(key),
                "{label} 必须点名配置键 {key}: {body}"
            );
        };

        // GET 面：list / show。
        for (label, url) in [
            ("GET list", tasks_url.as_str()),
            ("GET show", task_url.as_str()),
        ] {
            let (status, body) = get_json_status(&cli, url).await.expect(label);
            pinned(label, status, &body);
        }
        // POST 面：create / refresh / claim / release / assign / review /
        // close / comment。
        let post_cases: Vec<(&str, String)> = vec![
            ("POST create", tasks_url.clone()),
            ("POST refresh", format!("{tasks_url}/refresh")),
            ("POST claim", format!("{task_url}/claim")),
            ("POST release", format!("{task_url}/release")),
            ("POST assign", format!("{task_url}/assign")),
            ("POST review", format!("{task_url}/review")),
            ("POST close", format!("{task_url}/close")),
            ("POST comment", format!("{task_url}/comment")),
        ];
        for (label, url) in &post_cases {
            let (status, body) = post_json(&cli, url, serde_json::json!({}))
                .await
                .expect(label);
            pinned(label, status, &body);
        }

        // WS 订阅同样被挡（gate 在 lookup_project 里，watch 与 HTTP 同源）。
        let mut ws = ws_connect(&sb.webui_url()).await;
        {
            use futures_util::SinkExt;
            ws.send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({
                    "id": 7,
                    "method": "tasks.watch",
                    "params": { "project_id": project_id },
                })
                .to_string(),
            ))
            .await
            .expect("send tasks.watch");
        }
        let reply = ws_wait_frame(&mut ws, "tasks.watch gated", |frame| frame["id"] == 7).await;
        assert_eq!(
            reply["error"]["code"], "project_unavailable",
            "关闭时 WS 订阅必须报 project_unavailable: {reply}"
        );
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains(key),
            "WS 错误必须点名配置键: {reply}"
        );
        {
            use futures_util::SinkExt;
            let _ = ws
                .send(tokio_tungstenite::tungstenite::Message::Close(None))
                .await;
        }
    }

    /// rbac 登录：换 `sebas_webui_session=…` cookie（取 Set-Cookie 首段）。
    async fn rbac_login(
        cli: &reqwest::Client,
        base: &str,
        username: &str,
        password: &str,
    ) -> String {
        let resp = cli
            .post(format!("{base}/api/auth/login"))
            .json(&serde_json::json!({ "username": username, "password": password }))
            .send()
            .await
            .unwrap_or_else(|e| panic!("login as {username}: {e}"));
        assert_eq!(resp.status().as_u16(), 200, "login as {username}");
        resp.headers()
            .get("set-cookie")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_else(|| panic!("login as {username} must set a session cookie"))
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string()
    }

    /// 带 cookie 的 GET / POST：返回（状态码，JSON 体；非 JSON 体记 Null）。
    async fn request_authed(
        cli: &reqwest::Client,
        method: reqwest::Method,
        url: &str,
        cookie: Option<&str>,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut request = cli.request(method, url);
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let resp = request
            .send()
            .await
            .unwrap_or_else(|e| panic!("request {url}: {e}"));
        let status = resp.status().as_u16();
        let json = resp.json().await.unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    async fn get_authed(
        cli: &reqwest::Client,
        url: &str,
        cookie: Option<&str>,
    ) -> (u16, serde_json::Value) {
        request_authed(cli, reqwest::Method::GET, url, cookie, None).await
    }

    async fn post_authed(
        cli: &reqwest::Client,
        url: &str,
        cookie: &str,
        body: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        request_authed(cli, reqwest::Method::POST, url, Some(cookie), Some(body)).await
    }

    /// 进程级 rbac 旅程（restore-webui-auth 6.2 的进程层）：沙箱写
    /// `auth = "rbac"`、root 经 env 引导、登录后带 cookie 走全链路——未登录
    /// 401、`/api/auth/me` 如实报 rbac、member 管不了用户、claim 以会话用户名
    /// 做 `bd --actor`、评审闸（agent 非 reviewer 403 且任务不变 / reviewer
    /// 200 / 人类恒放行）、登出后 cookie 失效。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn task_center_rbac_journey() {
        if !bd_available() {
            panic!(
                "任务中心 e2e 需要 bd >= 1.3.4：把 {} 指向可执行文件或加入 PATH",
                sebas_webui::beads_client::BD_BIN_ENV
            );
        }
        const PASSWORD: &str = "sandbox-password8";

        let sb = Sandbox::new("testsuite_e2e", "task-center-rbac");
        // spawn 前在 [service.webui] 段内追加 auth = "rbac"。
        let config = std::fs::read_to_string(&sb.config_path).expect("read sandbox config");
        let port_line = format!("port = {}", sb.webui_port);
        let patched = config.replace(&port_line, &format!("{port_line}\nauth = \"rbac\""));
        assert_ne!(patched, config, "[service.webui] 段应含 port 行");
        std::fs::write(&sb.config_path, patched).expect("write sandbox config");

        // 项目目录与 workspace root 落在仓库之外的 /tmp 一次性目录（bd 的
        // 祖先 `.beads` 发现不得命中操作员真实库）。
        let root = task_center_root();
        let project_dir = root.path().join("task-project");
        std::fs::create_dir_all(&project_dir).expect("mkdir task project");
        let project_path = forward_slash(&project_dir);
        let root_path = forward_slash(root.path());
        let auth_db = forward_slash(&sb.path.join("auth.db"));

        let cli = http_client();
        // `BEADS_ACTOR` 故意钉成别的名字：rbac 下 claim 的 assignee 必须来自
        // 会话用户名（`bd --actor <username>`），不是这个回落值。
        let extra: Vec<(&str, &str)> = vec![
            ("SEBAS_WORKSPACE_ROOT", &root_path),
            ("SEBAS_WEBUI_AUTH_DB", &auth_db),
            ("SEBAS_WEBUI_USER", "alice"),
            ("SEBAS_WEBUI_PASSWORD", PASSWORD),
            ("BEADS_ACTOR", "sandbox-fallback"),
        ];
        // rbac 下 `/api/summary` 要凭据，就绪只能等 `/health`（start_extra）。
        let _core = sb.start_extra(&extra).await;
        let base = sb.webui_url();

        // 0) 未登录：API 401；`/api/auth/me` 恒 200 且如实报 rbac / 未认证。
        let (status, _) = get_authed(&cli, &format!("{base}/api/projects"), None).await;
        assert_eq!(status, 401, "rbac 下无凭据的 API 必须是 401");
        let (status, me) = get_authed(&cli, &format!("{base}/api/auth/me"), None).await;
        assert_eq!(status, 200, "auth/me 恒 200: {me}");
        assert_eq!(me["mode"], "rbac", "{me}");
        assert_eq!(me["authenticated"], false, "{me}");

        // 1) root（env 引导的 alice）登录；建两个 member：claude（config 里的
        //    agent kind）与 sebas（内置主体）；member 管不了用户。
        let alice = rbac_login(&cli, &base, "alice", PASSWORD).await;
        let (status, users) = get_authed(&cli, &format!("{base}/api/users"), Some(&alice)).await;
        assert_eq!(status, 200, "root 列用户: {users}");
        for username in ["claude", "sebas"] {
            let (status, created) = post_authed(
                &cli,
                &format!("{base}/api/users"),
                &alice,
                serde_json::json!({
                    "username": username,
                    "password": PASSWORD,
                    "role": "member",
                }),
            )
            .await;
            assert_eq!(status, 201, "create user {username}: {created}");
        }
        let claude = rbac_login(&cli, &base, "claude", PASSWORD).await;
        let sebas = rbac_login(&cli, &base, "sebas", PASSWORD).await;
        let (status, body) = get_authed(&cli, &format!("{base}/api/users"), Some(&claude)).await;
        assert_eq!(status, 403, "member 不得管用户: {body}");

        // 2) 项目注册 + 任务面板首访（惰性 `bd init` + 空列表）。
        let (status, project) = post_authed(
            &cli,
            &format!("{base}/api/projects"),
            &alice,
            serde_json::json!({ "path": project_path }),
        )
        .await;
        assert_eq!(status, 201, "register project: {project}");
        let project_id = project["id"].as_str().expect("project id").to_string();
        let tasks_url = format!("{base}/api/projects/{project_id}/tasks");
        let (status, board) = get_authed(&cli, &tasks_url, Some(&alice)).await;
        assert_eq!(status, 200, "first task panel visit: {board}");
        assert_eq!(board["tasks"], serde_json::json!([]), "fresh board: {board}");
        assert!(
            project_dir.join(".beads").is_dir(),
            "首次访问必须在项目目录内跑 bd init（.beads/ 的落点）"
        );

        // 3) 建任务（reviewer = claude）；alice 认领 → assignee 是会话用户名。
        let (status, created) = post_authed(
            &cli,
            &tasks_url,
            &alice,
            serde_json::json!({
                "title": "Ship the rbac task center",
                "description": "进程级 rbac 旅程",
                "reviewer": "claude",
            }),
        )
        .await;
        assert_eq!(status, 201, "create task: {created}");
        let task_id = created["id"].as_str().expect("task id").to_string();
        assert_eq!(created["metadata"]["reviewer"], "claude");
        let (status, claimed) = post_authed(
            &cli,
            &format!("{tasks_url}/{task_id}/claim"),
            &alice,
            serde_json::json!({}),
        )
        .await;
        assert_eq!(status, 200, "claim: {claimed}");
        assert_eq!(claimed["status"], "in_progress");
        assert_eq!(
            claimed["assignee"], "alice",
            "claim 必须以会话用户名做 bd actor: {claimed}"
        );

        // 4) 评审闸：agent 主体非 reviewer → 403，且任务不被改动。
        let task_url = format!("{tasks_url}/{task_id}");
        let (status, refused) = post_authed(
            &cli,
            &format!("{task_url}/close"),
            &sebas,
            serde_json::json!({ "reason": "reviewed" }),
        )
        .await;
        assert_eq!(status, 403, "非 reviewer 的 agent 主体必须被拒: {refused}");
        let (status, unchanged) = get_authed(&cli, &task_url, Some(&alice)).await;
        assert_eq!(status, 200, "show after refused close: {unchanged}");
        assert_ne!(
            unchanged["status"], "closed",
            "被拒的 close 不得改动任务: {unchanged}"
        );

        // 5) reviewer 本人 → 200 关闭。
        let (status, closed) = post_authed(
            &cli,
            &format!("{task_url}/close"),
            &claude,
            serde_json::json!({ "reason": "reviewed" }),
        )
        .await;
        assert_eq!(status, 200, "reviewer 关闭: {closed}");
        assert_eq!(closed["status"], "closed");
        assert_eq!(closed["close_reason"], "reviewed");

        // 6) 人类恒放行：第二个任务同样点名 claude 评审，alice 直接关。
        let (status, created_b) = post_authed(
            &cli,
            &tasks_url,
            &alice,
            serde_json::json!({
                "title": "Closed by a human",
                "reviewer": "claude",
            }),
        )
        .await;
        assert_eq!(status, 201, "create task B: {created_b}");
        let task_b = created_b["id"].as_str().expect("task id").to_string();
        let (status, closed_b) = post_authed(
            &cli,
            &format!("{tasks_url}/{task_b}/close"),
            &alice,
            serde_json::json!({ "reason": "cancelled" }),
        )
        .await;
        assert_eq!(status, 200, "人类恒放行: {closed_b}");
        assert_eq!(closed_b["status"], "closed");

        // 7) 登出后旧 cookie 失效。
        let (status, _) = post_authed(
            &cli,
            &format!("{base}/api/auth/logout"),
            &alice,
            serde_json::json!({}),
        )
        .await;
        assert_eq!(status, 200, "logout");
        let (status, _) = get_authed(&cli, &format!("{base}/api/projects"), Some(&alice)).await;
        assert_eq!(status, 401, "登出后的 cookie 必须失效");
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// add-shell-cli 8.1：`sebas shell` 的进程级旅程
//
// `sebas shell` 是**客户端**：只打运行中工作台的 JSON API，绝不拉起/停止任何
// 进程，也不在 HOME / SEBAS_HOME / 工作区写任何文件。每个用例都把工作台、
// CLI 的 HOME 与所有落点钉进 `/tmp/sebas-shell-*` 一次性目录，端口取自
// probed 空闲端口（≠ 9797），凭据为零：上游是进程内 `protocol = "fake"`
// provider，ACP 侧是工作区构建的 `fake-acp-agent` 桩。
// ═══════════════════════════════════════════════════════════════════════════

/// `sebas shell` 子进程的一次运行结果。
struct ShellCli {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl ShellCli {
    fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// 跑一次 `sebas shell --url <url> <args>`：env 清空后只钉一次性
/// `HOME` / `SEBAS_HOME`（CLI 绝不读写操作员的真实 home）。
async fn run_shell_cli(
    url: &str,
    cwd: &Path,
    home: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> ShellCli {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_sebas"));
    cmd.arg("shell")
        .arg("--url")
        .arg(url)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("HOME", home)
        .env("SEBAS_HOME", home)
        .env("NO_COLOR", "1");
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    let output = cmd
        .output()
        .await
        .unwrap_or_else(|e| panic!("spawn sebas shell {args:?}: {e}"));
    ShellCli {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// 把沙箱 config 里的所有落点（`[workspace] root` / `[skills] dir` /
/// `[media] download_dir`，三者都以沙箱路径为前缀）整体改钉到 `/tmp` 一次性
/// root 下，返回 `(sandbox_path, root_path)`。
fn repin_sandbox_config(sb: &Sandbox, root: &Path) -> (String, String) {
    let sandbox_path = forward_slash(&sb.path);
    let root_path = forward_slash(root);
    let config = std::fs::read_to_string(&sb.config_path)
        .unwrap_or_else(|e| panic!("read sandbox config {}: {e}", sb.config_path.display()));
    let patched = config.replace(&sandbox_path, &root_path);
    assert_ne!(
        patched, config,
        "sandbox config must name its own paths (workspace/skills/media)"
    );
    std::fs::write(&sb.config_path, patched)
        .unwrap_or_else(|e| panic!("write sandbox config {}: {e}", sb.config_path.display()));
    (sandbox_path, root_path)
}

mod shell_cli {
    use super::*;

    /// `new` → 自动注册 → `message --wait` → `watch` → 双会话 `focus=0` →
    /// fakeacp `perm` 审批 → 失败终态 → 不可达 / 用法错 → CLI 零落盘。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn shell_client_journey() {
        let sb = Sandbox::new("testsuite_e2e", "shell-cli");
        // 工作台状态、HOME、workspace/skills/media 全钉进 /tmp 一次性目录。
        let root = tempfile::Builder::new()
            .prefix("sebas-shell-")
            .tempdir()
            .expect("create /tmp shell sandbox");
        let (_, root_path) = repin_sandbox_config(&sb, root.path());
        for dir in ["downloads", "agents-skills"] {
            std::fs::create_dir_all(root.path().join(dir)).expect("mkdir sandbox dir");
        }
        let project_dir = root.path().join("project");
        std::fs::create_dir_all(&project_dir).expect("mkdir project");

        // ACP 桩：`[acp.agents.fakeacp]`（沙箱缺省只装配 `claude`）。
        let fake_acp = support::fake_acp_agent_bin();
        assert!(
            fake_acp.exists(),
            "找不到 {}：先构建它——cargo build -p sebas-acp --bin fake-acp-agent",
            fake_acp.display()
        );
        let config = std::fs::read_to_string(&sb.config_path).expect("read sandbox config");
        assert!(
            !config.contains("[acp.agents.fakeacp]"),
            "fakeacp section appended twice"
        );
        std::fs::write(
            &sb.config_path,
            format!(
                "{config}\n[acp.agents.fakeacp]\ndriver = \"acp\"\ncommand = [\"{}\"]\n",
                forward_slash(&fake_acp)
            ),
        )
        .expect("append fakeacp agent");

        let _core = sb.spawn_core_extra(&[
            ("SEBAS_HOME", root_path.as_str()),
            ("HOME", root_path.as_str()),
            ("SEBAS_WORKSPACE_ROOT", root_path.as_str()),
        ]);
        let cli = http_client();
        wait_reachable(&cli, &sb).await;
        assert_ne!(sb.webui_port, 9797, "sandbox must never bind 9797");

        // 零真实凭据：进程内 fake provider（无端点、无 key）。
        let (status, body) = post_json(
            &cli,
            &format!("{}/api/providers", sb.webui_url()),
            serde_json::json!({ "name": "fake", "base_url": "fake://" }),
        )
        .await
        .expect("register fake provider");
        assert_eq!(status, 201, "fake provider create: {body}");

        // 1) `new`：cwd 未注册 → 自动注册；stdout 只有 bare reference。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["new", "hi"],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(0),
            "new failed: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert_eq!(
            out.stdout.lines().count(),
            1,
            "stdout carries exactly the reference: {:?}",
            out.stdout
        );
        let reference = out.stdout.trim().to_string();
        assert!(!reference.is_empty(), "bare reference must be printed");
        assert!(
            out.stderr.contains("newly registered"),
            "auto-registration is reported on stderr: {}",
            out.stderr
        );

        // 请求体显式 `mode: "auto"` 的进程级证据：会话详情的 desired_mode。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["sessions", "show", &reference, "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "sessions show: {}", out.stderr);
        let detail: serde_json::Value = serde_json::from_str(&out.stdout).expect("detail json");
        assert_eq!(
            detail["desired_mode"], "auto",
            "the create request carries mode=auto: {detail}"
        );

        // 2) 首回合真跑完（watch 阻塞到 done，退出 0）。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["watch", &reference, "--until", "done", "--timeout", "120"],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(0),
            "watch --until done: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );

        // 3) `message --wait` 跑完真回合 → 退出 0，且打印增量 entries。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &[
                "message",
                &reference,
                "second turn",
                "--wait",
                "--timeout",
                "120",
            ],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(0),
            "message --wait: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert!(
            !out.stdout.trim().is_empty(),
            "the appended entries are printed on stdout"
        );

        // 4) 双会话 `sessions show` 恒带 focus=0：显示另一个会话后聚焦指针不动。
        //    聚焦指针由 ACP 侧持有（内置 `sebas` 内核不跟踪 focus），所以这里
        //    用两个 fakeacp 零轮占位——show 另一个之后 summary 的指针必须原样。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["sessions", "create", "--agent", "fakeacp"],
            &[],
        )
        .await;
        assert!(out.success(), "first fakeacp placeholder: {}", out.stderr);
        assert!(
            out.stderr.contains("reused"),
            "the registered ancestor is reused, not re-registered: {}",
            out.stderr
        );
        let reference_a = out.stdout.trim().to_string();
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["sessions", "create", "--agent", "fakeacp"],
            &[],
        )
        .await;
        assert!(out.success(), "second fakeacp placeholder: {}", out.stderr);
        let reference_b = out.stdout.trim().to_string();
        let (status, summary) = get_json_status(&cli, &format!("{}/api/summary", sb.webui_url()))
            .await
            .expect("summary before show");
        assert_eq!(status, 200);
        let focused_before = summary["active_session_key"].clone();
        assert!(
            focused_before.is_string(),
            "creating {reference_b} focuses it: {summary}"
        );
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["sessions", "show", &reference_a],
            &[],
        )
        .await;
        assert!(out.success(), "show the other session: {}", out.stderr);
        let (_, summary) = get_json_status(&cli, &format!("{}/api/summary", sb.webui_url()))
            .await
            .expect("summary after show");
        assert_eq!(
            summary["active_session_key"], focused_before,
            "showing {reference_a} must not move the focus pointer away from {reference_b}: {summary}"
        );

        // 5) fakeacp `perm`：--wait 泊车 → 3（stderr 带 request_id/tool_name/args）
        //    → approvals answer allow_once → 再等 → 0。复用第一个占位。
        let acp_ref = reference_a;
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["message", &acp_ref, "perm", "--wait", "--timeout", "120"],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(3),
            "a parked approval exits 3: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert!(
            out.stderr.contains("tc-"),
            "stderr names the request id: {}",
            out.stderr
        );
        assert!(
            out.stderr.contains("Bash"),
            "stderr names the tool: {}",
            out.stderr
        );
        assert!(
            out.stderr.contains("rm -rf /"),
            "stderr carries the tool arguments: {}",
            out.stderr
        );

        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["approvals", "list", &acp_ref, "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "approvals list: {}", out.stderr);
        let approvals: serde_json::Value =
            serde_json::from_str(&out.stdout).expect("approvals json");
        let request_id = approvals["approvals"]
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(|row| row["request_id"].as_str())
            .expect("a parked request id")
            .to_string();
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["approvals", "answer", &request_id, "allow_once"],
            &[],
        )
        .await;
        assert!(out.success(), "approvals answer: {}", out.stderr);
        assert!(
            out.stdout.contains("delivered"),
            "the answer is reported as delivered: {}",
            out.stdout
        );
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["watch", &acp_ref, "--until", "done", "--timeout", "120"],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(0),
            "the allowed turn settles to done: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );

        // 6) 失败终态 → 1（`crash` 让 ACP 桩中途 exit(1)）。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &[
                "new",
                "crash",
                "--agent",
                "fakeacp",
                "--wait",
                "--timeout",
                "120",
            ],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(1),
            "a failed terminal phase exits 1: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert!(!out.stderr.is_empty(), "the failure is reported on stderr");

        // 7) 不可达地址 → 4（借一个已释放的端口；绝不碰 9797）。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind dead port");
        let dead = listener.local_addr().expect("dead addr");
        drop(listener);
        let out = run_shell_cli(
            &format!("http://{dead}"),
            &project_dir,
            root.path(),
            &["status"],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(4),
            "unreachable exits 4: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert!(
            out.stderr.contains(&dead.to_string()),
            "stderr names the address: {}",
            out.stderr
        );

        // 8) 用法错 → 2（组缺子命令；clap 直接拒绝，不发请求）。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["sessions"],
            &[],
        )
        .await;
        assert_eq!(out.code, Some(2), "usage error exits 2: {}", out.stderr);

        // 9) CLI 零落盘：全新的空 HOME/SEBAS_HOME 跑 status，目录仍为空。
        let empty_home = tempfile::Builder::new()
            .prefix("sebas-shell-empty-")
            .tempdir()
            .expect("create empty home");
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            empty_home.path(),
            &["status"],
            &[],
        )
        .await;
        assert!(out.success(), "status from an empty home: {}", out.stderr);
        let residue: Vec<_> = std::fs::read_dir(empty_home.path())
            .expect("read empty home")
            .collect();
        assert!(
            residue.is_empty(),
            "sebas shell must write nothing under HOME/SEBAS_HOME: {residue:?}"
        );
    }
}

mod shell_cli_tasks {
    use super::task_center::{bd_available, bd_bin, task_center_root};
    use super::*;

    /// 任务中心动词的进程级旅程：项目解析（隐式祖先 / 显式 id / 不自动注册）、
    /// 全部十个动词、409 点名持有者。项目目录钉在 `/tmp/sebas-task-center-*`
    /// （仓库之外——`bd init` 的祖先发现不得命中操作员真实 `.beads`）。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn shell_task_verbs_journey() {
        if !bd_available() {
            panic!(
                "任务中心 e2e 需要 bd >= 1.3.4：把 {} 指向可执行文件或加入 PATH",
                sebas_webui::beads_client::BD_BIN_ENV
            );
        }
        let sb = Sandbox::new("testsuite_e2e", "shell-cli-tasks");
        let root = task_center_root();
        let project_dir = root.path().join("task-project");
        std::fs::create_dir_all(&project_dir).expect("mkdir task project");
        let project_path = forward_slash(&project_dir);
        let root_path = forward_slash(root.path());

        let _core = sb.spawn_core_extra(&[
            ("SEBAS_WORKSPACE_ROOT", root_path.as_str()),
            ("SEBAS_HOME", root_path.as_str()),
            ("HOME", root_path.as_str()),
            ("BEADS_ACTOR", "alice"),
        ]);
        let cli = http_client();
        wait_reachable(&cli, &sb).await;

        let (status, project) = post_json(
            &cli,
            &format!("{}/api/projects", sb.webui_url()),
            serde_json::json!({ "path": project_path }),
        )
        .await
        .expect("register task project");
        assert_eq!(status, 201, "register project: {project}");
        let project_id = project["id"].as_str().expect("project id").to_string();

        // 项目解析：cwd = 项目目录 → 最近已注册祖先（stderr 一行 notice）。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &[
                "tasks",
                "create",
                "--title",
                "Ship the shell CLI",
                "--description",
                "process-level e2e",
                "--reviewer",
                "claude",
                "--json",
            ],
            &[],
        )
        .await;
        assert_eq!(out.code, Some(0), "tasks create: {}", out.stderr);
        assert!(
            out.stderr.contains("reused"),
            "the nearest registered ancestor is reported on stderr: {}",
            out.stderr
        );
        let created: serde_json::Value = serde_json::from_str(&out.stdout).expect("create json");
        let task_id = created["id"].as_str().expect("task id").to_string();
        assert_eq!(created["status"], "open");
        assert_eq!(created["metadata"]["reviewer"], "claude");

        // list / show（隐式项目解析）。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "list", "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "tasks list: {}", out.stderr);
        let board: serde_json::Value = serde_json::from_str(&out.stdout).expect("list json");
        assert!(
            board["tasks"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["id"] == task_id.as_str())),
            "the created task is listed: {board}"
        );
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "show", &task_id, "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "tasks show: {}", out.stderr);
        let shown: serde_json::Value = serde_json::from_str(&out.stdout).expect("show json");
        assert_eq!(shown["title"], "Ship the shell CLI");
        assert_eq!(shown["description"], "process-level e2e");

        // claim → release → assign → review。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "claim", &task_id, "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "tasks claim: {}", out.stderr);
        let claimed: serde_json::Value = serde_json::from_str(&out.stdout).expect("claim json");
        assert_eq!(claimed["status"], "in_progress");
        assert_eq!(claimed["assignee"], "alice");

        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "release", &task_id, "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "tasks release: {}", out.stderr);
        let released: serde_json::Value = serde_json::from_str(&out.stdout).expect("release json");
        assert_eq!(released["status"], "open");

        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "assign", &task_id, "claude", "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "tasks assign: {}", out.stderr);
        let assigned: serde_json::Value = serde_json::from_str(&out.stdout).expect("assign json");
        assert_eq!(assigned["assignee"], "claude");

        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "review", &task_id, "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "tasks review: {}", out.stderr);
        let reviewed: serde_json::Value = serde_json::from_str(&out.stdout).expect("review json");
        assert!(
            reviewed["labels"]
                .as_array()
                .is_some_and(|labels| labels.iter().any(|label| label == "in-review")),
            "review adds the in-review label: {reviewed}"
        );

        // comment / close / refresh（close 用显式 --project <id>）。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "comment", &task_id, "looks good", "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "tasks comment: {}", out.stderr);
        let comment: serde_json::Value = serde_json::from_str(&out.stdout).expect("comment json");
        assert_eq!(comment["text"], "looks good");
        assert_eq!(comment["author"], "alice");

        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &[
                "tasks",
                "--project",
                &project_id,
                "close",
                &task_id,
                "--reason",
                "reviewed",
                "--json",
            ],
            &[],
        )
        .await;
        assert!(out.success(), "tasks close: {}", out.stderr);
        let closed: serde_json::Value = serde_json::from_str(&out.stdout).expect("close json");
        assert_eq!(closed["status"], "closed");
        assert_eq!(closed["close_reason"], "reviewed");

        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "refresh", "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "tasks refresh: {}", out.stderr);
        let refreshed: serde_json::Value = serde_json::from_str(&out.stdout).expect("refresh json");
        assert!(
            refreshed["tasks"].as_array().is_some_and(|rows| rows
                .iter()
                .any(|row| { row["id"] == task_id.as_str() && row["status"] == "closed" })),
            "refresh reloads the closed board: {refreshed}"
        );
        assert!(refreshed["last_seq"].is_number(), "{refreshed}");

        // 409：他人（bob）认领后 CLI claim → 1，stderr 点名持有者。
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "create", "--title", "Conflicted task", "--json"],
            &[],
        )
        .await;
        assert!(out.success(), "second create: {}", out.stderr);
        let second: serde_json::Value = serde_json::from_str(&out.stdout).expect("second create");
        let second_id = second["id"].as_str().expect("second task id").to_string();
        let claim_as_bob = tokio::process::Command::new(bd_bin())
            .arg("-C")
            .arg(&project_dir)
            .arg("--json")
            .arg("--no-color")
            .arg("--actor")
            .arg("bob")
            .args(["update", &second_id, "--claim"])
            .output()
            .await
            .expect("bd claim as bob");
        assert!(
            claim_as_bob.status.success(),
            "bd claim as bob: {}{}",
            String::from_utf8_lossy(&claim_as_bob.stdout),
            String::from_utf8_lossy(&claim_as_bob.stderr)
        );
        let out = run_shell_cli(
            &sb.webui_url(),
            &project_dir,
            root.path(),
            &["tasks", "claim", &second_id],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(1),
            "a lost claim race exits 1: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert!(
            out.stderr.contains("bob"),
            "the server names the holder: {}",
            out.stderr
        );

        // 不自动注册：项目外的 cwd 解析不到已注册祖先 → 2，注册表不变。
        let elsewhere = tempfile::Builder::new()
            .prefix("sebas-shell-elsewhere-")
            .tempdir()
            .expect("create elsewhere dir");
        let out = run_shell_cli(
            &sb.webui_url(),
            elsewhere.path(),
            root.path(),
            &["tasks", "list"],
            &[],
        )
        .await;
        assert_eq!(
            out.code,
            Some(2),
            "an unregistered cwd exits 2: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        let (status, projects) = get_json_status(&cli, &format!("{}/api/projects", sb.webui_url()))
            .await
            .expect("projects after failed resolution");
        assert_eq!(status, 200);
        assert_eq!(
            projects["projects"].as_array().map(Vec::len),
            Some(1),
            "tasks verbs never auto-register a project: {projects}"
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// add-shell-cli 8.1（review 补口）：`sebas shell` 的**鉴权**进程级旅程
//
// 两种模式各起一个一次性工作台：`token`（`[service.webui] auth = "token"` +
// `SEBAS_WEBUI_TOKEN`）与 `rbac`（`auth = "rbac"` + `SEBAS_WEBUI_AUTH_DB` +
// `SEBAS_WEBUI_USER` / `SEBAS_WEBUI_PASSWORD` 引导建 root）。工作台状态、
// HOME、auth.db、workspace/skills/media 全部钉进 `/tmp/sebas-shell-auth-*`，
// 端口取 probed 空闲端口（≠ 9797），凭据全是沙箱字面量——零真实凭据、不需要
// `bd`。登录限速是 5 次 / 30s（按来源 IP，成功登录即清零），所以每个用例最多
// 两次登录尝试，且成功的那次先跑。
// ═══════════════════════════════════════════════════════════════════════════

mod shell_cli_auth {
    use super::*;

    const TOKEN: &str = "sandbox-shell-token";
    const RBAC_USER: &str = "operator";
    const RBAC_PASSWORD: &str = "sandbox-shell-password";

    /// 鉴权沙箱：落点根在 `/tmp/sebas-shell-auth-*`，配置里的 workspace /
    /// skills / media 一并改钉过去，并往 `[service.webui]` 追加 auth 模式。
    fn auth_sandbox(sub: &str, auth_mode: &str) -> (Sandbox, tempfile::TempDir) {
        let sb = Sandbox::new("testsuite_e2e", sub);
        let root = tempfile::Builder::new()
            .prefix("sebas-shell-auth-")
            .tempdir_in("/tmp")
            .expect("create /tmp auth sandbox");
        repin_sandbox_config(&sb, root.path());
        for dir in ["downloads", "agents-skills", "work"] {
            std::fs::create_dir_all(root.path().join(dir)).expect("mkdir sandbox dir");
        }
        let config = std::fs::read_to_string(&sb.config_path).expect("read sandbox config");
        assert!(
            config.contains("[service.webui]"),
            "config must still carry [service.webui]: {config}"
        );
        // `[service.webui]` 是模板的最后一节，直接追加键即落在该表内。
        std::fs::write(
            &sb.config_path,
            format!("{config}\nauth = \"{auth_mode}\"\ntask_center_enabled = false\n"),
        )
        .expect("append auth mode");
        (sb, root)
    }

    /// 鉴权沙箱的就绪探针：`/health` 免鉴权（`/api/summary` 在鉴权模式下
    /// 无凭据恒 401，`wait_reachable` 用不了）。
    async fn wait_health(cli: &reqwest::Client, sb: &Sandbox) {
        let url = format!("{}/health", sb.webui_url());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(resp) = cli.get(&url).send().await
                && let Ok(body) = resp.text().await
                && body.trim() == "ok"
            {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "workbench never served /health within 30s; log at {}",
                sb.core_log.display()
            );
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// token 模式：带 `SEBAS_WEBUI_TOKEN` 成功；不带 → 5 且 stderr 点名模式与 env。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn shell_token_auth_journey() {
        let (sb, root) = auth_sandbox("shell-cli-auth-token", "token");
        let root_path = forward_slash(root.path());
        let _core = sb.spawn_core_extra(&[
            ("SEBAS_HOME", root_path.as_str()),
            ("HOME", root_path.as_str()),
            ("SEBAS_WORKSPACE_ROOT", root_path.as_str()),
            ("SEBAS_WEBUI_TOKEN", TOKEN),
        ]);
        let cli = http_client();
        wait_health(&cli, &sb).await;
        assert_ne!(sb.webui_port, 9797, "sandbox must never bind 9797");

        // 1) 带 token：Bearer 生效，动词成功。
        let out = run_shell_cli(
            &sb.webui_url(),
            root.path(),
            root.path(),
            &["status"],
            &[("SEBAS_WEBUI_TOKEN", TOKEN)],
        )
        .await;
        assert_eq!(
            out.code,
            Some(0),
            "token 模式带凭据必须成功: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );

        // 2) `whoami --json`：逐字透传服务端身份面（mode=token、已认证）。
        let out = run_shell_cli(
            &sb.webui_url(),
            root.path(),
            root.path(),
            &["whoami", "--json"],
            &[("SEBAS_WEBUI_TOKEN", TOKEN)],
        )
        .await;
        assert!(out.success(), "whoami: {}", out.stderr);
        let me: serde_json::Value = serde_json::from_str(&out.stdout).expect("whoami json");
        assert_eq!(me["mode"], "token", "{me}");
        assert_eq!(me["authenticated"], true, "{me}");

        // 3) 不带凭据：401 → 退出 5，stderr 点名模式与所需 env，stdout 无数据。
        let out = run_shell_cli(&sb.webui_url(), root.path(), root.path(), &["status"], &[]).await;
        assert_eq!(
            out.code,
            Some(5),
            "无凭据必须退出 5: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert!(
            out.stderr.contains("token"),
            "stderr 点名鉴权模式: {}",
            out.stderr
        );
        assert!(
            out.stderr.contains("SEBAS_WEBUI_TOKEN"),
            "stderr 点名所需 env: {}",
            out.stderr
        );
        assert!(
            out.stdout.is_empty(),
            "鉴权失败不得往 stdout 写数据: {:?}",
            out.stdout
        );
    }

    /// rbac 模式：正确凭据登录一次即成功；口令错 / 无凭据 → 5。
    #[tokio::test]
    #[ignore = "process-level e2e; run with -- --ignored or invoke testsuite-e2e"]
    async fn shell_rbac_auth_journey() {
        let (sb, root) = auth_sandbox("shell-cli-auth-rbac", "rbac");
        let root_path = forward_slash(root.path());
        let auth_db = forward_slash(&root.path().join("auth.db"));
        let _core = sb.spawn_core_extra(&[
            ("SEBAS_HOME", root_path.as_str()),
            ("HOME", root_path.as_str()),
            ("SEBAS_WORKSPACE_ROOT", root_path.as_str()),
            ("SEBAS_WEBUI_AUTH_DB", auth_db.as_str()),
            ("SEBAS_WEBUI_USER", RBAC_USER),
            ("SEBAS_WEBUI_PASSWORD", RBAC_PASSWORD),
        ]);
        let cli = http_client();
        wait_health(&cli, &sb).await;
        assert_ne!(sb.webui_port, 9797, "sandbox must never bind 9797");
        assert!(
            root.path().join("auth.db").exists(),
            "rbac 用户库必须落在沙箱根内: {}",
            auth_db
        );

        // 1) 正确凭据：每进程登录一次，cookie 只在内存，动词成功。
        let out = run_shell_cli(
            &sb.webui_url(),
            root.path(),
            root.path(),
            &["whoami", "--json"],
            &[
                ("SEBAS_SHELL_USER", RBAC_USER),
                ("SEBAS_SHELL_PASSWORD", RBAC_PASSWORD),
            ],
        )
        .await;
        assert_eq!(
            out.code,
            Some(0),
            "rbac 正确凭据必须成功: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        let me: serde_json::Value = serde_json::from_str(&out.stdout).expect("whoami json");
        assert_eq!(me["mode"], "rbac", "{me}");
        assert_eq!(me["authenticated"], true, "{me}");
        assert_eq!(me["username"], RBAC_USER, "{me}");

        // 2) 口令错：登录 401 → 退出 5，stderr 点名模式与所需 env
        //    （上一条成功登录已清零限速，这里只消耗 1 次，远低于 5 次 / 30s）。
        let out = run_shell_cli(
            &sb.webui_url(),
            root.path(),
            root.path(),
            &["status"],
            &[
                ("SEBAS_SHELL_USER", RBAC_USER),
                ("SEBAS_SHELL_PASSWORD", "wrong-password"),
            ],
        )
        .await;
        assert_eq!(
            out.code,
            Some(5),
            "口令错必须退出 5: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert!(out.stderr.contains("rbac"), "stderr 点名模式: {}", out.stderr);
        assert!(
            out.stderr.contains("SEBAS_SHELL_USER"),
            "stderr 点名所需 env: {}",
            out.stderr
        );
        assert!(
            out.stdout.is_empty(),
            "鉴权失败不得往 stdout 写数据: {:?}",
            out.stdout
        );

        // 3) 无凭据：不发登录请求（不消耗限速），API 401 → 退出 5。
        let out = run_shell_cli(&sb.webui_url(), root.path(), root.path(), &["status"], &[]).await;
        assert_eq!(
            out.code,
            Some(5),
            "rbac 无凭据必须退出 5: stdout={} stderr={}",
            out.stdout,
            out.stderr
        );
        assert!(
            out.stderr.contains("SEBAS_SHELL_PASSWORD"),
            "stderr 点名所需 env: {}",
            out.stderr
        );
    }
}
