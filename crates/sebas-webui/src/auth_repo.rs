//! webui 用户库 auth.db 的**行 struct 与表注册表**
//! （restore-webui-auth D9：归属按写入者——webui 是 auth.db 的唯一写入者）。
//!
//! 这里只有「域 schema 事实」：哪个表、什么约束的手写 DDL、schema 版本。
//! 连接配方（`sebas_db::conn::open`）、写事务入口
//! （`sebas_db::conn::transaction_immediate`）与标准 CRUD 的 SQL 构建器
//! （`sebas_db::record`）都取自共享持久层；存储行为（密码哈希、LastRoot
//! 保护、错误类型）在 [`crate::user_store`]。
//!
//! # 不迁移、不删库
//!
//! 本库**不走** `sebas_db::schema::open_and_sync`：auth.db 的兼容性语义是
//! 「`user_version` 高于本二进制支持的版本即拒绝启动」（D9）——旧库只读
//! 兼容 `user_version = 1`，既不按结构 diff 迁移，也不删库重建。
//! [`AUTH_TABLES`] 因此只提供**幂等建表 DDL** 与派生列清单
//! （[`UserRow::schema_columns`]，struct 即列的事实源）。

use rusqlite::Connection;
use sebas_db::schema::TableSchema;
use sebas_schema_derive::{ActiveRecord, SchemaColumns};

/// auth.db 的 schema 版本（`PRAGMA user_version`）。历史值 = 1；本 change
/// 不改 auth.db 的兼容性行为（D9：不迁移、不删库，版本不符即拒绝启动）。
pub const SCHEMA_VERSION: i64 = 1;

/// auth.db 的表注册表：唯一一张 `users` 表。
///
/// 建表 DDL 保留历史文本（`IF NOT EXISTS` 幂等——每次打开都可安全重放）；
/// 约束（主键 / `UNIQUE COLLATE NOCASE` / `role` CHECK）只在这里表达，
/// struct 只描述列。
pub static AUTH_TABLES: &[TableSchema] = &[TableSchema {
    name: "users",
    create_table_ddl: "CREATE TABLE IF NOT EXISTS users (
  id          INTEGER PRIMARY KEY,
  username    TEXT NOT NULL UNIQUE COLLATE NOCASE,
  role        TEXT NOT NULL CHECK (role IN ('root','admin','member','viewer')),
  iterations  INTEGER NOT NULL,
  salt_hex    TEXT NOT NULL,
  hash_hex    TEXT NOT NULL,
  enabled     INTEGER NOT NULL DEFAULT 1,
  created_at_unix INTEGER NOT NULL,
  updated_at_unix INTEGER NOT NULL
);",
    index_ddls: &["CREATE INDEX IF NOT EXISTS idx_users_enabled_root ON users(role, enabled);"],
    columns: UserRow::schema_columns(),
}];

/// `users` 表的一行（字段即列，与 [`AUTH_TABLES`] 的 DDL 一一对应）。
///
/// `id` 用 `Option` 承载自增主键的「未赋值」插入形态（`id = NULL` → SQLite
/// 分配 rowid）。标准 CRUD（`save` / `find` / `all` / `delete`）与
/// [`sebas_db::record::Record`] 实现由 derive 生成。
#[derive(Debug, Clone, PartialEq, Eq, SchemaColumns, ActiveRecord)]
#[active_record(table = "users")]
#[active_record(pk = "id")]
pub struct UserRow {
    pub id: Option<i64>,
    pub username: String,
    pub role: String,
    pub iterations: i64,
    pub salt_hex: String,
    pub hash_hex: String,
    pub enabled: bool,
    pub created_at_unix: i64,
    pub updated_at_unix: i64,
}

/// 版本兼容性判定：`user_version` 高于本二进制支持的 [`SCHEMA_VERSION`]
/// → 拒绝（由 [`crate::user_store`] 映射成 `IncompatibleVersion`）。
/// 缺表 / 低版本一律可开（建表幂等）。
pub fn version_supported(found: i64) -> bool {
    found <= SCHEMA_VERSION
}

/// 幂等建表 + 打版本戳。逐字执行注册表的建表段与索引段——**不做任何结构
/// diff / 迁移**（D9）。
pub fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    for table in AUTH_TABLES {
        conn.execute_batch(table.create_table_ddl)?;
        for index in table.index_ddls {
            conn.execute_batch(index)?;
        }
    }
    sebas_db::conn::set_user_version(conn, SCHEMA_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 注册表形状钉死：唯一一张 `users` 表，列清单与 `UserRow` 派生一致
    /// （struct 即列的事实源——改字段必然改这里）。
    #[test]
    fn registry_declares_users_table_with_derived_columns() {
        assert_eq!(AUTH_TABLES.len(), 1);
        let users = &AUTH_TABLES[0];
        assert_eq!(users.name, "users");
        assert_eq!(
            users.columns.iter().map(|c| c.name).collect::<Vec<_>>(),
            <UserRow as sebas_db::record::Record>::COLUMNS,
            "注册列必须与 UserRow 派生列逐个同名同序"
        );
        assert_eq!(users.index_ddls.len(), 1);
    }

    /// 建表幂等：重复执行不报错，且 `user_version` 钉在 [`SCHEMA_VERSION`]。
    #[test]
    fn ensure_schema_is_idempotent_and_stamps_version() {
        let dir = tempfile::tempdir().unwrap();
        let conn = sebas_db::conn::open(&dir.path().join("auth.db")).unwrap();
        ensure_schema(&conn).unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(
            sebas_db::conn::user_version(&conn).unwrap(),
            SCHEMA_VERSION
        );
        // 版本判定：高版本拒绝，当前与更低的放行。
        assert!(version_supported(SCHEMA_VERSION));
        assert!(version_supported(0));
        assert!(!version_supported(SCHEMA_VERSION + 1));
    }
}
