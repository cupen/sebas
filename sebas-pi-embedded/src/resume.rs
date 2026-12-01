//! 会话恢复：按 pi 会话 id 在 `sessions_dir` 下定位持久化 jsonl
//! （embed-pi-agent-runtime D6 / spec「Session persistence and resume」）。
//!
//! pi 的落点是 `<sessions_dir>/<encode_cwd(cwd)>/<timestamp>_<short_id>.jsonl`，
//! 文件名里的 `short_id` 是会话 id 的前 8 个字符（非法字符替换为 `_`）。所以
//! 扫描分两步：文件名粗筛（含 `_<short>.`）+ 首行 header 确认（`type ==
//! "session"` 且 `id == target`）。目录很大时按文件数上限停止；任何解析失败
//! 都只跳过该文件，调用方最终回落 fresh（诚实不伪造续接）。

use std::path::{Path, PathBuf};

/// 单次恢复定位扫描的文件数上限。
pub(crate) const MAX_SCAN_FILES: usize = 5_000;
/// 首行 header 的读取上限（正常 header 只有几百字节）。
const MAX_HEADER_BYTES: u64 = 64 * 1024;
/// 目录递归深度上限（落点固定一层 `<encoded_cwd>/`，留冗余给手工拷贝）。
const MAX_DEPTH: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocatedSession {
    pub path: PathBuf,
    /// header 里的 provider（恢复时对齐原会话的模型面，可缺省）。
    pub provider: Option<String>,
    pub model_id: Option<String>,
}

/// 在 `sessions_dir` 下找 header `id == target_id` 的会话文件。
pub(crate) fn locate_session(sessions_dir: &Path, target_id: &str) -> Option<LocatedSession> {
    let target = target_id.trim();
    if target.is_empty() {
        return None;
    }
    let short = short_id(target);
    let mut scanned = 0usize;
    let mut stack = vec![(sessions_dir.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if scanned >= MAX_SCAN_FILES {
                return None;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push((path, depth + 1));
                continue;
            }
            if !file_type.is_file() || !is_session_file(&path) {
                continue;
            }
            scanned += 1;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !name.contains(&format!("_{short}.")) {
                continue;
            }
            if let Some(found) = inspect_header(&path, target) {
                return Some(found);
            }
        }
    }
    None
}

fn is_session_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("jsonl") | Some("json")
    )
}

fn inspect_header(path: &Path, target_id: &str) -> Option<LocatedSession> {
    use std::io::{BufRead, BufReader, Read};
    let file = std::fs::File::open(path).ok()?;
    let mut reader = BufReader::new(file.take(MAX_HEADER_BYTES));
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    if line.trim().is_empty() {
        return None;
    }
    let header: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if header.get("type").and_then(serde_json::Value::as_str) != Some("session") {
        return None;
    }
    if header.get("id").and_then(serde_json::Value::as_str) != Some(target_id) {
        return None;
    }
    Some(LocatedSession {
        path: path.to_path_buf(),
        provider: header
            .get("provider")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        model_id: header
            .get("model_id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    })
}

/// 与 pi 的文件名规则同形：取前 8 个字符，非 `[A-Za-z0-9_-]` 替换为 `_`，
/// 全空时用 `session`。
fn short_id(id: &str) -> String {
    let prefix: String = id
        .chars()
        .take(8)
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if prefix.trim_matches('_').is_empty() {
        "session".to_string()
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_session(dir: &Path, file: &str, id: &str, provider: Option<&str>) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(file);
        let mut body = serde_json::json!({
            "type": "session",
            "version": 2,
            "id": id,
            "timestamp": "2026-01-01T00:00:00.000Z",
            "cwd": "/tmp/work",
        });
        if let Some(p) = provider {
            body["provider"] = serde_json::json!(p);
            body["model_id"] = serde_json::json!("claude-sonnet");
        }
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "{body}").unwrap();
        path
    }

    #[test]
    fn finds_session_by_header_id_across_project_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("encoded-cwd");
        let id = "abcdef01-2345-6789-abcd-ef0123456789";
        let path = write_session(
            &project,
            "2026-01-01T00-00-00.000Z_abcdef01.jsonl",
            id,
            Some("anthropic"),
        );
        let found = locate_session(tmp.path(), id).expect("found");
        assert_eq!(found.path, path);
        assert_eq!(found.provider.as_deref(), Some("anthropic"));
        assert_eq!(found.model_id.as_deref(), Some("claude-sonnet"));
    }

    #[test]
    fn missing_session_returns_none() {
        let tmp = tempfile::tempdir().unwrap();
        write_session(
            &tmp.path().join("p"),
            "2026-01-01T00-00-00.000Z_aaaabbbb.jsonl",
            "aaaabbbb-0000",
            None,
        );
        assert!(locate_session(tmp.path(), "ccccdddd-0000").is_none());
    }

    #[test]
    fn corrupt_header_returns_none() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("2026-01-01T00-00-00.000Z_deadbeef.jsonl"),
            "{not json\n",
        )
        .unwrap();
        assert!(locate_session(tmp.path(), "deadbeef-1111").is_none());
    }

    #[test]
    fn mismatched_id_with_same_prefix_is_not_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        write_session(
            &tmp.path().join("p"),
            "2026-01-01T00-00-00.000Z_abcdef01.jsonl",
            "abcdef01-other",
            None,
        );
        assert!(locate_session(tmp.path(), "abcdef01-wanted").is_none());
    }
}
