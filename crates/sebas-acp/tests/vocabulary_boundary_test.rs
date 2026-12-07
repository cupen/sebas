//! 驱动词表边界（own-sebas-agent 3.1：spec「Driver vocabulary lives in the
//! domain layer」）。
//!
//! 两条机械断言：
//! 1. `sebas-acp` 只依赖 `sebas-domain` 就能实现词表——依赖树里不出现任何
//!    其它驱动 crate（`sebas-agent` / `sebas-pi-embedded` 等）；
//! 2. 具体协议类型（`agent_client_protocol`）只出现在 `src/acp_driver/`
//!    模块内，驱动模块边界之外只观察中立的 `DriverEvent`/`DriverCommand`。

use std::path::{Path, PathBuf};
use std::process::Command;

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let mut entries = std::fs::read_dir(&d).expect("read dir");
        while let Some(entry) = entries.next().transpose().expect("dir entry") {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// spec「新驱动不必依赖既有驱动」：`sebas-acp` 的依赖树里只有 `sebas-domain`
/// 这一个 `sebas-*` crate（词表来源），不出现任何其它驱动 crate。
#[test]
fn dependency_tree_has_no_other_driver_crates() {
    let output = Command::new(env!("CARGO"))
        .args(["tree", "-p", "sebas-acp", "--depth", "1"])
        .current_dir(crate_root())
        .output()
        .expect("cargo tree must run");
    assert!(
        output.status.success(),
        "cargo tree -p sebas-acp failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let tree = String::from_utf8_lossy(&output.stdout);
    let sebas_deps: Vec<&str> = tree
        .lines()
        .skip(1)
        .filter_map(|line| line.split_whitespace().find(|t| t.starts_with("sebas-")))
        .collect();
    assert_eq!(
        sebas_deps,
        vec!["sebas-domain"],
        "sebas-acp 只应依赖 domain 提供的驱动词表，实际: {sebas_deps:?}"
    );
}

/// spec「协议类型不外泄」：协议 crate 的引用只在 `src/acp_driver/` 内。
#[test]
fn protocol_types_stay_inside_the_acp_driver_module() {
    let src = crate_root().join("src");
    let acp_driver = src.join("acp_driver");
    let mut scanned = 0;
    for file in rs_files(&src) {
        if file.starts_with(&acp_driver) {
            continue;
        }
        let rel = file.strip_prefix(crate_root()).unwrap();
        let text = std::fs::read_to_string(&file).expect("read source");
        // 只看代码：文档注释里提到协议 crate 名不构成类型泄漏。
        let code: String = text
            .lines()
            .filter(|line| {
                let t = line.trim_start();
                !(t.starts_with("//") || t.starts_with("/*") || t.starts_with('*'))
            })
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            concat!("agent_client", "_protocol"),
            concat!("agent-client", "-protocol"),
        ] {
            assert!(
                !code.contains(needle),
                "{} 引用了具体协议类型（协议类型不得越过驱动模块边界）",
                rel.display()
            );
        }
        scanned += 1;
    }
    assert!(scanned > 0, "应扫到驱动模块之外的源码");
}

/// 词表只有一份定义：`sebas_acp` 的再导出就是 `sebas_domain::driver` 的类型
/// （编译期同一类型，不是并行枚举）。
#[test]
fn vocabulary_is_one_type() {
    fn same_event(event: sebas_acp::DriverEvent) -> sebas_domain::driver::DriverEvent {
        event
    }
    fn same_command(command: sebas_acp::DriverCommand) -> sebas_domain::driver::DriverCommand {
        command
    }
    let event = same_event(sebas_acp::DriverEvent::Finished {
        session_id: "s".into(),
    });
    assert!(matches!(
        event,
        sebas_domain::driver::DriverEvent::Finished { .. }
    ));
    let command = same_command(sebas_acp::DriverCommand::Cancel {
        session_id: "s".into(),
    });
    assert!(matches!(
        command,
        sebas_domain::driver::DriverCommand::Cancel { .. }
    ));
}
