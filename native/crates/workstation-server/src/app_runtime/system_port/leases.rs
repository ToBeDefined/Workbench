//! SystemOps 池槽位 / 设备租约：经 store.repos.leases；导入/释放编排走 crate::pool_reset。

use super::super::launch_ops::resolve_pool_import_paths;
use super::super::{app_err_from_rpc, auth_from_actor};
use crate::hub::Hub;
use crate::pool_reset;
use crate::server::ConnAuth;
use crate::store::Store;
use crate::workspace::WorkspaceRootsCache;
use serde_json::json;
use std::sync::Arc;
use workstation_application::{ActorContext, AppError, BoxFuture};
use workstation_protocol::{DeviceLease, PoolSlotsResponse};

pub(super) fn list_pool_slots(store: Store) -> BoxFuture<'static, PoolSlotsResponse> {
    Box::pin(async move {
        Ok(PoolSlotsResponse {
            slots: store
                .repos
                .leases
                .list_pool_slots()
                .await
                .unwrap_or_default(),
        })
    })
}

pub(super) fn import_pool_slots(
    roots: Arc<WorkspaceRootsCache>,
    store: Store,
    hub: Arc<Hub>,
    actor: &ActorContext,
    raw_paths: Vec<String>,
    labels: Vec<String>,
    reset_cmd: Option<String>,
) -> BoxFuture<'static, PoolSlotsResponse> {
    let auth: ConnAuth = auth_from_actor(actor);
    Box::pin(async move {
        let paths = resolve_pool_import_paths(&roots, &store, &auth, &raw_paths)
            .await
            .map_err(app_err_from_rpc)?;
        if let Some(cmd) = reset_cmd.as_deref() {
            workstation_application::policy::validate_pool_reset_command(cmd, &paths[0]).map_err(
                |reason| AppError::forbidden_with_reason(reason, "command_policy_denied"),
            )?;
        }
        let slots = pool_reset::import_pool_slots(&store, paths, labels, reset_cmd)
            .await
            .map_err(app_err_from_rpc)?;
        hub.publish_push("overview", json!({ "reason": "pool_changed" }));
        Ok(PoolSlotsResponse { slots })
    })
}

pub(super) fn release_pool_slot(
    store: Store,
    slot_id: &str,
    task_id: &str,
    quarantine: bool,
) -> BoxFuture<'static, ()> {
    let sid = slot_id.to_string();
    let tid = task_id.to_string();
    Box::pin(async move {
        pool_reset::release_pool_slot(&store, &sid, &tid, quarantine)
            .await
            .map_err(app_err_from_rpc)
    })
}

pub(super) fn acquire_device(
    store: Store,
    device_id: &str,
    task_id: &str,
    ttl_ms: i64,
) -> BoxFuture<'static, DeviceLease> {
    let did = device_id.to_string();
    let tid = task_id.to_string();
    Box::pin(async move {
        let (lease, acquired) = store
            .repos
            .leases
            .acquire_device(&did, &tid, ttl_ms)
            .await?;
        if !acquired {
            return Err(AppError::infra(
                "WORKSPACE_BUSY",
                format!("设备 {} 已被任务 {:?} 占用", did, lease.holder_task_id),
                false,
            ));
        }
        Ok(lease)
    })
}

pub(super) fn release_device(
    store: Store,
    device_id: &str,
    task_id: &str,
) -> BoxFuture<'static, ()> {
    let did = device_id.to_string();
    let tid = task_id.to_string();
    Box::pin(async move { store.repos.leases.release_device(&did, &tid).await })
}
