use rusqlite::{Connection, Row, params};
use workstation_protocol::TaskRecord;

pub const TASK_COLS: &str = "id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,thread_id,active_run_id,pool_slot_id,parent_task_id,last_task_seq,created_at,updated_at,failure_sig,repeat_fail_count,archived_at,model,reasoning_effort,plan_mode,plan_phase,worktree_repo_root,worktree_path,pr_provider,pr_url,pr_number,pr_head_sha,ci_status,forked_from_task_id,forked_from_checkpoint_id";

pub fn task_from_row(r: &Row) -> rusqlite::Result<TaskRecord> {
    let vj: String = r.get(11)?;
    let pj: String = r.get(12)?;
    Ok(TaskRecord {
        id: r.get(0)?,
        title: r.get(1)?,
        objective: r.get(2)?,
        status: r.get(3)?,
        mode: r.get(4)?,
        driver_kind: r.get(5)?,
        cwd: r.get(6)?,
        effective_cwd: r.get(7)?,
        workspace_mode: r.get(8)?,
        isolation_mode: r.get(9)?,
        autonomy_profile: r.get(10)?,
        verify_commands: serde_json::from_str(&vj).unwrap_or_default(),
        protected_paths: serde_json::from_str(&pj).unwrap_or_default(),
        budget_usd: r.get(13)?,
        spent_usd: r.get(14)?,
        attempt: r.get(15)?,
        max_attempts: r.get(16)?,
        thread_id: r.get(17)?,
        active_run_id: r.get(18)?,
        pool_slot_id: r.get(19)?,
        parent_task_id: r.get(20)?,
        last_seq: r.get(21)?,
        created_at: r.get(22)?,
        updated_at: r.get(23)?,
        failure_sig: r.get(24)?,
        repeat_fail_count: r.get(25)?,
        archived_at: r.get(26)?,
        model: r.get(27)?,
        reasoning_effort: r.get(28)?,
        plan_mode: r.get::<_, i64>(29).unwrap_or(0) != 0,
        plan_phase: r.get(30)?,
        worktree_repo_root: r.get(31)?,
        worktree_path: r.get(32)?,
        pr_provider: r.get(33)?,
        pr_url: r.get(34)?,
        pr_number: r.get(35)?,
        pr_head_sha: r.get(36)?,
        ci_status: r.get(37)?,
        forked_from_task_id: r.get(38)?,
        forked_from_checkpoint_id: r.get(39)?,
    })
}

pub fn set_task_driver_kind_conn(
    conn: &Connection,
    task_id: &str,
    driver_kind: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE tasks SET driver_kind=?1 WHERE id=?2",
        params![driver_kind, task_id],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[tokio::test]
    async fn set_task_driver_kind_updates_row_and_decodes() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("tasks.db")).await.unwrap();
        db.run(|conn| {
            conn.execute(
                "INSERT INTO tasks(id, title, objective, status, mode, driver_kind, cwd, effective_cwd, workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at) \
                 VALUES ('t1', 't', 'obj', 'ready', 'autonomy', 'omp-rpc', '/tmp', '/tmp', 'shared', 'none', 'A2', 100, 100)",
                [],
            )?;
            let changed = set_task_driver_kind_conn(conn, "t1", "acp-v1")?;
            assert_eq!(changed, 1);
            let task = conn.query_row(
                &format!("SELECT {} FROM tasks WHERE id = ?1", TASK_COLS),
                params!["t1"],
                task_from_row,
            )?;
            assert_eq!(task.driver_kind, "acp-v1");
            Ok(())
        })
        .await
        .unwrap();
    }
}
