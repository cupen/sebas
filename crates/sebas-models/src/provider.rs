//! `ProviderRow` / `ModelAliasRow` — providers 与 model_aliases 表的
//! ActiveRecord struct + 按非键列的域查询。
//!
//! providers 表是**类型化列**：一行即一个 provider 实例，列名与 provider
//! 条目的字段逐一对应（`base_url` / `api_key` / `models` / 可选的
//! `model_facts`），JSON 值以文本进列（`models` 是模型 id 字符串数组，强→弱，
//! 首条是默认模型；`model_facts` 是模型 id → 事实对象）。条目校验在
//! `sebas_provider::config`（唯一事实源）；存储侧只见 `ProviderRow`——
//! `Item = Map<String, Value>` 只是 [`ProviderRow::from_item`] /
//! [`ProviderRow::to_item`] 边界上的 wire 形状。

use sebas_db::rusqlite::Connection;
use sebas_schema_derive::{ActiveRecord, SchemaColumns};
use serde_json::Value;

/// providers 行。PRIMARY KEY 等约束只在根 crate 注册表的 DDL 里表达。
/// 读取路径可能只取部分列，其余字段仅为 schema 声明存在, 故整体
/// allow(dead_code)。
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, SchemaColumns, ActiveRecord)]
#[active_record(table = "providers")]
#[active_record(pk = "id")]
pub struct ProviderRow {
    /// provider 名（= 条目映射的键）。
    pub id: String,
    /// 内核唯一会拨的 Anthropic Messages 端点根；`fake://` = 进程内假上游。
    pub base_url: Option<String>,
    /// 明文凭据；`None` = 匿名。
    pub api_key: Option<String>,
    /// `models`：模型 id 字符串数组的 JSON 文本。
    pub models: Option<String>,
    /// `model_facts`：模型 id → 事实对象的 JSON 文本（可选）。
    pub model_facts: Option<String>,
    #[column(default = "0")]
    pub deleted: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl ProviderRow {
    /// Item → 行（写入路径）。键 = provider 名。
    ///
    /// null 与缺失同义（归一为 `None`）：缺字段 = 未配置。
    pub fn from_item(id: &str, item: &serde_json::Map<String, Value>) -> Self {
        let now = sebas_domain::prim::now_unix();
        Self {
            id: id.to_string(),
            base_url: string_slot(item, "base_url"),
            api_key: string_slot(item, "api_key"),
            models: json_slot(item, "models"),
            model_facts: json_slot(item, "model_facts"),
            deleted: 0,
            created_at: now,
            updated_at: now,
        }
    }

    /// 行 → Item（读取路径）。`None` 列不产生键——与「缺字段 = 未配置」
    /// 的线上语义一致。`models` 按文本原样还原：存量行若带着旧形状（对象
    /// 数组），读出后由写路径的校验点名拒绝，读取方据此把该行呈现为不可用
    /// ——存储层不替旧形状做兼容解释。
    pub fn to_item(&self) -> serde_json::Map<String, Value> {
        let mut item = serde_json::Map::new();
        if let Some(v) = &self.base_url {
            item.insert("base_url".into(), Value::String(v.clone()));
        }
        if let Some(v) = &self.api_key {
            item.insert("api_key".into(), Value::String(v.clone()));
        }
        if let Some(text) = &self.models
            && let Ok(v) = serde_json::from_str::<Value>(text)
        {
            item.insert("models".into(), v);
        }
        if let Some(text) = &self.model_facts
            && let Ok(v) = serde_json::from_str::<Value>(text)
        {
            item.insert("model_facts".into(), v);
        }
        item
    }
}

fn string_slot(item: &serde_json::Map<String, Value>, field: &str) -> Option<String> {
    item.get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// JSON 槽位：值以文本进列（null / 缺失 = `None`）。
fn json_slot(item: &serde_json::Map<String, Value>, field: &str) -> Option<String> {
    item.get(field)
        .filter(|v| !v.is_null())
        .map(|v| serde_json::to_string(v).expect("serde_json::Value 序列化不会失败"))
}

/// model_aliases 行（主键 alias；`provider` 列带 REFERENCES providers(id)
/// 外键——清空顺序必须先 aliases 后 providers）。
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, SchemaColumns, ActiveRecord)]
#[active_record(table = "model_aliases")]
#[active_record(pk = "alias")]
pub struct ModelAliasRow {
    pub alias: String,
    pub provider: String,
    pub upstream_model: Option<String>,
    pub created_at: i64,
}

/// 按 provider 查别名（按非键列条件的手写查询——按 spec 返回 struct 实例）。
pub fn aliases_for_provider(
    conn: &mut Connection,
    provider: &str,
) -> Result<Vec<ModelAliasRow>, String> {
    use sebas_db::record::Record;
    let mut stmt = conn
        .prepare("SELECT alias, provider, upstream_model, created_at FROM model_aliases WHERE provider = ?1 ORDER BY alias")
        .map_err(|e| format!("准备 model_aliases 查询失败: {e}"))?;
    let rows = stmt
        .query_map(sebas_db::rusqlite::params![provider], ModelAliasRow::from_row)
        .map_err(|e| format!("查询 model_aliases 失败: {e}"))?;
    let mut aliases = Vec::new();
    for row in rows {
        aliases.push(row.map_err(|e| format!("读取 model_alias 行失败: {e}"))?);
    }
    Ok(aliases)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(entries: &[(&str, Value)]) -> serde_json::Map<String, Value> {
        entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    /// 条目 wire 形状经 serde 往返与写入时一致：两个字符串槽位 + 一个 JSON
    /// 槽位。
    #[test]
    fn item_row_item_round_trip_preserves_wire_shape() {
        let original = item(&[
            (
                "base_url",
                Value::String("https://api.deepseek.com/anthropic".into()),
            ),
            ("api_key", Value::String("sk-x".into())),
            ("models", serde_json::json!(["ds-chat", "ds-reasoner"])),
        ]);

        let row = ProviderRow::from_item("my-deepseek", &original);
        assert_eq!(row.id, "my-deepseek");
        assert_eq!(
            row.base_url.as_deref(),
            Some("https://api.deepseek.com/anthropic")
        );
        assert_eq!(row.models.as_deref(), Some(r#"["ds-chat","ds-reasoner"]"#));
        let back = row.to_item();
        assert_eq!(back, original, "wire 形状经 serde 往返逐字段一致");
    }

    /// 缺失槽位不产生键；显式 null 归一为缺失（缺字段 = 未配置）。
    #[test]
    fn absent_and_null_fields_stay_absent_on_wire() {
        let partial = item(&[("base_url", Value::String("https://x".into()))]);
        let row = ProviderRow::from_item("x", &partial);
        let back = row.to_item();
        assert_eq!(back, partial);
        assert!(!back.contains_key("api_key"));
        assert!(!back.contains_key("models"));

        let nulled = item(&[
            ("base_url", Value::String("https://x".into())),
            ("api_key", Value::Null),
            ("models", Value::Null),
        ]);
        let row = ProviderRow::from_item("x", &nulled);
        assert_eq!(
            row.to_item(),
            item(&[("base_url", Value::String("https://x".into()))]),
            "null 归一为缺失（缺字段 = 未配置）"
        );
    }

    /// 存储契约：Item = Map 不直接进存储路径——行才是事实源；ActiveRecord
    /// 的 upsert SQL 以新列清单生成（golden 形状钉在根 crate 的 repo 测试里，
    /// 这里钉列清单）。
    #[test]
    fn schema_columns_are_the_typed_provider_columns() {
        use sebas_db::record::Record;
        assert_eq!(
            ProviderRow::COLUMNS,
            &[
                "id",
                "base_url",
                "api_key",
                "models",
                "model_facts",
                "deleted",
                "created_at",
                "updated_at",
            ]
        );
        assert_eq!(ProviderRow::PK_COLUMNS, &["id"]);
        assert_eq!(ProviderRow::TABLE, "providers");
    }

    /// `model_facts` 是可选 JSON 槽位：缺失 / null 不产生键，存在则原样往返。
    #[test]
    fn model_facts_slot_round_trips_and_stays_absent_when_unset() {
        let without = item(&[("base_url", Value::String("https://x".into()))]);
        assert_eq!(ProviderRow::from_item("x", &without).model_facts, None);
        assert!(!ProviderRow::from_item("x", &without).to_item().contains_key("model_facts"));

        let facts = serde_json::json!({"m": {"text": true, "context_window": 200000}});
        let with = item(&[
            ("base_url", Value::String("https://x".into())),
            ("models", serde_json::json!(["m"])),
            ("model_facts", facts.clone()),
        ]);
        let row = ProviderRow::from_item("x", &with);
        assert!(row.model_facts.is_some());
        assert_eq!(row.to_item(), with);
    }

    /// 行的 CRUD 往返（save → find → 全等）：JSON 槽位以文本进列、按文本
    /// 出列，行全等（含逐字段语义）。
    #[test]
    fn typed_row_round_trips_through_sqlite() {
        use sebas_db::schema::{TableSchema, open_and_sync};
        let dir = tempfile::tempdir().unwrap();
        static TABLES: &[TableSchema] = &[TableSchema {
            name: "providers",
            create_table_ddl: "CREATE TABLE providers (
                id          TEXT PRIMARY KEY,
                base_url    TEXT,
                api_key     TEXT,
                models      TEXT,
                model_facts TEXT,
                deleted     INTEGER NOT NULL DEFAULT 0,
                created_at  INTEGER NOT NULL,
                updated_at  INTEGER NOT NULL
            );",
            index_ddls: &["CREATE INDEX idx_providers_deleted ON providers(deleted);"],
            columns: ProviderRow::schema_columns(),
        }];
        let conn = open_and_sync(&dir.path().join("p.db"), TABLES).unwrap().0;

        let original = item(&[
            ("base_url", Value::String("fake://".into())),
            ("models", serde_json::json!(["test/text"])),
            ("model_facts", serde_json::json!({"test/text": {"text": true}})),
        ]);
        let row = ProviderRow::from_item("fake", &original);
        row.save(&conn).unwrap();
        let found = ProviderRow::find(&conn, "fake").unwrap().unwrap();
        assert_eq!(found, row, "行经 SQLite 存取逐字段全等");
        assert_eq!(found.to_item(), original, "读回的行还原出原 wire 形状");
    }
}
