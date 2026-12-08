//! 三个启动闸 + 三条放行路径的进程级用例（restore-webui-auth 3.5 / 3.6）。
//!
//! 真二进制（`CARGO_BIN_EXE_sebas`）：拒绝时**非零退出、stderr 只有一行、
//! 端口不被占用**；放行时进程真的开始服务（`GET /health` 200）。
//!
//! 沙箱红线：一次性目录全部落在 `/tmp` 下，`SEBAS_HOME` / `HOME` / `XDG_*` /
//! `SEBAS_WEBUI_AUTH_DB` 全部钉进该目录，端口取随机空闲端口且绝不落在操作员
//! 实例的 9797 与既有套件端口上；每个用例结束即 kill + 删目录。

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// 操作员真实实例与既有套件的端口——本文件的用例一个都不许碰。
const FORBIDDEN_PORTS: [u16; 8] = [9797, 9877, 9879, 9893, 9894, 9895, 9899, 9890];

/// 启动 / 退出的宽限：debug 二进制 + 状态库初始化，30s 足够。
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const EXIT_TIMEOUT: Duration = Duration::from_secs(20);

struct Sandbox {
    dir: tempfile::TempDir,
    config: PathBuf,
    auth_db: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("sebas-auth-gates-{name}-"))
            .tempdir_in("/tmp")
            .expect("create /tmp sandbox dir");
        for sub in ["downloads", "skills", "work", "home", "xdg-config", "xdg-data"] {
            std::fs::create_dir_all(dir.path().join(sub)).expect("create sandbox subdir");
        }
        let config = dir.path().join("config.toml");
        Self {
            auth_db: dir.path().join("auth.db"),
            config,
            dir,
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// 写最小沙箱配置：所有路径钉进沙箱，`[service.webui]` 的额外键由用例给。
    fn write_config(&self, port: u16, webui_extra: &str) {
        let body = format!(
            "[acp]\ndefault = \"sebas\"\n\n\
             [media]\ndownload_dir = \"{root}/downloads\"\n\n\
             [workspace]\nroot = \"{root}/work\"\n\n\
             [skills]\ndir = \"{root}/skills\"\n\n\
             [service.webui]\nhost = \"127.0.0.1\"\nport = {port}\ntask_center_enabled = false\n{webui_extra}",
            root = self.path().display(),
        );
        std::fs::write(&self.config, body).expect("write sandbox config");
    }

    /// 钉死所有自有落点 + 清掉会干扰判定的继承变量。
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sebas"));
        cmd.arg("-c")
            .arg(&self.config)
            .env("SEBAS_HOME", self.path())
            .env("HOME", self.path().join("home"))
            .env("XDG_CONFIG_HOME", self.path().join("xdg-config"))
            .env("XDG_DATA_HOME", self.path().join("xdg-data"))
            .env("SEBAS_WEBUI_AUTH_DB", &self.auth_db)
            .env("NO_COLOR", "1")
            .env_remove("SEBAS_STATE_DIR")
            .env_remove("SEBAS_STATE_DB")
            .env_remove("SEBAS_SETTINGS_DB")
            .env_remove("SEBAS_PROJECTS_DB")
            .env_remove("SEBAS_ARCHIVE_PATH")
            .env_remove("SEBAS_WORKSPACE_ROOT")
            .env_remove("SEBAS_WEBUI_TOKEN")
            .env_remove("SEBAS_WEBUI_USER")
            .env_remove("SEBAS_WEBUI_PASSWORD");
        cmd
    }
}

/// 一个已启动（或启动失败）的工作台进程；Drop 时保证 kill + 回收。
struct Workbench {
    child: Child,
    stdout_path: PathBuf,
    stderr_path: PathBuf,
}

impl Workbench {
    fn spawn(cmd: &mut Command, dir: &Path) -> Self {
        let stdout_path = dir.join("stdout.log");
        let stderr_path = dir.join("stderr.log");
        let out = std::fs::File::create(&stdout_path).expect("create stdout log");
        let err = std::fs::File::create(&stderr_path).expect("create stderr log");
        let child = cmd
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .expect("spawn sebas");
        Self {
            child,
            stdout_path,
            stderr_path,
        }
    }

    fn stdout(&self) -> String {
        std::fs::read_to_string(&self.stdout_path).unwrap_or_default()
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }

    /// 等进程自己退出（拒绝启动的用例）；超时仍活着 → kill 并 panic。
    fn wait_exit(mut self) -> (i32, String, String) {
        let deadline = Instant::now() + EXIT_TIMEOUT;
        loop {
            match self.child.try_wait().expect("try_wait") {
                Some(status) => {
                    let code = status.code().unwrap_or(-1);
                    return (code, self.stdout(), self.stderr());
                }
                None if Instant::now() >= deadline => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    panic!(
                        "进程未在 {EXIT_TIMEOUT:?} 内退出（闸门没有拒绝启动？）：\nstdout={}\nstderr={}",
                        self.stdout(),
                        self.stderr()
                    );
                }
                None => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// 等服务就绪（放行路径）：`GET /health` 200 即返回；进程先退出则 panic。
    fn wait_ready(&mut self, host: IpAddr, port: u16) {
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                panic!(
                    "进程提前退出（code={:?}）——放行路径不该失败：\nstdout={}\nstderr={}",
                    status.code(),
                    self.stdout(),
                    self.stderr()
                );
            }
            if let Some((status, _body)) = http_get(host, port, "/health", &[]) {
                if status == 200 {
                    return;
                }
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!(
                    "{STARTUP_TIMEOUT:?} 内 /health 未就绪：\nstdout={}\nstderr={}",
                    self.stdout(),
                    self.stderr()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Workbench {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 极简 HTTP/1.1 GET（零依赖、无异步运行时）：返回 `(status, body)`。
fn http_get(host: IpAddr, port: u16, path: &str, headers: &[(&str, &str)]) -> Option<(u16, String)> {
    let addr = SocketAddr::new(connect_host(host), port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (name, value) in headers {
        req.push_str(&format!("{name}: {value}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status: u16 = head.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, body.to_string()))
}

/// 通配绑定（`0.0.0.0`）的探测端点回落到 loopback。
fn connect_host(host: IpAddr) -> IpAddr {
    if host.is_unspecified() {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        host
    }
}

/// 取一个空闲端口（绑定 :0 后立即释放）。断言不落在禁用端口上。
fn free_port(host: IpAddr) -> u16 {
    let listener = TcpListener::bind(SocketAddr::new(host, 0)).expect("bind ephemeral port");
    let port = listener.local_addr().expect("local_addr").port();
    drop(listener);
    assert!(
        !FORBIDDEN_PORTS.contains(&port),
        "随机端口 {port} 撞上禁用端口——重跑即可"
    );
    port
}

/// 端口确实没人占（拒绝启动的用例断言「闸门不占端口」）。
fn assert_port_free(host: IpAddr, port: u16) {
    match TcpListener::bind(SocketAddr::new(host, port)) {
        Ok(listener) => drop(listener),
        Err(e) => panic!("端口 {host}:{port} 仍被占用——闸门必须拒绝在绑定之前：{e}"),
    }
}

/// 本机一个非 loopback 地址（UDP connect 只读本地地址，不发包）；拿不到就
/// 回退通配地址 `0.0.0.0`（同样是非 loopback，走同一条闸）。
fn non_loopback_host() -> IpAddr {
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0")
        && let Ok(()) = sock.connect("8.8.8.8:80")
        && let Ok(addr) = sock.local_addr()
        && !addr.ip().is_loopback()
        && !addr.ip().is_unspecified()
    {
        return addr.ip();
    }
    IpAddr::V4(Ipv4Addr::UNSPECIFIED)
}

/// 拒绝启动的断言三件套：非零退出（普通 1）、stderr 只有一行、端口空闲。
fn assert_refused(sb: &Sandbox, host: IpAddr, port: u16, cmd: &mut Command) -> String {
    let wb = Workbench::spawn(cmd, sb.path());
    let (code, stdout, stderr) = wb.wait_exit();
    assert_ne!(code, 0, "闸门必须以非零退出：stdout={stdout}\nstderr={stderr}");
    assert_eq!(code, 1, "拒绝启动不预留专用退出码（普通 1）：stderr={stderr}");
    let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1, "stderr 必须只有一行原因：{stderr}");
    assert!(
        !stdout.contains("webui dashboard started"),
        "拒绝启动不得打印就绪信息：{stdout}"
    );
    assert_port_free(host, port);
    stderr
}

// ── 闸 (a)：auth = "rbac" 零用户 ─────────────────────────────────────────

#[test]
fn rbac_with_zero_users_refuses_startup_and_names_both_bootstrap_paths() {
    let sb = Sandbox::new("rbac-zero");
    let host = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let port = free_port(host);
    sb.write_config(port, "auth = \"rbac\"\n");

    let stderr = assert_refused(
        &sb,
        host,
        port,
        &mut sb.command()
            .args(["--host", "127.0.0.1", "--port", &port.to_string()]),
    );
    assert!(
        stderr.contains("sebas auth add"),
        "必须点名 CLI 引导：{stderr}"
    );
    assert!(
        stderr.contains("SEBAS_WEBUI_USER") && stderr.contains("SEBAS_WEBUI_PASSWORD"),
        "必须点名 env 引导：{stderr}"
    );
    assert!(stderr.contains("rbac"), "必须点名触发闸门的模式：{stderr}");
}

// ── 闸 (b)：auth = "token" 缺 env ────────────────────────────────────────

#[test]
fn token_mode_without_env_token_refuses_startup_and_names_the_variable() {
    let sb = Sandbox::new("token-missing");
    let host = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let port = free_port(host);
    sb.write_config(port, "auth = \"token\"\n");

    let stderr = assert_refused(
        &sb,
        host,
        port,
        &mut sb.command()
            .args(["--host", "127.0.0.1", "--port", &port.to_string()]),
    );
    assert!(
        stderr.contains("SEBAS_WEBUI_TOKEN"),
        "必须点名环境变量：{stderr}"
    );
}

#[test]
fn token_mode_with_empty_env_token_refuses_startup() {
    let sb = Sandbox::new("token-empty");
    let host = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let port = free_port(host);
    sb.write_config(port, "auth = \"token\"\n");

    let stderr = assert_refused(
        &sb,
        host,
        port,
        &mut sb.command()
            .env("SEBAS_WEBUI_TOKEN", "   ")
            .args(["--host", "127.0.0.1", "--port", &port.to_string()]),
    );
    assert!(
        stderr.contains("SEBAS_WEBUI_TOKEN"),
        "空 token 同样点名环境变量：{stderr}"
    );
}

// ── 闸 (c)：非 loopback 且无鉴权无放行 ───────────────────────────────────

#[test]
fn non_loopback_bind_without_auth_or_opt_in_refuses_startup() {
    let sb = Sandbox::new("bind-refuse");
    let host = non_loopback_host();
    let port = free_port(host);
    sb.write_config(port, "");

    let stderr = assert_refused(
        &sb,
        host,
        port,
        &mut sb.command()
            .args(["--host", &host.to_string(), "--port", &port.to_string()]),
    );
    assert!(
        stderr.contains("loopback"),
        "必须点名绑定地址不是 loopback：{stderr}"
    );
    assert!(
        stderr.contains("allow_non_loopback_bind"),
        "必须点名显式放行的两条路径：{stderr}"
    );
    assert!(
        stderr.contains("auth"),
        "必须点名鉴权配置这条放行路径：{stderr}"
    );
}

// ── 放行路径 1：配置键 opt-in ────────────────────────────────────────────

#[test]
fn non_loopback_bind_allowed_by_config_key_serves_and_warns() {
    let sb = Sandbox::new("bind-optin-config");
    let host = non_loopback_host();
    let port = free_port(host);
    sb.write_config(port, "allow_non_loopback_bind = true\n");

    let mut wb = Workbench::spawn(
        &mut sb.command()
            .args(["--host", &host.to_string(), "--port", &port.to_string()]),
        sb.path(),
    );
    wb.wait_ready(host, port);
    assert!(
        wb.stdout().contains("no access control"),
        "显式放行的无鉴权绑定必须打「无访问控制」警告：{}",
        wb.stdout()
    );
    // 放行 = 全部路由免登录：`/api/auth/me` 报告 off。
    let (status, body) = http_get(host, port, "/api/auth/me", &[]).expect("GET /api/auth/me");
    assert_eq!(status, 200, "body={body}");
    assert!(body.contains("\"mode\":\"off\""), "body={body}");
}

// ── 放行路径 2：CLI 旗标 opt-in ──────────────────────────────────────────

#[test]
fn non_loopback_bind_allowed_by_cli_flag_serves_and_warns() {
    let sb = Sandbox::new("bind-optin-flag");
    let host = non_loopback_host();
    let port = free_port(host);
    sb.write_config(port, "");

    let mut wb = Workbench::spawn(
        &mut sb.command().args([
            "--allow-non-loopback-bind",
            "--host",
            &host.to_string(),
            "--port",
            &port.to_string(),
        ]),
        sb.path(),
    );
    wb.wait_ready(host, port);
    assert!(
        wb.stdout().contains("no access control"),
        "旗标放行的无鉴权绑定必须打「无访问控制」警告：{}",
        wb.stdout()
    );
}

// ── 放行路径 3：鉴权已配置 ───────────────────────────────────────────────

#[test]
fn non_loopback_bind_allowed_by_configured_token_auth() {
    let sb = Sandbox::new("bind-auth-token");
    let host = non_loopback_host();
    let port = free_port(host);
    sb.write_config(port, "auth = \"token\"\n");

    let mut wb = Workbench::spawn(
        &mut sb.command()
            .env("SEBAS_WEBUI_TOKEN", "sandbox-token-value")
            .args(["--host", &host.to_string(), "--port", &port.to_string()]),
        sb.path(),
    );
    wb.wait_ready(host, port);
    assert!(
        !wb.stdout().contains("no access control"),
        "鉴权已配置时不得打「无访问控制」警告：{}",
        wb.stdout()
    );

    // 静态面与 /health 免鉴权；API 面要求 token。
    let (me_status, me_body) = http_get(host, port, "/api/auth/me", &[]).expect("GET /api/auth/me");
    assert_eq!(me_status, 200, "body={me_body}");
    assert!(me_body.contains("\"mode\":\"token\""), "body={me_body}");
    assert!(
        me_body.contains("\"authenticated\":false"),
        "无凭据时未认证：{me_body}"
    );

    let (anon, _body) = http_get(host, port, "/api/summary", &[]).expect("GET /api/summary");
    assert_eq!(anon, 401, "token 模式下无凭据的 API 必须是 401");

    let (authed, _body) = http_get(
        host,
        port,
        "/api/summary",
        &[("Authorization", "Bearer sandbox-token-value")],
    )
    .expect("GET /api/summary with Bearer");
    assert_eq!(authed, 200, "Bearer token 按 root 身份服务");
}

// ── rbac 装配：env 引导建 root 后正常起（loopback）────────────────────────

#[test]
fn rbac_env_bootstrap_creates_root_and_serves_on_loopback() {
    let sb = Sandbox::new("rbac-bootstrap");
    let host = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let port = free_port(host);
    sb.write_config(port, "auth = \"rbac\"\n");

    let mut wb = Workbench::spawn(
        &mut sb.command()
            .env("SEBAS_WEBUI_USER", "operator")
            .env("SEBAS_WEBUI_PASSWORD", "sandbox-password")
            .args(["--host", "127.0.0.1", "--port", &port.to_string()]),
        sb.path(),
    );
    wb.wait_ready(host, port);

    let (status, body) = http_get(host, port, "/api/auth/me", &[]).expect("GET /api/auth/me");
    assert_eq!(status, 200, "body={body}");
    assert!(body.contains("\"mode\":\"rbac\""), "body={body}");
    assert!(
        body.contains("\"authenticated\":false"),
        "未登录即未认证：{body}"
    );
    assert!(
        sb.auth_db.exists(),
        "rbac 模式必须在沙箱内建用户库：{}",
        sb.auth_db.display()
    );

    let (anon, _body) = http_get(host, port, "/api/sessions", &[]).expect("GET /api/sessions");
    assert_eq!(anon, 401, "rbac 模式下无会话的 API 必须是 401");
}
