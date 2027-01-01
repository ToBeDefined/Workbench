mod acp_handlers;
mod followup;
mod omp_handlers;

use super::{Clock, Supervisor, TaskRuntime};
use crate::AppState;
use crate::drivers::UiResponder;
use crate::types::*;
use omp_handlers::OmpDialogContext;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::broadcast;
use workstation_application::supervisor_policy;

impl Supervisor {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle_ui_request(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        responder: &UiResponder,
        rt: &Arc<TaskRuntime>,
        id: String,
        method: &str,
        params: Value,
    ) {
        let mut gate_rx = self.gate_tx.subscribe();
        let gate_rx = &mut gate_rx;

        if method == "acp_fs_write" {
            self.handle_acp_fs_write(state, task_id, responder, rt, gate_rx, &params)
                .await;
            return;
        }
        if method == "acp_permission" {
            self.handle_acp_permission(state, task_id, responder, rt, gate_rx, &params)
                .await;
            return;
        }

        // omp extension_ui_request (aligned with omp RPC v2 ExtensionUiRequest schema)
        // Fire-and-forget notifications in omp never register a pendingRequests entry: never reply or open a Gate for them.
        if self
            .try_handle_omp_notification(state, task_id, method, &params)
            .await
        {
            return;
        }

        // HTML form (would require WebView which is forbidden) and opt-in `ask` dialog: reply with schema-valid cancel immediately.
        if method == "form" || method == "ask" {
            state
                .store
                .append_event(
                    Some(task_id.to_string()),
                    None,
                    "ui_dialog_auto_cancelled",
                    json!({
                        "method": method,
                        "title": params.get("title").and_then(Value::as_str).unwrap_or(""),
                        "reason": "dialog kind not renderable without WebView or requires opt-in"
                    }),
                )
                .await
                .ok();
            responder.reply_ui(&id, json!({ "cancelled": true }));
            return;
        }

        let approval_flag = params.get("approval").and_then(Value::as_bool);
        let options: Vec<String> = params
            .get("options")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let title = params
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| params.get("message").and_then(Value::as_str))
            .unwrap_or("确认请求")
            .to_string();
        let summary = params
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| params.get("description").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        let command = params.get("command").and_then(Value::as_str).unwrap_or("");
        let timeout_ms = params
            .get("timeout")
            .and_then(Value::as_i64)
            .filter(|t| *t > 0)
            .map(|t| {
                (t as u64)
                    .saturating_sub(250)
                    .max(1_000)
                    .min(self.gate_timeout_ms)
            })
            .unwrap_or(self.gate_timeout_ms);
        let task = state.store.get_task(task_id).await.ok().flatten();
        let cwd = task
            .as_ref()
            .map(|t| t.effective_cwd.clone())
            .unwrap_or_default();
        let prof = task
            .as_ref()
            .map(|t| t.autonomy_profile.clone())
            .unwrap_or_else(|| "A2".into());

        let dlg = OmpDialogContext {
            id: &id,
            method,
            params: &params,
            title: &title,
            summary: &summary,
            command,
            options: &options,
            timeout_ms,
            task: task.as_ref(),
            cwd: &cwd,
            prof: &prof,
        };

        if supervisor_policy::classify_ui_dialog_is_permission(
            method,
            approval_flag,
            command,
            &options,
        ) {
            self.handle_omp_permission(state, task_id, responder, rt, gate_rx, &dlg)
                .await;
            return;
        }

        if method == "input" || method == "editor" {
            self.handle_omp_input_editor(state, task_id, responder, rt, gate_rx, &dlg)
                .await;
            return;
        }

        if method == "select"
            && !options.is_empty()
            && self
                .handle_omp_select(state, task_id, responder, rt, gate_rx, &dlg)
                .await
        {
            return;
        }

        // Fallback: never leave an unknown interactive dialog hanging forever without a protocol-valid reply.
        responder.reply_ui(&id, json!({ "cancelled": true }));
    }
}

pub(super) async fn wait_gate_choice(
    state: &Arc<AppState>,
    gate_id: &str,
    rx: &mut broadcast::Receiver<GateRecord>,
    rt: &Arc<TaskRuntime>,
    timeout_ms: u64,
    clock: &dyn Clock,
) -> Option<GateRecord> {
    if let Ok(Some(g)) = state.store.get_gate(gate_id).await
        && g.status != "open"
    {
        return Some(g);
    }
    let deadline_ms = clock.monotonic_ms().saturating_add(timeout_ms);
    loop {
        if clock.monotonic_ms() >= deadline_ms {
            return None;
        }
        tokio::select! {
            _ = clock.sleep(std::time::Duration::from_millis(500)) => {
                if rt.flags.cancel_requested.load(Ordering::SeqCst) { return None; }
                if let Ok(Some(g)) = state.store.get_gate(gate_id).await
                    && g.status != "open" { return Some(g); }
            }
            msg = rx.recv() => {
                match msg {
                    Ok(g) if g.id == gate_id => return Some(g),
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if let Ok(Some(g)) = state.store.get_gate(gate_id).await
                            && g.status != "open" { return Some(g); }
                    }
                    Err(_) => return None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::DriverCmd;
    use crate::supervisor::clock::test_support::FakeClock;
    use crate::supervisor::test_support::{create_test_task, make_test_state_with};
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn wait_gate_choice_times_out_fast_with_fake_clock() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::auto_advance(1_000));
        let supervisor =
            Arc::new(Supervisor::new(dir.path().to_path_buf(), None).with_clock(clock.clone()));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        let (gate, _) = state
            .store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Approve command?",
                "summary",
                "high",
                &json!({ "kind": "permission" }),
                vec![GateChoice {
                    id: "allow_once".into(),
                    label: "Allow".into(),
                }],
                Some("allow_once".into()),
                json!({}),
                None,
            )
            .await
            .unwrap();

        let mut rx = supervisor.gate_tx.subscribe();
        let res = wait_gate_choice(&state, &gate.id, &mut rx, &rt, 5_000, clock.as_ref()).await;
        assert!(res.is_none());
        assert_eq!(clock.recorded_sleeps().len(), 10);
    }

    #[tokio::test]
    async fn handle_ui_request_confirm_creates_gate_and_replies_on_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor =
            Arc::new(Supervisor::new(dir.path().to_path_buf(), None).with_clock(clock));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let responder = UiResponder { tx: cmd_tx };

        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let rt_c = rt.clone();
        let tid_c = task.id.clone();
        let ui_task = tokio::spawn(async move {
            sup_c
                .handle_ui_request(
                    &st_c,
                    &tid_c,
                    &responder,
                    &rt_c,
                    "ui_req_1".into(),
                    "confirm",
                    json!({
                        "approval": true,
                        "title": "Run dangerous command",
                        "command": "rm -rf /tmp/nonexistent_unit_test_target"
                    }),
                )
                .await;
        });

        // Wait briefly for the gate to be persisted in Store.
        let gate = loop {
            let gates = state
                .store
                .list_gates(Some("open".into()), Some(task.id.clone()), 10)
                .await
                .unwrap();
            if let Some(g) = gates.into_iter().next() {
                break g;
            }
            tokio::task::yield_now().await;
        };

        let resolved = state
            .store
            .resolve_gate(&GateResolveRequest {
                gate_id: gate.id.clone(),
                choice: "allow_once".into(),
                note: None,
                expected_revision: None,
                action_digest: None,
                idempotency_key: None,
            })
            .await
            .unwrap();
        supervisor.notify_gate_resolved(resolved);

        ui_task.await.unwrap();

        match cmd_rx.try_recv().unwrap() {
            DriverCmd::ReplyUi { id, payload } => {
                assert_eq!(id, "ui_req_1");
                assert_eq!(
                    payload.get("confirmed").and_then(Value::as_bool),
                    Some(true)
                );
            }
            other => panic!("expected ReplyUi, got {:?}", std::mem::discriminant(&other)),
        }
    }

    #[tokio::test]
    async fn handle_ui_request_cancel_closes_matching_open_gate() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        let (gate, _) = state
            .store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Pending dialog",
                "summary",
                "medium",
                &json!({ "kind": "permission" }),
                vec![GateChoice {
                    id: "allow_once".into(),
                    label: "Allow".into(),
                }],
                None,
                json!({ "uiRequestId": "req-cancel-99" }),
                None,
            )
            .await
            .unwrap();

        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let responder = UiResponder { tx: cmd_tx };

        supervisor
            .handle_ui_request(
                &state,
                &task.id,
                &responder,
                &rt,
                "cancel_1".into(),
                "cancel",
                json!({ "targetId": "req-cancel-99" }),
            )
            .await;

        let updated = state.store.get_gate(&gate.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "cancelled");
    }
}
