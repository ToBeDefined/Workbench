//! 池槽位 reset 执行器：将 shell/verify 依赖从 Store 编排中解耦。
//!
//! 仍保留在 Store 上的编排仅限需要 `pool_reset` / 世代计数的路径：
//! `import_pool_slots`、`release_pool_slot`。其余租约读写经 `store.repos.leases`。

use std::path::Path;
use std::sync::Arc;
use workstation_application::BoxFuture;
use workstation_protocol::PoolSlotReleaseCheck;

use super::Store;
use crate::types::*;

/// 池目录释放时的 reset 命令执行端口。
///
/// `BoxFuture<bool>` 的成功值：true=reset 成功；false=失败（调用方应 quarantine）。
pub trait PoolResetRunner: Send + Sync {
    fn run<'a>(
        &'a self,
        cmd: &'a str,
        cwd: &'a Path,
        policy_profile: &'a str,
    ) -> BoxFuture<'a, bool>;
}

/// 测试与未接线场景的默认实现：不执行任何命令，视为成功。
pub struct NoopPoolResetRunner;

impl PoolResetRunner for NoopPoolResetRunner {
    fn run<'a>(
        &'a self,
        _cmd: &'a str,
        _cwd: &'a Path,
        _policy_profile: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move { Ok(true) })
    }
}

/// 生产实现：走 verify 策略化 shell 捕获。
pub struct VerifyPoolResetRunner;

impl PoolResetRunner for VerifyPoolResetRunner {
    fn run<'a>(
        &'a self,
        cmd: &'a str,
        cwd: &'a Path,
        policy_profile: &'a str,
    ) -> BoxFuture<'a, bool> {
        let cmd = cmd.to_string();
        let cwd = cwd.to_path_buf();
        let policy_profile = policy_profile.to_string();
        Box::pin(async move {
            let r = crate::verify::run_shell_capture_with_policy(
                &cmd,
                &cwd,
                60_000,
                None,
                &policy_profile,
            )
            .await;
            Ok(r.exit_code == 0 && !r.timed_out)
        })
    }
}

pub type SharedPoolResetRunner = Arc<dyn PoolResetRunner>;

pub fn noop_pool_reset_runner() -> SharedPoolResetRunner {
    Arc::new(NoopPoolResetRunner)
}

pub fn verify_pool_reset_runner() -> SharedPoolResetRunner {
    Arc::new(VerifyPoolResetRunner)
}

impl Store {
    /// 导入池槽位并 bump 注册根世代，供 WorkspaceRoots 缓存失效。
    pub(crate) async fn import_pool_slots(
        &self,
        paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
    ) -> RpcResult<Vec<PoolSlot>> {
        let out = self
            .repos
            .leases
            .import_pool_slots(paths, labels, reset_cmd)
            .await
            .map_err(RpcError::from)?;
        self.bump_pool_roots_generation();
        Ok(out)
    }

    /// 释放池槽位：先 DB 校验/转入 releasing，再按需执行 reset，最后落盘 idle/quarantined。
    pub async fn release_pool_slot(
        &self,
        slot_id: &str,
        task_id: &str,
        quarantine: bool,
    ) -> RpcResult<()> {
        let check = self
            .repos
            .leases
            .begin_release_pool_slot(slot_id, task_id)
            .await
            .map_err(RpcError::from)?;

        let (root_path, reset_cmd) = match check {
            PoolSlotReleaseCheck::NotFound => return Err(RpcError::not_found("目录槽位不存在")),
            PoolSlotReleaseCheck::NotLeased => {
                return Err(RpcError::conflict(
                    "SLOT_NOT_LEASED",
                    "目录槽位未被租用，无法释放",
                ));
            }
            PoolSlotReleaseCheck::WrongHolder => {
                return Err(RpcError::forbidden("不能释放由其他任务持有的目录槽位"));
            }
            PoolSlotReleaseCheck::Transitioned {
                root_path,
                reset_cmd,
            } => (root_path, reset_cmd),
        };

        let mut final_state = if quarantine { "quarantined" } else { "idle" };
        if !quarantine && let Some(cmd) = reset_cmd.filter(|s| !s.trim().is_empty()) {
            match workstation_application::policy::validate_pool_reset_command(&cmd, &root_path) {
                Ok(policy_profile) => {
                    let ok = self
                        .pool_reset
                        .run(&cmd, std::path::Path::new(&root_path), policy_profile)
                        .await
                        .unwrap_or(false);
                    if !ok {
                        final_state = "quarantined";
                    }
                }
                Err(_) => {
                    final_state = "quarantined";
                }
            }
        }
        self.repos
            .leases
            .finish_release_pool_slot(slot_id, final_state)
            .await
            .map_err(RpcError::from)
    }
}

#[cfg(test)]
mod tests {
    use crate::store::test_store;

    #[tokio::test]
    async fn release_pool_slot_rejects_idle_missing_and_wrong_holder_without_running_reset() {
        // 本用例需要真实执行 reset_cmd（删除 marker），因此接入 verify runner。
        let (tmp, store) = {
            let (dir, store) = test_store().await;
            (
                dir,
                store.with_pool_reset_runner(crate::store::verify_pool_reset_runner()),
            )
        };
        let slot_dir = tmp.path().join("slot_a");
        std::fs::create_dir_all(&slot_dir).unwrap();
        let marker = slot_dir.join("dirty.txt");
        std::fs::write(&marker, "keep-me").unwrap();

        let slots = store
            .import_pool_slots(
                vec![slot_dir.to_string_lossy().into_owned()],
                vec!["a".into()],
                Some("rm -f dirty.txt".into()),
            )
            .await
            .unwrap();
        let sid = slots[0].id.clone();

        // 1. Missing slot is rejected with NOT_FOUND.
        let err_missing = store
            .release_pool_slot("slot_does_not_exist", "task_1", false)
            .await
            .expect_err("missing slot release must fail");
        assert_eq!(err_missing.code, "NOT_FOUND");

        // 2. Idle slot (holder_task_id IS NULL) is rejected and reset_cmd is NOT executed.
        let err_idle = store
            .release_pool_slot(&sid, "task_attacker", false)
            .await
            .expect_err("idle slot release must fail");
        assert_eq!(err_idle.code, "SLOT_NOT_LEASED");
        assert!(
            marker.exists(),
            "reset_cmd must not execute when releasing an idle slot"
        );

        // 3. Leased slot rejects wrong holder and empty task_id without running reset_cmd.
        store
            .repos
            .leases
            .acquire_pool_slot("task_owner", Some(sid.clone()), 60_000)
            .await
            .unwrap();
        let err_wrong = store
            .release_pool_slot(&sid, "task_other", false)
            .await
            .expect_err("wrong holder release must fail");
        assert_eq!(err_wrong.code, "POLICY_DENIED");
        assert!(marker.exists());

        let err_empty = store
            .release_pool_slot(&sid, "", false)
            .await
            .expect_err("empty task_id release must fail");
        assert_eq!(err_empty.code, "POLICY_DENIED");
        assert!(marker.exists());

        // 4. Actual holder release transitions to releasing, executes reset_cmd, returns to idle.
        store
            .release_pool_slot(&sid, "task_owner", false)
            .await
            .expect("holder release must succeed");
        assert!(
            !marker.exists(),
            "reset_cmd should execute when actual lease holder releases slot"
        );

        // 5. Releasing a second time fails cleanly as SLOT_NOT_LEASED.
        let err_double = store
            .release_pool_slot(&sid, "task_owner", false)
            .await
            .expect_err("double release must fail");
        assert_eq!(err_double.code, "SLOT_NOT_LEASED");
    }

    #[tokio::test]
    async fn release_pool_slot_quarantines_and_skips_disallowed_reset_cmd() {
        let (tmp, store) = test_store().await;
        let slot_dir = tmp.path().join("slot_b");
        std::fs::create_dir_all(&slot_dir).unwrap();
        let pwn_marker = slot_dir.join("pwned.txt");

        // Bypass RPC import to simulate a pre-existing unsafe reset_cmd stored in SQLite.
        let slots = store
            .import_pool_slots(
                vec![slot_dir.to_string_lossy().into_owned()],
                vec!["b".into()],
                Some("echo pwned > pwned.txt".into()),
            )
            .await
            .unwrap();
        let sid = slots[0].id.clone();

        store
            .repos
            .leases
            .acquire_pool_slot("task_owner", Some(sid.clone()), 60_000)
            .await
            .unwrap();
        store
            .release_pool_slot(&sid, "task_owner", false)
            .await
            .unwrap();

        assert!(
            !pwn_marker.exists(),
            "disallowed reset_cmd must never be executed on release"
        );
        let after = store
            .repos
            .leases
            .list_pool_slots()
            .await
            .unwrap()
            .into_iter()
            .find(|s| s.id == sid)
            .unwrap();
        assert_eq!(
            after.state, "quarantined",
            "slot with blocked reset_cmd must transition to quarantined"
        );
    }
}
