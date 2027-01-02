use super::{Store, TASK_COLS, emit_event_tx, meta_set_conn, task_from_row};
use crate::types::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use workstation_domain::{DomainError, TaskStatus, validate_task_status_transition};

pub(super) fn normalize_optional_launch_setting(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        None
    } else {
        Some(truncate_chars(trimmed, 200))
    }
}

#[derive(Debug, Clone)]
pub struct LaunchWorkflowNodeSeed {
    pub node_id: String,
    pub title: String,
    pub kind: String,
}

#[derive(Debug, Clone)]
pub struct LaunchTaskBundle {
    pub req: LaunchRequest,
    pub mode: String,
    pub origin: String,
    pub mobile_spec_json: Option<String>,
    pub workflow_spec_json: Option<String>,
    pub source_template_id: Option<String>,
    pub source_template_version: Option<i64>,
    pub layout_json: Option<String>,
    pub workflow_nodes: Vec<LaunchWorkflowNodeSeed>,
    pub initial_graph_version_spec_json: Option<String>,
    pub initial_graph_version_actor: Option<String>,
    pub initial_graph_version_reason: Option<String>,
    pub touch_template_id: Option<String>,
    pub work_units: Vec<(String, String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFilter {
    ActiveOnly,
    IncludeAll,
    ArchivedOnly,
}

impl ArchiveFilter {
    pub(crate) fn from_rpc_params(params: &Value) -> Self {
        if params
            .get("archivedOnly")
            .or_else(|| params.get("archived"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            Self::ArchivedOnly
        } else if params
            .get("includeArchived")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            Self::IncludeAll
        } else {
            Self::ActiveOnly
        }
    }
}

pub(super) fn get_task_conn(conn: &Connection, id: &str) -> rusqlite::Result<Option<TaskRecord>> {
    conn.query_row(
        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
        params![id],
        task_from_row,
    )
    .optional()
}

pub(super) fn get_task_with_graph_version_conn(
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

pub(super) fn list_tasks_conn(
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

pub(super) fn recent_runs_conn(
    conn: &Connection,
    task_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<RunRecord>> {
    let lim = limit.clamp(1, 100);
    let mut stmt = conn.prepare("SELECT id,task_id,attempt,kind,status,started_at,ended_at,exit_code,failure_sig,verify_status,tree_hash,cost_usd,tokens,summary FROM runs WHERE task_id=? ORDER BY started_at DESC, id DESC LIMIT ?")?;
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

pub(super) fn list_verifications_conn(
    conn: &Connection,
    task_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<VerificationRecord>> {
    let lim = limit.clamp(1, 100);
    let mut stmt = conn.prepare("SELECT id,task_id,run_id,attempt,status,commands_json,tree_hash,baseline_tree_hash,protected_violations_json,log_digest_json,log_artifact_id,created_at FROM verifications WHERE task_id=? ORDER BY created_at DESC, id DESC LIMIT ?")?;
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

pub(super) fn list_hypotheses_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Vec<HypothesisRecord>> {
    let mut stmt = conn.prepare("SELECT id,task_id,statement,status,evidence,created_at,updated_at FROM hypotheses WHERE task_id=? ORDER BY updated_at DESC LIMIT 200")?;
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

pub(super) fn list_decisions_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Vec<DecisionRecord>> {
    let mut stmt = conn.prepare("SELECT id,task_id,title,rationale,created_at FROM decisions WHERE task_id=? ORDER BY created_at DESC LIMIT 100")?;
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

pub(super) fn list_work_units_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Vec<WorkUnitRecord>> {
    let mut stmt = conn.prepare("SELECT id,task_id,title,status,updated_at FROM work_units WHERE task_id=? ORDER BY updated_at DESC LIMIT 100")?;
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

impl Store {
    pub async fn create_task(
        &self,
        req: &LaunchRequest,
        mode: &str,
    ) -> RpcResult<(TaskRecord, bool)> {
        let req_c = req.clone();
        let mode_c = mode.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<(TaskRecord, bool)> {
            let tx = conn.transaction()?;
            if let Some(k) = &req_c.idempotency_key {
                let existing: Option<TaskRecord> = tx.query_row(&format!("SELECT {} FROM tasks WHERE idempotency_key = ?", TASK_COLS), params![k], task_from_row).optional()?;
                if let Some(t) = existing {
                    tx.commit()?;
                    return Ok((t, true));
                }
            }
            let goal = truncate_chars(req_c.goal.trim(), 32 * 1024);
            if goal.is_empty() {
                return Err(anyhow::anyhow!("INVALID_INPUT:goal must not be empty"));
            }
            let id = new_id("task");
            let now = now_ms();
            let title = req_c.title.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| truncate_chars(&goal, 60));
            let cwd = req_c.cwd.clone().unwrap_or_else(|| ".".into());
            let iso = req_c.isolation_mode.clone().unwrap_or_else(|| "auto".into());
            let autonomy = req_c.autonomy_profile.clone().unwrap_or_else(|| "A2".into());
            let driver = req_c.driver_kind.clone().unwrap_or_else(|| "omp-rpc".into());
            let max_attempts = req_c.max_attempts.unwrap_or(4).clamp(1, 20);
            let vj = serde_json::to_string(&req_c.verify_commands).unwrap_or_default();
            let pj = serde_json::to_string(&req_c.protected_paths).unwrap_or_default();
            let model = normalize_optional_launch_setting(req_c.model.as_deref());
            let reasoning_effort = normalize_optional_launch_setting(req_c.reasoning_effort.as_deref());
            let plan_mode_int: i64 = if req_c.plan_mode { 1 } else { 0 };
            let initial_plan_phase: Option<&str> = if req_c.plan_mode { Some("planning") } else { None };
            tx.execute(
                "INSERT INTO tasks(id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,parent_task_id,created_at,updated_at,idempotency_key,model,reasoning_effort,plan_mode,plan_phase) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id, title, goal, "ready", mode_c, driver, cwd, cwd, iso, iso, autonomy, vj, pj, req_c.budget_usd, 0.0f64, 0, max_attempts, req_c.parent_task_id, now, now, req_c.idempotency_key, model, reasoning_effort, plan_mode_int, initial_plan_phase],
            )?;
            let t: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row)?;
            let ev_tx = emit_event_tx(&tx, Some(&t.id), None, "task_created", serde_json::to_value(&t).unwrap_or(Value::Null))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok((t, false))
        }).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn record_task_forked(
        &self,
        task_id: &str,
        effective_cwd: &str,
        worktree_repo_root: &str,
        forked_from_task_id: &str,
        forked_from_checkpoint_id: &str,
        checkpoint_attempt: i64,
        tree_oid: &str,
    ) -> RpcResult<TaskRecord> {
        let tid = task_id.to_string();
        let eff = effective_cwd.to_string();
        let repo_root = worktree_repo_root.to_string();
        let src_tid = forked_from_task_id.to_string();
        let src_cp = forked_from_checkpoint_id.to_string();
        let oid = tree_oid.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<TaskRecord> {
            let tx = conn.transaction()?;
            let now = now_ms();
            let changed = tx.execute(
                "UPDATE tasks SET effective_cwd = ?1, workspace_mode = 'worktree', isolation_mode = 'worktree', worktree_repo_root = ?2, worktree_path = ?1, forked_from_task_id = ?3, forked_from_checkpoint_id = ?4, updated_at = ?5 WHERE id = ?6",
                params![eff, repo_root, src_tid, src_cp, now, tid],
            )?;
            if changed == 0 {
                return Err(anyhow::anyhow!("NOT_FOUND:task not found"));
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
            _hub.publish_event(ev_tx);
            Ok(t)
        })
        .await
    }

    pub async fn create_launched_task_bundle(
        &self,
        bundle: LaunchTaskBundle,
    ) -> RpcResult<(TaskRecord, bool)> {
        self.tx(move |conn, hub| -> anyhow::Result<(TaskRecord, bool)> {
            let tx = conn.transaction()?;
            if let Some(k) = &bundle.req.idempotency_key {
                let existing: Option<TaskRecord> = tx
                    .query_row(
                        &format!("SELECT {} FROM tasks WHERE idempotency_key = ?", TASK_COLS),
                        params![k],
                        task_from_row,
                    )
                    .optional()?;
                if let Some(t) = existing {
                    tx.commit()?;
                    return Ok((t, true));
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
            let vj = serde_json::to_string(&bundle.req.verify_commands).unwrap_or_default();
            let pj = serde_json::to_string(&bundle.req.protected_paths).unwrap_or_default();
            let model = normalize_optional_launch_setting(bundle.req.model.as_deref());
            let reasoning_effort =
                normalize_optional_launch_setting(bundle.req.reasoning_effort.as_deref());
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
                    stmt.execute(params![&t.id, &node.node_id, node_title, &node.kind, now])?;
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
            hub.publish_event(ev_tx);
            Ok((t, false))
        })
        .await
    }

    pub async fn get_task(&self, id: &str) -> RpcResult<Option<TaskRecord>> {
        let id = id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Option<TaskRecord>> {
                Ok(get_task_conn(conn, &id)?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub(crate) async fn get_task_by_thread(
        &self,
        thread_id: &str,
    ) -> RpcResult<Option<TaskRecord>> {
        let tid = thread_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<Option<TaskRecord>> {
            Ok(conn.query_row(&format!("SELECT {} FROM tasks WHERE thread_id = ? ORDER BY updated_at DESC LIMIT 1", TASK_COLS), params![tid], task_from_row).optional()?)
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_tasks(
        &self,
        status: Option<String>,
        limit: i64,
        cursor_updated_at: Option<i64>,
        cursor_id: Option<String>,
    ) -> RpcResult<Vec<TaskRecord>> {
        self.list_tasks_with_archive(
            status,
            ArchiveFilter::ActiveOnly,
            limit,
            cursor_updated_at,
            cursor_id,
        )
        .await
    }

    pub(crate) async fn list_tasks_with_archive(
        &self,
        status: Option<String>,
        archive_filter: ArchiveFilter,
        limit: i64,
        cursor_updated_at: Option<i64>,
        cursor_id: Option<String>,
    ) -> RpcResult<Vec<TaskRecord>> {
        let lim = limit.clamp(1, 200);
        self.db
            .read(move |conn| -> anyhow::Result<Vec<TaskRecord>> {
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
            .map_err(RpcError::internal)
    }

    pub(crate) async fn transition_task_status(
        &self,
        id: &str,
        to: TaskStatus,
        emit_kind: Option<&str>,
    ) -> RpcResult<TaskRecord> {
        let id = id.to_string();
        let ek = emit_kind.map(|s| s.to_string());
        let res = self
            .tx(move |conn, _hub| -> anyhow::Result<TaskRecord> {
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
                if let Some(kind) = ek {
                    emitted = Some(emit_event_tx(
                        &tx,
                        Some(&id),
                        t.active_run_id.as_deref(),
                        &kind,
                        serde_json::to_value(&t).unwrap_or(Value::Null),
                    )?);
                }
                tx.commit()?;
                if let Some(e) = emitted {
                    _hub.publish_event(e);
                }
                Ok(t)
            })
            .await?;
        self.notify_status_change(&res.id, &res.status);
        Ok(res)
    }

    pub(crate) async fn transition_task_status_with_patch(
        &self,
        id: &str,
        to: TaskStatus,
        patch: Value,
        emit_kind: Option<&str>,
    ) -> RpcResult<TaskRecord> {
        if patch.get("status").is_some() {
            return Err(RpcError::from(DomainError::field_invalid(
                "status",
                "task status must be passed as a typed TaskStatus, not inside patch JSON",
            )));
        }
        let id = id.to_string();
        let ek = emit_kind.map(|s| s.to_string());
        let res = self
            .tx(move |conn, _hub| -> anyhow::Result<TaskRecord> {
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
                if let Some(kind) = ek {
                    emitted = Some(emit_event_tx(
                        &tx,
                        Some(&id),
                        t.active_run_id.as_deref(),
                        &kind,
                        serde_json::to_value(&t).unwrap_or(Value::Null),
                    )?);
                }
                tx.commit()?;
                if let Some(e) = emitted {
                    _hub.publish_event(e);
                }
                Ok(t)
            })
            .await?;
        self.notify_status_change(&res.id, &res.status);
        Ok(res)
    }

    pub async fn append_task_done(
        &self,
        task_id: &str,
        run_id: Option<String>,
        payload: workstation_protocol::TaskDonePayload,
    ) -> RpcResult<EventEnvelope> {
        self.append_event(
            Some(task_id.to_string()),
            run_id,
            workstation_protocol::event::TASK_DONE_KIND,
            payload.to_value(),
        )
        .await
    }

    pub(crate) async fn record_mobile_adhoc_done(
        &self,
        task_id: &str,
        passed: bool,
    ) -> RpcResult<EventEnvelope> {
        self.append_event(
            Some(task_id.to_string()),
            None,
            "mobile_adhoc_done",
            json!({ "passed": passed }),
        )
        .await
    }

    pub(crate) async fn patch_task(&self, id: &str, patch: Value) -> RpcResult<TaskRecord> {
        if patch.get("status").is_some() {
            return Err(RpcError::from(DomainError::field_invalid(
                "status",
                "task status cannot be mutated via patch_task; use Store::transition_task_status",
            )));
        }
        let id = id.to_string();
        let res = self.db.run(move |conn| -> anyhow::Result<TaskRecord> {
            let tx = conn.transaction()?;
            let cur: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row)?;
            let eff = patch.get("effectiveCwd").and_then(Value::as_str).unwrap_or(&cur.effective_cwd).to_string();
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
            let attempt = patch.get("attempt").and_then(Value::as_i64).unwrap_or(cur.attempt);
            let spent = patch.get("spentUsd").and_then(Value::as_f64).unwrap_or(cur.spent_usd);
            let thread_id = match patch.get("threadId") { Some(Value::Null) => None, Some(Value::String(s)) => Some(s.clone()), _ => cur.thread_id.clone() };
            let active_run_id = match patch.get("activeRunId") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                _ => cur.active_run_id.clone(),
            };
            let pool_slot_id = patch.get("poolSlotId").and_then(Value::as_str).map(|s| s.to_string()).or(cur.pool_slot_id.clone());
            let failure_sig = patch.get("failureSig").and_then(Value::as_str).unwrap_or(&cur.failure_sig).to_string();
            let repeat = patch.get("repeatFailCount").and_then(Value::as_i64).unwrap_or(cur.repeat_fail_count);
            let max_attempts = patch.get("maxAttempts").and_then(Value::as_i64).unwrap_or(cur.max_attempts).clamp(1, 50);
            let title = patch.get("title").and_then(Value::as_str).map(|s| truncate_chars(s, 300)).unwrap_or(cur.title);
            let verify_json = patch.get("verifyCommands").and_then(Value::as_array).map(|arr| {
                serde_json::to_string(&arr.iter().filter_map(Value::as_str).map(|s| s.to_string()).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into())
            }).unwrap_or_else(|| serde_json::to_string(&cur.verify_commands).unwrap_or_else(|_| "[]".into()));
            let prot_json = patch.get("protectedPaths").and_then(Value::as_array).map(|arr| {
                serde_json::to_string(&arr.iter().filter_map(Value::as_str).map(|s| s.to_string()).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into())
            }).unwrap_or_else(|| serde_json::to_string(&cur.protected_paths).unwrap_or_else(|_| "[]".into()));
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
            let plan_mode_int: i64 = if patch.get("planMode").and_then(Value::as_bool).unwrap_or(cur.plan_mode) { 1 } else { 0 };
            let plan_phase: Option<String> = match patch.get("planPhase") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                _ => cur.plan_phase.clone(),
            };
            tx.execute(
                "UPDATE tasks SET effective_cwd=?, workspace_mode=?, worktree_repo_root=?, worktree_path=?, attempt=?, spent_usd=?, thread_id=?, active_run_id=?, pool_slot_id=?, failure_sig=?, repeat_fail_count=?, max_attempts=?, updated_at=?, title=?, verify_commands_json=?, protected_paths_json=?, budget_usd=?, archived_at=?, plan_mode=?, plan_phase=? WHERE id=?",
                params![eff, workspace_mode, worktree_repo_root, worktree_path, attempt, spent, thread_id, active_run_id, pool_slot_id, failure_sig, repeat, max_attempts, now_ms(), title, verify_json, prot_json, budget_usd, archived_at, plan_mode_int, plan_phase, id],
            )?;
            let t: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row)?;
            tx.commit()?;
            Ok(t)
        }).await.map_err(RpcError::internal)?;
        Ok(res)
    }

    pub async fn insert_run(
        &self,
        id: &str,
        task_id: &str,
        attempt: i64,
        kind: &str,
        status: &str,
    ) -> RpcResult<RunRecord> {
        let id = id.to_string();
        let tid = task_id.to_string();
        let k = kind.to_string();
        let st = status.to_string();
        self.db.run(move |conn| -> anyhow::Result<RunRecord> {
            let now = now_ms();
            conn.execute("INSERT INTO runs(id, task_id, attempt, kind, status, started_at) VALUES (?,?,?,?,?,?)", params![id, tid, attempt, k, st, now])?;
            Ok(RunRecord { id, task_id: tid, attempt, kind: k, status: st, started_at: now, ended_at: None, exit_code: None, failure_sig: String::new(), verify_status: None, tree_hash: String::new(), cost_usd: 0.0, tokens: 0, summary: String::new(), verification: None })
        }).await.map_err(RpcError::internal)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn finish_run(
        &self,
        run_id: &str,
        status: &str,
        exit_code: Option<i64>,
        summary: &str,
        tree_hash: &str,
        failure_sig: &str,
        verify_status: Option<&str>,
        cost_usd: f64,
        tokens: i64,
    ) -> RpcResult<()> {
        let rid = run_id.to_string();
        let st = status.to_string();
        let sm = truncate_chars(summary, 4096);
        let th = tree_hash.to_string();
        let fs = failure_sig.to_string();
        let vs = verify_status.map(|s| s.to_string());
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("UPDATE runs SET status=?, ended_at=?, exit_code=?, summary=?, tree_hash=?, failure_sig=?, verify_status=?, cost_usd=?, tokens=? WHERE id=?",
                params![st, now_ms(), exit_code, sm, th, fs, vs, cost_usd, tokens.max(0), rid])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub(crate) async fn task_total_tokens(&self, task_id: &str) -> i64 {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<i64> {
                Ok(conn.query_row(
                    "SELECT COALESCE(SUM(tokens), 0) FROM runs WHERE task_id = ?",
                    params![tid],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .await
            .unwrap_or(0)
    }

    pub(crate) async fn recent_runs(&self, task_id: &str, limit: i64) -> RpcResult<Vec<RunRecord>> {
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        self.db
            .read(move |conn| -> anyhow::Result<Vec<RunRecord>> {
                Ok(recent_runs_conn(conn, &tid, lim)?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn upsert_hypothesis(
        &self,
        task_id: &str,
        id: &str,
        statement: &str,
        status: &str,
        evidence: &str,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        let hid = id.to_string();
        let st = truncate_chars(statement, 2048);
        let sta = status.to_string();
        let ev = truncate_chars(evidence, 8192);
        self.tx(move |conn, _hub| -> anyhow::Result<()> {
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute("INSERT INTO hypotheses(id,task_id,statement,status,evidence,created_at,updated_at) VALUES (?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET status=excluded.status, evidence=excluded.evidence, updated_at=excluded.updated_at",
                params![hid, tid, st, sta, ev, now, now])?;
            tx.execute("DELETE FROM hypotheses WHERE task_id=? AND id NOT IN (SELECT id FROM hypotheses WHERE task_id=? ORDER BY updated_at DESC LIMIT 200)", params![tid, tid])?;
            let ev_tx = emit_event_tx(&tx, Some(&tid), None, "hypothesis_recorded", json!({ "id": hid, "statement": st, "status": sta, "evidence": ev }))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn add_decision(&self, task_id: &str, title: &str, rationale: &str) -> RpcResult<()> {
        let tid = task_id.to_string();
        let t = truncate_chars(title, 512);
        let r = truncate_chars(rationale, 4096);
        self.db.run(move |conn| -> anyhow::Result<()> {
            let id = new_id("dec");
            conn.execute("INSERT INTO decisions(id,task_id,title,rationale,created_at) VALUES (?,?,?,?,?)", params![id, tid, t, r, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn upsert_work_unit(
        &self,
        task_id: &str,
        id: &str,
        title: &str,
        status: &str,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        let wid = id.to_string();
        let t = truncate_chars(title, 512);
        let st = status.to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO work_units(id,task_id,title,status,updated_at) VALUES (?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET title=excluded.title, status=excluded.status, updated_at=excluded.updated_at",
                params![wid, tid, t, st, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub(crate) async fn upsert_work_units_batch(
        &self,
        task_id: &str,
        units: Vec<(String, String, String)>,
    ) -> RpcResult<()> {
        if units.is_empty() {
            return Ok(());
        }
        let tid = task_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<()> {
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
            .map_err(RpcError::internal)
    }

    pub async fn save_verification(&self, v: &VerificationRecord) -> RpcResult<()> {
        let v = v.clone();
        self.tx(move |conn, _hub| -> anyhow::Result<()> {
            let tx = conn.transaction()?;
            tx.execute("INSERT INTO verifications(id,task_id,run_id,attempt,status,commands_json,tree_hash,baseline_tree_hash,protected_violations_json,log_digest_json,log_artifact_id,created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
                params![v.id, v.task_id, v.run_id, v.attempt, v.status, serde_json::to_string(&v.commands)?, v.tree_hash, v.baseline_tree_hash, serde_json::to_string(&v.protected_violations)?, serde_json::to_string(&v.log_digest)?, v.log_artifact_id, v.created_at])?;
            let ev_tx = emit_event_tx(&tx, Some(&v.task_id), v.run_id.as_deref(), "verification_completed", serde_json::to_value(&v).unwrap_or(Value::Null))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_verifications(
        &self,
        task_id: &str,
        limit: i64,
    ) -> RpcResult<Vec<VerificationRecord>> {
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        self.db
            .read(move |conn| -> anyhow::Result<Vec<VerificationRecord>> {
                Ok(list_verifications_conn(conn, &tid, lim)?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn set_task_pr_link(
        &self,
        task_id: &str,
        provider: &str,
        url: &str,
        number: Option<i64>,
        head_sha: Option<&str>,
        ci_status: Option<&str>,
    ) -> RpcResult<Option<TaskRecord>> {
        let tid = task_id.to_string();
        let prov = provider.trim().to_string();
        let pr_url = url.trim().to_string();
        let sha = head_sha
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let ci = ci_status
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self.tx(move |conn, hub| -> anyhow::Result<Option<TaskRecord>> {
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
            hub.publish_event(ev_tx);
            Ok(Some(t))
        })
        .await
    }

    pub async fn set_task_ci_status(
        &self,
        task_id: &str,
        ci_status: &str,
        head_sha: Option<&str>,
    ) -> RpcResult<bool> {
        let tid = task_id.to_string();
        let ci = ci_status.trim().to_string();
        let sha = head_sha
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self.tx(move |conn, hub| -> anyhow::Result<bool> {
            let tx = conn.transaction()?;
            let now = now_ms();
            let changed = tx.execute(
                "UPDATE tasks SET ci_status=?1, pr_head_sha=COALESCE(?2, pr_head_sha), updated_at=?3 WHERE id=?4",
                params![ci, sha, now, tid],
            )?;
            if changed == 0 {
                tx.commit()?;
                return Ok(false);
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
            hub.publish_event(ev_tx);
            Ok(true)
        })
        .await
    }

    pub(crate) async fn set_task_archived(
        &self,
        task_id: &str,
        archived: bool,
    ) -> RpcResult<TaskRecord> {
        let tid = task_id.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<TaskRecord> {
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
            let ev_kind = if archived { "task_archived" } else { "task_restored" };
            let ev_tx = emit_event_tx(
                &tx,
                Some(&tid),
                None,
                ev_kind,
                json!({ "taskId": tid, "archived": archived, "archivedAt": t.archived_at, "status": t.status }),
            )?;
            tx.commit()?;
            _hub.publish_event(ev_tx);
            Ok(t)
        })
        .await
    }

    pub(crate) async fn archive_or_delete_task(
        &self,
        task_id: &str,
        delete: bool,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<()> {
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
            } else {
                tx.execute("UPDATE tasks SET archived_at=?1, active_run_id=NULL, updated_at=?1 WHERE id=?2", params![now, tid])?;
                let ev_tx = emit_event_tx(&tx, Some(&tid), None, "task_archived", json!({ "taskId": tid, "archived": true, "archivedAt": now }))?;
                tx.commit()?;
                _hub.publish_event(ev_tx);
            }
            Ok(())
        }).await
    }

    pub(crate) async fn list_hypotheses(&self, task_id: &str) -> RpcResult<Vec<HypothesisRecord>> {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Vec<HypothesisRecord>> {
                Ok(list_hypotheses_conn(conn, &tid)?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn list_decisions(&self, task_id: &str) -> RpcResult<Vec<DecisionRecord>> {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Vec<DecisionRecord>> {
                Ok(list_decisions_conn(conn, &tid)?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn list_work_units(&self, task_id: &str) -> RpcResult<Vec<WorkUnitRecord>> {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Vec<WorkUnitRecord>> {
                Ok(list_work_units_conn(conn, &tid)?)
            })
            .await
            .map_err(RpcError::internal)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn save_capsule(
        &self,
        task_id: &str,
        from_driver: &str,
        to_driver: &str,
        summary_md: &str,
        est_tokens: i64,
        omitted: i64,
        capsule: &Value,
    ) -> RpcResult<String> {
        let tid = task_id.to_string();
        let fd = from_driver.to_string();
        let td = to_driver.to_string();
        let sm = summary_md.to_string();
        let cj = serde_json::to_string(capsule).unwrap_or_else(|_| "{}".into());
        self.db.run(move |conn| -> anyhow::Result<String> {
            let id = new_id("cap");
            conn.execute("INSERT INTO capsules(id,task_id,from_driver,to_driver,summary_md,estimated_tokens,omitted_count,capsule_json,created_at) VALUES (?,?,?,?,?,?,?,?,?)",
                params![id, tid, fd, td, sm, est_tokens, omitted, cj, now_ms()])?;
            Ok(id)
        }).await.map_err(RpcError::internal)
    }

    pub(crate) async fn set_task_driver_kind(
        &self,
        task_id: &str,
        driver_kind: &str,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        let dk = driver_kind.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<()> {
                super::infra_tasks::set_task_driver_kind_conn(conn, &tid, &dk)?;
                Ok(())
            })
            .await
            .map_err(RpcError::internal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{test_launch_req, test_store};

    #[test]
    fn archive_filter_parses_rpc_params() {
        assert_eq!(
            ArchiveFilter::from_rpc_params(&json!({})),
            ArchiveFilter::ActiveOnly
        );
        assert_eq!(
            ArchiveFilter::from_rpc_params(&json!({ "includeArchived": true })),
            ArchiveFilter::IncludeAll
        );
        assert_eq!(
            ArchiveFilter::from_rpc_params(&json!({ "archivedOnly": true })),
            ArchiveFilter::ArchivedOnly
        );
        assert_eq!(
            ArchiveFilter::from_rpc_params(&json!({ "archived": true, "includeArchived": true })),
            ArchiveFilter::ArchivedOnly
        );
    }

    #[tokio::test]
    async fn create_task_validates_goal_and_honors_idempotency() {
        let (dir, store) = test_store().await;
        let empty = test_launch_req("   ", dir.path());
        let err = store.create_task(&empty, "autonomy").await.unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        let mut req = test_launch_req("ship unit tests", dir.path());
        req.idempotency_key = Some("idem-1".into());
        let (t1, dedup1) = store.create_task(&req, "autonomy").await.unwrap();
        assert!(!dedup1);
        assert_eq!(t1.status, "ready");

        let (t2, dedup2) = store.create_task(&req, "autonomy").await.unwrap();
        assert!(dedup2);
        assert_eq!(t1.id, t2.id);
    }

    #[tokio::test]
    async fn patch_archive_filter_and_delete_task_lifecycle() {
        let (dir, store) = test_store().await;
        let (t1, _) = store
            .create_task(&test_launch_req("task one", dir.path()), "autonomy")
            .await
            .unwrap();
        let (t2, _) = store
            .create_task(&test_launch_req("task two", dir.path()), "autonomy")
            .await
            .unwrap();

        let patched = store
            .transition_task_status_with_patch(
                &t1.id,
                TaskStatus::Running,
                json!({
                    "title": "Renamed One",
                    "threadId": "thread-1",
                    "attempt": 2,
                    "spentUsd": 1.25,
                    "verifyCommands": ["cargo test"],
                    "protectedPaths": ["Cargo.lock"],
                }),
                None,
            )
            .await
            .unwrap();
        assert_eq!(patched.title, "Renamed One");
        assert_eq!(patched.status, "running");
        assert_eq!(patched.thread_id.as_deref(), Some("thread-1"));
        assert_eq!(patched.verify_commands, vec!["cargo test"]);
        assert_eq!(patched.protected_paths, vec!["Cargo.lock"]);

        // patch_task must reject untyped status writes while allowing metadata patches.
        let status_err = store
            .patch_task(&t1.id, json!({ "status": "done" }))
            .await
            .unwrap_err();
        assert_eq!(status_err.code, "INVALID_INPUT");
        let meta_only = store
            .patch_task(&t1.id, json!({ "spentUsd": 2.5 }))
            .await
            .unwrap();
        assert_eq!(meta_only.spent_usd, 2.5);
        assert_eq!(meta_only.status, "running");

        let by_thread = store.get_task_by_thread("thread-1").await.unwrap().unwrap();
        assert_eq!(by_thread.id, t1.id);

        let archived = store.set_task_archived(&t1.id, true).await.unwrap();
        assert!(archived.archived_at.is_some());

        let active = store
            .list_tasks_with_archive(None, ArchiveFilter::ActiveOnly, 20, None, None)
            .await
            .unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, t2.id);

        let only_archived = store
            .list_tasks_with_archive(None, ArchiveFilter::ArchivedOnly, 20, None, None)
            .await
            .unwrap();
        assert_eq!(only_archived.len(), 1);
        assert_eq!(only_archived[0].id, t1.id);

        let all = store
            .list_tasks_with_archive(None, ArchiveFilter::IncludeAll, 20, None, None)
            .await
            .unwrap();
        assert_eq!(all.len(), 2);

        store.archive_or_delete_task(&t1.id, true).await.unwrap();
        assert!(store.get_task(&t1.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn runs_verifications_hypotheses_decisions_and_work_units_persist() {
        let (dir, store) = test_store().await;
        let (task, _) = store
            .create_task(&test_launch_req("records test", dir.path()), "autonomy")
            .await
            .unwrap();

        let run = store
            .insert_run("run-1", &task.id, 1, "agent", "running")
            .await
            .unwrap();
        assert_eq!(run.id, "run-1");
        store
            .finish_run(
                "run-1",
                "done",
                Some(0),
                "completed cleanly",
                "tree123",
                "",
                Some("passed"),
                0.42,
                1250,
            )
            .await
            .unwrap();
        let runs = store.recent_runs(&task.id, 10).await.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, "done");
        assert_eq!(runs[0].exit_code, Some(0));
        assert_eq!(runs[0].verify_status.as_deref(), Some("passed"));
        assert_eq!(runs[0].tokens, 1250);

        let ver = VerificationRecord {
            id: "ver-1".into(),
            task_id: task.id.clone(),
            run_id: Some("run-1".into()),
            attempt: 1,
            status: "passed".into(),
            commands: vec!["cargo test".into()],
            tree_hash: "abc123".into(),
            baseline_tree_hash: "abc000".into(),
            protected_violations: vec![],
            log_digest: json!({ "summary": "all green" }),
            log_artifact_id: None,
            created_at: now_ms(),
        };
        store.save_verification(&ver).await.unwrap();
        let vers = store.list_verifications(&task.id, 10).await.unwrap();
        assert_eq!(vers.len(), 1);
        assert_eq!(vers[0].status, "passed");

        store
            .upsert_hypothesis(&task.id, "h1", "initial", "open", "pending")
            .await
            .unwrap();
        store
            .upsert_hypothesis(&task.id, "h1", "initial", "rejected", "failed test")
            .await
            .unwrap();
        let hyps = store.list_hypotheses(&task.id).await.unwrap();
        assert_eq!(hyps.len(), 1);
        assert_eq!(hyps[0].status, "rejected");

        store
            .add_decision(&task.id, "Use pure builder", "Easier to test")
            .await
            .unwrap();
        assert_eq!(store.list_decisions(&task.id).await.unwrap().len(), 1);

        store
            .upsert_work_unit(&task.id, "wu-1", "Add tests", "in_progress")
            .await
            .unwrap();
        store
            .upsert_work_unit(&task.id, "wu-1", "Add tests", "done")
            .await
            .unwrap();
        let wus = store.list_work_units(&task.id).await.unwrap();
        assert_eq!(wus.len(), 1);
        assert_eq!(wus[0].status, "done");

        let cap_id = store
            .save_capsule(
                &task.id,
                "omp-rpc",
                "codex-rpc",
                "# Summary",
                42,
                3,
                &json!({ "ok": true }),
            )
            .await
            .unwrap();
        assert!(cap_id.starts_with("cap_"));

        let linked = store
            .set_task_pr_link(
                &task.id,
                "github",
                "https://github.com/ToBeDefined/Workstation/pull/142",
                Some(142),
                Some("deadbeef"),
                Some("pending"),
            )
            .await
            .unwrap()
            .expect("task should exist");
        assert_eq!(linked.pr_provider.as_deref(), Some("github"));
        assert_eq!(
            linked.pr_url.as_deref(),
            Some("https://github.com/ToBeDefined/Workstation/pull/142")
        );
        assert_eq!(linked.pr_number, Some(142));
        assert_eq!(linked.pr_head_sha.as_deref(), Some("deadbeef"));
        assert_eq!(linked.ci_status.as_deref(), Some("pending"));

        assert!(
            store
                .set_task_ci_status(&task.id, "fail", None)
                .await
                .unwrap()
        );
        let reloaded = store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(reloaded.ci_status.as_deref(), Some("fail"));
        assert_eq!(reloaded.pr_head_sha.as_deref(), Some("deadbeef"));
    }

    #[tokio::test]
    async fn transition_task_status_enforces_domain_rules_and_rejects_invalid_jumps() {
        let (dir, store) = test_store().await;
        let (task, _) = store
            .create_task(&test_launch_req("transition guard", dir.path()), "autonomy")
            .await
            .unwrap();
        assert_eq!(task.status, "ready");

        // Ready -> Done is invalid (must run / verify first).
        let err = store
            .transition_task_status(&task.id, TaskStatus::Done, None)
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(
            store.get_task(&task.id).await.unwrap().unwrap().status,
            "ready"
        );

        // Ready -> Running -> Verifying -> Done is valid.
        let t = store
            .transition_task_status(&task.id, TaskStatus::Running, None)
            .await
            .unwrap();
        assert_eq!(t.status, "running");
        let t = store
            .transition_task_status(&task.id, TaskStatus::Verifying, None)
            .await
            .unwrap();
        assert_eq!(t.status, "verifying");
        let t = store
            .transition_task_status(&task.id, TaskStatus::Done, None)
            .await
            .unwrap();
        assert_eq!(t.status, "done");

        // Done -> Running is invalid; must go Done -> Ready first.
        let err = store
            .transition_task_status(&task.id, TaskStatus::Running, None)
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        // Reactivation Done -> Ready -> Running succeeds.
        let t = store
            .transition_task_status(&task.id, TaskStatus::Ready, None)
            .await
            .unwrap();
        assert_eq!(t.status, "ready");
        let t = store
            .transition_task_status(&task.id, TaskStatus::Running, None)
            .await
            .unwrap();
        assert_eq!(t.status, "running");
    }
}
