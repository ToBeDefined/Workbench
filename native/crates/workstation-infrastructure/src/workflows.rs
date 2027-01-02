mod queries;
mod repo;
mod specs;

pub use queries::{
    WorkflowTaskSpecsRow, child_runtime_map_conn, get_workflow_graph_version_conn,
    get_workflow_spec_conn, get_workflow_task_specs_conn, list_child_open_gates_conn,
    list_mobile_runs_conn, list_wfn_conn,
};
pub use repo::SqliteWorkflowRepo;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::tasks::SqliteTaskRepo;
    use rusqlite::{OptionalExtension, params};
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::Mutex;
    use workstation_application::TaskRepository;
    use workstation_application::{EventBroadcaster, WorkflowRepository};
    use workstation_protocol::{EventEnvelope, LaunchRequest};

    #[derive(Default)]
    struct CaptureBus(Mutex<Vec<EventEnvelope>>);

    impl EventBroadcaster for CaptureBus {
        fn broadcast(&self, event: &EventEnvelope) {
            self.0.lock().unwrap().push(event.clone());
        }
    }

    #[tokio::test]
    async fn complete_workflow_node_ok_prunes_hypotheses_to_200_and_emits_two_events() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("wf.db")).await.unwrap();
        let bus = Arc::new(CaptureBus::default());
        let tasks = SqliteTaskRepo::new(db.clone(), bus.clone());
        let workflows = SqliteWorkflowRepo::new(db.clone(), bus.clone());

        let req: LaunchRequest = serde_json::from_value(json!({
            "goal": "wf complete",
            "cwd": dir.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let (parent, _) = tasks.create_task(req, "workflow".into()).await.unwrap();

        workflows
            .upsert_workflow_node(
                &parent.id,
                "node_build",
                "Build",
                "agent",
                "running",
                Some("child_123".into()),
                "in progress",
                Some(2),
            )
            .await
            .unwrap();

        // Seed 205 hypotheses so completing the node triggers the 200-row pruning query.
        let pid_seed = parent.id.clone();
        db.run(move |conn| -> anyhow::Result<()> {
            for i in 0..205i64 {
                conn.execute(
                    "INSERT INTO hypotheses(id,task_id,statement,status,evidence,created_at,updated_at) VALUES (?,?,?,?,?,?,?)",
                    params![
                        format!("h_old_{:03}", i),
                        pid_seed,
                        format!("stmt {}", i),
                        "supported",
                        "ev",
                        1_000 + i,
                        1_000 + i
                    ],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();

        bus.0.lock().unwrap().clear();
        let rows = workflows
            .complete_workflow_node_ok(
                &parent.id,
                "node_build",
                "Build",
                "agent",
                None,
                "all checks passed",
                2,
            )
            .await
            .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].node_id, "node_build");
        assert_eq!(rows[0].status, "done");
        assert_eq!(rows[0].summary, "all checks passed");
        assert_eq!(rows[0].child_task_id.as_deref(), Some("child_123"));

        let pid_check = parent.id.clone();
        let (hyp_count, wf_hyp_status): (i64, Option<String>) = db
            .read(move |conn| -> anyhow::Result<(i64, Option<String>)> {
                let cnt: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM hypotheses WHERE task_id = ?1",
                    params![pid_check],
                    |r| r.get(0),
                )?;
                let st: Option<String> = conn
                    .query_row(
                        "SELECT status FROM hypotheses WHERE task_id = ?1 AND id = 'wf_node_build'",
                        params![pid_check],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok((cnt, st))
            })
            .await
            .unwrap();
        assert_eq!(hyp_count, 200);
        assert_eq!(wf_hyp_status.as_deref(), Some("supported"));

        let events = bus.0.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, "hypothesis_recorded");
        assert_eq!(events[0].payload["id"], "wf_node_build");
        assert_eq!(events[1].kind, "workflow_node_done");
        assert_eq!(events[1].payload["nodeId"], "node_build");
    }

    #[tokio::test]
    async fn repository_dtos_roundtrip_persisted_json_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("dto-roundtrip.db"))
            .await
            .unwrap();
        let bus = Arc::new(CaptureBus::default());
        let tasks = SqliteTaskRepo::new(db.clone(), bus.clone());
        let workflows = SqliteWorkflowRepo::new(db.clone(), bus);

        let req: LaunchRequest = serde_json::from_value(json!({
            "goal": "dto roundtrip",
            "cwd": dir.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let (parent, _) = tasks.create_task(req, "workflow".into()).await.unwrap();

        let capsule_json = json!({
            "schemaVersion": 1,
            "nested": { "items": [true, null, "x"] },
            "ratio": 1.5
        });
        let cap_id = tasks
            .save_capsule(
                &parent.id,
                "omp-rpc",
                "acp",
                "summary",
                12,
                0,
                workstation_protocol::CapsulePayload::from(capsule_json.clone()),
            )
            .await
            .unwrap();
        let stored_cap: String = db
            .read(move |conn| -> anyhow::Result<String> {
                Ok(conn.query_row(
                    "SELECT capsule_json FROM capsules WHERE id=?1",
                    params![cap_id],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(stored_cap, capsule_json.to_string());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&stored_cap).unwrap(),
            capsule_json
        );

        let spec_raw = "{ \"name\": \"CI\", \"nodes\": [] }";
        workflows
            .set_task_workflow_spec(&parent.id, spec_raw)
            .await
            .unwrap();
        assert_eq!(
            workflows.get_workflow_spec(&parent.id).await.unwrap(),
            Some(spec_raw.to_string())
        );

        let evidence_value = json!({ "id": "mr-1", "screenshots": [] });
        let evidence: workstation_protocol::MobileRunEvidence =
            serde_json::from_value(evidence_value.clone()).unwrap();
        workflows
            .insert_mobile_run("mr-1", &parent.id, "ios", "sim-1", "passed", "ok", evidence)
            .await
            .unwrap();
        let runs = workflows
            .list_mobile_runs(Some(parent.id.clone()), 10)
            .await
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(serde_json::to_value(&runs[0]).unwrap(), evidence_value);

        workflows
            .upsert_workflow_node(
                &parent.id,
                "n1",
                "Build",
                "agent",
                "running",
                None,
                "starting",
                Some(3),
            )
            .await
            .unwrap();
        let node_rows = workflows.list_workflow_nodes(&parent.id).await.unwrap();
        assert_eq!(node_rows.len(), 1);
        let updated_at = node_rows[0].updated_at;
        assert_eq!(
            node_rows[0].to_value(),
            json!({
                "nodeId": "n1",
                "id": "n1",
                "title": "Build",
                "kind": "agent",
                "kindLabel": "智能体实现",
                "status": "running",
                "childTaskId": null,
                "childStatus": null,
                "childOpenGates": 0,
                "blockedByChildGate": false,
                "attempt": 3,
                "summary": "starting",
                "updatedAt": updated_at,
                "dependsOn": [],
                "verifyCommands": [],
                "optional": false,
                "locked": false,
                "protectedPaths": []
            })
        );

        let layout_value = json!({ "nodes": { "n1": { "x": 10, "y": 20, "note": null } } });
        workflows
            .save_workflow_layout(
                &parent.id,
                workstation_protocol::WorkflowLayoutJson::from(layout_value.clone()),
            )
            .await
            .unwrap();
        let (loaded_layout, _, _) = workflows
            .get_workflow_layout_and_origin(&parent.id)
            .await
            .unwrap();
        assert_eq!(loaded_layout.to_value(), layout_value);
    }
}
