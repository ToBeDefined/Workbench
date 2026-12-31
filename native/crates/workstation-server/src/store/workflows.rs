use super::{GATE_COLS, Store, gate_from_row};
use crate::types::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

impl Store {
    pub async fn child_runtime_map(
        &self,
        parent_id: &str,
    ) -> std::collections::HashMap<String, (String, i64)> {
        let p = parent_id.to_string();
        self.db
            .read(
                move |conn| -> anyhow::Result<std::collections::HashMap<String, (String, i64)>> {
                    Ok(child_runtime_map_conn(conn, &p)?)
                },
            )
            .await
            .unwrap_or_default()
    }

    pub async fn set_task_mobile_spec(&self, task_id: &str, spec_json: &str) -> RpcResult<()> {
        let tid = task_id.to_string();
        let js = truncate_chars(spec_json, 128 * 1024).to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO task_specs(task_id, mobile_spec_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET mobile_spec_json=excluded.mobile_spec_json, updated_at=excluded.updated_at", params![tid, js, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_task_mobile_spec(
        &self,
        task_id: &str,
    ) -> Option<crate::mobile::MobileVerifySpec> {
        let tid = task_id.to_string();
        let row: Option<String> = self
            .db
            .read(move |conn| -> anyhow::Result<Option<String>> {
                Ok(conn
                    .query_row(
                        "SELECT mobile_spec_json FROM task_specs WHERE task_id=?1",
                        params![tid],
                        |r| r.get(0),
                    )
                    .optional()?)
            })
            .await
            .ok()
            .flatten();
        row.and_then(|s| serde_json::from_str(&s).ok())
    }

    pub async fn set_task_workflow_spec(&self, task_id: &str, spec_json: &str) -> RpcResult<()> {
        let tid = task_id.to_string();
        let js = truncate_chars(spec_json, 256 * 1024).to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO task_specs(task_id, workflow_spec_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET workflow_spec_json=excluded.workflow_spec_json, updated_at=excluded.updated_at", params![tid, js, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_workflow_spec(&self, task_id: &str) -> Option<Value> {
        let tid = task_id.to_string();
        let row: Option<String> = self
            .db
            .read(move |conn| -> anyhow::Result<Option<String>> {
                Ok(conn
                    .query_row(
                        "SELECT workflow_spec_json FROM task_specs WHERE task_id=?1",
                        params![tid],
                        |r| r.get(0),
                    )
                    .optional()?)
            })
            .await
            .ok()
            .flatten();
        row.and_then(|s| serde_json::from_str(&s).ok())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_mobile_run(
        &self,
        id: &str,
        task_id: &str,
        platform: &str,
        device_id: &str,
        status: &str,
        summary: &str,
        evidence: &Value,
    ) -> RpcResult<()> {
        let (id_c, tid_c, p_c, d_c, st_c, sm_c, ej_c) = (
            id.to_string(),
            task_id.to_string(),
            platform.to_string(),
            device_id.to_string(),
            status.to_string(),
            truncate_chars(summary, 4000).to_string(),
            evidence.to_string(),
        );
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO mobile_runs(id, task_id, platform, device_id, status, summary, evidence_json, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![id_c, tid_c, p_c, d_c, st_c, sm_c, ej_c, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_mobile_runs(&self, task_id: Option<String>, limit: i64) -> Vec<Value> {
        let lim = limit.clamp(1, 100);
        self.db
            .read(move |conn| -> anyhow::Result<Vec<Value>> {
                Ok(list_mobile_runs_conn(conn, task_id.as_deref(), lim)?)
            })
            .await
            .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_workflow_node(
        &self,
        parent_id: &str,
        node_id: &str,
        title: &str,
        kind: &str,
        status: &str,
        child_task_id: Option<&str>,
        summary: &str,
        attempt: Option<i64>,
    ) -> RpcResult<()> {
        let (p, n, t, k, s, ct, sm, at) = (
            parent_id.to_string(),
            node_id.to_string(),
            truncate_chars(title, 300).to_string(),
            kind.to_string(),
            status.to_string(),
            child_task_id.map(|s| s.to_string()),
            truncate_chars(summary, 4000).to_string(),
            attempt,
        );
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute(
                "INSERT INTO workflow_nodes(parent_task_id, node_id, title, kind, status, child_task_id, attempt, summary, updated_at) VALUES(?1,?2,?3,?4,?5,?6,COALESCE(?7,0),?8,?9) \
                 ON CONFLICT(parent_task_id, node_id) DO UPDATE SET title=excluded.title, kind=excluded.kind, status=excluded.status, child_task_id=COALESCE(excluded.child_task_id, child_task_id), attempt=COALESCE(?7, attempt), summary=excluded.summary, updated_at=excluded.updated_at",
                params![p, n, t, k, s, ct, at, sm, now_ms()],
            )?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_workflow_nodes(&self, parent_id: &str) -> Vec<Value> {
        let p = parent_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Vec<Value>> { Ok(list_wfn_conn(conn, &p)) })
            .await
            .unwrap_or_default()
    }

    pub async fn list_child_open_gates(&self, parent_id: &str) -> Vec<GateRecord> {
        let p = parent_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Vec<GateRecord>> {
                Ok(list_child_open_gates_conn(conn, &p)?)
            })
            .await
            .unwrap_or_default()
    }

    pub async fn sum_child_spent(&self, parent_id: &str) -> f64 {
        let p = parent_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<f64> {
                Ok(conn
                    .query_row(
                        "SELECT COALESCE(SUM(spent_usd), 0) FROM tasks WHERE parent_task_id=?1",
                        params![p],
                        |r| r.get(0),
                    )
                    .unwrap_or(0.0))
            })
            .await
            .unwrap_or(0.0)
    }

    pub async fn list_child_paused_tasks(&self, parent_id: &str) -> Vec<String> {
        let p = parent_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<Vec<String>> {
            let mut stmt = conn.prepare("SELECT id FROM tasks WHERE parent_task_id=?1 AND status IN ('paused','waiting_gate') LIMIT 100")?;
            let rs = stmt.query_map(params![p], |r| r.get::<_, String>(0))?;
            Ok(rs.flatten().collect())
        }).await.unwrap_or_default()
    }

    pub async fn get_workflow_graph_version(&self, task_id: &str) -> i64 {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<i64> {
                Ok(conn
                    .query_row(
                        "SELECT workflow_graph_version FROM tasks WHERE id=?",
                        params![tid],
                        |r| r.get(0),
                    )
                    .unwrap_or(1))
            })
            .await
            .unwrap_or(1)
    }

    pub async fn save_workflow_layout(&self, task_id: &str, layout: &Value) -> RpcResult<i64> {
        let tid = task_id.to_string();
        let js = truncate_chars(&layout.to_string(), 256 * 1024).to_string();
        self.db.run(move |conn| -> anyhow::Result<i64> {
            let now = now_ms();
            conn.execute(
                "INSERT INTO task_specs(task_id, layout_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET layout_json=excluded.layout_json, updated_at=excluded.updated_at",
                params![tid, js, now],
            )?;
            Ok(now)
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_workflow_layout_and_origin(
        &self,
        task_id: &str,
    ) -> (Value, Option<String>, Option<i64>) {
        let tid = task_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<(Value, Option<String>, Option<i64>)> {
            let row: Option<(Option<String>, Option<String>, Option<i64>)> = conn.query_row(
                "SELECT layout_json, source_template_id, source_template_version FROM task_specs WHERE task_id=?1",
                params![tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?;
            Ok(match row {
                Some((lj, sid, sver)) => (lj.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({})), sid, sver),
                None => (json!({}), None, None),
            })
        }).await.unwrap_or_else(|_| (json!({}), None, None))
    }

    pub async fn set_task_workflow_origin_and_layout(
        &self,
        task_id: &str,
        template_id: Option<&str>,
        template_version: Option<i64>,
        layout: Option<&Value>,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        let sid = template_id.map(|s| truncate_chars(s, 80).to_string());
        let lj = layout.map(|l| truncate_chars(&l.to_string(), 256 * 1024).to_string());
        self.db.run(move |conn| -> anyhow::Result<()> {
            let now = now_ms();
            conn.execute(
                "INSERT INTO task_specs(task_id, source_template_id, source_template_version, layout_json, updated_at) VALUES(?1,?2,?3,COALESCE(?4,'{}'),?5) \
                 ON CONFLICT(task_id) DO UPDATE SET source_template_id=excluded.source_template_id, source_template_version=excluded.source_template_version, layout_json=CASE WHEN ?4 IS NOT NULL THEN excluded.layout_json ELSE task_specs.layout_json END, updated_at=excluded.updated_at",
                params![tid, sid, template_version, lj, now],
            )?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }
}

pub(super) fn list_mobile_runs_conn(
    conn: &Connection,
    task_id: Option<&str>,
    limit: i64,
) -> rusqlite::Result<Vec<Value>> {
    let lim = limit.clamp(1, 100);
    let mut out = Vec::new();
    if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
        let mut stmt = conn.prepare("SELECT evidence_json FROM mobile_runs WHERE task_id=?1 ORDER BY created_at DESC, id DESC LIMIT ?2")?;
        let rows = stmt.query_map(params![tid, lim], |r| r.get::<_, String>(0))?;
        for r in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<Value>(&r) {
                out.push(v);
            }
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT evidence_json FROM mobile_runs ORDER BY created_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![lim], |r| r.get::<_, String>(0))?;
        for r in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<Value>(&r) {
                out.push(v);
            }
        }
    }
    Ok(out)
}

pub(super) fn list_child_open_gates_conn(
    conn: &Connection,
    parent_id: &str,
) -> rusqlite::Result<Vec<GateRecord>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM gates WHERE status='open' AND task_id IN (SELECT id FROM tasks WHERE parent_task_id=?1) ORDER BY created_at ASC, id ASC LIMIT 200",
        GATE_COLS
    ))?;
    let rows = stmt.query_map(params![parent_id], gate_from_row)?;
    let mut out = Vec::new();
    for r in rows.flatten() {
        out.push(r);
    }
    Ok(out)
}

pub(super) struct WorkflowTaskSpecsRow {
    pub workflow_spec: Option<Value>,
    pub raw_layout: Value,
    pub source_template_id: Option<String>,
    pub source_template_version: Option<i64>,
    pub has_parent_mobile: bool,
}

pub(super) fn get_workflow_task_specs_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<WorkflowTaskSpecsRow> {
    let row = conn
        .query_row(
            "SELECT workflow_spec_json, layout_json, source_template_id, source_template_version, mobile_spec_json FROM task_specs WHERE task_id=?1",
            params![task_id],
            |r| {
                let wj: Option<String> = r.get(0)?;
                let lj: Option<String> = r.get(1)?;
                let source_template_id: Option<String> = r.get(2)?;
                let source_template_version: Option<i64> = r.get(3)?;
                let mj: Option<String> = r.get(4)?;
                Ok(WorkflowTaskSpecsRow {
                    workflow_spec: wj.and_then(|s| serde_json::from_str(&s).ok()),
                    raw_layout: lj
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_else(|| json!({})),
                    source_template_id,
                    source_template_version,
                    has_parent_mobile: mj
                        .and_then(|s| {
                            serde_json::from_str::<crate::mobile::MobileVerifySpec>(&s).ok()
                        })
                        .is_some(),
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or_else(|| WorkflowTaskSpecsRow {
        workflow_spec: None,
        raw_layout: json!({}),
        source_template_id: None,
        source_template_version: None,
        has_parent_mobile: false,
    }))
}

pub(super) fn get_workflow_spec_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Option<Value>> {
    let row: Option<Option<String>> = conn
        .query_row(
            "SELECT workflow_spec_json FROM task_specs WHERE task_id=?1",
            params![task_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.flatten().and_then(|s| serde_json::from_str(&s).ok()))
}

pub(super) fn get_workflow_graph_version_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<i64> {
    let row: Option<Option<i64>> = conn
        .query_row(
            "SELECT workflow_graph_version FROM tasks WHERE id=?1",
            params![task_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.flatten().unwrap_or(1))
}

pub(super) fn child_runtime_map_conn(
    conn: &Connection,
    parent_id: &str,
) -> rusqlite::Result<std::collections::HashMap<String, (String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.status, (SELECT COUNT(*) FROM gates g WHERE g.task_id=t.id AND g.status='open') FROM tasks t WHERE t.parent_task_id=?1 LIMIT 500",
    )?;
    let rows = stmt.query_map(params![parent_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            (r.get::<_, String>(1)?, r.get::<_, i64>(2)?),
        ))
    })?;
    let mut out = std::collections::HashMap::new();
    for r in rows.flatten() {
        out.insert(r.0, r.1);
    }
    Ok(out)
}

pub(super) fn list_wfn_conn(conn: &Connection, parent_id: &str) -> Vec<Value> {
    let mut stmt = match conn.prepare("SELECT node_id, title, kind, status, child_task_id, attempt, summary, updated_at FROM workflow_nodes WHERE parent_task_id=?1 AND status != 'removed' ORDER BY rowid ASC LIMIT 200") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = stmt.query_map(params![parent_id], |r| {
        let kind: String = r.get(2)?;
        let kl = crate::workflow::node_kind_label(&kind);
        Ok(json!({
            "nodeId": r.get::<_, String>(0)?, "id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?,
            "kind": kind, "kindLabel": kl, "status": r.get::<_, String>(3)?,
            "childTaskId": r.get::<_, Option<String>>(4)?, "attempt": r.get::<_, i64>(5)?,
            "summary": r.get::<_, String>(6)?, "updatedAt": r.get::<_, i64>(7)?,
        }))
    });
    match rows {
        Ok(rs) => rs.flatten().collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{test_launch_req, test_store};

    #[tokio::test]
    async fn specs_mobile_runs_workflow_nodes_and_layout_round_trip() {
        let (dir, store) = test_store().await;
        let (parent, _) = store
            .create_task(&test_launch_req("workflow parent", dir.path()), "workflow")
            .await
            .unwrap();

        let mobile_spec = json!({
            "platform": "ios",
            "appBundleId": "com.example.app",
            "checks": ["launch"]
        });
        store
            .set_task_mobile_spec(&parent.id, &mobile_spec.to_string())
            .await
            .unwrap();
        let loaded_mobile = store.get_task_mobile_spec(&parent.id).await.unwrap();
        assert_eq!(loaded_mobile.platform, "ios");

        let wf_spec = json!({ "name": "CI", "nodes": [] });
        store
            .set_task_workflow_spec(&parent.id, &wf_spec.to_string())
            .await
            .unwrap();
        assert_eq!(
            store.get_workflow_spec(&parent.id).await.unwrap()["name"],
            "CI"
        );

        store
            .insert_mobile_run(
                "mrun-1",
                &parent.id,
                "ios",
                "sim-1",
                "passed",
                "verified",
                &json!({ "id": "mrun-1", "screenshots": [] }),
            )
            .await
            .unwrap();
        let mruns = store.list_mobile_runs(Some(parent.id.clone()), 10).await;
        assert_eq!(mruns.len(), 1);
        assert_eq!(mruns[0]["id"], "mrun-1");

        store
            .upsert_workflow_node(
                &parent.id,
                "n1",
                "Build",
                "agent",
                "running",
                None,
                "starting",
                Some(1),
            )
            .await
            .unwrap();
        store
            .upsert_workflow_node(
                &parent.id,
                "n1",
                "Build",
                "agent",
                "done",
                None,
                "finished",
                Some(1),
            )
            .await
            .unwrap();
        let nodes = store.list_workflow_nodes(&parent.id).await;
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["status"], "done");
        assert_eq!(nodes[0]["summary"], "finished");

        let layout = json!({ "nodes": { "n1": { "x": 10, "y": 20 } } });
        store
            .save_workflow_layout(&parent.id, &layout)
            .await
            .unwrap();
        store
            .set_task_workflow_origin_and_layout(&parent.id, Some("tpl-ci"), Some(2), None)
            .await
            .unwrap();
        let (loaded_layout, tpl_id, tpl_ver) =
            store.get_workflow_layout_and_origin(&parent.id).await;
        assert_eq!(loaded_layout["nodes"]["n1"]["x"], 10);
        assert_eq!(tpl_id.as_deref(), Some("tpl-ci"));
        assert_eq!(tpl_ver, Some(2));
        assert_eq!(store.get_workflow_graph_version(&parent.id).await, 1);
    }

    #[tokio::test]
    async fn child_runtime_map_gates_spent_and_paused_queries_work() {
        let (dir, store) = test_store().await;
        let (parent, _) = store
            .create_task(&test_launch_req("parent", dir.path()), "workflow")
            .await
            .unwrap();

        let mut c1_req = test_launch_req("child 1", dir.path());
        c1_req.parent_task_id = Some(parent.id.clone());
        let (c1, _) = store.create_task(&c1_req, "autonomy").await.unwrap();
        store
            .patch_task(&c1.id, json!({ "status": "paused", "spentUsd": 1.5 }))
            .await
            .unwrap();

        let mut c2_req = test_launch_req("child 2", dir.path());
        c2_req.parent_task_id = Some(parent.id.clone());
        let (c2, _) = store.create_task(&c2_req, "autonomy").await.unwrap();
        store
            .patch_task(&c2.id, json!({ "status": "running", "spentUsd": 2.25 }))
            .await
            .unwrap();
        store
            .create_gate(
                Some(c2.id.clone()),
                "permission",
                "Child gate",
                "Approve",
                "low",
                &json!({}),
                vec![],
                None,
                json!({}),
                None,
            )
            .await
            .unwrap();

        let map = store.child_runtime_map(&parent.id).await;
        assert_eq!(map.get(&c1.id), Some(&("paused".to_string(), 0)));
        assert_eq!(map.get(&c2.id), Some(&("waiting_gate".to_string(), 1)));

        let child_gates = store.list_child_open_gates(&parent.id).await;
        assert_eq!(child_gates.len(), 1);
        assert_eq!(child_gates[0].task_id.as_deref(), Some(c2.id.as_str()));

        let total_spent = store.sum_child_spent(&parent.id).await;
        assert!((total_spent - 3.75).abs() < 1e-6);

        let paused = store.list_child_paused_tasks(&parent.id).await;
        assert_eq!(paused.len(), 2);
    }
}
