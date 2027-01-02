use super::rows::{
    TASK_COLS, list_decisions_conn, list_hypotheses_conn, list_verifications_conn,
    list_work_units_conn, recent_runs_conn, set_task_driver_kind_conn, task_from_row,
};
use crate::outbox::{emit_event_tx, now_ms};
use crate::util::{map_repo_anyhow, new_id};
use rusqlite::params;
use serde_json::{Value, json};
use workstation_application::BoxFuture;
use workstation_domain::model::truncate_chars;
use workstation_protocol::{
    DecisionRecord, EventEnvelope, HypothesisRecord, RunRecord, TaskRecord, VerificationRecord,
    WorkUnitRecord,
};

pub(super) struct FinishRunArgs<'a> {
    pub(super) run_id: &'a str,
    pub(super) status: &'a str,
    pub(super) exit_code: Option<i64>,
    pub(super) summary: &'a str,
    pub(super) tree_hash: &'a str,
    pub(super) failure_sig: &'a str,
    pub(super) verify_status: Option<String>,
    pub(super) cost_usd: f64,
    pub(super) tokens: i64,
}

pub(super) struct SaveCapsuleArgs<'a> {
    pub(super) task_id: &'a str,
    pub(super) from_driver: &'a str,
    pub(super) to_driver: &'a str,
    pub(super) summary_md: &'a str,
    pub(super) est_tokens: i64,
    pub(super) omitted: i64,
    pub(super) capsule: Value,
}

impl super::SqliteTaskRepo {
    pub(super) fn insert_run_impl(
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

    pub(super) fn finish_run_impl(&self, args: FinishRunArgs<'_>) -> BoxFuture<'_, ()> {
        let FinishRunArgs {
            run_id,
            status,
            exit_code,
            summary,
            tree_hash,
            failure_sig,
            verify_status,
            cost_usd,
            tokens,
        } = args;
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

    pub(super) fn task_total_tokens_impl(&self, task_id: &str) -> BoxFuture<'_, i64> {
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

    pub(super) fn recent_runs_impl(
        &self,
        task_id: &str,
        limit: i64,
    ) -> BoxFuture<'_, Vec<RunRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        Box::pin(async move {
            db.read(move |conn| Ok(recent_runs_conn(conn, &tid, lim)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn upsert_hypothesis_impl(
        &self,
        task_id: &str,
        id: &str,
        statement: &str,
        status: &str,
        evidence: &str,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let bus = self.uow.bus.clone();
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

    pub(super) fn add_decision_impl(
        &self,
        task_id: &str,
        title: &str,
        rationale: &str,
    ) -> BoxFuture<'_, ()> {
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

    pub(super) fn upsert_work_unit_impl(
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

    pub(super) fn upsert_work_units_batch_impl(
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

    pub(super) fn save_verification_impl(&self, v: VerificationRecord) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let bus = self.uow.bus.clone();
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

    pub(super) fn list_verifications_impl(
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

    pub(super) fn set_task_archived_impl(
        &self,
        task_id: &str,
        archived: bool,
    ) -> BoxFuture<'_, TaskRecord> {
        let db = self.db.clone();
        let bus = self.uow.bus.clone();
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

    pub(super) fn set_task_pr_link_impl(
        &self,
        task_id: &str,
        provider: &str,
        url: &str,
        number: Option<i64>,
        head_sha: Option<String>,
        ci_status: Option<String>,
    ) -> BoxFuture<'_, Option<TaskRecord>> {
        let db = self.db.clone();
        let bus = self.uow.bus.clone();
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

    pub(super) fn set_task_ci_status_impl(
        &self,
        task_id: &str,
        ci_status: &str,
        head_sha: Option<String>,
    ) -> BoxFuture<'_, bool> {
        let db = self.db.clone();
        let bus = self.uow.bus.clone();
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

    pub(super) fn archive_or_delete_task_impl(
        &self,
        task_id: &str,
        delete: bool,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let bus = self.uow.bus.clone();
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

    pub(super) fn list_hypotheses_impl(
        &self,
        task_id: &str,
    ) -> BoxFuture<'_, Vec<HypothesisRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(list_hypotheses_conn(conn, &tid)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn list_decisions_impl(&self, task_id: &str) -> BoxFuture<'_, Vec<DecisionRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(list_decisions_conn(conn, &tid)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn list_work_units_impl(&self, task_id: &str) -> BoxFuture<'_, Vec<WorkUnitRecord>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(list_work_units_conn(conn, &tid)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn save_capsule_impl(&self, args: SaveCapsuleArgs<'_>) -> BoxFuture<'_, String> {
        let SaveCapsuleArgs {
            task_id,
            from_driver,
            to_driver,
            summary_md,
            est_tokens,
            omitted,
            capsule,
        } = args;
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

    pub(super) fn set_task_driver_kind_impl(
        &self,
        task_id: &str,
        driver_kind: &str,
    ) -> BoxFuture<'_, ()> {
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
}
