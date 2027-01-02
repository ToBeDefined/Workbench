use super::{GATE_COLS, Store, emit_event_tx, extract_input_gate_metadata, gate_from_row};
use crate::types::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(super) fn list_gates_conn(
    conn: &Connection,
    status: Option<&str>,
    task_id: Option<&str>,
    limit: i64,
) -> rusqlite::Result<Vec<GateRecord>> {
    let lim = limit.clamp(1, 500);
    let mut sql = format!("SELECT {} FROM gates", GATE_COLS);
    let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    let mut conds = Vec::new();
    if let Some(st) = status.filter(|s| !s.is_empty() && *s != "all") {
        conds.push("status = ?");
        binds.push(Box::new(st.to_string()));
    }
    if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
        conds.push("task_id = ?");
        binds.push(Box::new(tid.to_string()));
    }
    if !conds.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&conds.join(" AND "));
    }
    sql.push_str(if status == Some("open") {
        " ORDER BY created_at ASC, id ASC LIMIT ?"
    } else {
        " ORDER BY created_at DESC, id DESC LIMIT ?"
    });
    binds.push(Box::new(lim));
    let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(refs.as_slice(), gate_from_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub(super) fn list_task_open_gates_conn(
    conn: &Connection,
    task_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<GateRecord>> {
    let lim = limit.clamp(1, 500);
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM gates WHERE task_id = ?1 AND status = 'open' ORDER BY created_at DESC, id DESC LIMIT ?2",
        GATE_COLS
    ))?;
    let rows = stmt.query_map(params![task_id, lim], gate_from_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub(super) fn queued_steer_count_conn(conn: &Connection, task_id: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM steer_items WHERE task_id=? AND status='queued'",
        params![task_id],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

impl Store {
    #[allow(clippy::too_many_arguments)]
    pub async fn create_gate(
        &self,
        task_id: Option<String>,
        kind: &str,
        title: &str,
        summary: &str,
        risk_class: &str,
        action: &Value,
        choices: Vec<GateChoice>,
        recommended: Option<String>,
        context: Value,
        idempotency_key: Option<String>,
    ) -> RpcResult<(GateRecord, bool)> {
        let kd = kind.to_string();
        let tt = truncate_chars(title, 512);
        let sm = truncate_chars(summary, 4096);
        let rc = risk_class.to_string();
        let cj = serde_json::to_string(&choices).unwrap_or_else(|_| "[]".into());
        let cx = serde_json::to_string(&context).unwrap_or_else(|_| "{}".into());
        let ad = action_digest(action);
        let act = action.clone();
        let (g, deduped, updated_waiting_gate) = self.tx(move |conn, _hub| -> anyhow::Result<(GateRecord, bool, bool)> {
            let tx = conn.transaction()?;
            if let Some(k) = &idempotency_key {
                let ex: Option<GateRecord> = tx.query_row(&format!("SELECT {} FROM gates WHERE idempotency_key = ?", GATE_COLS), params![k], gate_from_row).optional()?;
                if let Some(g) = ex {
                    tx.commit()?;
                    return Ok((g, true, false));
                }
            }
            let id = new_id("gate");
            let now = now_ms();
            tx.execute("INSERT INTO gates(id,task_id,kind,status,title,summary,risk_class,action_digest,choices_json,recommended,context_json,created_at,idempotency_key) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id, task_id, kd, "open", tt, sm, rc, ad, cj, recommended, cx, now, idempotency_key])?;
            let mut updated_waiting_gate = false;
            if let Some(tid_str) = &task_id
                && let Some(cur_st) = tx
                    .query_row(
                        "SELECT status FROM tasks WHERE id = ?",
                        params![tid_str],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                && let Ok(cur) = workstation_domain::TaskStatus::parse(&cur_st)
                && matches!(
                    cur,
                    workstation_domain::TaskStatus::Running
                        | workstation_domain::TaskStatus::Verifying
                        | workstation_domain::TaskStatus::Repairing
                )
                && workstation_domain::validate_task_status_transition(
                    cur,
                    workstation_domain::TaskStatus::WaitingGate,
                )
                .is_ok()
            {
                let n = tx.execute(
                    "UPDATE tasks SET status=?1, updated_at=?2 WHERE id=?3",
                    params![
                        workstation_domain::TaskStatus::WaitingGate.as_str(),
                        now,
                        tid_str
                    ],
                )?;
                updated_waiting_gate = n > 0;
            }
            let g: GateRecord = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![id], gate_from_row)?;
            let ev_tx = emit_event_tx(&tx, g.task_id.as_deref(), None, "gate_opened", json!({ "gate": g, "action": act }))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok((g, false, updated_waiting_gate))
        }).await.map_err(RpcError::internal)?;
        if updated_waiting_gate && let Some(tid) = g.task_id.as_deref() {
            self.notify_status_change(tid, "waiting_gate");
        }
        Ok((g, deduped))
    }

    pub async fn resolve_gate(&self, req: &GateResolveRequest) -> RpcResult<GateRecord> {
        self.resolve_gate_with_transition(req).await.map(|(g, _)| g)
    }

    pub(crate) async fn resolve_gate_with_transition(
        &self,
        req: &GateResolveRequest,
    ) -> RpcResult<(GateRecord, bool)> {
        let r = req.clone();
        self.tx(move |conn, _hub| -> anyhow::Result<(GateRecord, bool)> {
            let tx = conn.transaction()?;
            let g: Option<GateRecord> = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![r.gate_id], gate_from_row).optional()?;
            let Some(g) = g else {
                return Err(anyhow::anyhow!("GATE_NOT_FOUND:gate not found"));
            };
            if g.status != "open" {
                if g.choice.as_deref() == Some(r.choice.as_str()) {
                    tx.commit()?;
                    return Ok((g, false));
                }
                return Err(anyhow::anyhow!("GATE_ALREADY_RESOLVED:gate {} already {}", g.id, g.status));
            }
            if let Some(exp) = r.expected_revision
                && exp != g.revision {
                    return Err(anyhow::anyhow!("VERSION_CONFLICT:gate revision mismatch"));
                }
            if let Some(d) = &r.action_digest
                && d != &g.action_digest {
                    return Err(anyhow::anyhow!("VERSION_CONFLICT:gate actionDigest mismatch"));
                }
            if !g.choices.is_empty() && !g.choices.iter().any(|c| c.id == r.choice) {
                let allowed: Vec<&str> = g.choices.iter().map(|c| c.id.as_str()).collect();
                return Err(anyhow::anyhow!("INVALID_INPUT:choice '{}' 不在该门禁允许的选项内（可选: {}）", r.choice, allowed.join(", ")));
            }
            let now = now_ms();
            let changed = tx.execute("UPDATE gates SET status='resolved', choice=?, revision=revision+1, resolved_at=? WHERE id=? AND status='open'",
                params![r.choice, now, r.gate_id])?;
            if changed == 0 {
                return Err(anyhow::anyhow!("GATE_ALREADY_RESOLVED:gate {} already resolved", g.id));
            }
            let is_secret_input = g.kind == "input_request" && g.is_secret == Some(true);
            if !is_secret_input && let Some(note) = &r.note {
                tx.execute("INSERT INTO gate_notes(gate_id,note) VALUES (?,?) ON CONFLICT(gate_id) DO UPDATE SET note=excluded.note", params![r.gate_id, note])?;
            }
            let updated: GateRecord = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![r.gate_id], gate_from_row)?;
            let choice_label = g
                .choices
                .iter()
                .find(|c| c.id == r.choice)
                .map(|c| c.label.trim())
                .filter(|lbl| !lbl.is_empty());
            let mut ev_payload = json!({
                "gateId": updated.id,
                "choice": updated.choice,
                "revision": updated.revision
            });
            if let Some(lbl) = choice_label {
                ev_payload["choiceLabel"] = json!(lbl);
            }
            let ev_tx = emit_event_tx(&tx, updated.task_id.as_deref(), None, "gate_resolved", ev_payload)?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok((updated, true))
        }).await
    }

    pub(crate) async fn cancel_gate_from_driver(
        &self,
        gate_id: &str,
    ) -> RpcResult<Option<GateRecord>> {
        let gid = gate_id.to_string();
        self.tx(move |conn, hub| -> anyhow::Result<Option<GateRecord>> {
            let tx = conn.transaction()?;
            let changed = tx.execute("UPDATE gates SET status='cancelled', revision=revision+1, resolved_at=? WHERE id=? AND status='open'", params![now_ms(), gid])?;
            if changed == 0 {
                tx.commit()?;
                return Ok(None);
            }
            let g: GateRecord = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![gid], gate_from_row)?;
            let ev = emit_event_tx(&tx, g.task_id.as_deref(), None, "gate_cancelled", json!({ "gateId": g.id, "revision": g.revision }))?;
            tx.commit()?;
            hub.publish_event(ev);
            Ok(Some(g))
        }).await
    }

    pub(crate) async fn get_gate_note(&self, gate_id: &str) -> Option<String> {
        let gid = gate_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Option<String>> {
                let s: Option<String> = conn
                    .query_row(
                        "SELECT note FROM gate_notes WHERE gate_id=?",
                        params![gid],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(s)
            })
            .await
            .ok()
            .flatten()
    }

    pub async fn get_gate(&self, gate_id: &str) -> RpcResult<Option<GateRecord>> {
        let gid = gate_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Option<GateRecord>> {
                Ok(conn
                    .query_row(
                        &format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS),
                        params![gid],
                        gate_from_row,
                    )
                    .optional()?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub(crate) async fn get_gate_context(&self, gate_id: &str) -> Value {
        let gid = gate_id.to_string();
        let s = self
            .db
            .read(move |conn| -> anyhow::Result<String> {
                Ok(conn
                    .query_row(
                        "SELECT context_json FROM gates WHERE id=?",
                        params![gid],
                        |r| r.get(0),
                    )
                    .unwrap_or_else(|_| "{}".into()))
            })
            .await
            .unwrap_or_else(|_| "{}".into());
        serde_json::from_str(&s).unwrap_or_else(|_| json!({}))
    }

    pub async fn list_gates(
        &self,
        status: Option<String>,
        task_id: Option<String>,
        limit: i64,
    ) -> RpcResult<Vec<GateRecord>> {
        let lim = limit.clamp(1, 500);
        self.db
            .read(move |conn| -> anyhow::Result<Vec<GateRecord>> {
                Ok(list_gates_conn(
                    conn,
                    status.as_deref(),
                    task_id.as_deref(),
                    lim,
                )?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn enqueue_steer(&self, task_id: &str, text: &str, mode: &str) -> RpcResult<String> {
        self.enqueue_steer_with_attachments(task_id, text, mode, &[])
            .await
    }

    pub async fn enqueue_steer_with_attachments(
        &self,
        task_id: &str,
        text: &str,
        mode: &str,
        attachments: &[PromptAttachment],
    ) -> RpcResult<String> {
        let tid = task_id.to_string();
        let tx_text = truncate_chars(text, 32768);
        let m = mode.to_string();
        let att_json = serde_json::to_string(attachments).unwrap_or_else(|_| "[]".to_string());
        self.db.run(move |conn| -> anyhow::Result<String> {
            let id = new_id("st");
            conn.execute(
                "INSERT INTO steer_items(id,task_id,text,mode,status,created_at,attachments_json) VALUES (?,?,?,?, 'queued', ?, ?)",
                params![id, tid, tx_text, m, now_ms(), att_json],
            )?;
            Ok(id)
        }).await.map_err(RpcError::internal)
    }

    #[cfg(test)]
    pub(crate) async fn drain_queued_steer(
        &self,
        task_id: &str,
        limit: i64,
    ) -> RpcResult<Vec<(String, String)>> {
        let items = self.drain_queued_steer_items(task_id, limit).await?;
        Ok(items.into_iter().map(|i| (i.id, i.text)).collect())
    }

    pub async fn drain_queued_steer_items(
        &self,
        task_id: &str,
        limit: i64,
    ) -> RpcResult<Vec<QueuedSteerItem>> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<QueuedSteerItem>> {
            let tx = conn.transaction()?;
            let mut items = Vec::new();
            {
                let mut stmt = tx.prepare("SELECT id,text,attachments_json FROM steer_items WHERE task_id=? AND status='queued' ORDER BY created_at ASC, rowid ASC LIMIT ?")?;
                let rows = stmt.query_map(params![tid, limit], |r| {
                    let id: String = r.get(0)?;
                    let text: String = r.get(1)?;
                    let att_json: String = r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "[]".into());
                    let attachments: Vec<PromptAttachment> = serde_json::from_str(&att_json).unwrap_or_default();
                    Ok(QueuedSteerItem { id, text, attachments })
                })?;
                for r in rows { items.push(r?); }
            }
            for item in &items {
                tx.execute("UPDATE steer_items SET status='consumed', consumed_at=? WHERE id=?", params![now_ms(), item.id])?;
            }
            tx.commit()?;
            Ok(items)
        }).await.map_err(RpcError::internal)
    }

    /// Read-only view of queued steer items. Items stay 'queued' until explicitly acknowledged via
    /// consume_steer_ids, so a workflow tick that does not start any agent node never drops user directives.
    #[cfg(test)]
    pub(crate) async fn peek_queued_steer(
        &self,
        task_id: &str,
        limit: i64,
    ) -> Vec<(String, String)> {
        self.peek_queued_steer_items(task_id, limit)
            .await
            .into_iter()
            .map(|i| (i.id, i.text))
            .collect()
    }

    pub async fn peek_queued_steer_items(&self, task_id: &str, limit: i64) -> Vec<QueuedSteerItem> {
        let tid = task_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<Vec<QueuedSteerItem>> {
            let mut stmt = conn.prepare("SELECT id,text,attachments_json FROM steer_items WHERE task_id=?1 AND status='queued' ORDER BY created_at ASC, rowid ASC LIMIT ?2")?;
            let rows = stmt.query_map(params![tid, limit.clamp(1, 200)], |r| {
                let id: String = r.get(0)?;
                let text: String = r.get(1)?;
                let att_json: String = r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "[]".into());
                let attachments: Vec<PromptAttachment> = serde_json::from_str(&att_json).unwrap_or_default();
                Ok(QueuedSteerItem { id, text, attachments })
            })?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub(crate) async fn consume_steer_ids(&self, ids: &[String]) -> RpcResult<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let ids_c = ids.to_vec();
        self.db.run(move |conn| -> anyhow::Result<usize> {
            let now = now_ms();
            let mut n = 0usize;
            for id in &ids_c {
                n += conn.execute("UPDATE steer_items SET status='consumed', consumed_at=?1 WHERE id=?2 AND status='queued'", params![now, id])?;
            }
            Ok(n)
        }).await.map_err(RpcError::internal)
    }

    pub(crate) async fn mark_gates_consumed(&self, ids: &[String]) -> RpcResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let ids_c = ids.to_vec();
        self.db
            .run(move |conn| -> anyhow::Result<()> {
                let now = now_ms();
                for id in &ids_c {
                    conn.execute(
                        "UPDATE gates SET consumed_at=?1 WHERE id=?2 AND consumed_at IS NULL",
                        params![now, id],
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(RpcError::internal)
    }

    pub(crate) async fn list_unconsumed_resolved_gates(
        &self,
        task_id: &str,
        kinds: &[&str],
    ) -> Vec<(GateRecord, Value)> {
        if kinds.is_empty() {
            return Vec::new();
        }
        let tid = task_id.to_string();
        let ks: Vec<String> = kinds.iter().map(|s| s.to_string()).collect();
        self.db.read(move |conn| -> anyhow::Result<Vec<(GateRecord, Value)>> {
            let placeholders: Vec<String> = (1..=ks.len()).map(|i| format!("?{}", i + 1)).collect();
            let sql = format!(
                "SELECT id, task_id, kind, status, title, summary, risk_class, action_digest, choices_json, recommended, revision, choice, created_at, resolved_at, context_json \
                 FROM gates WHERE task_id=?1 AND status='resolved' AND consumed_at IS NULL AND kind IN ({}) ORDER BY resolved_at ASC, created_at ASC, rowid ASC LIMIT 100",
                placeholders.join(",")
            );
            let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::with_capacity(ks.len() + 1);
            binds.push(Box::new(tid));
            for k in &ks { binds.push(Box::new(k.clone())); }
            let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(refs.as_slice(), |r| {
                let kind: String = r.get(2)?;
                let cj: String = r.get(8)?;
                let cx: String = r.get(14)?;
                let (is_secret, prefill, multiline) = extract_input_gate_metadata(&kind, &cx);
                Ok((GateRecord {
                    id: r.get(0)?, task_id: r.get(1)?, kind, status: r.get(3)?, title: r.get(4)?,
                    summary: r.get(5)?, risk_class: r.get(6)?, action_digest: r.get(7)?,
                    choices: serde_json::from_str(&cj).unwrap_or_default(), recommended: r.get(9)?,
                    revision: r.get(10)?, choice: r.get(11)?, created_at: r.get(12)?, resolved_at: r.get(13)?,
                    is_secret, prefill, multiline,
                }, serde_json::from_str::<Value>(&cx).unwrap_or_else(|_| json!({}))))
            })?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn open_workflow_gate_node_ids(
        &self,
        task_id: &str,
    ) -> std::collections::HashSet<String> {
        let tid = task_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<std::collections::HashSet<String>> {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT json_extract(context_json, '$.nodeId') FROM gates WHERE task_id=?1 AND status='open' AND kind IN ('workflow_node_failed','workflow_approval')"
            )?;
            let rows = stmt.query_map(params![tid], |r| r.get::<_, Option<String>>(0))?;
            let mut out = std::collections::HashSet::new();
            for r in rows.flatten().flatten() { out.insert(r); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) async fn has_open_gates(&self, task_id: &str) -> bool {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<bool> {
                Ok(conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM gates WHERE task_id=?1 AND status='open')",
                    params![tid],
                    |r| r.get::<_, i64>(0),
                )? != 0)
            })
            .await
            .unwrap_or(false)
    }

    pub(crate) async fn last_workflow_budget_gate_base(&self, task_id: &str) -> Option<f64> {
        let tid = task_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<Option<f64>> {
            let cx: Option<String> = conn.query_row(
                "SELECT context_json FROM gates WHERE task_id=?1 AND kind='budget' AND json_extract(context_json, '$.workflowBudget')=1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                params![tid], |r| r.get(0),
            ).optional()?;
            Ok(cx.and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v.get("budgetBase").and_then(Value::as_f64)))
        }).await.ok().flatten()
    }

    pub(crate) async fn cancel_open_workflow_gates(
        &self,
        task_id: &str,
        reason: &str,
    ) -> RpcResult<usize> {
        let tid = task_id.to_string();
        let rsn = truncate_chars(reason, 300).to_string();
        self.tx(move |conn, hub| -> anyhow::Result<usize> {
            let tx = conn.transaction()?;
            let ids: Vec<String> = {
                let mut stmt = tx.prepare("SELECT id FROM gates WHERE task_id=?1 AND status='open' AND kind IN ('workflow_node_failed','workflow_approval','budget')")?;
                let rs = stmt.query_map(params![tid], |r| r.get::<_, String>(0))?;
                rs.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let now = now_ms();
            for gid in &ids {
                let changed = tx.execute("UPDATE gates SET status='cancelled', revision=revision+1, resolved_at=?1 WHERE id=?2 AND status='open'", params![now, gid])?;
                if changed > 0 {
                    let ev = emit_event_tx(&tx, Some(&tid), None, "gate_cancelled", json!({ "gateId": gid, "reason": rsn }))?;
                    hub.publish_event(ev);
                }
            }
            tx.commit()?;
            Ok(ids.len())
        }).await
    }

    #[cfg(test)]
    pub(crate) async fn queued_steer_count(&self, task_id: &str) -> i64 {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<i64> { Ok(queued_steer_count_conn(conn, &tid)) })
            .await
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{test_launch_req, test_store};

    fn allow_deny_choices() -> Vec<GateChoice> {
        vec![
            GateChoice {
                id: "allow".into(),
                label: "Allow".into(),
                rule_prefixes: Vec::new(),
            },
            GateChoice {
                id: "deny".into(),
                label: "Deny".into(),
                rule_prefixes: Vec::new(),
            },
        ]
    }

    #[tokio::test]
    async fn create_and_resolve_gate_enforces_revision_digest_choice_and_idempotency() {
        let (dir, store) = test_store().await;
        let (task, _) = store
            .create_task(&test_launch_req("gate test", dir.path()), "autonomy")
            .await
            .unwrap();
        store
            .transition_task_status(&task.id, workstation_domain::TaskStatus::Running, None)
            .await
            .unwrap();

        let (g1, dedup1) = store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Run deploy?",
                "Needs approval",
                "high",
                &json!({ "cmd": "deploy" }),
                allow_deny_choices(),
                Some("allow".into()),
                json!({ "nodeId": "n1" }),
                Some("gate-idem-1".into()),
            )
            .await
            .unwrap();
        assert!(!dedup1);
        assert_eq!(g1.status, "open");
        assert!(store.has_open_gates(&task.id).await);

        let updated_task = store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated_task.status, "waiting_gate");

        // Idempotent creation returns the same gate.
        let (g1_again, dedup2) = store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Run deploy?",
                "Needs approval",
                "high",
                &json!({ "cmd": "deploy" }),
                allow_deny_choices(),
                Some("allow".into()),
                json!({}),
                Some("gate-idem-1".into()),
            )
            .await
            .unwrap();
        assert!(dedup2);
        assert_eq!(g1.id, g1_again.id);

        // Wrong revision -> VERSION_CONFLICT
        let err = store
            .resolve_gate(&GateResolveRequest {
                gate_id: g1.id.clone(),
                choice: "allow".into(),
                expected_revision: Some(g1.revision + 5),
                action_digest: None,
                note: None,
                idempotency_key: None,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, "VERSION_CONFLICT");

        // Wrong action_digest -> VERSION_CONFLICT
        let err = store
            .resolve_gate(&GateResolveRequest {
                gate_id: g1.id.clone(),
                choice: "allow".into(),
                expected_revision: Some(g1.revision),
                action_digest: Some("wrong-digest".into()),
                note: None,
                idempotency_key: None,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, "VERSION_CONFLICT");

        // Disallowed choice -> INVALID_INPUT
        let err = store
            .resolve_gate(&GateResolveRequest {
                gate_id: g1.id.clone(),
                choice: "invalid_option".into(),
                expected_revision: Some(g1.revision),
                action_digest: Some(g1.action_digest.clone()),
                note: None,
                idempotency_key: None,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        // Happy path resolution
        let (resolved, transitioned) = store
            .resolve_gate_with_transition(&GateResolveRequest {
                gate_id: g1.id.clone(),
                choice: "allow".into(),
                expected_revision: Some(g1.revision),
                action_digest: Some(g1.action_digest.clone()),
                note: Some("looks safe".into()),
                idempotency_key: None,
            })
            .await
            .unwrap();
        assert!(transitioned);
        assert_eq!(resolved.status, "resolved");
        assert_eq!(resolved.choice.as_deref(), Some("allow"));
        assert_eq!(
            store.get_gate_note(&g1.id).await.as_deref(),
            Some("looks safe")
        );

        // Re-resolving with same choice is idempotent (transitioned = false)
        let (_, transitioned_again) = store
            .resolve_gate_with_transition(&GateResolveRequest {
                gate_id: g1.id.clone(),
                choice: "allow".into(),
                expected_revision: None,
                action_digest: None,
                note: None,
                idempotency_key: None,
            })
            .await
            .unwrap();
        assert!(!transitioned_again);

        // Re-resolving with conflicting choice -> GATE_ALREADY_RESOLVED
        let err = store
            .resolve_gate(&GateResolveRequest {
                gate_id: g1.id.clone(),
                choice: "deny".into(),
                expected_revision: None,
                action_digest: None,
                note: None,
                idempotency_key: None,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, "GATE_ALREADY_RESOLVED");
    }

    #[tokio::test]
    async fn secret_input_gate_omits_note_and_cancel_and_steer_queue_work() {
        let (dir, store) = test_store().await;
        let (task, _) = store
            .create_task(&test_launch_req("secret gate", dir.path()), "autonomy")
            .await
            .unwrap();

        let (secret_gate, _) = store
            .create_gate(
                Some(task.id.clone()),
                "input_request",
                "API Token",
                "Enter token",
                "high",
                &json!({ "kind": "secret" }),
                vec![GateChoice {
                    id: "submit".into(),
                    label: "Submit".into(),
                    rule_prefixes: Vec::new(),
                }],
                None,
                json!({ "isSecret": true, "prefill": "should-hide" }),
                None,
            )
            .await
            .unwrap();
        assert_eq!(secret_gate.is_secret, Some(true));
        assert_eq!(secret_gate.prefill, None);

        store
            .resolve_gate(&GateResolveRequest {
                gate_id: secret_gate.id.clone(),
                choice: "submit".into(),
                expected_revision: None,
                action_digest: None,
                note: Some("super-secret-value".into()),
                idempotency_key: None,
            })
            .await
            .unwrap();
        assert_eq!(store.get_gate_note(&secret_gate.id).await, None);

        let (wf_gate, _) = store
            .create_gate(
                Some(task.id.clone()),
                "workflow_approval",
                "Approve step",
                "Continue?",
                "medium",
                &json!({ "step": "deploy" }),
                allow_deny_choices(),
                None,
                json!({ "nodeId": "deploy_node" }),
                None,
            )
            .await
            .unwrap();
        assert!(
            store
                .open_workflow_gate_node_ids(&task.id)
                .await
                .contains("deploy_node")
        );
        let cancelled = store
            .cancel_open_workflow_gates(&task.id, "superseded")
            .await
            .unwrap();
        assert_eq!(cancelled, 1);
        assert_eq!(
            store.get_gate(&wf_gate.id).await.unwrap().unwrap().status,
            "cancelled"
        );

        let s1 = store
            .enqueue_steer(&task.id, "first steer", "queue")
            .await
            .unwrap();
        let s2 = store
            .enqueue_steer(&task.id, "second steer", "queue")
            .await
            .unwrap();
        assert_eq!(store.queued_steer_count(&task.id).await, 2);
        let peeked = store.peek_queued_steer(&task.id, 10).await;
        assert_eq!(peeked.len(), 2);
        assert_eq!(store.consume_steer_ids(&[s1]).await.unwrap(), 1);
        let drained = store.drain_queued_steer(&task.id, 10).await.unwrap();
        assert_eq!(drained, vec![(s2, "second steer".to_string())]);
        assert_eq!(store.queued_steer_count(&task.id).await, 0);
    }

    #[tokio::test]
    async fn cancel_gate_from_driver_updates_db_emits_event_and_is_idempotent() {
        let (dir, store) = test_store().await;
        let (task, _) = store
            .create_task(
                &test_launch_req("driver cancel gate", dir.path()),
                "autonomy",
            )
            .await
            .unwrap();
        let (gate, _) = store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Run build?",
                "Approve build",
                "medium",
                &json!({ "cmd": "cargo build" }),
                allow_deny_choices(),
                Some("allow".into()),
                json!({ "nodeId": "n-build", "attempt": 1 }),
                None,
            )
            .await
            .unwrap();

        let mut ev_rx = store.hub.event_tx.subscribe();
        let cancelled = store
            .cancel_gate_from_driver(&gate.id)
            .await
            .unwrap()
            .expect("open gate should be cancelled");
        assert_eq!(cancelled.id, gate.id);
        assert_eq!(cancelled.status, "cancelled");
        assert_eq!(cancelled.revision, gate.revision + 1);
        assert!(cancelled.resolved_at.is_some());

        // Persisted in SQLite
        let persisted = store.get_gate(&gate.id).await.unwrap().unwrap();
        assert_eq!(persisted.status, "cancelled");
        assert_eq!(persisted.revision, gate.revision + 1);

        // Published to Hub
        let ev = ev_rx.try_recv().expect("expected gate_cancelled event");
        assert_eq!(ev.kind, "gate_cancelled");
        assert_eq!(ev.task_id.as_deref(), Some(task.id.as_str()));
        assert_eq!(ev.payload["gateId"], json!(gate.id));
        assert_eq!(ev.payload["revision"], json!(cancelled.revision));

        // Cancelling again or cancelling missing gate returns Ok(None) and emits no event
        assert!(
            store
                .cancel_gate_from_driver(&gate.id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .cancel_gate_from_driver("gate_nonexistent")
                .await
                .unwrap()
                .is_none()
        );
        assert!(ev_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn get_gate_context_mark_consumed_and_list_unconsumed_resolved_gates() {
        let (dir, store) = test_store().await;
        let (task_a, _) = store
            .create_task(&test_launch_req("task a", dir.path()), "autonomy")
            .await
            .unwrap();
        let (task_b, _) = store
            .create_task(&test_launch_req("task b", dir.path()), "autonomy")
            .await
            .unwrap();

        let ctx_1 = json!({ "nodeId": "n1", "reason": "approval" });
        let (g1, _) = store
            .create_gate(
                Some(task_a.id.clone()),
                "workflow_approval",
                "Approve n1",
                "Proceed?",
                "medium",
                &json!({ "node": "n1" }),
                allow_deny_choices(),
                None,
                ctx_1.clone(),
                None,
            )
            .await
            .unwrap();
        let ctx_2 = json!({ "nodeId": "n2", "prefill": "default-val", "multiline": true });
        let (g2, _) = store
            .create_gate(
                Some(task_a.id.clone()),
                "input_request",
                "Provide input",
                "Enter value",
                "low",
                &json!({ "node": "n2" }),
                vec![GateChoice {
                    id: "submit".into(),
                    label: "Submit".into(),
                    rule_prefixes: Vec::new(),
                }],
                None,
                ctx_2.clone(),
                None,
            )
            .await
            .unwrap();
        let (g_other_kind, _) = store
            .create_gate(
                Some(task_a.id.clone()),
                "permission",
                "Other kind",
                "Perm",
                "low",
                &json!({}),
                allow_deny_choices(),
                None,
                json!({ "ignored": true }),
                None,
            )
            .await
            .unwrap();
        let (_g_open, _) = store
            .create_gate(
                Some(task_a.id.clone()),
                "workflow_approval",
                "Still open",
                "Open",
                "low",
                &json!({}),
                allow_deny_choices(),
                None,
                json!({ "nodeId": "open" }),
                None,
            )
            .await
            .unwrap();
        let (g_task_b, _) = store
            .create_gate(
                Some(task_b.id.clone()),
                "workflow_approval",
                "Task B gate",
                "Other task",
                "low",
                &json!({}),
                allow_deny_choices(),
                None,
                json!({ "nodeId": "b1" }),
                None,
            )
            .await
            .unwrap();

        // get_gate_context returns stored JSON and defaults to {} for unknown ID
        assert_eq!(store.get_gate_context(&g1.id).await, ctx_1);
        assert_eq!(store.get_gate_context("gate_missing").await, json!({}));

        // Resolve g1, g2, g_other_kind, and g_task_b
        for (gid, choice) in [
            (&g1.id, "allow"),
            (&g2.id, "submit"),
            (&g_other_kind.id, "allow"),
            (&g_task_b.id, "allow"),
        ] {
            store
                .resolve_gate(&GateResolveRequest {
                    gate_id: gid.clone(),
                    choice: choice.into(),
                    expected_revision: None,
                    action_digest: None,
                    note: None,
                    idempotency_key: None,
                })
                .await
                .unwrap();
        }

        // Empty kinds -> empty vec
        assert!(
            store
                .list_unconsumed_resolved_gates(&task_a.id, &[])
                .await
                .is_empty()
        );

        // Multi-kind IN query returns only resolved, unconsumed gates for task_a matching kinds
        let unconsumed = store
            .list_unconsumed_resolved_gates(&task_a.id, &["workflow_approval", "input_request"])
            .await;
        assert_eq!(unconsumed.len(), 2);
        assert_eq!(unconsumed[0].0.id, g1.id);
        assert_eq!(unconsumed[0].1, ctx_1);
        assert_eq!(unconsumed[1].0.id, g2.id);
        assert_eq!(unconsumed[1].1, ctx_2);
        assert_eq!(unconsumed[1].0.prefill.as_deref(), Some("default-val"));
        assert_eq!(unconsumed[1].0.multiline, Some(true));

        // mark_gates_consumed with empty slice is a no-op
        store.mark_gates_consumed(&[]).await.unwrap();
        assert_eq!(
            store
                .list_unconsumed_resolved_gates(&task_a.id, &["workflow_approval", "input_request"])
                .await
                .len(),
            2
        );

        // Mark g1 consumed -> only g2 remains
        store
            .mark_gates_consumed(std::slice::from_ref(&g1.id))
            .await
            .unwrap();
        let remaining = store
            .list_unconsumed_resolved_gates(&task_a.id, &["workflow_approval", "input_request"])
            .await;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].0.id, g2.id);

        // Re-marking g1 and marking g2 leaves none
        store
            .mark_gates_consumed(&[g1.id.clone(), g2.id.clone()])
            .await
            .unwrap();
        assert!(
            store
                .list_unconsumed_resolved_gates(&task_a.id, &["workflow_approval", "input_request"])
                .await
                .is_empty()
        );
    }

    #[tokio::test]
    async fn last_workflow_budget_gate_base_filters_by_kind_and_workflow_budget_flag() {
        let (dir, store) = test_store().await;
        let (task, _) = store
            .create_task(&test_launch_req("budget gate", dir.path()), "workflow")
            .await
            .unwrap();

        assert_eq!(store.last_workflow_budget_gate_base(&task.id).await, None);

        // Non-workflow budget gate is ignored
        store
            .create_gate(
                Some(task.id.clone()),
                "budget",
                "Task budget",
                "Limit reached",
                "medium",
                &json!({}),
                allow_deny_choices(),
                None,
                json!({ "workflowBudget": false, "budgetBase": 5.0 }),
                None,
            )
            .await
            .unwrap();
        assert_eq!(store.last_workflow_budget_gate_base(&task.id).await, None);

        // Non-budget gate with workflowBudget=true is ignored
        store
            .create_gate(
                Some(task.id.clone()),
                "workflow_approval",
                "Approval",
                "Check",
                "medium",
                &json!({}),
                allow_deny_choices(),
                None,
                json!({ "workflowBudget": true, "budgetBase": 99.0 }),
                None,
            )
            .await
            .unwrap();
        assert_eq!(store.last_workflow_budget_gate_base(&task.id).await, None);

        // First workflow budget gate
        store
            .create_gate(
                Some(task.id.clone()),
                "budget",
                "Workflow budget 1",
                "Limit 1",
                "medium",
                &json!({}),
                allow_deny_choices(),
                None,
                json!({ "workflowBudget": true, "budgetBase": 10.5 }),
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            store.last_workflow_budget_gate_base(&task.id).await,
            Some(10.5)
        );

        // Newer workflow budget gate supersedes the earlier base
        store
            .create_gate(
                Some(task.id.clone()),
                "budget",
                "Workflow budget 2",
                "Limit 2",
                "medium",
                &json!({}),
                allow_deny_choices(),
                None,
                json!({ "workflowBudget": true, "budgetBase": 25.75 }),
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            store.last_workflow_budget_gate_base(&task.id).await,
            Some(25.75)
        );
    }
}
