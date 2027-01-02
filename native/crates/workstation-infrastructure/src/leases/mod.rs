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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use std::sync::Arc;
    use workstation_application::LeaseRepository;
    use workstation_protocol::{DeviceLease, PoolSlotReleaseCheck};

    async fn test_lease_repo() -> (tempfile::TempDir, Arc<SqliteLeaseRepo>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("leases.db")).await.unwrap();
        (dir, SqliteLeaseRepo::new(db))
    }

    #[tokio::test]
    async fn pool_slots_import_acquire_conflict_and_release_lifecycle() {
        // 覆盖原 server store/leases 门面：导入/争用/错误 holder/隔离释放路径（不含 reset 编排）。
        let (dir, repo) = test_lease_repo().await;
        let slot_a = dir.path().join("slot-a");
        std::fs::create_dir_all(&slot_a).unwrap();
        let slot_a_str = slot_a.to_string_lossy().to_string();

        let slots = repo
            .import_pool_slots(vec![slot_a_str.clone()], vec!["alpha".into()], None)
            .await
            .unwrap();
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].label, "alpha");
        assert_eq!(slots[0].state, "idle");

        let leased = repo
            .acquire_pool_slot("task-1", Some(slots[0].id.clone()), 60_000)
            .await
            .unwrap();
        assert_eq!(leased.state, "leased");
        assert_eq!(leased.holder_task_id.as_deref(), Some("task-1"));

        let busy = repo
            .acquire_pool_slot("task-2", None, 60_000)
            .await
            .unwrap_err();
        assert_eq!(busy.rpc_code(), "POOL_EXHAUSTED");

        let wrong = repo
            .begin_release_pool_slot(&leased.id, "task-2")
            .await
            .unwrap();
        assert!(matches!(wrong, PoolSlotReleaseCheck::WrongHolder));

        let check = repo
            .begin_release_pool_slot(&leased.id, "task-1")
            .await
            .unwrap();
        assert!(matches!(check, PoolSlotReleaseCheck::Transitioned { .. }));
        repo.finish_release_pool_slot(&leased.id, "quarantined")
            .await
            .unwrap();
        let after_q = repo.list_pool_slots().await.unwrap();
        assert_eq!(after_q[0].state, "quarantined");

        let roots = repo.list_registered_workspace_roots().await.unwrap();
        assert!(roots.contains(&slot_a_str));
    }

    #[tokio::test]
    async fn writer_and_device_leases_enforce_exclusivity_and_reconcile() {
        // 覆盖原 server store/leases 门面：writer/device 互斥与过期回收。
        let (_dir, repo) = test_lease_repo().await;

        let first = repo
            .acquire_writer_lease("repo:/tmp/a", "task-1", 60_000)
            .await
            .unwrap();
        assert!(first.is_none());
        // 同一任务可重入（holder 已存在时返回自身）
        let same = repo
            .acquire_writer_lease("repo:/tmp/a", "task-1", 60_000)
            .await
            .unwrap();
        assert_eq!(same.as_deref(), Some("task-1"));
        let conflict = repo
            .acquire_writer_lease("repo:/tmp/a", "task-2", 60_000)
            .await
            .unwrap();
        assert_eq!(conflict.as_deref(), Some("task-1"));

        repo.release_writer_lease("repo:/tmp/a", "task-1")
            .await
            .unwrap();
        let taken = repo
            .acquire_writer_lease("repo:/tmp/a", "task-2", 60_000)
            .await
            .unwrap();
        assert!(taken.is_none());

        let devices = repo
            .upsert_devices(vec![DeviceLease {
                device_id: "ios-sim-1".into(),
                platform: "ios".into(),
                name: "iPhone 16".into(),
                state: "idle".into(),
                holder_task_id: None,
                lease_expires_at: None,
            }])
            .await
            .unwrap();
        assert_eq!(devices.len(), 1);

        let (dev_lease, acquired) = repo
            .acquire_device("ios-sim-1", "task-1", 60_000)
            .await
            .unwrap();
        assert!(acquired);
        assert_eq!(dev_lease.state, "leased");

        let (busy_lease, busy_ok) = repo
            .acquire_device("ios-sim-1", "task-2", 60_000)
            .await
            .unwrap();
        assert!(!busy_ok);
        assert_eq!(busy_lease.holder_task_id.as_deref(), Some("task-1"));

        repo.release_device("ios-sim-1", "task-1").await.unwrap();
        assert_eq!(repo.list_devices().await.unwrap()[0].state, "idle");

        // 过期设备租约由 reconcile_leases 回收
        repo.acquire_device("ios-sim-1", "task-1", -1_000)
            .await
            .unwrap();
        repo.reconcile_leases().await.unwrap();
        assert_eq!(repo.list_devices().await.unwrap()[0].state, "idle");
    }
}
