//! SystemOps 侧 maintenance/meta 直连 repos 的小助手（避免撑爆 system_port 行预算）。

use crate::store::Store;
use serde_json::{Value, json};

/// 读取 DB 统计；失败时回退空对象以保持 health 可用。
pub(super) async fn db_stats_value(store: &Store) -> Value {
    store
        .repos
        .maintenance
        .db_stats()
        .await
        .map(|s| s.to_value())
        .unwrap_or_else(|_| json!({}))
}
