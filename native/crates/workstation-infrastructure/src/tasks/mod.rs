use crate::db::Db;
use std::sync::Arc;
use workstation_application::ports::TaskPatch;
use workstation_application::{BoxFuture, EventBroadcaster, TaskRepository};
use workstation_domain::TaskStatus;
use workstation_protocol::{
    ArchiveFilter, CapsuleInputs, CapsulePayload, DecisionRecord, HypothesisRecord, LaunchRequest,
    LaunchTaskBundle, MissionSnapshot, OverviewSnapshot, RunRecord, TaskRecord, VerificationRecord,
    WorkUnitRecord, WorkflowGraphSnapshot, WorkflowNodesSnapshot,
};

mod creation;
mod records;
mod rows;
mod snapshots;
mod transitions;

pub use rows::*;

pub struct SqliteTaskRepo {
    pub db: Db,
    uow: Arc<crate::SqliteUnitOfWork>,
}

impl SqliteTaskRepo {
    pub fn new(db: Db, bus: Arc<dyn EventBroadcaster>) -> Arc<Self> {
        Self::with_uow(crate::SqliteUnitOfWork::new(db, bus))
    }

    pub(crate) fn with_uow(uow: Arc<crate::SqliteUnitOfWork>) -> Arc<Self> {
        Arc::new(Self {
            db: uow.db.clone(),
            uow,
        })
    }
}

impl TaskRepository for SqliteTaskRepo {
    fn create_task(&self, req: LaunchRequest, mode: String) -> BoxFuture<'_, (TaskRecord, bool)> {
        self.create_task_impl(req, mode)
    }

    fn create_launched_task_bundle(
        &self,
        bundle: LaunchTaskBundle,
    ) -> BoxFuture<'_, (TaskRecord, bool)> {
        self.create_launched_task_bundle_impl(bundle)
    }

    fn record_task_forked(
        &self,
        task_id: &str,
        effective_cwd: &str,
        worktree_repo_root: &str,
        forked_from_task_id: &str,
        forked_from_checkpoint_id: &str,
        checkpoint_attempt: i64,
        tree_oid: &str,
    ) -> BoxFuture<'_, TaskRecord> {
        self.record_task_forked_impl(creation::RecordTaskForkedArgs {
            task_id,
            effective_cwd,
            worktree_repo_root,
            forked_from_task_id,
            forked_from_checkpoint_id,
            checkpoint_attempt,
            tree_oid,
        })
    }

    fn get_task(&self, id: &str) -> BoxFuture<'_, Option<TaskRecord>> {
        self.get_task_impl(id)
    }

    fn get_task_by_thread(&self, thread_id: &str) -> BoxFuture<'_, Option<TaskRecord>> {
        self.get_task_by_thread_impl(thread_id)
    }

    fn list_tasks(
        &self,
        status: Option<String>,
        archive_filter: ArchiveFilter,
        limit: i64,
        cursor_updated_at: Option<i64>,
        cursor_id: Option<String>,
    ) -> BoxFuture<'_, Vec<TaskRecord>> {
        self.list_tasks_impl(status, archive_filter, limit, cursor_updated_at, cursor_id)
    }

    fn transition_task_status(
        &self,
        id: &str,
        to: TaskStatus,
        emit_kind: Option<String>,
    ) -> BoxFuture<'_, TaskRecord> {
        self.transition_task_status_impl(id, to, emit_kind)
    }

    fn transition_task_status_with_patch(
        &self,
        id: &str,
        to: TaskStatus,
        patch: TaskPatch,
        emit_kind: Option<String>,
    ) -> BoxFuture<'_, TaskRecord> {
        self.transition_task_status_with_patch_impl(id, to, patch, emit_kind)
    }

    fn patch_task(&self, id: &str, patch: TaskPatch) -> BoxFuture<'_, TaskRecord> {
        self.patch_task_impl(id, patch)
    }

    fn insert_run(
        &self,
        id: &str,
        task_id: &str,
        attempt: i64,
        kind: &str,
        status: &str,
    ) -> BoxFuture<'_, RunRecord> {
        self.insert_run_impl(id, task_id, attempt, kind, status)
    }

    fn finish_run(
        &self,
        run_id: &str,
        status: &str,
        exit_code: Option<i64>,
        summary: &str,
        tree_hash: &str,
        failure_sig: &str,
        verify_status: Option<String>,
        cost_usd: f64,
        tokens: i64,
    ) -> BoxFuture<'_, ()> {
        self.finish_run_impl(records::FinishRunArgs {
            run_id,
            status,
            exit_code,
            summary,
            tree_hash,
            failure_sig,
            verify_status,
            cost_usd,
            tokens,
        })
    }

    fn task_total_tokens(&self, task_id: &str) -> BoxFuture<'_, i64> {
        self.task_total_tokens_impl(task_id)
    }

    fn recent_runs(&self, task_id: &str, limit: i64) -> BoxFuture<'_, Vec<RunRecord>> {
        self.recent_runs_impl(task_id, limit)
    }

    fn upsert_hypothesis(
        &self,
        task_id: &str,
        id: &str,
        statement: &str,
        status: &str,
        evidence: &str,
    ) -> BoxFuture<'_, ()> {
        self.upsert_hypothesis_impl(task_id, id, statement, status, evidence)
    }

    fn add_decision(&self, task_id: &str, title: &str, rationale: &str) -> BoxFuture<'_, ()> {
        self.add_decision_impl(task_id, title, rationale)
    }

    fn upsert_work_unit(
        &self,
        task_id: &str,
        id: &str,
        title: &str,
        status: &str,
    ) -> BoxFuture<'_, ()> {
        self.upsert_work_unit_impl(task_id, id, title, status)
    }

    fn upsert_work_units_batch(
        &self,
        task_id: &str,
        units: Vec<(String, String, String)>,
    ) -> BoxFuture<'_, ()> {
        self.upsert_work_units_batch_impl(task_id, units)
    }

    fn save_verification(&self, v: VerificationRecord) -> BoxFuture<'_, ()> {
        self.save_verification_impl(v)
    }

    fn list_verifications(
        &self,
        task_id: &str,
        limit: i64,
    ) -> BoxFuture<'_, Vec<VerificationRecord>> {
        self.list_verifications_impl(task_id, limit)
    }

    fn set_task_archived(&self, task_id: &str, archived: bool) -> BoxFuture<'_, TaskRecord> {
        self.set_task_archived_impl(task_id, archived)
    }

    fn set_task_pr_link(
        &self,
        task_id: &str,
        provider: &str,
        url: &str,
        number: Option<i64>,
        head_sha: Option<String>,
        ci_status: Option<String>,
    ) -> BoxFuture<'_, Option<TaskRecord>> {
        self.set_task_pr_link_impl(task_id, provider, url, number, head_sha, ci_status)
    }

    fn set_task_ci_status(
        &self,
        task_id: &str,
        ci_status: &str,
        head_sha: Option<String>,
    ) -> BoxFuture<'_, bool> {
        self.set_task_ci_status_impl(task_id, ci_status, head_sha)
    }

    fn archive_or_delete_task(&self, task_id: &str, delete: bool) -> BoxFuture<'_, ()> {
        self.archive_or_delete_task_impl(task_id, delete)
    }

    fn list_hypotheses(&self, task_id: &str) -> BoxFuture<'_, Vec<HypothesisRecord>> {
        self.list_hypotheses_impl(task_id)
    }

    fn list_decisions(&self, task_id: &str) -> BoxFuture<'_, Vec<DecisionRecord>> {
        self.list_decisions_impl(task_id)
    }

    fn list_work_units(&self, task_id: &str) -> BoxFuture<'_, Vec<WorkUnitRecord>> {
        self.list_work_units_impl(task_id)
    }

    fn save_capsule(
        &self,
        task_id: &str,
        from_driver: &str,
        to_driver: &str,
        summary_md: &str,
        est_tokens: i64,
        omitted: i64,
        capsule: CapsulePayload,
    ) -> BoxFuture<'_, String> {
        self.save_capsule_impl(records::SaveCapsuleArgs {
            task_id,
            from_driver,
            to_driver,
            summary_md,
            est_tokens,
            omitted,
            capsule,
        })
    }

    fn set_task_driver_kind(&self, task_id: &str, driver_kind: &str) -> BoxFuture<'_, ()> {
        self.set_task_driver_kind_impl(task_id, driver_kind)
    }

    fn get_overview_snapshot(
        &self,
        limit: i64,
        archive_filter: ArchiveFilter,
    ) -> BoxFuture<'_, OverviewSnapshot> {
        self.get_overview_snapshot_impl(limit, archive_filter)
    }

    fn get_mission_snapshot(&self, task_id: &str) -> BoxFuture<'_, Option<MissionSnapshot>> {
        self.get_mission_snapshot_impl(task_id)
    }

    fn get_workflow_graph_snapshot(
        &self,
        task_id: &str,
    ) -> BoxFuture<'_, Option<WorkflowGraphSnapshot>> {
        self.get_workflow_graph_snapshot_impl(task_id)
    }

    fn get_workflow_nodes_snapshot(&self, task_id: &str) -> BoxFuture<'_, WorkflowNodesSnapshot> {
        self.get_workflow_nodes_snapshot_impl(task_id)
    }

    fn get_capsule_inputs(&self, task_id: &str) -> BoxFuture<'_, CapsuleInputs> {
        self.get_capsule_inputs_impl(task_id)
    }

    fn recover_after_restart_tx(&self) -> BoxFuture<'_, Vec<(String, String, bool)>> {
        self.recover_after_restart_tx_impl()
    }
}

#[cfg(test)]
mod tests;
