//! 覆盖原 server store/gates 门面：create/resolve/cancel/steer/context 主路径。

use super::*;
use crate::db::Db;
use crate::repositories::SqliteRepositories;
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;
use workstation_application::EventBroadcaster;
use workstation_domain::TaskStatus;
use workstation_protocol::{EventEnvelope, GateChoice, GateResolveRequest, LaunchRequest};

struct RecordingBus(Mutex<Vec<EventEnvelope>>);

impl RecordingBus {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Vec::new())))
    }

    fn events(&self) -> Vec<EventEnvelope> {
        self.0.lock().clone()
    }
}

impl EventBroadcaster for RecordingBus {
    fn broadcast(&self, ev: &EventEnvelope) {
        self.0.lock().push(ev.clone());
    }
}

struct NoopBus;
impl EventBroadcaster for NoopBus {
    fn broadcast(&self, _ev: &EventEnvelope) {}
}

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

async fn test_repos() -> (tempfile::TempDir, SqliteRepositories) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("gates-repos.db")).await.unwrap();
    let repos = SqliteRepositories::new(db, Arc::new(NoopBus));
    (dir, repos)
}

async fn test_repos_with_bus() -> (tempfile::TempDir, SqliteRepositories, Arc<RecordingBus>) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("gates-bus.db")).await.unwrap();
    let bus = RecordingBus::new();
    let repos = SqliteRepositories::new(db, bus.clone());
    (dir, repos, bus)
}

fn launch_req(goal: &str, cwd: &std::path::Path) -> LaunchRequest {
    serde_json::from_value(json!({
        "goal": goal,
        "cwd": cwd.to_string_lossy().to_string(),
    }))
    .expect("valid LaunchRequest")
}

#[tokio::test]
async fn create_and_resolve_gate_enforces_revision_digest_choice_and_idempotency() {
    let (dir, repos) = test_repos().await;
    let (task, _) = repos
        .tasks
        .create_task(launch_req("gate test", dir.path()), "autonomy".into())
        .await
        .unwrap();
    repos
        .tasks
        .transition_task_status(&task.id, TaskStatus::Running, None)
        .await
        .unwrap();

    let (g1, dedup1, updated_waiting) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "permission".into(),
            title: "Run deploy?".into(),
            summary: "Needs approval".into(),
            risk_class: "high".into(),
            action: json!({ "cmd": "deploy" }),
            choices: allow_deny_choices(),
            recommended: Some("allow".into()),
            context: json!({ "nodeId": "n1" }),
            idempotency_key: Some("gate-idem-1".into()),
        })
        .await
        .unwrap();
    assert!(!dedup1);
    assert!(updated_waiting);
    assert_eq!(g1.status, "open");
    assert!(repos.gates.has_open_gates(&task.id).await.unwrap());
    assert_eq!(
        repos
            .tasks
            .get_task(&task.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        "waiting_gate"
    );

    let (g1_again, dedup2, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "permission".into(),
            title: "Run deploy?".into(),
            summary: "Needs approval".into(),
            risk_class: "high".into(),
            action: json!({ "cmd": "deploy" }),
            choices: allow_deny_choices(),
            recommended: Some("allow".into()),
            context: json!({}),
            idempotency_key: Some("gate-idem-1".into()),
        })
        .await
        .unwrap();
    assert!(dedup2);
    assert_eq!(g1.id, g1_again.id);

    let err = repos
        .gates
        .resolve_gate_with_transition(GateResolveRequest {
            gate_id: g1.id.clone(),
            choice: "allow".into(),
            expected_revision: Some(g1.revision + 5),
            action_digest: None,
            note: None,
            idempotency_key: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.rpc_code(), "VERSION_CONFLICT");

    let err = repos
        .gates
        .resolve_gate_with_transition(GateResolveRequest {
            gate_id: g1.id.clone(),
            choice: "allow".into(),
            expected_revision: Some(g1.revision),
            action_digest: Some("wrong-digest".into()),
            note: None,
            idempotency_key: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.rpc_code(), "VERSION_CONFLICT");

    let err = repos
        .gates
        .resolve_gate_with_transition(GateResolveRequest {
            gate_id: g1.id.clone(),
            choice: "invalid_option".into(),
            expected_revision: Some(g1.revision),
            action_digest: Some(g1.action_digest.clone()),
            note: None,
            idempotency_key: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.rpc_code(), "INVALID_INPUT");

    let (resolved, transitioned) = repos
        .gates
        .resolve_gate_with_transition(GateResolveRequest {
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
        repos.gates.get_gate_note(&g1.id).await.unwrap().as_deref(),
        Some("looks safe")
    );

    let (_, transitioned_again) = repos
        .gates
        .resolve_gate_with_transition(GateResolveRequest {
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

    let err = repos
        .gates
        .resolve_gate_with_transition(GateResolveRequest {
            gate_id: g1.id.clone(),
            choice: "deny".into(),
            expected_revision: None,
            action_digest: None,
            note: None,
            idempotency_key: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.rpc_code(), "GATE_ALREADY_RESOLVED");
}

#[tokio::test]
async fn secret_input_gate_omits_note_and_cancel_and_steer_queue_work() {
    let (dir, repos) = test_repos().await;
    let (task, _) = repos
        .tasks
        .create_task(launch_req("secret gate", dir.path()), "autonomy".into())
        .await
        .unwrap();

    let (secret_gate, _, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "input_request".into(),
            title: "API Token".into(),
            summary: "Enter token".into(),
            risk_class: "high".into(),
            action: json!({ "kind": "secret" }),
            choices: vec![GateChoice {
                id: "submit".into(),
                label: "Submit".into(),
                rule_prefixes: Vec::new(),
            }],
            recommended: None,
            context: json!({ "isSecret": true, "prefill": "should-hide" }),
            idempotency_key: None,
        })
        .await
        .unwrap();
    assert_eq!(secret_gate.is_secret, Some(true));
    assert_eq!(secret_gate.prefill, None);

    repos
        .gates
        .resolve_gate_with_transition(GateResolveRequest {
            gate_id: secret_gate.id.clone(),
            choice: "submit".into(),
            expected_revision: None,
            action_digest: None,
            note: Some("super-secret-value".into()),
            idempotency_key: None,
        })
        .await
        .unwrap();
    assert_eq!(
        repos.gates.get_gate_note(&secret_gate.id).await.unwrap(),
        None
    );

    let (wf_gate, _, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "workflow_approval".into(),
            title: "Approve step".into(),
            summary: "Continue?".into(),
            risk_class: "medium".into(),
            action: json!({ "step": "deploy" }),
            choices: allow_deny_choices(),
            recommended: None,
            context: json!({ "nodeId": "deploy_node" }),
            idempotency_key: None,
        })
        .await
        .unwrap();
    assert!(
        repos
            .gates
            .open_workflow_gate_node_ids(&task.id)
            .await
            .unwrap()
            .contains("deploy_node")
    );
    let cancelled = repos
        .gates
        .cancel_open_workflow_gates(&task.id, "superseded")
        .await
        .unwrap();
    assert_eq!(cancelled, 1);
    assert_eq!(
        repos
            .gates
            .get_gate(&wf_gate.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        "cancelled"
    );

    let s1 = repos
        .gates
        .enqueue_steer_with_attachments(&task.id, "first steer", "queue", Vec::new())
        .await
        .unwrap();
    let s2 = repos
        .gates
        .enqueue_steer_with_attachments(&task.id, "second steer", "queue", Vec::new())
        .await
        .unwrap();
    assert_eq!(repos.gates.queued_steer_count(&task.id).await.unwrap(), 2);
    let peeked = repos
        .gates
        .peek_queued_steer_items(&task.id, 10)
        .await
        .unwrap();
    assert_eq!(peeked.len(), 2);
    assert_eq!(repos.gates.consume_steer_ids(vec![s1]).await.unwrap(), 1);
    let drained = repos
        .gates
        .drain_queued_steer_items(&task.id, 10)
        .await
        .unwrap();
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].id, s2);
    assert_eq!(drained[0].text, "second steer");
    assert_eq!(repos.gates.queued_steer_count(&task.id).await.unwrap(), 0);
}

#[tokio::test]
async fn cancel_gate_from_driver_updates_db_emits_event_and_is_idempotent() {
    let (dir, repos, bus) = test_repos_with_bus().await;
    let (task, _) = repos
        .tasks
        .create_task(
            launch_req("driver cancel gate", dir.path()),
            "autonomy".into(),
        )
        .await
        .unwrap();
    let (gate, _, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "permission".into(),
            title: "Run build?".into(),
            summary: "Approve build".into(),
            risk_class: "medium".into(),
            action: json!({ "cmd": "cargo build" }),
            choices: allow_deny_choices(),
            recommended: Some("allow".into()),
            context: json!({ "nodeId": "n-build", "attempt": 1 }),
            idempotency_key: None,
        })
        .await
        .unwrap();

    bus.0.lock().clear();
    let cancelled = repos
        .gates
        .cancel_gate_from_driver(&gate.id)
        .await
        .unwrap()
        .expect("open gate should be cancelled");
    assert_eq!(cancelled.id, gate.id);
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(cancelled.revision, gate.revision + 1);
    assert!(cancelled.resolved_at.is_some());

    let persisted = repos.gates.get_gate(&gate.id).await.unwrap().unwrap();
    assert_eq!(persisted.status, "cancelled");
    assert_eq!(persisted.revision, gate.revision + 1);

    let evs = bus.events();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].kind, "gate_cancelled");
    assert_eq!(evs[0].task_id.as_deref(), Some(task.id.as_str()));
    assert_eq!(evs[0].payload["gateId"], json!(gate.id));
    assert_eq!(evs[0].payload["revision"], json!(cancelled.revision));

    assert!(
        repos
            .gates
            .cancel_gate_from_driver(&gate.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repos
            .gates
            .cancel_gate_from_driver("gate_nonexistent")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(bus.events().len(), 1);
}

#[tokio::test]
async fn get_gate_context_mark_consumed_and_list_unconsumed_resolved_gates() {
    let (dir, repos) = test_repos().await;
    let (task_a, _) = repos
        .tasks
        .create_task(launch_req("task a", dir.path()), "autonomy".into())
        .await
        .unwrap();
    let (task_b, _) = repos
        .tasks
        .create_task(launch_req("task b", dir.path()), "autonomy".into())
        .await
        .unwrap();

    let ctx_1 = json!({ "nodeId": "n1", "reason": "approval" });
    let (g1, _, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task_a.id.clone()),
            kind: "workflow_approval".into(),
            title: "Approve n1".into(),
            summary: "Proceed?".into(),
            risk_class: "medium".into(),
            action: json!({ "node": "n1" }),
            choices: allow_deny_choices(),
            recommended: None,
            context: ctx_1.clone(),
            idempotency_key: None,
        })
        .await
        .unwrap();
    let ctx_2 = json!({ "nodeId": "n2", "prefill": "default-val", "multiline": true });
    let (g2, _, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task_a.id.clone()),
            kind: "input_request".into(),
            title: "Provide input".into(),
            summary: "Enter value".into(),
            risk_class: "low".into(),
            action: json!({ "node": "n2" }),
            choices: vec![GateChoice {
                id: "submit".into(),
                label: "Submit".into(),
                rule_prefixes: Vec::new(),
            }],
            recommended: None,
            context: ctx_2.clone(),
            idempotency_key: None,
        })
        .await
        .unwrap();
    let (g_other_kind, _, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task_a.id.clone()),
            kind: "permission".into(),
            title: "Other kind".into(),
            summary: "Perm".into(),
            risk_class: "low".into(),
            action: json!({}),
            choices: allow_deny_choices(),
            recommended: None,
            context: json!({ "ignored": true }),
            idempotency_key: None,
        })
        .await
        .unwrap();
    let (_g_open, _, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task_a.id.clone()),
            kind: "workflow_approval".into(),
            title: "Still open".into(),
            summary: "Open".into(),
            risk_class: "low".into(),
            action: json!({}),
            choices: allow_deny_choices(),
            recommended: None,
            context: json!({ "nodeId": "open" }),
            idempotency_key: None,
        })
        .await
        .unwrap();
    let (g_task_b, _, _) = repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task_b.id.clone()),
            kind: "workflow_approval".into(),
            title: "Task B gate".into(),
            summary: "Other task".into(),
            risk_class: "low".into(),
            action: json!({}),
            choices: allow_deny_choices(),
            recommended: None,
            context: json!({ "nodeId": "b1" }),
            idempotency_key: None,
        })
        .await
        .unwrap();

    let ctx = repos.gates.get_gate_context(&g1.id).await.unwrap();
    assert_eq!(ctx.node_id.as_deref(), Some("n1"));
    assert_eq!(ctx.reason.as_deref(), Some("approval"));
    assert_eq!(
        repos.gates.get_gate_context("gate_missing").await.unwrap(),
        Default::default()
    );

    for (gid, choice) in [
        (&g1.id, "allow"),
        (&g2.id, "submit"),
        (&g_other_kind.id, "allow"),
        (&g_task_b.id, "allow"),
    ] {
        repos
            .gates
            .resolve_gate_with_transition(GateResolveRequest {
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

    assert!(
        repos
            .gates
            .list_unconsumed_resolved_gates(&task_a.id, vec![])
            .await
            .unwrap()
            .is_empty()
    );

    let unconsumed = repos
        .gates
        .list_unconsumed_resolved_gates(
            &task_a.id,
            vec!["workflow_approval".into(), "input_request".into()],
        )
        .await
        .unwrap();
    assert_eq!(unconsumed.len(), 2);
    assert_eq!(unconsumed[0].0.id, g1.id);
    assert_eq!(unconsumed[0].1.clone().into_value(), ctx_1);
    assert_eq!(unconsumed[1].0.id, g2.id);
    assert_eq!(unconsumed[1].1.clone().into_value(), ctx_2);
    assert_eq!(unconsumed[1].0.prefill.as_deref(), Some("default-val"));
    assert_eq!(unconsumed[1].0.multiline, Some(true));

    repos.gates.mark_gates_consumed(vec![]).await.unwrap();
    assert_eq!(
        repos
            .gates
            .list_unconsumed_resolved_gates(
                &task_a.id,
                vec!["workflow_approval".into(), "input_request".into()],
            )
            .await
            .unwrap()
            .len(),
        2
    );

    repos
        .gates
        .mark_gates_consumed(vec![g1.id.clone()])
        .await
        .unwrap();
    let remaining = repos
        .gates
        .list_unconsumed_resolved_gates(
            &task_a.id,
            vec!["workflow_approval".into(), "input_request".into()],
        )
        .await
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].0.id, g2.id);

    repos
        .gates
        .mark_gates_consumed(vec![g1.id.clone(), g2.id.clone()])
        .await
        .unwrap();
    assert!(
        repos
            .gates
            .list_unconsumed_resolved_gates(
                &task_a.id,
                vec!["workflow_approval".into(), "input_request".into()],
            )
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn last_workflow_budget_gate_base_filters_by_kind_and_workflow_budget_flag() {
    let (dir, repos) = test_repos().await;
    let (task, _) = repos
        .tasks
        .create_task(launch_req("budget gate", dir.path()), "workflow".into())
        .await
        .unwrap();

    assert_eq!(
        repos
            .gates
            .last_workflow_budget_gate_base(&task.id)
            .await
            .unwrap(),
        None
    );

    repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "budget".into(),
            title: "Task budget".into(),
            summary: "Limit reached".into(),
            risk_class: "medium".into(),
            action: json!({}),
            choices: allow_deny_choices(),
            recommended: None,
            context: json!({ "workflowBudget": false, "budgetBase": 5.0 }),
            idempotency_key: None,
        })
        .await
        .unwrap();
    assert_eq!(
        repos
            .gates
            .last_workflow_budget_gate_base(&task.id)
            .await
            .unwrap(),
        None
    );

    repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "workflow_approval".into(),
            title: "Approval".into(),
            summary: "Check".into(),
            risk_class: "medium".into(),
            action: json!({}),
            choices: allow_deny_choices(),
            recommended: None,
            context: json!({ "workflowBudget": true, "budgetBase": 99.0 }),
            idempotency_key: None,
        })
        .await
        .unwrap();
    assert_eq!(
        repos
            .gates
            .last_workflow_budget_gate_base(&task.id)
            .await
            .unwrap(),
        None
    );

    repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "budget".into(),
            title: "Workflow budget 1".into(),
            summary: "Limit 1".into(),
            risk_class: "medium".into(),
            action: json!({}),
            choices: allow_deny_choices(),
            recommended: None,
            context: json!({ "workflowBudget": true, "budgetBase": 10.5 }),
            idempotency_key: None,
        })
        .await
        .unwrap();
    assert_eq!(
        repos
            .gates
            .last_workflow_budget_gate_base(&task.id)
            .await
            .unwrap(),
        Some(10.5)
    );

    repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(task.id.clone()),
            kind: "budget".into(),
            title: "Workflow budget 2".into(),
            summary: "Limit 2".into(),
            risk_class: "medium".into(),
            action: json!({}),
            choices: allow_deny_choices(),
            recommended: None,
            context: json!({ "workflowBudget": true, "budgetBase": 25.75 }),
            idempotency_key: None,
        })
        .await
        .unwrap();
    assert_eq!(
        repos
            .gates
            .last_workflow_budget_gate_base(&task.id)
            .await
            .unwrap(),
        Some(25.75)
    );
}
