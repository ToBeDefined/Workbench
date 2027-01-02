use super::super::app_err_from_rpc;
use crate::store::Store;
use crate::types::*;
use workstation_application::BoxFuture;

pub(super) fn recent_events_page(
    store: &Store,
    task_id: Option<String>,
    before: Option<i64>,
    limit: i64,
) -> BoxFuture<'static, (Vec<EventEnvelope>, bool)> {
    let store = store.clone();
    Box::pin(async move {
        // 读路径直连 EventRepository；失败时与原 Store 门面一致退回空页。
        Ok(store
            .repos
            .events
            .recent_events_page(task_id, before, limit)
            .await
            .unwrap_or_else(|_| (Vec::new(), false)))
    })
}

pub(super) fn events_after_page(
    store: &Store,
    task_id: Option<String>,
    after: i64,
    limit: i64,
) -> BoxFuture<'static, (Vec<EventEnvelope>, bool)> {
    let store = store.clone();
    Box::pin(async move {
        store
            .repos
            .events
            .events_after_page(task_id, after, limit)
            .await
            .map_err(app_err_from_rpc)
    })
}

pub(super) fn events_after(
    store: &Store,
    task_id: Option<String>,
    after: i64,
    limit: i64,
) -> BoxFuture<'static, Vec<EventEnvelope>> {
    let store = store.clone();
    Box::pin(async move {
        store
            .repos
            .events
            .events_after_page(task_id, after, limit)
            .await
            .map(|(rows, _)| rows)
            .map_err(app_err_from_rpc)
    })
}
