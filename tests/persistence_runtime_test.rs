//! extract-sebas-db 1.3：`sebas-db` 叶子属性与域无关性的机械断言。
//!
//! spec「The execution model carries no domain knowledge」与 design D1 的
//! 依赖图红线，在这里以机器可核对的方式钉住：
//!
//! 1. `cargo tree -p sebas-db` 不得出现任何 sebas-* crate（叶子属性——
//!    引入域依赖或角色 crate 即失败）；
//! 2. `sebas-db` 的公开源文件不得出现域表名字面量或域/角色 crate 引用
//!    （公开面纪律——域表名 `projects` / `session_map` / `users` 等只能
//!    出现在根注册表或按写入者归属的模型 crate）；
//! 3. `libactor` 同样保持叶子属性——共享 actor 执行模型必须能被任意组件
//!    复用，不得反向依赖任何 sebas-* crate。

use std::path::{Path, PathBuf};
use std::process::Command;

const DOMAIN_TABLE_LITERALS: &[&str] = &[
    // 带引号的字符串字面量形态：正常代码文本不会包含这些带引号的域表名。
    "\"projects\"",
    "\"session_map\"",
    "\"model_aliases\"",
    "\"providers\"",
    "\"settings\"",
    "\"users\"",
];

const FORBIDDEN_CRATE_REFS: &[&str] = &[
    "sebas_domain",
    "sebas_dispatch",
    "sebas_webui",
    "sebas_acp",
    "sebas_channels",
    "sebas_models",
    "sebas_state",
];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn sebas_db_src_dir() -> PathBuf {
    workspace_root().join("crates").join("sebas-db").join("src")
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

/// 1.3 验收（依赖图）：sebas-db 的依赖树不得包含任何 sebas-* crate。
/// 临时给 sebas-db 加一个域依赖（如 `sebas-domain = { path = "../sebas-domain" }`）
/// 本测试即红（失败演示已做并在 change 汇报中记录）。
#[test]
fn sebas_db_dependency_tree_contains_no_sebas_crates() {
    assert_tree_has_no_sebas_crates("sebas-db");
}

/// formalize-actor-interface：共享 actor 执行模型是可复用叶子库。
/// `sebas-db` 依赖 `libactor` 之后仍保持叶子树——actor crate 自身也不得
/// 反向依赖任何 sebas-* crate。
#[test]
fn libactor_dependency_tree_contains_no_sebas_crates() {
    assert_tree_has_no_sebas_crates("libactor");
}

fn assert_tree_has_no_sebas_crates(package: &str) {
    let output = Command::new(env!("CARGO"))
        .args(["tree", "-p", package])
        .current_dir(workspace_root())
        .output()
        .expect("cargo tree must run");
    assert!(
        output.status.success(),
        "cargo tree -p {package} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let tree = String::from_utf8_lossy(&output.stdout);
    let mut lines = tree.lines();
    let root = lines.next().expect("tree prints the package itself");
    assert!(
        root.starts_with(package),
        "tree root should be {package} itself: {root}"
    );
    for line in lines {
        // 只看包名 token：worktree 路径里可能自带 "sebas-"（如
        // `…/sebas-workbench-gaps/crates/libactor`），整行子串匹配会误报。
        let name = line
            .trim_start_matches(['│', '├', '└', '─', ' '])
            .split_whitespace()
            .next()
            .unwrap_or_default();
        assert!(
            !name.starts_with("sebas-"),
            "{package} 依赖树出现 sebas-* crate（叶子属性被破坏）: {line}"
        );
    }
}

/// 1.3 验收（公开面）：sebas-db 源文件不得出现域表名字面量或域/角色
/// crate 引用——runtime 只认识泛型 Record 与元数据，不认识任何域表。
#[test]
fn sebas_db_public_surface_names_no_domain_tables_or_role_crates() {
    let files = rs_files(&sebas_db_src_dir());
    assert!(!files.is_empty(), "sebas-db/src must contain rust sources");

    for file in files {
        let rel = file.strip_prefix(workspace_root()).unwrap();
        let src = std::fs::read_to_string(&file).expect("read source");
        for table in DOMAIN_TABLE_LITERALS {
            assert!(
                !src.contains(table),
                "{} 出现域表名字面量 {table}（域 schema 事实不得下沉 sebas-db）",
                rel.display()
            );
        }
        for crate_ref in FORBIDDEN_CRATE_REFS {
            assert!(
                !src.contains(crate_ref),
                "{} 引用了域/角色 crate `{crate_ref}`（sebas-db 必须域无关）",
                rel.display()
            );
        }
    }
}

/// derive 生成路径已迁移（design D3）：sebas-schema-derive 不再生成指向根
/// crate 的路径，任何 crate 声明 schema 模型只需依赖 sebas-db。
#[test]
fn schema_derive_references_shared_persistence_crate_only() {
    let derive_lib = std::fs::read_to_string(
        workspace_root()
            .join("crates")
            .join("sebas-schema-derive")
            .join("src")
            .join("lib.rs"),
    )
    .expect("read derive lib.rs");
    assert!(
        !derive_lib.contains("sebas_state"),
        "derive 生成路径不得再指向根 crate 的 sebas_state"
    );
    assert!(
        derive_lib.contains(":: sebas_db :: schema :: SchemaColumn"),
        "derive 生成路径应指向 ::sebas_db::schema::SchemaColumn"
    );
}

/// spec「No component carries a private migration mechanism」（review 补钉）：
/// 表结构 diff 的实现（`pragma_table_info` 的使用）只允许存在于 sebas-db——
/// 原已删除的 `src/sebas_state/migration.rs` 不得回魂，其他 crate 也不得长出
/// 第二份 table-diffing。
#[test]
fn table_diffing_exists_only_in_sebas_db() {
    assert!(
        !workspace_root()
            .join("src")
            .join("sebas_state")
            .join("migration.rs")
            .exists(),
        "src/sebas_state/migration.rs 已下沉 sebas-db，不得回魂"
    );
    let mut scanned = 0;
    for dir in [
        workspace_root().join("src"),
        workspace_root().join("crates").join("sebas-webui").join("src"),
        workspace_root().join("crates").join("sebas-models").join("src"),
    ] {
        for file in rs_files(&dir) {
            let rel = file.strip_prefix(workspace_root()).unwrap();
            let src = std::fs::read_to_string(&file).expect("read source");
            scanned += 1;
            assert!(
                !src.contains("pragma_table_info"),
                "{} 出现表结构 diff 原语 `pragma_table_info`（迁移机制只允许 sebas-db 一份）",
                rel.display()
            );
        }
    }
    assert!(scanned > 0, "至少应扫到根 crate 与角色 crate 的源码");
}
