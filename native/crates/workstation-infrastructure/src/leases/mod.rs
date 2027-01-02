mod devices;
mod pool;
mod rows;
mod writer;

pub use rows::{dev_from_row, pool_from_row};

use crate::db::Db;
use std::sync::Arc;
use workstation_application::{BoxFuture, LeaseRepository};
use workstation_protocol::{DeviceLease, PoolSlot, PoolSlotReleaseCheck};

pub struct SqliteLeaseRepo {
    pub db: Db,
}

impl SqliteLeaseRepo {
    pub fn new(db: Db) -> Arc<Self> {
        Arc::new(Self { db })
    }
}

impl LeaseRepository for SqliteLeaseRepo {
    fn import_pool_slots(
        &self,
        paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
    ) -> BoxFuture<'_, Vec<PoolSlot>> {
        self.import_pool_slots_impl(paths, labels, reset_cmd)
    }

    fn list_pool_slots(&self) -> BoxFuture<'_, Vec<PoolSlot>> {
        self.list_pool_slots_impl()
    }

    fn list_registered_workspace_roots(&self) -> BoxFuture<'_, Vec<String>> {
        self.list_registered_workspace_roots_impl()
    }

    fn acquire_pool_slot(
        &self,
        task_id: &str,
        preferred_id: Option<String>,
        ttl_ms: i64,
    ) -> BoxFuture<'_, PoolSlot> {
        self.acquire_pool_slot_impl(task_id, preferred_id, ttl_ms)
    }

    fn begin_release_pool_slot(
        &self,
        slot_id: &str,
        task_id: &str,
    ) -> BoxFuture<'_, PoolSlotReleaseCheck> {
        self.begin_release_pool_slot_impl(slot_id, task_id)
    }

    fn finish_release_pool_slot(&self, slot_id: &str, final_state: &str) -> BoxFuture<'_, ()> {
        self.finish_release_pool_slot_impl(slot_id, final_state)
    }

    fn acquire_writer_lease(
        &self,
        scope: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> BoxFuture<'_, Option<String>> {
        self.acquire_writer_lease_impl(scope, task_id, ttl_ms)
    }

    fn release_writer_lease(&self, scope: &str, task_id: &str) -> BoxFuture<'_, ()> {
        self.release_writer_lease_impl(scope, task_id)
    }

    fn renew_workspace_lease(
        &self,
        scope: &str,
        holder: &str,
        task_id: &str,
        pool_slot_id: Option<String>,
        expires_at: i64,
    ) -> BoxFuture<'_, ()> {
        self.renew_workspace_lease_impl(scope, holder, task_id, pool_slot_id, expires_at)
    }

    fn upsert_devices(&self, devices: Vec<DeviceLease>) -> BoxFuture<'_, Vec<DeviceLease>> {
        self.upsert_devices_impl(devices)
    }

    fn list_devices(&self) -> BoxFuture<'_, Vec<DeviceLease>> {
        self.list_devices_impl()
    }

    fn acquire_device(
        &self,
        device_id: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> BoxFuture<'_, (DeviceLease, bool)> {
        self.acquire_device_impl(device_id, task_id, ttl_ms)
    }

    fn release_device(&self, device_id: &str, task_id: &str) -> BoxFuture<'_, ()> {
        self.release_device_impl(device_id, task_id)
    }

    fn reconcile_leases(&self) -> BoxFuture<'_, i64> {
        self.reconcile_leases_impl()
    }
}
