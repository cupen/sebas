//! Model 列表抓取与单模型可用性检查：单端点、一次只读请求、5s 硬上界。
//!
//! provider 行只有一个 `base_url`（内置内核唯一会拨的 Anthropic Messages 根），
//! 探测目标因此也只有一个：[`models_url`] 拼出的 `{base_url}/v1/models`，带
//! `x-api-key`（匿名行为空串）与 `anthropic-version`——与 `sebas-llm` 的回合
//! 客户端同一套头。**没有候选列表、不回退**：失败就如实失败。
//!
//! [`check_model`] 打同一个根的 `{base_url}/v1/messages`（[`messages_url`]），
//! 用 `max_tokens: 1` 的最小回合同时判定凭据与模型名——列表抓取做不到这点
//! （模型在列表里也未必能跑）。
//!
//! 错误串与检查结论脱敏：只含状态码/类别，绝不含 key 与上游 body 内容。

use serde_json::Value;
use std::time::Duration;

/// 探测与回合共用的 Anthropic 版本头。
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// 单次抓取的超时上限（provider-management spec「5 s timeout」）。
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

/// 抓取专用客户端。进程内复用连接池；5s 上限由 [`fetch_models`] 在调用层
/// 用 `tokio::time::timeout` 兜底执行（不依赖 builder 成功与否）。
pub fn fetch_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .build()
        .unwrap_or_default()
}

fn trim_trailing_slash(s: &str) -> &str {
    let mut end = s.len();
    while end > 0 && s.as_bytes()[end - 1] == b'/' {
        end -= 1;
    }
    &s[..end]
}

/// 模型列表 URL：尾斜杠归一后拼 `/v1/models`（多根尾斜杠不产生 `//models`）。
pub fn models_url(base_url: &str) -> String {
    format!("{}/v1/models", trim_trailing_slash(base_url.trim()))
}

/// 回合 URL：与 [`models_url`] 同一套尾斜杠归一——探测与回合对同一个
/// `base_url` 给出同一种结果（写错就一起失败，不各错各的）。
pub fn messages_url(base_url: &str) -> String {
    format!("{}/v1/messages", trim_trailing_slash(base_url.trim()))
}

/// 单模型可用性检查的结论。`category` 词表：
/// `ok` / `auth` / `model` / `rate_limited` / `upstream` / `unreachable` /
/// `fake`（进程内假上游，不拨号）。**只含状态码/类别**：绝不含 key 材料与
/// 上游 body。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCheck {
    pub ok: bool,
    pub category: &'static str,
    pub status: Option<u16>,
    pub detail: String,
}

impl ModelCheck {
    /// 按状态码分类（词表见类型文档）。
    pub fn from_code(code: u16) -> Self {
        let (ok, category) = match code {
            200..=299 => (true, "ok"),
            // 鉴权先于模型查找：401/403 = 凭据问题。
            401 | 403 => (false, "auth"),
            // 最小请求体下的 400/404 几乎总是模型 id（或 Base URL 路径）。
            400 | 404 => (false, "model"),
            429 => (false, "rate_limited"),
            _ => (false, "upstream"),
        };
        Self {
            ok,
            category,
            status: Some(code),
            detail: format!("HTTP {code}"),
        }
    }

    fn from_status(status: reqwest::StatusCode) -> Self {
        Self::from_code(status.as_u16())
    }

    fn unreachable(detail: String) -> Self {
        Self {
            ok: false,
            category: "unreachable",
            status: None,
            detail,
        }
    }

    /// 进程内假上游（`fake://`）：没有端点、没有凭据，不拨号。
    pub fn fake() -> Self {
        Self {
            ok: true,
            category: "fake",
            status: None,
            detail: "进程内假上游（fake://）不做真实校验".into(),
        }
    }

    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "ok": self.ok,
            "category": self.category,
            "status": self.status,
            "detail": self.detail,
        })
    }
}

/// 单模型可用性检查：向 `{base_url}/v1/messages` 发一次 `max_tokens: 1` 的
/// 最小回合，**同时判定凭据与模型名**（列表抓取只能证明模型在清单里）。
/// 结论恒为 [`ModelCheck`]——网络/超时归 `unreachable`，其余按状态码分类；
/// 响应 body 不读、不转发。
pub async fn check_model(
    client: &reqwest::Client,
    base_url: &str,
    key: Option<&str>,
    model: &str,
) -> ModelCheck {
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 1,
        "messages": [{"role": "user", "content": "ping"}],
    });
    let url = messages_url(base_url);
    let send = async {
        client
            .post(&url)
            .header("x-api-key", key.unwrap_or_default())
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&body)
            .send()
            .await
    };
    match tokio::time::timeout(FETCH_TIMEOUT, send).await {
        Ok(Ok(resp)) => ModelCheck::from_status(resp.status()),
        Ok(Err(e)) => {
            // reqwest 错误文本可能带 URL（不含 key——key 走请求头），但也可能
            // 带代理/IO 细节；这里只保留类别 + 状态码（若有）。
            let cat = if e.is_timeout() {
                "超时"
            } else if e.is_connect() {
                "连接失败"
            } else {
                "请求失败"
            };
            ModelCheck::unreachable(format!(
                "{cat}: {}",
                e.status().map(|s| s.to_string()).unwrap_or_default()
            ))
        }
        Err(_elapsed) => ModelCheck::unreachable("超时: 5s".into()),
    }
}

/// GET 上游 model 列表（`data[].id`）。错误串脱敏：只含状态码/类别，不含 key
/// 与 body。解析不出 `data` 数组 → 空 Vec（HTTP 200 下的真实空列表；调用方
/// 决定呈现口径）。
pub async fn fetch_models(
    client: &reqwest::Client,
    url: &str,
    key: Option<&str>,
) -> Result<Vec<String>, String> {
    // 5s 硬上界在调用层执行：builder 失败退化出的默认客户端也不会越过它。
    let send = async {
        client
            .get(url)
            .header("x-api-key", key.unwrap_or_default())
            .header("anthropic-version", ANTHROPIC_VERSION)
            .send()
            .await
    };
    let resp = match tokio::time::timeout(FETCH_TIMEOUT, send).await {
        Ok(Ok(resp)) => resp,
        Ok(Err(e)) => {
            // reqwest 错误文本可能带 URL（不含 key——key 走请求头），但也可能
            // 带代理/IO 细节；这里只保留类别 + 状态码（若有）。
            let cat = if e.is_timeout() {
                "超时"
            } else if e.is_connect() {
                "连接失败"
            } else {
                "请求失败"
            };
            return Err(format!(
                "{cat}: {}",
                e.status().map(|s| s.to_string()).unwrap_or_default()
            ));
        }
        Err(_elapsed) => return Err("超时: 5s".into()),
    };
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    let body: Value = resp
        .text()
        .await
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| "响应不是 JSON".to_string())?;
    let list = body
        .get("data")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_url_appends_the_anthropic_path() {
        assert_eq!(models_url("https://api.example"), "https://api.example/v1/models");
        assert_eq!(
            models_url(" https://api.example/anthropic/ "),
            "https://api.example/anthropic/v1/models"
        );
    }

    /// 尾斜杠 normalize：多根尾斜杠归一，不产生 `//models`。`base_url` 里的
    /// `/v1` 不做特殊处理——回合客户端同样无条件拼 `/v1/messages`，探测与回合
    /// 因此对同一个 base_url 给出同一种结果（写错就一起失败，不各错各的）。
    #[test]
    fn models_url_trims_trailing_slashes() {
        assert_eq!(
            models_url("https://api.example.com///"),
            "https://api.example.com/v1/models"
        );
        assert_eq!(
            models_url("https://api.example.com/v1"),
            "https://api.example.com/v1/v1/models"
        );
    }

    /// 本地内存 mock（无外联）：把收到的请求（含 body）交回测试，回固定响应。
    /// 返回上游根（`http://127.0.0.1:<port>`）。
    fn serve_base(status_line: &str, body: &str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let response = format!(
            "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in listener.incoming().flatten() {
                let mut s = stream;
                let mut buf: Vec<u8> = Vec::new();
                let mut chunk = [0u8; 4096];
                // 读到「头 + 声明的 body 长度」为止（POST 带 body，一次 read 未必收全）。
                loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some(head_end) = text.find("\r\n\r\n") else {
                        continue;
                    };
                    let declared = text[..head_end]
                        .lines()
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    if buf.len() >= head_end + 4 + declared {
                        break;
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&buf).to_string());
                let _ = s.write_all(response.as_bytes());
            }
        });
        (format!("http://{addr}"), rx)
    }

    fn serve_once(status_line: &str, body: &str) -> (String, std::sync::mpsc::Receiver<String>) {
        let (base, rx) = serve_base(status_line, body);
        (format!("{base}/v1/models"), rx)
    }

    fn received(rx: &std::sync::mpsc::Receiver<String>) -> String {
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("upstream received a request")
    }

    #[tokio::test]
    async fn fetch_models_parses_data_ids_with_anthropic_headers() {
        let (url, rx) = serve_once(
            "HTTP/1.1 200 OK",
            r#"{"data":[{"id":"m-one"},{"id":"m-two"}]}"#,
        );
        let models = fetch_models(&fetch_client(), &url, Some("sk-x"))
            .await
            .expect("200 with data[] parses");
        assert_eq!(models, vec!["m-one".to_string(), "m-two".to_string()]);

        let request = received(&rx).to_ascii_lowercase();
        assert!(request.contains("x-api-key: sk-x"), "{request}");
        assert!(
            request.contains(&format!("anthropic-version: {ANTHROPIC_VERSION}")),
            "{request}"
        );
    }

    /// 匿名行（无 key）仍带 `x-api-key` 头且值为空——与回合客户端同一形状。
    #[tokio::test]
    async fn anonymous_fetch_sends_an_empty_key_header() {
        let (url, rx) = serve_once("HTTP/1.1 200 OK", r#"{"data":[]}"#);
        let models = fetch_models(&fetch_client(), &url, None)
            .await
            .expect("anonymous 200 parses");
        assert!(models.is_empty());
        let request = received(&rx).to_ascii_lowercase();
        assert!(request.contains("x-api-key:"), "{request}");
        assert!(!request.contains("sk-"), "no key material: {request}");
    }

    /// 非 2xx → 只含状态码的错误（不带 body、不带 key）。
    #[tokio::test]
    async fn fetch_models_sanitizes_error_status() {
        let (url, _rx) = serve_once(
            "HTTP/1.1 401 Unauthorized",
            r#"{"error":"secret-upstream-detail"}"#,
        );
        let err = fetch_models(&fetch_client(), &url, Some("sk-leaky"))
            .await
            .expect_err("401 must be an error");
        assert!(err.contains("401"), "error names the status: {err}");
        assert!(
            !err.contains("secret-upstream-detail"),
            "no upstream body: {err}"
        );
        assert!(!err.contains("sk-leaky"), "no key material: {err}");
    }

    /// 连接不通 → 类别化错误（不 panic、被 5s 上界兜住）。
    #[tokio::test]
    async fn fetch_models_connection_failure_is_category_error() {
        // 端口 1（tcpmux）在本环境无监听者：连接立即被拒。
        let err = fetch_models(&fetch_client(), "http://127.0.0.1:1/v1/models", None)
            .await
            .expect_err("unroutable port must fail");
        assert!(
            err.contains("连接失败") || err.contains("超时"),
            "category error (refused or bounded timeout): {err}"
        );
    }

    #[test]
    fn messages_url_appends_the_anthropic_path() {
        assert_eq!(
            messages_url("https://api.example"),
            "https://api.example/v1/messages"
        );
        assert_eq!(
            messages_url(" https://api.example/anthropic/// "),
            "https://api.example/anthropic/v1/messages"
        );
    }

    /// 2xx → `ok`；请求打的是 `/v1/messages`、带 key 与最小 body。
    #[tokio::test]
    async fn check_model_sends_a_minimal_messages_request_and_reports_ok() {
        let (base, rx) = serve_base("HTTP/1.1 200 OK", r#"{"id":"msg_1"}"#);
        let check = check_model(&fetch_client(), &base, Some("sk-x"), "m-one").await;
        assert!(check.ok);
        assert_eq!(check.category, "ok");
        assert_eq!(check.status, Some(200));

        let request = received(&rx);
        let lower = request.to_ascii_lowercase();
        assert!(lower.starts_with("post /v1/messages"), "{request}");
        assert!(lower.contains("x-api-key: sk-x"), "{request}");
        assert!(
            lower.contains(&format!("anthropic-version: {ANTHROPIC_VERSION}")),
            "{request}"
        );
        assert!(request.contains(r#""model":"m-one""#), "{request}");
        assert!(request.contains(r#""max_tokens":1"#), "{request}");
    }

    /// 状态码分类：401/403 → auth、400/404 → model、429 → 限流、5xx → 上游；
    /// 结论里只有状态码，绝无上游 body 与 key 材料。
    #[tokio::test]
    async fn check_model_classifies_status_without_leaking_body_or_key() {
        for (line, category, code) in [
            ("HTTP/1.1 401 Unauthorized", "auth", 401u16),
            ("HTTP/1.1 403 Forbidden", "auth", 403),
            ("HTTP/1.1 404 Not Found", "model", 404),
            ("HTTP/1.1 400 Bad Request", "model", 400),
            ("HTTP/1.1 429 Too Many Requests", "rate_limited", 429),
            ("HTTP/1.1 500 Internal Server Error", "upstream", 500),
        ] {
            let (base, _rx) = serve_base(line, r#"{"error":"secret-upstream-detail"}"#);
            let check = check_model(&fetch_client(), &base, Some("sk-leaky"), "m-one").await;
            assert!(!check.ok, "{line}");
            assert_eq!(check.category, category, "{line}");
            assert_eq!(check.status, Some(code), "{line}");
            let rendered = check.to_value().to_string();
            assert!(!rendered.contains("secret-upstream-detail"), "{rendered}");
            assert!(!rendered.contains("sk-leaky"), "{rendered}");
        }
    }

    /// 连接不通 → `unreachable`（类别化结论，不 panic、被 5s 上界兜住）。
    #[tokio::test]
    async fn check_model_connection_failure_is_unreachable() {
        let check = check_model(&fetch_client(), "http://127.0.0.1:1", None, "m-one").await;
        assert!(!check.ok);
        assert_eq!(check.category, "unreachable");
        assert_eq!(check.status, None);
        assert!(
            check.detail.contains("连接失败") || check.detail.contains("超时"),
            "category detail: {}",
            check.detail
        );
    }

    /// 进程内假上游：不拨号，结论如实标注。
    #[test]
    fn fake_check_never_dials() {
        let check = ModelCheck::fake();
        assert!(check.ok);
        assert_eq!(check.category, "fake");
        assert_eq!(check.status, None);
    }
}
