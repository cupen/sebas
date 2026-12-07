//! `sebas-llm` 叶子纪律的机械断言（own-sebas-agent spec「Leaf discipline」）。
//!
//! 供应商协议实现与客户端契约是执行面最底层：它不得依赖任何 `sebas-*`
//! crate。给本 crate 加一个 `sebas-*` 依赖（哪怕是 path 依赖）本测试即红。

use std::path::PathBuf;
use std::process::Command;

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn dependency_tree_contains_no_sebas_crates() {
    let output = Command::new(env!("CARGO"))
        .args(["tree", "-p", "sebas-llm"])
        .current_dir(crate_root())
        .output()
        .expect("cargo tree must run");
    assert!(
        output.status.success(),
        "cargo tree -p sebas-llm failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let tree = String::from_utf8_lossy(&output.stdout);
    let mut lines = tree.lines();
    let root = lines.next().expect("tree prints the package itself");
    assert!(
        root.starts_with("sebas-llm"),
        "unexpected tree root: {root}"
    );
    for line in lines {
        assert!(
            !line.contains("sebas-"),
            "sebas-llm 依赖树出现 sebas-* crate（叶子属性被破坏）: {line}"
        );
    }
}
