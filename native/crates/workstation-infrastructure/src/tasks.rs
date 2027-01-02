use crate::checkpoints::list_checkpoints_conn;
use crate::db::Db;
use crate::gates::{list_gates_conn, list_task_open_gates_conn, queued_steer_count_conn};
use crate::meta::meta_set_conn;
use crate::outbox::{emit_event_tx, now_ms};
use crate::util::{map_repo_anyhow, new_id};
use crate::workflows::{
    child_runtime_map_conn, get_workflow_graph_version_conn, get_workflow_spec_conn,
    get_workflow_task_specs_conn, list_child_open_gates_conn, list_mobile_runs_conn, list_wfn_conn,
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use workstation_application::{BoxFuture, EventBroadcaster, TaskRepository};
use workstation_domain::model::truncate_chars;
use workstation_domain::{DomainError, TaskStatus, validate_task_status_transition};
use workstation_protocol::{
    ArchiveFilter, CapsuleInputs, DecisionRecord, EventEnvelope, HypothesisRecord, LaunchRequest,
    LaunchTaskBundle, MissionSnapshot, OverviewSnapshot, RunRecord, TaskRecord, VerificationRecord,
    WorkUnitRecord, WorkflowGraphSnapshot, WorkflowNodesSnapshot,
};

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

pub fn get_task_conn(conn: &Connection, id: &str) -> rusqlite::Result<Option<TaskRecord>> {
    conn.query_row(
        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
        params![id],
        task_from_row,
    )
    .optional()
}

pub fn get_task_with_graph_version_conn(
    conn: &Connection,
    id: &str,
) -> rusqlite::Result<Option<(TaskRecord, i64)>> {
    conn.query_row(
        &format!(
            "SELECT {}, workflow_graph_version FROM tasks WHERE id = ?1",
            TASK_COLS
        ),
        params![id],
        |r| {
            let task = task_from_row(r)?;
            let graph_version = r
                .get::<_, Option<i64>>("workflow_graph_version")?
                .unwrap_or(1);
            Ok((task, graph_version))
        },
    )
    .optional()
}

pub fn list_tasks_conn(
    conn: &Connection,
    status: Option<&str>,
    archive_filter: ArchiveFilter,
    limit: i64,
    cursor_updated_at: Option<i64>,
    cursor_id: Option<&str>,
) -> rusqlite::Result<Vec<TaskRecord>> {
    let lim = limit.clamp(1, 200);
    let mut sql = format!("SELECT {} FROM tasks", TASK_COLS);
    let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    let mut conds = Vec::new();
    let effective_filter = if status == Some("archived") {
        ArchiveFilter::ArchivedOnly
    } else {
        archive_filter
    };
    match effective_filter {
        ArchiveFilter::ActiveOnly => conds.push("archived_at IS NULL"),
        ArchiveFilter::ArchivedOnly => conds.push("archived_at IS NOT NULL"),
        ArchiveFilter::IncludeAll => {}
    }
    if let Some(st) = status.filter(|s| !s.is_empty() && *s != "all" && *s != "archived") {
        conds.push("status = ?");
        binds.push(Box::new(st.to_string()));
    }
    if let (Some(ts), Some(id)) = (cursor_updated_at, cursor_id.filter(|s| !s.is_empty())) {
        conds.push("(updated_at < ? OR (updated_at = ? AND id < ?))");
        binds.push(Box::new(ts));
        binds.push(Box::new(ts));
        binds.push(Box::new(id.to_string()));
    }
    if !conds.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&conds.join(" AND "));
    }
    sql.push_str(" ORDER BY updated_at DESC, id DESC LIMIT ?");
    binds.push(Box::new(lim));
    let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(refs.as_slice(), task_from_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn recent_runs_conn(
    conn: &Connection,
    task_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<RunRecord>> {
    let lim = limit.clamp(1, 100);
    let mut stmt = conn.prepare(
        "SELECT id,task_id,attempt,kind,status,started_at,ended_at,exit_code,failure_sig,verify_status,tree_hash,cost_usd,tokens,summary FROM runs WHERE task_id=? ORDER BY started_at DESC, id DESC LIMIT ?",
    )?;
    let rows = stmt.query_map(params![task_id, lim], |r| {
        Ok(RunRecord {
            id: r.get(0)?,
            task_id: r.get(1)?,
            attempt: r.get(2)?,
            kind: r.get(3)?,
            status: r.get(4)?,
            started_at: r.get(5)?,
            ended_at: r.get(6)?,
            exit_code: r.get(7)?,
            failure_sig: r.get(8)?,
            verify_status: r.get(9)?,
            tree_hash: r.get(10)?,
            cost_usd: r.get(11)?,
            tokens: r.get(12)?,
            summary: r.get(13)?,
            verification: None,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_verifications_conn(
    conn: &Connection,
    task_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<VerificationRecord>> {
    let lim = limit.clamp(1, 100);
    let mut stmt = conn.prepare(
        "SELECT id,task_id,run_id,attempt,status,commands_json,tree_hash,baseline_tree_hash,protected_violations_json,log_digest_json,log_artifact_id,created_at FROM verifications WHERE task_id=? ORDER BY created_at DESC, id DESC LIMIT ?",
    )?;
    let rows = stmt.query_map(params![task_id, lim], |r| {
        let cj: String = r.get(5)?;
        let pvj: String = r.get(8)?;
        let ldj: String = r.get(9)?;
        Ok(VerificationRecord {
            id: r.get(0)?,
            task_id: r.get(1)?,
            run_id: r.get(2)?,
            attempt: r.get(3)?,
            status: r.get(4)?,
            commands: serde_json::from_str(&cj).unwrap_or_default(),
            tree_hash: r.get(6)?,
            baseline_tree_hash: r.get(7)?,
            protected_violations: serde_json::from_str(&pvj).unwrap_or_default(),
            log_digest: serde_json::from_str(&ldj).unwrap_or(Value::Null),
            log_artifact_id: r.get(10)?,
            created_at: r.get(11)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_hypotheses_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Vec<HypothesisRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id,task_id,statement,status,evidence,created_at,updated_at FROM hypotheses WHERE task_id=? ORDER BY updated_at DESC LIMIT 200",
    )?;
    let rows = stmt.query_map(params![task_id], |r| {
        Ok(HypothesisRecord {
            id: r.get(0)?,
            task_id: r.get(1)?,
            statement: r.get(2)?,
            status: r.get(3)?,
            evidence: r.get(4)?,
            created_at: r.get(5)?,
            updated_at: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_decisions_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Vec<DecisionRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id,task_id,title,rationale,created_at FROM decisions WHERE task_id=? ORDER BY created_at DESC LIMIT 100",
    )?;
    let rows = stmt.query_map(params![task_id], |r| {
        Ok(DecisionRecord {
            id: r.get(0)?,
            task_id: r.get(1)?,
            title: r.get(2)?,
            rationale: r.get(3)?,
            created_at: r.get(4)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn list_work_units_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Vec<WorkUnitRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id,task_id,title,status,updated_at FROM work_units WHERE task_id=? ORDER BY updated_at DESC LIMIT 100",
    )?;
    let rows = stmt.query_map(params![task_id], |r| {
        Ok(WorkUnitRecord {
            id: r.get(0)?,
            task_id: r.get(1)?,
            title: r.get(2)?,
            status: r.get(3)?,
            updated_at: r.get(4)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub(crate) fn normalize_optional_launch_setting(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        None
    } else {
        Some(truncate_chars(trimmed, 200))
    }
}

pub struct SqliteTaskRepo {
    pub db: Db,
    pub bus: Arc<dyn EventBroadcaster>,
}

impl SqliteTaskRepo {
    pub fn new(db: Db, bus: Arc<dyn EventBroadcaster>) -> Arc<Self> {
        Arc::new(Self { db, bus })
    }
}

impl TaskRepository for SqliteTaskRepo {
    fn create_task(&self, req: LaunchRequest, mode: String) -> BoxFuture<'_, (TaskRecord, bool)> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        Box::pin(async move {
            let (t, dedup, ev) = db
                .run(
                    move |conn| -> anyhow::Result<(TaskRecord, bool, Option<EventEnvelope>)> {
                        let tx = conn.transaction()?;
                        if let Some(k) = &req.idempotency_key {
                            let existing: Option<TaskRecord> = tx
                                .query_row(
                                    &format!(
                                        "SELECT {} FROM tasks WHERE idempotency_key = ?",
                                        TASK_COLS
                                    ),
                                    params![k],
                                    task_from_row,
                                )
                                .optional()?;
                            if let Some(t) = existing {
                                tx.commit()?;
                                return Ok((t, true, None));
                            }
                        }
                        let goal = truncate_chars(req.goal.trim(), 32 * 1024);
                        if goal.is_empty() {
                            return Err(anyhow::anyhow!("INVALID_INPUT:goal must not be empty"));
                        }
                        let id = new_id("task");
                        let now = now_ms();
                        let title = req
                            .title
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| truncate_chars(&goal, 60));
                        let cwd = req.cwd.clone().unwrap_or_else(|| ".".into());
                        let iso = req.isolation_mode.clone().unwrap_or_else(|| "auto".into());
                        let autonomy = req.autonomy_profile.clone().unwrap_or_else(|| "A2".into());
                        let driver = req.driver_kind.clone().unwrap_or_else(|| "omp-rpc".into());
                        let max_attempts = req.max_attempts.unwrap_or(4).clamp(1, 20);
                        let vj = serde_json::to_string(&req.verify_commands).unwrap_or_default();
                        let pj = serde_json::to_string(&req.protected_paths).unwrap_or_default();
                        let model = normalize_optional_launch_setting(req.model.as_deref());
                        let reasoning_effort =
                            normalize_optional_launch_setting(req.reasoning_effort.as_deref());
                        let plan_mode_int: i64 = if req.plan_mode { 1 } else { 0 };
                        let initial_plan_phase: Option<&str> =
                            if req.plan_mode { Some("planning") } else { None };
                        tx.execute(
                            "INSERT INTO tasks(id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,parent_task_id,created_at,updated_at,idempotency_key,model,reasoning_effort,plan_mode,plan_phase) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                            params![
                                id,
                                title,
                                goal,
                                "ready",
                                mode,
                                driver,
                                cwd,
                                cwd,
                                iso,
                                iso,
                                autonomy,
                                vj,
                                pj,
                                req.budget_usd,
                                0.0f64,
                                0,
                                max_attempts,
                                req.parent_task_id,
                                now,
                                now,
                                req.idempotency_key,
                                model,
                                reasoning_effort,
                                plan_mode_int,
                                initial_plan_phase
                            ],
                        )?;
                        let t: TaskRecord = tx.query_row(
                            &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                            params![id],
                            task_from_row,
                        )?;
                        let ev_tx = emit_event_tx(
                            &tx,
                            Some(&t.id),
                            None,
                            "task_created",
                            serde_json::to_value(&t).unwrap_or(Value::Null),
                        )?;
                        tx.commit()?;
                        Ok((t, false, Some(ev_tx)))
                    },
                )
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(ev) = ev {
                bus.broadcast(&ev);
            }
            Ok((t, dedup))
        })
    }

    fn create_launched_task_bundle(
        &self,
        bundle: LaunchTaskBundle,
    ) -> BoxFuture<'_, (TaskRecord, bool)> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        Box::pin(async move {
            let (t, dedup, ev) = db
                .run(
                    move |conn| -> anyhow::Result<(TaskRecord, bool, Option<EventEnvelope>)> {
                        let tx = conn.transaction()?;
                        if let Some(k) = &bundle.req.idempotency_key {
                            let existing: Option<TaskRecord> = tx
                                .query_row(
                                    &format!(
                                        "SELECT {} FROM tasks WHERE idempotency_key = ?",
                                        TASK_COLS
                                    ),
                                    params![k],
                                    task_from_row,
                                )
                                .optional()?;
                            if let Some(t) = existing {
                                tx.commit()?;
                                return Ok((t, true, None));
                            }
                        }

                        let goal = truncate_chars(bundle.req.goal.trim(), 32 * 1024);
                        if goal.is_empty() {
                            return Err(anyhow::anyhow!("INVALID_INPUT:goal must not be empty"));
                        }
                        let id = new_id("task");
                        let now = now_ms();
                        let title = bundle
                            .req
                            .title
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| truncate_chars(&goal, 60));
                        let cwd = bundle.req.cwd.clone().unwrap_or_else(|| ".".into());
                        let iso = bundle
                            .req
                            .isolation_mode
                            .clone()
                            .unwrap_or_else(|| "auto".into());
                        let autonomy = bundle
                            .req
                            .autonomy_profile
                            .clone()
                            .unwrap_or_else(|| "A2".into());
                        let driver = bundle
                            .req
                            .driver_kind
                            .clone()
                            .unwrap_or_else(|| "omp-rpc".into());
                        let max_attempts = bundle.req.max_attempts.unwrap_or(4).clamp(1, 20);
                        let vj =
                            serde_json::to_string(&bundle.req.verify_commands).unwrap_or_default();
                        let pj =
                            serde_json::to_string(&bundle.req.protected_paths).unwrap_or_default();
                        let model = normalize_optional_launch_setting(bundle.req.model.as_deref());
                        let reasoning_effort = normalize_optional_launch_setting(
                            bundle.req.reasoning_effort.as_deref(),
                        );
                        let plan_mode_int: i64 = if bundle.req.plan_mode { 1 } else { 0 };
                        let initial_plan_phase: Option<&str> = if bundle.req.plan_mode {
                            Some("planning")
                        } else {
                            None
                        };

                        tx.execute(
                            "INSERT INTO tasks(id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,parent_task_id,created_at,updated_at,idempotency_key,workflow_graph_version,model,reasoning_effort,plan_mode,plan_phase) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                            params![
                                id,
                                title,
                                goal,
                                "ready",
                                bundle.mode,
                                driver,
                                cwd,
                                cwd,
                                iso,
                                iso,
                                autonomy,
                                vj,
                                pj,
                                bundle.req.budget_usd,
                                0.0f64,
                                0,
                                max_attempts,
                                bundle.req.parent_task_id,
                                now,
                                now,
                                bundle.req.idempotency_key,
                                1i64,
                                model,
                                reasoning_effort,
                                plan_mode_int,
                                initial_plan_phase,
                            ],
                        )?;
                        let t: TaskRecord = tx.query_row(
                            &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                            params![id],
                            task_from_row,
                        )?;

                        let mobile_spec_json = bundle
                            .mobile_spec_json
                            .as_deref()
                            .map(|s| truncate_chars(s, 128 * 1024));
                        let workflow_spec_json = bundle
                            .workflow_spec_json
                            .as_deref()
                            .map(|s| truncate_chars(s, 256 * 1024));
                        let source_template_id = bundle
                            .source_template_id
                            .as_deref()
                            .map(|s| truncate_chars(s, 80));
                        let layout_json = bundle
                            .layout_json
                            .as_deref()
                            .map(|s| truncate_chars(s, 256 * 1024));
                        if mobile_spec_json.is_some()
                            || workflow_spec_json.is_some()
                            || source_template_id.is_some()
                            || bundle.source_template_version.is_some()
                            || layout_json.is_some()
                        {
                            tx.execute(
                                "INSERT INTO task_specs(task_id, mobile_spec_json, workflow_spec_json, source_template_id, source_template_version, layout_json, updated_at) VALUES(?1,?2,?3,?4,?5,COALESCE(?6,'{}'),?7) \
                                 ON CONFLICT(task_id) DO UPDATE SET mobile_spec_json=COALESCE(excluded.mobile_spec_json, task_specs.mobile_spec_json), workflow_spec_json=COALESCE(excluded.workflow_spec_json, task_specs.workflow_spec_json), source_template_id=COALESCE(excluded.source_template_id, task_specs.source_template_id), source_template_version=COALESCE(excluded.source_template_version, task_specs.source_template_version), layout_json=CASE WHEN ?6 IS NOT NULL THEN excluded.layout_json ELSE task_specs.layout_json END, updated_at=excluded.updated_at",
                                params![
                                    &t.id,
                                    mobile_spec_json,
                                    workflow_spec_json,
                                    source_template_id,
                                    bundle.source_template_version,
                                    layout_json,
                                    now,
                                ],
                            )?;
                        }

                        if !bundle.workflow_nodes.is_empty() {
                            let mut stmt = tx.prepare_cached(
                                "INSERT INTO workflow_nodes(parent_task_id, node_id, title, kind, status, child_task_id, attempt, summary, updated_at) VALUES(?1,?2,?3,?4,'pending',NULL,0,'',?5) \
                                 ON CONFLICT(parent_task_id, node_id) DO UPDATE SET title=excluded.title, kind=excluded.kind, status=excluded.status, child_task_id=COALESCE(excluded.child_task_id, child_task_id), attempt=excluded.attempt, summary=excluded.summary, updated_at=excluded.updated_at",
                            )?;
                            for node in &bundle.workflow_nodes {
                                let node_title = truncate_chars(&node.title, 300);
                                stmt.execute(params![
                                    &t.id,
                                    &node.node_id,
                                    node_title,
                                    &node.kind,
                                    now
                                ])?;
                            }
                        }

                        if let Some(spec_json) = &bundle.initial_graph_version_spec_json {
                            let actor = truncate_chars(
                                bundle
                                    .initial_graph_version_actor
                                    .as_deref()
                                    .unwrap_or("launch"),
                                120,
                            );
                            let reason = truncate_chars(
                                bundle.initial_graph_version_reason.as_deref().unwrap_or(""),
                                300,
                            );
                            tx.execute(
                                "INSERT INTO workflow_graph_versions(task_id, graph_version, previous_version, spec_json, ops_json, actor, reason, idempotency_key, created_at) VALUES(?1,1,1,?2,'[]',?3,?4,NULL,?5) \
                                 ON CONFLICT(task_id, graph_version) DO NOTHING",
                                params![&t.id, spec_json, actor, reason, now],
                            )?;
                        }

                        if let Some(tid) = &bundle.touch_template_id {
                            tx.execute(
                                "UPDATE workflow_templates SET use_count=use_count+1, last_used_at=?1 WHERE id=?2",
                                params![now, tid],
                            )?;
                        }

                        meta_set_conn(&tx, &format!("task_origin:{}", t.id), &bundle.origin)?;

                        if !bundle.work_units.is_empty() {
                            let mut stmt = tx.prepare_cached(
                                "INSERT INTO work_units(id,task_id,title,status,updated_at) VALUES (?,?,?,?,?) \
                                 ON CONFLICT(id) DO UPDATE SET title=excluded.title, status=excluded.status, updated_at=excluded.updated_at",
                            )?;
                            for (wid, wu_title, st) in &bundle.work_units {
                                let wu_title_t = truncate_chars(wu_title, 512);
                                stmt.execute(params![wid, &t.id, wu_title_t, st, now])?;
                            }
                        }

                        let ev_tx = emit_event_tx(
                            &tx,
                            Some(&t.id),
                            None,
                            "task_created",
                            serde_json::to_value(&t).unwrap_or(Value::Null),
                        )?;
                        tx.commit()?;
                        Ok((t, false, Some(ev_tx)))
                    },
                )
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(ev) = ev {
                bus.broadcast(&ev);
            }
            Ok((t, dedup))
        })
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
        let db = self.db.clone();
        let bus = self.bus.clone();
        let tid = task_id.to_string();
        let eff = effective_cwd.to_string();
        let repo_root = worktree_repo_root.to_string();
        let src_tid = forked_from_task_id.to_string();
        let src_cp = forked_from_checkpoint_id.to_string();
        let oid = tree_oid.to_string();
        Box::pin(async move {
            let (t, ev) = db
                .run(move |conn| -> anyhow::Result<(TaskRecord, EventEnvelope)> {
                    let tx = conn.transaction()?;
                    let now = now_ms();
                    let changed = tx.execute(
                        "UPDATE tasks SET effective_cwd = ?1, workspace_mode = 'worktree', isolation_mode = 'worktree', worktree_repo_root = ?2, worktree_path = ?1, forked_from_task_id = ?3, forked_from_checkpoint_id = ?4, updated_at = ?5 WHERE id = ?6",
                        params![eff, repo_root, src_tid, src_cp, now, tid],
                    )?;
                    if changed == 0 {
                        return Err(anyhow::Error::new(DomainError::not_found("task", &tid)));
                    }
                    let t: TaskRecord = tx.query_row(
                        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                        params![tid],
                        task_from_row,
                    )?;
                    let payload = json!({
                        "taskId": t.id,
                        "forkedFromTaskId": src_tid,
                        "forkedFromCheckpointId": src_cp,
                        "worktreePath": eff,
                        "attempt": checkpoint_attempt,
                        "treeOid": oid,
                    });
                    let ev_tx = emit_event_tx(&tx, Some(&t.id), None, "task_forked", payload)?;
                    tx.commit()?;
                    Ok((t, ev_tx))
                })
                .await
                .map_err(map_repo_anyhow)?;
            bus.broadcast(&ev);
            Ok(t)
        })
    }

    fn get_task(&self, id: &str) -> BoxFuture<'_, Option<TaskRecord>> {
        let db = self.db.clone();
        let id = id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(get_task_conn(conn, &id)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn get_task_by_thread(&self, thread_id: &str) -> BoxFuture<'_, Option<TaskRecord>> {
        let db = self.db.clone();
        let tid = thread_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Option<TaskRecord>> {
                Ok(conn
                    .query_row(
                        &format!(
                            "SELECT {} FROM tasks WHERE thread_id = ? ORDER BY updated_at DESC LIMIT 1",
                            TASK_COLS
                        ),
                        params![tid],
                        task_from_row,
                    )
                    .optional()?)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn list_tasks(
        &self,
        status: Option<String>,
        archive_filter: ArchiveFilter,
        limit: i64,
        cursor_updated_at: Option<i64>,
        cursor_id: Option<String>,
    ) -> BoxFuture<'_, Vec<TaskRecord>> {
        let db = self.db.clone();
        let lim = limit.clamp(1, 200);
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Vec<TaskRecord>> {
                Ok(list_tasks_conn(
                    conn,
                    status.as_deref(),
                    archive_filter,
                    lim,
                    cursor_updated_at,
                    cursor_id.as_deref(),
                )?)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn transition_task_status(
        &self,
        id: &str,
        to: TaskStatus,
        emit_kind: Option<String>,
    ) -> BoxFuture<'_, TaskRecord> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let id = id.to_string();
        Box::pin(async move {
            let (t, emitted) = db
                .run(move |conn| -> anyhow::Result<(TaskRecord, Option<EventEnvelope>)> {
                    let tx = conn.transaction()?;
                    let cur_status: Option<String> = tx
                        .query_row(
                            "SELECT status FROM tasks WHERE id = ?",
                            params![id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(cur_status) = cur_status else {
                        return Err(anyhow::Error::new(DomainError::not_found("task", &id)));
                    };
                    let from = TaskStatus::parse(&cur_status).map_err(anyhow::Error::new)?;
                    validate_task_status_transition(from, to).map_err(anyhow::Error::new)?;
                    let clear_run = to.clears_active_run_id();
                    tx.execute(
                        "UPDATE tasks SET status = ?1, active_run_id = CASE WHEN ?2 THEN NULL ELSE active_run_id END, updated_at = ?3 WHERE id = ?4",
                        params![to.as_str(), clear_run, now_ms(), id],
                    )?;
                    let t: TaskRecord = tx.query_row(
                        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                        params![id],
                        task_from_row,
                    )?;
                    let mut emitted = None;
                    if let Some(kind) = emit_kind {
                        emitted = Some(emit_event_tx(
                            &tx,
                            Some(&id),
                            t.active_run_id.as_deref(),
                            &kind,
                            serde_json::to_value(&t).unwrap_or(Value::Null),
                        )?);
                    }
                    tx.commit()?;
                    Ok((t, emitted))
                })
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(e) = emitted {
                bus.broadcast(&e);
            }
            Ok(t)
        })
    }

    fn transition_task_status_with_patch(
        &self,
        id: &str,
        to: TaskStatus,
        patch: Value,
        emit_kind: Option<String>,
    ) -> BoxFuture<'_, TaskRecord> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let id = id.to_string();
        Box::pin(async move {
            if patch.get("status").is_some() {
                return Err(DomainError::field_invalid(
                    "status",
                    "task status must be passed as a typed TaskStatus, not inside patch JSON",
                )
                .into());
            }
            let (t, emitted) = db
                .run(move |conn| -> anyhow::Result<(TaskRecord, Option<EventEnvelope>)> {
                    let tx = conn.transaction()?;
                    let cur: Option<TaskRecord> = tx
                        .query_row(
                            &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                            params![id],
                            task_from_row,
                        )
                        .optional()?;
                    let Some(cur) = cur else {
                        return Err(anyhow::Error::new(DomainError::not_found("task", &id)));
                    };
                    let from = TaskStatus::parse(&cur.status).map_err(anyhow::Error::new)?;
                    validate_task_status_transition(from, to).map_err(anyhow::Error::new)?;
                    let eff = patch
                        .get("effectiveCwd")
                        .and_then(Value::as_str)
                        .unwrap_or(&cur.effective_cwd)
                        .to_string();
                    let workspace_mode = patch
                        .get("workspaceMode")
                        .and_then(Value::as_str)
                        .unwrap_or(&cur.workspace_mode)
                        .to_string();
                    let worktree_repo_root = match patch.get("worktreeRepoRoot") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.worktree_repo_root.clone(),
                    };
                    let worktree_path = match patch.get("worktreePath") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.worktree_path.clone(),
                    };
                    let attempt = patch
                        .get("attempt")
                        .and_then(Value::as_i64)
                        .unwrap_or(cur.attempt);
                    let spent = patch
                        .get("spentUsd")
                        .and_then(Value::as_f64)
                        .unwrap_or(cur.spent_usd);
                    let thread_id = match patch.get("threadId") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.thread_id.clone(),
                    };
                    let active_run_id = match patch.get("activeRunId") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ if to.clears_active_run_id() => None,
                        _ => cur.active_run_id.clone(),
                    };
                    let pool_slot_id = match patch.get("poolSlotId") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.pool_slot_id.clone(),
                    };
                    let failure_sig = patch
                        .get("failureSig")
                        .and_then(Value::as_str)
                        .unwrap_or(&cur.failure_sig)
                        .to_string();
                    let repeat = patch
                        .get("repeatFailCount")
                        .and_then(Value::as_i64)
                        .unwrap_or(cur.repeat_fail_count);
                    let max_attempts = patch
                        .get("maxAttempts")
                        .and_then(Value::as_i64)
                        .unwrap_or(cur.max_attempts)
                        .clamp(1, 50);
                    let title = patch
                        .get("title")
                        .and_then(Value::as_str)
                        .map(|s| truncate_chars(s, 300))
                        .unwrap_or(cur.title);
                    let verify_json = patch
                        .get("verifyCommands")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            serde_json::to_string(
                                &arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(|s| s.to_string())
                                    .collect::<Vec<_>>(),
                            )
                            .unwrap_or_else(|_| "[]".into())
                        })
                        .unwrap_or_else(|| {
                            serde_json::to_string(&cur.verify_commands)
                                .unwrap_or_else(|_| "[]".into())
                        });
                    let prot_json = patch
                        .get("protectedPaths")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            serde_json::to_string(
                                &arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(|s| s.to_string())
                                    .collect::<Vec<_>>(),
                            )
                            .unwrap_or_else(|_| "[]".into())
                        })
                        .unwrap_or_else(|| {
                            serde_json::to_string(&cur.protected_paths)
                                .unwrap_or_else(|_| "[]".into())
                        });
                    let budget_usd: Option<f64> = match patch.get("budgetUsd") {
                        Some(Value::Null) => None,
                        Some(v) => v.as_f64().or(cur.budget_usd),
                        None => cur.budget_usd,
                    };
                    let archived_at: Option<i64> = match patch.get("archivedAt") {
                        Some(Value::Null) => None,
                        Some(v) => v.as_i64().or(cur.archived_at),
                        None => cur.archived_at,
                    };
                    let plan_mode_int: i64 = if patch
                        .get("planMode")
                        .and_then(Value::as_bool)
                        .unwrap_or(cur.plan_mode)
                    {
                        1
                    } else {
                        0
                    };
                    let plan_phase: Option<String> = match patch.get("planPhase") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.plan_phase.clone(),
                    };
                    tx.execute(
                        "UPDATE tasks SET status=?, effective_cwd=?, workspace_mode=?, worktree_repo_root=?, worktree_path=?, attempt=?, spent_usd=?, thread_id=?, active_run_id=?, pool_slot_id=?, failure_sig=?, repeat_fail_count=?, max_attempts=?, updated_at=?, title=?, verify_commands_json=?, protected_paths_json=?, budget_usd=?, archived_at=?, plan_mode=?, plan_phase=? WHERE id=?",
                        params![
                            to.as_str(),
                            eff,
                            workspace_mode,
                            worktree_repo_root,
                            worktree_path,
                            attempt,
                            spent,
                            thread_id,
                            active_run_id,
                            pool_slot_id,
                            failure_sig,
                            repeat,
                            max_attempts,
                            now_ms(),
                            title,
                            verify_json,
                            prot_json,
                            budget_usd,
                            archived_at,
                            plan_mode_int,
                            plan_phase,
                            id
                        ],
                    )?;
                    let t: TaskRecord = tx.query_row(
                        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                        params![id],
                        task_from_row,
                    )?;
                    let mut emitted = None;
                    if let Some(kind) = emit_kind {
                        emitted = Some(emit_event_tx(
                            &tx,
                            Some(&id),
                            t.active_run_id.as_deref(),
                            &kind,
                            serde_json::to_value(&t).unwrap_or(Value::Null),
                        )?);
                    }
                    tx.commit()?;
                    Ok((t, emitted))
                })
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(e) = emitted {
                bus.broadcast(&e);
            }
            Ok(t)
        })
    }

    fn patch_task(&self, id: &str, patch: Value) -> BoxFuture<'_, TaskRecord> {
        let db = self.db.clone();
        let id = id.to_string();
        Box::pin(async move {
            if patch.get("status").is_some() {
                return Err(DomainError::field_invalid(
                    "status",
                    "task status cannot be mutated via patch_task; use Store::transition_task_status",
                )
                .into());
            }
            db.run(move |conn| -> anyhow::Result<TaskRecord> {
                let tx = conn.transaction()?;
                let cur: TaskRecord = tx.query_row(
                    &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                    params![id],
                    task_from_row,
                )?;
                let eff = patch
                    .get("effectiveCwd")
                    .and_then(Value::as_str)
                    .unwrap_or(&cur.effective_cwd)
                    .to_string();
                let workspace_mode = patch
                    .get("workspaceMode")
                    .and_then(Value::as_str)
                    .unwrap_or(&cur.workspace_mode)
                    .to_string();
                let worktree_repo_root = match patch.get("worktreeRepoRoot") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.worktree_repo_root.clone(),
                };
                let worktree_path = match patch.get("worktreePath") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.worktree_path.clone(),
                };
                let attempt = patch
                    .get("attempt")
                    .and_then(Value::as_i64)
                    .unwrap_or(cur.attempt);
                let spent = patch
                    .get("spentUsd")
                    .and_then(Value::as_f64)
                    .unwrap_or(cur.spent_usd);
                let thread_id = match patch.get("threadId") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.thread_id.clone(),
                };
                let active_run_id = match patch.get("activeRunId") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.active_run_id.clone(),
                };
                let pool_slot_id = patch
                    .get("poolSlotId")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string())
                    .or(cur.pool_slot_id.clone());
                let failure_sig = patch
                    .get("failureSig")
                    .and_then(Value::as_str)
                    .unwrap_or(&cur.failure_sig)
                    .to_string();
                let repeat = patch
                    .get("repeatFailCount")
                    .and_then(Value::as_i64)
                    .unwrap_or(cur.repeat_fail_count);
                let max_attempts = patch
                    .get("maxAttempts")
                    .and_then(Value::as_i64)
                    .unwrap_or(cur.max_attempts)
                    .clamp(1, 50);
                let title = patch
                    .get("title")
                    .and_then(Value::as_str)
                    .map(|s| truncate_chars(s, 300))
                    .unwrap_or(cur.title);
                let verify_json = patch
                    .get("verifyCommands")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        serde_json::to_string(
                            &arr.iter()
                                .filter_map(Value::as_str)
                                .map(|s| s.to_string())
                                .collect::<Vec<_>>(),
                        )
                        .unwrap_or_else(|_| "[]".into())
                    })
                    .unwrap_or_else(|| {
                        serde_json::to_string(&cur.verify_commands).unwrap_or_else(|_| "[]".into())
                    });
                let prot_json = patch
                    .get("protectedPaths")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        serde_json::to_string(
                            &arr.iter()
                                .filter_map(Value::as_str)
                                .map(|s| s.to_string())
                                .collect::<Vec<_>>(),
                        )
                        .unwrap_or_else(|_| "[]".into())
                    })
                    .unwrap_or_else(|| {
                        serde_json::to_string(&cur.protected_paths).unwrap_or_else(|_| "[]".into())
                    });
                let budget_usd: Option<f64> = match patch.get("budgetUsd") {
                    Some(Value::Null) => None,
                    Some(v) => v.as_f64().or(cur.budget_usd),
                    None => cur.budget_usd,
                };
                let pool_slot_id = match patch.get("poolSlotId") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => pool_slot_id,
                };
                let archived_at: Option<i64> = match patch.get("archivedAt") {
                    Some(Value::Null) => None,
                    Some(v) => v.as_i64().or(cur.archived_at),
                    None => cur.archived_at,
                };
                let plan_mode_int: i64 = if patch
                    .get("planMode")
                    .and_then(Value::as_bool)
                    .unwrap_or(cur.plan_mode)
                {
                    1
                } else {
                    0
                };
                let plan_phase: Option<String> = match patch.get("planPhase") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.plan_phase.clone(),
                };
                tx.execute(
                    "UPDATE tasks SET effective_cwd=?, workspace_mode=?, worktree_repo_root=?, worktree_path=?, attempt=?, spent_usd=?, thread_id=?, active_run_id=?, pool_slot_id=?, failure_sig=?, repeat_fail_count=?, max_attempts=?, updated_at=?, title=?, verify_commands_json=?, protected_paths_json=?, budget_usd=?, archived_at=?, plan_mode=?, plan_phase=? WHERE id=?",
                    params![
                        eff,
                        workspace_mode,
                        worktree_repo_root,
                        worktree_path,
                        attempt,
                        spent,
                        thread_id,
                        active_run_id,
                        pool_slot_id,
                        failure_sig,
                        repeat,
                        max_attempts,
                        now_ms(),
                        title,
                        verify_json,
                        prot_json,
                        budget_usd,
                        archived_at,
                        plan_mode_int,
                        plan_phase,
                        id
                    ],
                )?;
                let t: TaskRecord = tx.query_row(
                    &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                    params![id],
                    task_from_row,
                )?;
                tx.commit()?;
                Ok(t)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn insert_run(
        &self,
        id: &str,
        task_id: &str,
        attempt: i64,
        kind: &str,
        status: &str,
    ) -> BoxFuture<'_, RunRecord> {
        let db = self.db.clone();
        let id = id.to_string();
        let tid = task_id.to_string();
        let k = kind.to_string();
        let st = status.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<RunRecord> {
                let now = now_ms();
                conn.execute(
                    "INSERT INTO runs(id, task_id, attempt, kind, status, started_at) VALUES (?,?,?,?,?,?)",
                    params![id, tid, attempt, k, st, now],
                )?;
                Ok(RunRecord {
                    id,
                    task_id: tid,
                    attempt,
                    kind: k,
                    status: st,
                    started_at: now,
                    ended_at: None,
                    exit_code: None,
                    failure_sig: String::new(),
                    verify_status: None,
                    tree_hash: String::new(),
                    cost_usd: 0.0,
                    tokens: 0,
                    summary: String::new(),
                    verification: None,
                })
            })
            .await
            .map_err(map_repo_anyhow)
        })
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
        let db = self.db.clone();
        let rid = run_id.to_string();
        let st = status.to_string();
        let sm = truncate_chars(summary, 4096);
        let th = tree_hash.to_string();
        let fs = failure_sig.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "UPDATE runs SET status=?, ended_at=?, exit_code=?, summary=?, tree_hash=?, failure_sig=?, verify_status=?, cost_usd=?, tokens=? WHERE id=?",
                    params![
                        st,
                        now_ms(),
                        exit_code,
                        sm,
                        th,
                        fs,
                        verify_status,
                        cost_usd,
                        tokens.max(0),
                        rid
                    ],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn task_total_tokens(&self, task_id: &str) -> BoxFuture<'_, i64> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<i64> {
                Ok(conn.query_row(
                    "SELECT COALESCE(SUM(tokens), 0) FROM runs WHERE task_id = ?",
                    params![tid],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn recent_runs(&self, task_id: &str, limit: i64) -> BoxFuture<'_, Vec<RunRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        Box::pin(async move {
            db.read(move |conn| Ok(recent_runs_conn(conn, &tid, lim)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn upsert_hypothesis(
        &self,
        task_id: &str,
        id: &str,
        statement: &str,
        status: &str,
        evidence: &str,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let tid = task_id.to_string();
        let hid = id.to_string();
        let st = truncate_chars(statement, 2048);
        let sta = status.to_string();
        let ev_str = truncate_chars(evidence, 8192);
        Box::pin(async move {
            let ev_tx = db
                .run(move |conn| -> anyhow::Result<EventEnvelope> {
                    let tx = conn.transaction()?;
                    let now = now_ms();
                    tx.execute(
                        "INSERT INTO hypotheses(id,task_id,statement,status,evidence,created_at,updated_at) VALUES (?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET status=excluded.status, evidence=excluded.evidence, updated_at=excluded.updated_at",
                        params![hid, tid, st, sta, ev_str, now, now],
                    )?;
                    tx.execute(
                        "DELETE FROM hypotheses WHERE task_id=? AND id NOT IN (SELECT id FROM hypotheses WHERE task_id=? ORDER BY updated_at DESC LIMIT 200)",
                        params![tid, tid],
                    )?;
                    let ev_tx = emit_event_tx(
                        &tx,
                        Some(&tid),
                        None,
                        "hypothesis_recorded",
                        json!({ "id": hid, "statement": st, "status": sta, "evidence": ev_str }),
                    )?;
                    tx.commit()?;
                    Ok(ev_tx)
                })
                .await
                .map_err(map_repo_anyhow)?;
            bus.broadcast(&ev_tx);
            Ok(())
        })
    }

    fn add_decision(&self, task_id: &str, title: &str, rationale: &str) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let t = truncate_chars(title, 512);
        let r = truncate_chars(rationale, 4096);
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                let id = new_id("dec");
                conn.execute(
                    "INSERT INTO decisions(id,task_id,title,rationale,created_at) VALUES (?,?,?,?,?)",
                    params![id, tid, t, r, now_ms()],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn upsert_work_unit(
        &self,
        task_id: &str,
        id: &str,
        title: &str,
        status: &str,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let wid = id.to_string();
        let t = truncate_chars(title, 512);
        let st = status.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "INSERT INTO work_units(id,task_id,title,status,updated_at) VALUES (?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET title=excluded.title, status=excluded.status, updated_at=excluded.updated_at",
                    params![wid, tid, t, st, now_ms()],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn upsert_work_units_batch(
        &self,
        task_id: &str,
        units: Vec<(String, String, String)>,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            if units.is_empty() {
                return Ok(());
            }
            db.run(move |conn| -> anyhow::Result<()> {
                let tx = conn.transaction()?;
                let now = now_ms();
                {
                    let mut stmt = tx.prepare_cached(
                        "INSERT INTO work_units(id,task_id,title,status,updated_at) VALUES (?,?,?,?,?) \
                         ON CONFLICT(id) DO UPDATE SET title=excluded.title, status=excluded.status, updated_at=excluded.updated_at",
                    )?;
                    for (wid, title, st) in units {
                        let t = truncate_chars(&title, 512);
                        stmt.execute(params![wid, tid, t, st, now])?;
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn save_verification(&self, v: VerificationRecord) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        Box::pin(async move {
            let ev_tx = db
                .run(move |conn| -> anyhow::Result<EventEnvelope> {
                    let tx = conn.transaction()?;
                    tx.execute(
                        "INSERT INTO verifications(id,task_id,run_id,attempt,status,commands_json,tree_hash,baseline_tree_hash,protected_violations_json,log_digest_json,log_artifact_id,created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
                        params![
                            v.id,
                            v.task_id,
                            v.run_id,
                            v.attempt,
                            v.status,
                            serde_json::to_string(&v.commands)?,
                            v.tree_hash,
                            v.baseline_tree_hash,
                            serde_json::to_string(&v.protected_violations)?,
                            serde_json::to_string(&v.log_digest)?,
                            v.log_artifact_id,
                            v.created_at
                        ],
                    )?;
                    let ev_tx = emit_event_tx(
                        &tx,
                        Some(&v.task_id),
                        v.run_id.as_deref(),
                        "verification_completed",
                        serde_json::to_value(&v).unwrap_or(Value::Null),
                    )?;
                    tx.commit()?;
                    Ok(ev_tx)
                })
                .await
                .map_err(map_repo_anyhow)?;
            bus.broadcast(&ev_tx);
            Ok(())
        })
    }

    fn list_verifications(
        &self,
        task_id: &str,
        limit: i64,
    ) -> BoxFuture<'_, Vec<VerificationRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        Box::pin(async move {
            db.read(move |conn| Ok(list_verifications_conn(conn, &tid, lim)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn set_task_archived(&self, task_id: &str, archived: bool) -> BoxFuture<'_, TaskRecord> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let (t, ev_tx) = db
                .run(move |conn| -> anyhow::Result<(TaskRecord, EventEnvelope)> {
                    let tx = conn.transaction()?;
                    let now = now_ms();
                    let archived_at: Option<i64> = if archived { Some(now) } else { None };
                    tx.execute(
                        "UPDATE tasks SET archived_at=?1, active_run_id=CASE WHEN ?2 THEN NULL ELSE active_run_id END, updated_at=?3 WHERE id=?4",
                        params![archived_at, archived, now, tid],
                    )?;
                    let t: TaskRecord = tx.query_row(
                        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                        params![tid],
                        task_from_row,
                    )?;
                    let ev_kind = if archived {
                        "task_archived"
                    } else {
                        "task_restored"
                    };
                    let ev_tx = emit_event_tx(
                        &tx,
                        Some(&tid),
                        None,
                        ev_kind,
                        json!({ "taskId": tid, "archived": archived, "archivedAt": t.archived_at, "status": t.status }),
                    )?;
                    tx.commit()?;
                    Ok((t, ev_tx))
                })
                .await
                .map_err(map_repo_anyhow)?;
            bus.broadcast(&ev_tx);
            Ok(t)
        })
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
        let db = self.db.clone();
        let bus = self.bus.clone();
        let tid = task_id.to_string();
        let prov = provider.trim().to_string();
        let pr_url = url.trim().to_string();
        let sha = head_sha
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let ci = ci_status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Box::pin(async move {
            let res = db
                .run(
                    move |conn| -> anyhow::Result<Option<(TaskRecord, EventEnvelope)>> {
                        let tx = conn.transaction()?;
                        let now = now_ms();
                        let changed = tx.execute(
                            "UPDATE tasks SET pr_provider=?1, pr_url=?2, pr_number=?3, pr_head_sha=COALESCE(?4, pr_head_sha), ci_status=COALESCE(?5, ci_status), updated_at=?6 WHERE id=?7",
                            params![prov, pr_url, number, sha, ci, now, tid],
                        )?;
                        if changed == 0 {
                            tx.commit()?;
                            return Ok(None);
                        }
                        let t: TaskRecord = tx.query_row(
                            &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                            params![tid],
                            task_from_row,
                        )?;
                        let ev_tx = emit_event_tx(
                            &tx,
                            Some(&tid),
                            None,
                            "task_pr_linked",
                            json!({
                                "taskId": tid,
                                "prProvider": t.pr_provider,
                                "prUrl": t.pr_url,
                                "prNumber": t.pr_number,
                                "prHeadSha": t.pr_head_sha,
                                "ciStatus": t.ci_status,
                            }),
                        )?;
                        tx.commit()?;
                        Ok(Some((t, ev_tx)))
                    },
                )
                .await
                .map_err(map_repo_anyhow)?;
            if let Some((t, ev_tx)) = res {
                bus.broadcast(&ev_tx);
                Ok(Some(t))
            } else {
                Ok(None)
            }
        })
    }

    fn set_task_ci_status(
        &self,
        task_id: &str,
        ci_status: &str,
        head_sha: Option<String>,
    ) -> BoxFuture<'_, bool> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let tid = task_id.to_string();
        let ci = ci_status.trim().to_string();
        let sha = head_sha
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Box::pin(async move {
            let ev_opt = db
                .run(move |conn| -> anyhow::Result<Option<EventEnvelope>> {
                    let tx = conn.transaction()?;
                    let now = now_ms();
                    let changed = tx.execute(
                        "UPDATE tasks SET ci_status=?1, pr_head_sha=COALESCE(?2, pr_head_sha), updated_at=?3 WHERE id=?4",
                        params![ci, sha, now, tid],
                    )?;
                    if changed == 0 {
                        tx.commit()?;
                        return Ok(None);
                    }
                    let ev_tx = emit_event_tx(
                        &tx,
                        Some(&tid),
                        None,
                        "task_ci_updated",
                        json!({
                            "taskId": tid,
                            "ciStatus": ci,
                            "prHeadSha": sha,
                        }),
                    )?;
                    tx.commit()?;
                    Ok(Some(ev_tx))
                })
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(ev_tx) = ev_opt {
                bus.broadcast(&ev_tx);
                Ok(true)
            } else {
                Ok(false)
            }
        })
    }

    fn archive_or_delete_task(&self, task_id: &str, delete: bool) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let ev_opt = db
                .run(move |conn| -> anyhow::Result<Option<EventEnvelope>> {
                    let tx = conn.transaction()?;
                    let now = now_ms();
                    if delete {
                        tx.execute("DELETE FROM checkpoints WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM runs WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM verifications WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM hypotheses WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM decisions WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM work_units WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM steer_items WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM gates WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM events WHERE task_id=?", params![tid])?;
                        tx.execute("DELETE FROM tasks WHERE id=?", params![tid])?;
                        tx.commit()?;
                        Ok(None)
                    } else {
                        tx.execute(
                            "UPDATE tasks SET archived_at=?1, active_run_id=NULL, updated_at=?1 WHERE id=?2",
                            params![now, tid],
                        )?;
                        let ev_tx = emit_event_tx(
                            &tx,
                            Some(&tid),
                            None,
                            "task_archived",
                            json!({ "taskId": tid, "archived": true, "archivedAt": now }),
                        )?;
                        tx.commit()?;
                        Ok(Some(ev_tx))
                    }
                })
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(ev) = ev_opt {
                bus.broadcast(&ev);
            }
            Ok(())
        })
    }

    fn list_hypotheses(&self, task_id: &str) -> BoxFuture<'_, Vec<HypothesisRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(list_hypotheses_conn(conn, &tid)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn list_decisions(&self, task_id: &str) -> BoxFuture<'_, Vec<DecisionRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(list_decisions_conn(conn, &tid)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn list_work_units(&self, task_id: &str) -> BoxFuture<'_, Vec<WorkUnitRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(list_work_units_conn(conn, &tid)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn save_capsule(
        &self,
        task_id: &str,
        from_driver: &str,
        to_driver: &str,
        summary_md: &str,
        est_tokens: i64,
        omitted: i64,
        capsule: Value,
    ) -> BoxFuture<'_, String> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let fd = from_driver.to_string();
        let td = to_driver.to_string();
        let sm = summary_md.to_string();
        let cj = serde_json::to_string(&capsule).unwrap_or_else(|_| "{}".into());
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<String> {
                let id = new_id("cap");
                conn.execute(
                    "INSERT INTO capsules(id,task_id,from_driver,to_driver,summary_md,estimated_tokens,omitted_count,capsule_json,created_at) VALUES (?,?,?,?,?,?,?,?,?)",
                    params![id, tid, fd, td, sm, est_tokens, omitted, cj, now_ms()],
                )?;
                Ok(id)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn set_task_driver_kind(&self, task_id: &str, driver_kind: &str) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let dk = driver_kind.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                set_task_driver_kind_conn(conn, &tid, &dk)?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_overview_snapshot(
        &self,
        limit: i64,
        archive_filter: ArchiveFilter,
    ) -> BoxFuture<'_, OverviewSnapshot> {
        let db = self.db.clone();
        let lim = limit.clamp(1, 200);
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<OverviewSnapshot> {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                let tasks = list_tasks_conn(&tx, None, archive_filter, lim, None, None)?;
                let open_gates = list_gates_conn(&tx, Some("open"), None, 500)?;
                let mut cost_known_tasks = std::collections::HashSet::new();
                for t in &tasks {
                    if t.spent_usd > 0.0 {
                        cost_known_tasks.insert(t.id.clone());
                    }
                }
                if let Ok(mut stmt) = tx.prepare(
                    "SELECT DISTINCT task_id FROM events WHERE kind = 'turn_usage' AND task_id IS NOT NULL AND json_extract(payload_json, '$.costKnown') = 1",
                ) && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0))
                {
                    for tid in rows.flatten() {
                        cost_known_tasks.insert(tid);
                    }
                }
                tx.commit()?;
                Ok(OverviewSnapshot {
                    tasks,
                    open_gates,
                    cost_known_tasks,
                })
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_mission_snapshot(&self, task_id: &str) -> BoxFuture<'_, Option<MissionSnapshot>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Option<MissionSnapshot>> {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                let Some(task) = get_task_conn(&tx, &tid)? else {
                    tx.commit()?;
                    return Ok(None);
                };
                let hypotheses = list_hypotheses_conn(&tx, &tid)?;
                let decisions = list_decisions_conn(&tx, &tid)?;
                let work_units = list_work_units_conn(&tx, &tid)?;
                let verifications = list_verifications_conn(&tx, &tid, 20)?;
                let runs = recent_runs_conn(&tx, &tid, 30)?;
                let open_gates = list_task_open_gates_conn(&tx, &tid, 100)?;
                let queued_steer_count = queued_steer_count_conn(&tx, &tid);
                let checkpoints = list_checkpoints_conn(&tx, &tid, 50)?;
                let child_open_gates = list_child_open_gates_conn(&tx, &tid)?;
                let workflow_nodes = list_wfn_conn(&tx, &tid);
                let mobile_runs = list_mobile_runs_conn(&tx, Some(&tid), 20)?;
                let total_tokens: i64 = tx
                    .query_row(
                        "SELECT COALESCE(SUM(tokens), 0) FROM runs WHERE task_id = ?",
                        params![tid],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap_or(0);
                let mut cost_known = task.spent_usd > 0.0;
                let mut context_used: Option<i64> = None;
                let mut context_size: Option<i64> = None;
                if !cost_known
                    && let Ok(known_cnt) = tx.query_row(
                        "SELECT COUNT(1) FROM events WHERE task_id = ? AND kind = 'turn_usage' AND json_extract(payload_json, '$.costKnown') = 1",
                        params![tid],
                        |r| r.get::<_, i64>(0),
                    )
                    && known_cnt > 0
                {
                    cost_known = true;
                }
                if let Ok(payload_str) = tx.query_row(
                    "SELECT payload_json FROM events WHERE task_id = ? AND kind = 'turn_usage' ORDER BY seq DESC LIMIT 1",
                    params![tid],
                    |r| r.get::<_, String>(0),
                ) && let Ok(payload) = serde_json::from_str::<Value>(&payload_str)
                {
                    if payload.get("costKnown").and_then(Value::as_bool) == Some(true) {
                        cost_known = true;
                    }
                    context_used = payload.get("contextUsed").and_then(Value::as_i64);
                    context_size = payload.get("contextSize").and_then(Value::as_i64);
                }
                tx.commit()?;
                Ok(Some(MissionSnapshot {
                    task,
                    hypotheses,
                    decisions,
                    work_units,
                    verifications,
                    runs,
                    open_gates,
                    queued_steer_count,
                    checkpoints,
                    child_open_gates,
                    workflow_nodes,
                    mobile_runs,
                    total_tokens,
                    cost_known,
                    context_used,
                    context_size,
                }))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_workflow_graph_snapshot(
        &self,
        task_id: &str,
    ) -> BoxFuture<'_, Option<WorkflowGraphSnapshot>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(
                move |conn| -> anyhow::Result<Option<WorkflowGraphSnapshot>> {
                    let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                    let Some((task, graph_version)) = get_task_with_graph_version_conn(&tx, &tid)?
                    else {
                        tx.commit()?;
                        return Ok(None);
                    };
                    if task.mode != "workflow" {
                        tx.commit()?;
                        return Ok(Some(WorkflowGraphSnapshot {
                            task,
                            graph_version,
                            workflow_spec: None,
                            runtime_nodes: Vec::new(),
                            child_runtime_map: HashMap::new(),
                            raw_layout: json!({}),
                            source_template_id: None,
                            source_template_version: None,
                            has_parent_mobile: false,
                        }));
                    }
                    let specs = get_workflow_task_specs_conn(&tx, &tid)?;
                    let runtime_nodes = list_wfn_conn(&tx, &tid);
                    let child_runtime_map = child_runtime_map_conn(&tx, &tid)?;
                    tx.commit()?;
                    Ok(Some(WorkflowGraphSnapshot {
                        task,
                        graph_version,
                        workflow_spec: specs.workflow_spec,
                        runtime_nodes,
                        child_runtime_map,
                        raw_layout: specs.raw_layout,
                        source_template_id: specs.source_template_id,
                        source_template_version: specs.source_template_version,
                        has_parent_mobile: specs.has_parent_mobile,
                    }))
                },
            )
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_workflow_nodes_snapshot(&self, task_id: &str) -> BoxFuture<'_, WorkflowNodesSnapshot> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<WorkflowNodesSnapshot> {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                let graph_version = get_workflow_graph_version_conn(&tx, &tid)?;
                let nodes = list_wfn_conn(&tx, &tid);
                let spec = get_workflow_spec_conn(&tx, &tid)?;
                tx.commit()?;
                Ok(WorkflowNodesSnapshot {
                    nodes,
                    spec,
                    graph_version,
                })
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_capsule_inputs(&self, task_id: &str) -> BoxFuture<'_, CapsuleInputs> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<CapsuleInputs> {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                let hypotheses = list_hypotheses_conn(&tx, &tid)?;
                let decisions = list_decisions_conn(&tx, &tid)?;
                let work_units = list_work_units_conn(&tx, &tid)?;
                let verifications = list_verifications_conn(&tx, &tid, 10)?;
                let runs = recent_runs_conn(&tx, &tid, 12)?;
                let event_count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM (SELECT 1 FROM events WHERE task_id=?1 AND seq > 0 ORDER BY seq ASC LIMIT 500)",
                    params![tid],
                    |r| r.get(0),
                )?;
                tx.commit()?;
                Ok(CapsuleInputs {
                    hypotheses,
                    decisions,
                    work_units,
                    verifications,
                    runs,
                    event_count,
                })
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn recover_after_restart_tx(&self) -> BoxFuture<'_, Vec<(String, String, bool)>> {
        type RestartRecoveryOutcome = (Vec<(String, String, bool)>, Vec<EventEnvelope>);
        let db = self.db.clone();
        let bus = self.bus.clone();
        Box::pin(async move {
            let now = now_ms();
            let (interrupted, evs) = db
                .run(move |conn| -> anyhow::Result<RestartRecoveryOutcome> {
                        let tx = conn.transaction()?;
                        tx.execute(
                            "UPDATE pool_slots SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE state IN ('leased','releasing')",
                            [],
                        )?;
                        tx.execute("DELETE FROM writer_leases", [])?;
                        tx.execute(
                            "UPDATE device_leases SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE state='leased'",
                            [],
                        )?;

                        let mut evs = Vec::new();
                        let orphan_driver_gates: Vec<String> = {
                            let mut stmt = tx.prepare(
                                "SELECT id FROM gates WHERE status='open' AND kind IN ('permission','input_request','select_request')",
                            )?;
                            let rs = stmt.query_map([], |r| r.get::<_, String>(0))?;
                            rs.flatten().collect()
                        };
                        for gid in orphan_driver_gates {
                            let changed = tx.execute(
                                "UPDATE gates SET status='cancelled', revision=revision+1, resolved_at=? WHERE id=? AND status='open'",
                                params![now, gid],
                            )?;
                            if changed > 0
                                && let Ok(ev) = emit_event_tx(
                                    &tx,
                                    None,
                                    None,
                                    "gate_cancelled",
                                    json!({ "gateId": gid, "reason": "server_restart_orphan_dialog" }),
                                )
                            {
                                evs.push(ev);
                            }
                        }

                        let _ = tx.execute(
                            "UPDATE workflow_nodes SET status='pending', summary='服务重启：中断节点已重置为待执行（已完成节点保留）', updated_at=? WHERE status='running'",
                            params![now],
                        )?;

                        let candidates: Vec<(String, String, String)> = {
                            let mut stmt = tx.prepare(
                                "SELECT id, mode, status FROM tasks WHERE status IN ('running','verifying','repairing','queued_lease') \
                                 OR (status='waiting_gate' AND id NOT IN (SELECT task_id FROM gates WHERE status='open' AND task_id IS NOT NULL))",
                            )?;
                            let rs = stmt.query_map([], |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                ))
                            })?;
                            rs.flatten().collect()
                        };
                        let mut interrupted = Vec::new();
                        for (tid, mode, old_st) in candidates {
                            let from =
                                TaskStatus::parse(&old_st).map_err(anyhow::Error::new)?;
                            validate_task_status_transition(from, TaskStatus::Paused)
                                .map_err(anyhow::Error::new)?;
                            tx.execute(
                                "UPDATE tasks SET status=?1, active_run_id=NULL, updated_at=?2 WHERE id=?3",
                                params![TaskStatus::Paused.as_str(), now, tid],
                            )?;
                            if let Ok(ev) = emit_event_tx(
                                &tx,
                                Some(&tid),
                                None,
                                "task_interrupted",
                                json!({ "reason": "server_restart", "previousStatus": old_st, "mode": mode }),
                            ) {
                                evs.push(ev);
                            }
                            let open_cnt: i64 = tx
                                .query_row(
                                    "SELECT COUNT(*) FROM gates WHERE task_id=? AND status='open'",
                                    params![tid],
                                    |r| r.get(0),
                                )
                                .unwrap_or(0);
                            interrupted.push((tid, mode, open_cnt == 0));
                        }
                        tx.commit()?;
                        Ok((interrupted, evs))
                    },
                )
                .await
                .map_err(map_repo_anyhow)?;
            for ev in &evs {
                bus.broadcast(ev);
            }
            Ok(interrupted)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[tokio::test]
    async fn create_launched_task_bundle_rolls_back_completely_on_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use workstation_protocol::LaunchWorkflowNodeSeed;

        struct CountingBroadcaster(AtomicUsize);
        impl EventBroadcaster for CountingBroadcaster {
            fn broadcast(&self, _ev: &EventEnvelope) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("rollback.db")).await.unwrap();
        let bus = Arc::new(CountingBroadcaster(AtomicUsize::new(0)));
        let repo = SqliteTaskRepo::new(db.clone(), bus.clone());

        db.run(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER fail_wu_insert BEFORE INSERT ON work_units BEGIN SELECT RAISE(ABORT, 'injected_wu_failure'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();

        let req: LaunchRequest = serde_json::from_value(json!({
            "goal": "Rollback atomicity test",
            "cwd": tmp.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let bundle = LaunchTaskBundle {
            req,
            mode: "workflow".into(),
            origin: "local".into(),
            mobile_spec_json: None,
            workflow_spec_json: Some("{\"nodes\":[]}".into()),
            source_template_id: None,
            source_template_version: None,
            layout_json: Some("{}".into()),
            workflow_nodes: vec![LaunchWorkflowNodeSeed {
                node_id: "n0".into(),
                title: "Node 0".into(),
                kind: "agent".into(),
            }],
            initial_graph_version_spec_json: Some("{\"nodes\":[]}".into()),
            initial_graph_version_actor: Some("launch".into()),
            initial_graph_version_reason: Some("test".into()),
            touch_template_id: None,
            work_units: vec![("wu_crit_0".into(), "Criterion 0".into(), "pending".into())],
        };

        let err = repo.create_launched_task_bundle(bundle).await;
        assert!(
            err.is_err(),
            "expected injected trigger error to fail transaction"
        );

        let counts: (i64, i64, i64, i64, i64, i64) = db
            .read(|conn| {
                Ok((
                    conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?,
                    conn.query_row("SELECT COUNT(*) FROM task_specs", [], |r| r.get(0))?,
                    conn.query_row("SELECT COUNT(*) FROM workflow_nodes", [], |r| r.get(0))?,
                    conn.query_row("SELECT COUNT(*) FROM workflow_graph_versions", [], |r| {
                        r.get(0)
                    })?,
                    conn.query_row("SELECT COUNT(*) FROM work_units", [], |r| r.get(0))?,
                    conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(
            counts,
            (0, 0, 0, 0, 0, 0),
            "all rows must roll back atomically"
        );
        assert_eq!(
            bus.0.load(Ordering::Relaxed),
            0,
            "task_created must not be published when transaction rolls back"
        );
    }
}
