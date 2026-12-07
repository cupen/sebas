//! Provider 注册表权威（own-sebas-agent 5.4）：内核装配与可用性报告都从
//! settings.db 的 providers 解析端点 / 凭据 / 模型面；盘上残留的 legacy
//! `providers.json` 不再是任何数据源。
//!
//! 独立测试二进制的原因（同 `state_channel_contract_test.rs`）：ENGINE 是
//! 进程级槽，在独立二进制里显式初始化 fake engine 才不会与其它测试的引擎
//! 互踩。`state_store::load()` 走 `block_in_place`，用 multi_thread 运行时。

use sebas_dispatch::state_store::PersistedState;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Once, OnceLock};

/// fake engine 的可检视 providers 表。
#[derive(Default)]
struct FakeInner {
    providers: Mutex<BTreeMap<String, serde_json::Map<String, serde_json::Value>>>,
    deleted: Mutex<Vec<String>>,
}

struct FakeEngine {
    inner: Arc<FakeInner>,
}

fn fake_inner() -> Arc<FakeInner> {
    static INNER: OnceLock<Arc<FakeInner>> = OnceLock::new();
    static INIT: Once = Once::new();
    let inner = INNER.get_or_init(|| Arc::new(FakeInner::default()));
    INIT.call_once(|| {
        sebas_dispatch::state_store::init_engine(Box::new(FakeEngine {
            inner: inner.clone(),
        }));
    });
    inner.clone()
}

#[async_trait::async_trait]
impl sebas_dispatch::state_store::StateStoreEngine for FakeEngine {
    async fn load_persisted_state(&self) -> PersistedState {
        PersistedState {
            providers: self.inner.providers.lock().unwrap().clone(),
            deleted: self.inner.deleted.lock().unwrap().clone(),
            ..PersistedState::default()
        }
    }
    async fn save_persisted_state(&self, _state: PersistedState) -> anyhow::Result<()> {
        Ok(())
    }
    async fn load_settings(&self) -> Result<Option<serde_json::Value>, String> {
        Ok(None)
    }
    async fn save_settings(&self, _cfg: serde_json::Value) -> Result<(), String> {
        Ok(())
    }
    async fn load_projects(&self) -> Result<Vec<sebas_models::project::ProjectRow>, String> {
        Ok(Vec::new())
    }
    async fn save_projects(
        &self,
        _projects: Vec<sebas_models::project::ProjectRow>,
    ) -> Result<(), String> {
        Ok(())
    }
    async fn add_project(
        &self,
        _node_id: &str,
        _path: &str,
        _name: &str,
        _added_at: i64,
    ) -> Result<(), String> {
        Ok(())
    }
    async fn remove_project(&self, _path: &str) -> Result<bool, String> {
        Ok(true)
    }
    async fn set_project_default_agent(&self, _id: &str, _agent: &str) -> Result<(), String> {
        Ok(())
    }
    // fix-webui-qa-round9 3.1：测试替身不承载项目域——诚实拒绝。
    async fn rename_project(&self, _id: &str, _name: &str) -> Result<bool, String> {
        Err("rename: 测试替身不承载项目域".into())
    }
}

/// seed 库里的 provider（带 default_model）。
fn seed_store_provider(name: &str, default_model: &str) {
    let inner = fake_inner();
    let mut item = serde_json::Map::new();
    item.insert(
        "base_url_anthropic".into(),
        serde_json::json!("https://store.example/anthropic"),
    );
    item.insert("api_key".into(), serde_json::json!("sk-store"));
    item.insert("default_model".into(), serde_json::json!(default_model));
    inner.providers.lock().unwrap().insert(name.into(), item);
}

/// fake engine 是进程级单例：串行化每个用例的 seed / 断言。异步锁——用例在持锁
/// 期间 `await` 状态库载入，std 锁会让 clippy 报 `await_holding_lock`。
static TEST_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

fn reset_store() {
    let inner = fake_inner();
    inner.providers.lock().unwrap().clear();
    inner.deleted.lock().unwrap().clear();
}

/// 库里的 provider 解析出端点 / 凭据 / 默认模型——内核装配与可用性报告
/// 共用这一份纯解析（own-sebas-agent 5.4）。
#[tokio::test(flavor = "multi_thread")]
async fn resolves_endpoint_and_credential_from_store() {
    let _g = TEST_LOCK.lock().await;
    reset_store();
    seed_store_provider("alpha", "store-model");

    let state = sebas_dispatch::state_store::load_async().await;
    let resolved = sebas::provider_resolution::resolve_from_registry(&state).expect("resolves");
    assert_eq!(resolved.name, "alpha");
    assert_eq!(resolved.base_url, "https://store.example/anthropic");
    assert_eq!(resolved.api_key, "sk-store", "库里的 api_key 生效");
    assert_eq!(resolved.default_model, "store-model");
}

/// 库里 tombstone 的 provider 视同不存在：不可解析、槽位报操作者语言 cause。
#[tokio::test(flavor = "multi_thread")]
async fn store_tombstone_is_excluded() {
    let _g = TEST_LOCK.lock().await;
    reset_store();
    seed_store_provider("gone", "store-model");
    fake_inner().deleted.lock().unwrap().push("gone".into());

    let state = sebas_dispatch::state_store::load_async().await;
    assert!(
        sebas::provider_resolution::resolve_from_registry(&state).is_none(),
        "墓碑 provider 不得被解析"
    );
    let (ok, cause) = sebas::provider_resolution::registry_ready(&state);
    assert!(!ok);
    assert_eq!(
        cause.as_deref(),
        Some(sebas::provider_resolution::SEBAS_NO_PROVIDER_CAUSE),
        "cause 只指向配置面（操作者语言）"
    );
}

/// 空注册表：不可达，cause 不提任何实现标识（env 变量名 / 安装指令）。
#[tokio::test(flavor = "multi_thread")]
async fn empty_registry_reports_operator_language_cause() {
    let _g = TEST_LOCK.lock().await;
    reset_store();

    let state = sebas_dispatch::state_store::load_async().await;
    assert!(sebas::provider_resolution::resolve_from_registry(&state).is_none());
    let (ok, cause) = sebas::provider_resolution::registry_ready(&state);
    assert!(!ok);
    let cause = cause.expect("不可达必须有 cause");
    assert!(cause.contains("设置"), "cause 指向配置面: {cause}");
    assert!(!cause.contains("SEBAS_"), "cause 不含 env 标识: {cause}");
    assert!(!cause.contains("安装"), "cause 不含安装指令: {cause}");
}
