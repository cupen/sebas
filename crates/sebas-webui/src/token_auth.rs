//! token 模式（restore-webui-auth D4）：单 token、恒视为 root。
//!
//! # token 只从 env 来
//!
//! [`TOKEN_ENV`]（`SEBAS_WEBUI_TOKEN`）是唯一来源——不进配置文件、不落盘、
//! 不进 argv。缺失或为空即 [`TokenAuthError`]，由启动闸拒绝启动（stderr 点名
//! env 名）。本模式**不开用户库**、不注册 `/api/users*`。
//!
//! # 三种呈递
//!
//! | 呈递 | 入口 | 用途 |
//! |---|---|---|
//! | `Authorization: Bearer <token>` | [`TokenAuth::identity_from_parts`] | API |
//! | 已换发的会话 cookie | [`TokenAuth::identity_from_parts`] | 浏览器后续请求（API 与 `/ws` 升级都认） |
//! | `?token=<token>` | [`TokenAuth::identity_from_query`] | 无法带 cookie 的客户端（非浏览器 WS / curl） |
//!
//! 浏览器首次以 `/?token=<token>` 打开时，路由层调
//! [`TokenAuth::exchange_query_token_for_cookie`] 换一张 HttpOnly cookie
//! （[`crate::auth::SESSION_COOKIE_NAME`]，值是内存会话 id——**不回写 token
//! 本身**）；query 里的 token 随后由前端 `history.replaceState` 清掉。换得
//! cookie 之后 API 与 `/ws` 升级一律认该 cookie，`?token=` 只是等价呈递
//! （design D4）。
//!
//! # 比较与身份
//!
//! 比较恒常量时间（[`crate::user_store::constant_time_eq`]，不按前缀短路）。
//! 认出的身份恒为 root（[`root_identity`]：无用户 id、无用户名）。
//!
//! # 与 rbac 模式的接缝
//!
//! 与 [`crate::auth::AuthHandle`] 同一对方法：`mode()`（模式名）与
//! `identity_from_parts()`（从请求部件解析身份）——路由层据此按同一形状执法。
//! `?token=` 与换 cookie 是本模式独有的两个补充入口。

use crate::admin_auth::SessionStore;
use crate::auth::{Identity, SESSION_COOKIE_NAME, extract_webui_session_cookie};
use crate::rbac::Role;
use crate::user_store::constant_time_eq;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Uri, header};
use std::fmt;

/// token 的唯一来源（环境变量名）。
pub const TOKEN_ENV: &str = "SEBAS_WEBUI_TOKEN";

/// token 模式的模式名（`/api/auth/me` 的 `mode` 词表）。
pub const MODE_TOKEN: &str = "token";

/// 换发的会话 cookie 的 `Max-Age`（秒）——与历史登录 cookie 同值。
pub const COOKIE_MAX_AGE_SECS: u64 = 86_400;

/// token 模式没有用户库：会话绑定的用户 id 恒为哨兵 `0`
/// （[`crate::admin_auth::Session::user_id`] 的保留语义）。
const NO_USER_ID: i64 = 0;

/// token 模式启动期拒绝（缺失 / 为空）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenAuthError {
    /// env 未设置。
    Missing,
    /// env 已设置但为空（或全空白）。
    Empty,
}

impl fmt::Display for TokenAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenAuthError::Missing => write!(
                f,
                "auth = \"token\" 需要环境变量 {TOKEN_ENV}（未设置）；token 不读配置文件、不进 argv"
            ),
            TokenAuthError::Empty => write!(
                f,
                "环境变量 {TOKEN_ENV} 为空；请设置一个非空 token"
            ),
        }
    }
}

impl std::error::Error for TokenAuthError {}

/// token 模式的鉴权句柄：单个 token + 内存会话表（换发的 cookie）。
#[derive(Debug, Clone)]
pub struct TokenAuth {
    token: String,
    sessions: SessionStore,
}

/// 一次性换 cookie 的结果：`Set-Cookie` 头值 + 内存会话 id。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieExchange {
    /// 内存会话 id（cookie 的值）。
    pub session_id: String,
    /// 完整 `Set-Cookie` 头值。
    pub set_cookie: String,
}

impl TokenAuth {
    /// 从 [`TOKEN_ENV`] 读 token 构造句柄。缺失 / 为空 → [`TokenAuthError`]
    /// （启动闸据此拒绝启动）。
    pub fn from_env() -> Result<Self, TokenAuthError> {
        match std::env::var(TOKEN_ENV) {
            Ok(token) => Self::new(token),
            Err(_) => Err(TokenAuthError::Missing),
        }
    }

    /// 以显式 token 构造（测试与装配用；生产走 [`Self::from_env`]）。
    /// 空串 / 全空白一律拒绝；token 值**原样保留**（不 trim）。
    pub fn new(token: impl Into<String>) -> Result<Self, TokenAuthError> {
        let token = token.into();
        if token.trim().is_empty() {
            return Err(TokenAuthError::Empty);
        }
        Ok(Self {
            token,
            sessions: SessionStore::new(),
        })
    }

    /// 模式名（与 [`crate::auth::AuthHandle::mode`] 同一接缝）。
    pub fn mode(&self) -> &'static str {
        MODE_TOKEN
    }

    /// 常量时间比较呈递值与 token（长度不等直接 false，不按前缀短路）。
    pub fn verify(&self, presented: &str) -> bool {
        constant_time_eq(presented.as_bytes(), self.token.as_bytes())
    }

    /// 从请求部件解析身份：`Authorization: Bearer <token>` 优先，其次是换发的
    /// 会话 cookie。
    ///
    /// `Authorization` 头**是 Bearer 形态时即为权威**：token 错就整体拒绝
    /// （不回退到 cookie，fail-closed）；其它 scheme（Basic 等）被忽略，继续
    /// 看 cookie。无任何呈递 → `None`。
    pub async fn identity_from_parts(&self, parts: &Parts) -> Option<Identity> {
        if let Some(presented) = bearer_token(&parts.headers) {
            return self.verify(presented).then(root_identity);
        }
        let session_id = extract_webui_session_cookie(&parts.headers)?;
        self.identity_for_session(&session_id).await
    }

    /// 从 `?token=<token>` 解析身份（无法带 cookie 的客户端——非浏览器 WS /
    /// curl——的等价呈递）。值按 `%XX` 百分号解码（`+` 不当空格——token 不是
    /// 表单字段）。
    pub async fn identity_from_query(&self, uri: &Uri) -> Option<Identity> {
        let presented = query_token(uri)?;
        self.verify(&presented).then(root_identity)
    }

    /// `/ws` 升级的解析顺序（design D4）：先请求部件（换得的 cookie / Bearer），
    /// 都没有再退到 `?token=`。路由层可直接用它，不必自己排两种呈递的先后。
    pub async fn identity_for_ws(&self, parts: &Parts) -> Option<Identity> {
        match self.identity_from_parts(parts).await {
            Some(identity) => Some(identity),
            None => self.identity_from_query(&parts.uri).await,
        }
    }

    /// 一次性换 cookie：`?token=<token>` 校验通过即建内存会话，返回
    /// `Set-Cookie` 头值。token 错 / 无 query → `None`。
    pub async fn exchange_query_token_for_cookie(&self, uri: &Uri) -> Option<CookieExchange> {
        let presented = query_token(uri)?;
        if !self.verify(&presented) {
            return None;
        }
        let session_id = self.mint_session().await;
        Some(CookieExchange {
            set_cookie: Self::cookie_header(&session_id),
            session_id,
        })
    }

    /// 建一个内存会话（cookie 的值；24h 不活动 TTL，见 [`SessionStore`]）。
    pub async fn mint_session(&self) -> String {
        self.sessions.create(NO_USER_ID).await.0
    }

    /// 换发的会话 id → 身份（会话存在且未过期 → root）。
    pub async fn identity_for_session(&self, session_id: &str) -> Option<Identity> {
        self.sessions.validate(session_id).await.ok().map(|_| root_identity())
    }

    /// 注销：移除换发的会话（与 [`crate::auth::AuthHandle::logout`] 同形）。
    pub async fn logout(&self, session_id: &str) {
        self.sessions.remove(session_id).await;
    }

    /// `Set-Cookie` 头值（与历史登录 cookie 逐字同形）：
    /// `<name>=<session>; Path=/; HttpOnly; SameSite=Lax; Max-Age=86400`。
    pub fn cookie_header(session_id: &str) -> String {
        format!(
            "{SESSION_COOKIE_NAME}={session_id}; Path=/; HttpOnly; SameSite=Lax; Max-Age={COOKIE_MAX_AGE_SECS}"
        )
    }

    /// 登出用的清除 cookie 头值（`Max-Age=0`）。
    pub fn expired_cookie_header() -> String {
        format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
    }
}

/// token 模式的恒定身份：root、无用户 id（哨兵 `0`）、无用户名（design D4）。
pub fn root_identity() -> Identity {
    Identity {
        user_id: NO_USER_ID,
        username: None,
        role: Role::Root,
    }
}

/// `Authorization: Bearer <token>` → token 值（scheme 大小写不敏感；值两侧
/// 空白剥掉）。非 Bearer scheme → `None`。
fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = raw.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| rest.trim())
        .filter(|token| !token.is_empty())
}

/// `?token=<值>` → 值（第一个 `token` 参数；`%XX` 百分号解码）。
fn query_token(uri: &Uri) -> Option<String> {
    let query = uri.query()?;
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        if name != "token" {
            return None;
        }
        urlencoding::decode(value).ok().map(|v| v.into_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_env::{EnvVar, lock};

    const TOKEN: &str = "s3cret-token-value";

    fn auth() -> TokenAuth {
        TokenAuth::new(TOKEN).expect("非空 token")
    }

    fn parts_with(headers: &[(&str, &str)]) -> Parts {
        let mut builder = axum::http::Request::builder().uri("/api/sessions");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(()).unwrap().into_parts().0
    }

    fn uri_with(query: &str) -> Uri {
        format!("/ws?{query}").parse().unwrap()
    }

    #[tokio::test]
    async fn valid_bearer_resolves_root_identity() {
        let auth = auth();
        assert_eq!(auth.mode(), MODE_TOKEN);

        for header_value in [
            format!("Bearer {TOKEN}"),
            format!("bearer {TOKEN}"),
            format!("BEARER   {TOKEN}  "),
        ] {
            let parts = parts_with(&[(header::AUTHORIZATION.as_str(), &header_value)]);
            let identity = auth
                .identity_from_parts(&parts)
                .await
                .unwrap_or_else(|| panic!("{header_value:?} 应被接受"));
            assert_eq!(identity, root_identity());
            assert_eq!(identity.role, Role::Root);
            assert_eq!(identity.user_id, 0, "token 模式没有用户 id");
            assert_eq!(identity.username, None, "token 模式没有用户名");
        }
    }

    /// 错 token 一律拒绝——包括**共享前缀**的串（不许按前缀短路放行）、
    /// 更长的串、空 Bearer、以及完全没带头的请求。
    #[tokio::test]
    async fn wrong_or_missing_bearer_is_rejected() {
        let auth = auth();
        let token_without_last_char = &TOKEN[..TOKEN.len() - 1];
        for presented in [
            "wrong-token-value",
            token_without_last_char, // 共享前缀（真 token 的前缀）
            format!("{TOKEN}x").as_str(),
            "",
        ] {
            assert!(!auth.verify(presented), "{presented:?} 不得通过");
            let parts = parts_with(&[(
                header::AUTHORIZATION.as_str(),
                &format!("Bearer {presented}"),
            )]);
            assert!(
                auth.identity_from_parts(&parts).await.is_none(),
                "Bearer {presented:?} 不得解析出身份"
            );
        }

        // 没带 Authorization 头 / 头值非 Bearer 形态 → None。
        assert!(auth.identity_from_parts(&parts_with(&[])).await.is_none());
        assert!(
            auth.identity_from_parts(&parts_with(&[(header::AUTHORIZATION.as_str(), TOKEN)]))
                .await
                .is_none(),
            "裸 token（无 Bearer scheme）不是合法呈递"
        );
    }

    /// Bearer 形态的错 token 是权威判定：**不**回退到有效的会话 cookie。
    #[tokio::test]
    async fn wrong_bearer_does_not_fall_back_to_a_valid_cookie() {
        let auth = auth();
        let session = auth.mint_session().await;
        let cookie = format!("{SESSION_COOKIE_NAME}={session}");

        // cookie 单独有效。
        let cookie_only = parts_with(&[(header::COOKIE.as_str(), &cookie)]);
        assert_eq!(
            auth.identity_from_parts(&cookie_only).await,
            Some(root_identity())
        );

        // 错 Bearer + 有效 cookie → 整体拒绝。
        let both = parts_with(&[
            (header::AUTHORIZATION.as_str(), "Bearer nope"),
            (header::COOKIE.as_str(), &cookie),
        ]);
        assert!(auth.identity_from_parts(&both).await.is_none());

        // 非 Bearer scheme 被忽略，继续看 cookie。
        let basic = parts_with(&[
            (header::AUTHORIZATION.as_str(), "Basic dXNlcjpwYXNz"),
            (header::COOKIE.as_str(), &cookie),
        ]);
        assert_eq!(
            auth.identity_from_parts(&basic).await,
            Some(root_identity())
        );
    }

    /// 启动期：env 缺失 → `Missing`；env 空 / 全空白 → `Empty`。
    #[test]
    fn missing_or_empty_env_token_is_refused_at_construction() {
        let _guard = lock();
        let _unset = EnvVar::set(TOKEN_ENV, None);
        assert_eq!(TokenAuth::from_env().err(), Some(TokenAuthError::Missing));
        assert!(
            TokenAuthError::Missing.to_string().contains(TOKEN_ENV),
            "错误文案必须点名 env 名"
        );

        for empty in ["", "   "] {
            let _set = EnvVar::set(TOKEN_ENV, Some(empty));
            assert_eq!(
                TokenAuth::from_env().err(),
                Some(TokenAuthError::Empty),
                "{empty:?} 应被拒"
            );
        }

        let _set = EnvVar::set(TOKEN_ENV, Some(TOKEN));
        let auth = TokenAuth::from_env().expect("非空 env 应可构造");
        assert!(auth.verify(TOKEN));
        // 构造器同样拒绝空 token（不经 env）。
        assert_eq!(
            TokenAuth::new("").err(),
            Some(TokenAuthError::Empty),
            "显式构造的空 token 也拒绝"
        );
    }

    /// `?token=` 呈递（`/ws` 升级）：对值放行、错值 / 无 query / 别的参数拒绝；
    /// 值按百分号解码。
    #[tokio::test]
    async fn query_token_resolves_only_for_the_exact_token() {
        let auth = auth();

        assert_eq!(
            auth.identity_from_query(&uri_with(&format!("token={TOKEN}")))
                .await,
            Some(root_identity())
        );
        // 多个参数里取第一个 token。
        assert_eq!(
            auth.identity_from_query(&uri_with(&format!("a=1&token={TOKEN}&b=2")))
                .await,
            Some(root_identity())
        );
        // 百分号编码的值解码后比较。
        let encoded = urlencoding::encode("tok en+1");
        let spaced = TokenAuth::new("tok en+1").unwrap();
        assert_eq!(
            spaced
                .identity_from_query(&uri_with(&format!("token={encoded}")))
                .await,
            Some(root_identity()),
            "百分号解码后与 token 逐字比较（+ 不当空格）"
        );

        // 错值 / 前缀 / 无 query / 别的参数名。
        for query in [
            "",
            "token=wrong",
            &format!("token={}", &TOKEN[..TOKEN.len() - 1]),
            &format!("tokens={TOKEN}"),
            &format!("TOKEN={TOKEN}"),
        ] {
            assert!(
                auth.identity_from_query(&uri_with(query)).await.is_none(),
                "query {query:?} 不得解析出身份"
            );
        }
    }

    /// `/ws` 升级的呈递顺序（design D4）：cookie / Bearer 优先，其次 `?token=`。
    #[tokio::test]
    async fn ws_upgrade_accepts_cookie_first_then_query_token() {
        let auth = auth();
        let session = auth.mint_session().await;

        // 带 cookie：不需要 query。
        let mut parts = parts_with(&[(
            header::COOKIE.as_str(),
            &format!("{SESSION_COOKIE_NAME}={session}"),
        )]);
        parts.uri = uri_with("");
        assert_eq!(auth.identity_for_ws(&parts).await, Some(root_identity()));

        // 无 cookie：退到 `?token=`。
        let mut parts = parts_with(&[]);
        parts.uri = uri_with(&format!("token={TOKEN}"));
        assert_eq!(auth.identity_for_ws(&parts).await, Some(root_identity()));

        // 两者都没有 / query 是错值：拒绝。
        let mut parts = parts_with(&[]);
        parts.uri = uri_with("token=wrong");
        assert!(auth.identity_for_ws(&parts).await.is_none());
        parts.uri = uri_with("");
        assert!(auth.identity_for_ws(&parts).await.is_none());
    }

    /// 一次性换 cookie：`Set-Cookie` 形状钉死；换出的会话 id 之后按 cookie
    /// 呈递有效；错 token 不换；随机 cookie 无效；登出后失效。
    #[tokio::test]
    async fn one_shot_cookie_exchange_mints_httponly_session() {
        let auth = auth();
        let uri = uri_with(&format!("token={TOKEN}"));

        let exchange = auth
            .exchange_query_token_for_cookie(&uri)
            .await
            .expect("对 token 应换出 cookie");
        assert_eq!(
            exchange.set_cookie,
            format!(
                "{SESSION_COOKIE_NAME}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={COOKIE_MAX_AGE_SECS}",
                exchange.session_id
            )
        );
        assert!(
            !exchange.set_cookie.contains(TOKEN),
            "cookie 值不得回写 token 本身"
        );
        assert_ne!(exchange.session_id, TOKEN);

        // 换出的会话 id 按 cookie 呈递有效（后续请求不再带 token）。
        let parts = parts_with(&[(
            header::COOKIE.as_str(),
            &format!("other=1; {SESSION_COOKIE_NAME}={}", exchange.session_id),
        )]);
        assert_eq!(
            auth.identity_from_parts(&parts).await,
            Some(root_identity())
        );

        // 错 token 不换 cookie。
        assert!(
            auth.exchange_query_token_for_cookie(&uri_with("token=wrong"))
                .await
                .is_none()
        );
        // 无 query 也不换。
        assert!(
            auth.exchange_query_token_for_cookie(&uri_with(""))
                .await
                .is_none()
        );

        // 随机 cookie 值无效。
        let forged = parts_with(&[(
            header::COOKIE.as_str(),
            &format!("{SESSION_COOKIE_NAME}=deadbeef"),
        )]);
        assert!(auth.identity_from_parts(&forged).await.is_none());

        // 登出后同一 cookie 失效，清除头值是 Max-Age=0。
        auth.logout(&exchange.session_id).await;
        assert!(auth.identity_from_parts(&parts).await.is_none());
        assert_eq!(
            TokenAuth::expired_cookie_header(),
            format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
        );
    }
}
