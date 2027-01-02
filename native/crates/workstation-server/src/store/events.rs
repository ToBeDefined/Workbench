use super::{Store, emit_event_tx, infra_events, truncate_chars};
use crate::types::*;
use serde_json::{Value, json};

impl Store {
    async fn emit_event(
        &self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &str,
        payload: Value,
    ) -> RpcResult<EventEnvelope> {
        let k = kind.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<EventEnvelope> {
            let tx = conn.transaction()?;
            let ev = emit_event_tx(&tx, task_id.as_deref(), run_id.as_deref(), &k, payload)?;
            tx.commit()?;
            _hub.publish_event(ev.clone());
            Ok(ev)
        })
        .await
        .map_err(RpcError::internal)
    }

    pub async fn append_event(
        &self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &str,
        payload: Value,
    ) -> RpcResult<EventEnvelope> {
        self.emit_event(task_id, run_id, kind, payload).await
    }

    pub async fn record_prompt_submitted(
        &self,
        task_id: &str,
        text: &str,
        attachments: &[PromptAttachment],
    ) {
        let att_summary = crate::attachments::summarize_attachments_for_event(attachments);
        self.emit_event(
            Some(task_id.to_string()),
            None,
            "prompt_submitted",
            json!({
                "text": truncate_chars(text, 500),
                "attachments": att_summary,
            }),
        )
        .await
        .ok();
    }

    pub async fn record_prompt_queued(
        &self,
        task_id: &str,
        steer_id: &str,
        mode: &str,
        text: &str,
        attachments: Vec<Value>,
    ) {
        self.emit_event(
            Some(task_id.to_string()),
            None,
            "prompt_queued",
            json!({
                "steerId": steer_id,
                "mode": mode,
                "preview": truncate_chars(text, 120),
                "attachments": attachments,
            }),
        )
        .await
        .ok();
    }

    pub async fn record_attachment_error(&self, task_id: &str, run_id: &str, error: &str) {
        self.emit_event(
            Some(task_id.to_string()),
            Some(run_id.to_string()),
            "attachment_error",
            json!({ "error": error }),
        )
        .await
        .ok();
    }

    pub async fn record_system_notice(
        &self,
        task_id: &str,
        kind: &str,
        message: &str,
        metadata: Value,
    ) {
        self.emit_event(
            Some(task_id.to_string()),
            None,
            "system_notice",
            json!({ "kind": kind, "message": message, "metadata": metadata }),
        )
        .await
        .ok();
    }

    pub async fn events_after(
        &self,
        task_id: Option<String>,
        after_seq: i64,
        limit: i64,
    ) -> RpcResult<Vec<EventEnvelope>> {
        Ok(self.events_after_page(task_id, after_seq, limit).await?.0)
    }

    pub(crate) async fn events_after_page(
        &self,
        task_id: Option<String>,
        after_seq: i64,
        limit: i64,
    ) -> RpcResult<(Vec<EventEnvelope>, bool)> {
        self.db
            .read(move |conn| {
                Ok(infra_events::events_after_page_conn(
                    conn,
                    task_id.as_deref(),
                    after_seq,
                    limit,
                )?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn recent_events(&self, task_id: &str, limit: i64) -> Vec<EventEnvelope> {
        self.recent_events_page(Some(task_id.to_string()), None, limit)
            .await
            .0
    }

    pub(crate) async fn recent_events_page(
        &self,
        task_id: Option<String>,
        before_seq: Option<i64>,
        limit: i64,
    ) -> (Vec<EventEnvelope>, bool) {
        self.db
            .read(move |conn| {
                Ok(infra_events::recent_events_page_conn(
                    conn,
                    task_id.as_deref(),
                    before_seq,
                    limit,
                )?)
            })
            .await
            .unwrap_or_else(|_| (Vec::new(), false))
    }

    pub(crate) async fn last_agent_message(&self, task_id: &str) -> Option<String> {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| Ok(infra_events::last_agent_message_conn(conn, &tid)?))
            .await
            .ok()
            .flatten()
    }

    pub async fn search_tasks_and_events(
        &self,
        query: String,
        limit: Option<i64>,
        include_gates: bool,
        include_evidence: bool,
    ) -> RpcResult<TaskSearchResponse> {
        self.db
            .read(move |conn| {
                Ok(infra_events::search_tasks_and_events_conn(
                    conn,
                    &query,
                    limit,
                    include_gates,
                    include_evidence,
                )?)
            })
            .await
            .map_err(RpcError::internal)
    }

    #[cfg(test)]
    pub(crate) async fn seed_events_for_test(
        &self,
        events: Vec<(Option<String>, String, Value)>,
    ) -> RpcResult<Vec<EventEnvelope>> {
        self.tx(move |conn, _hub| -> anyhow::Result<Vec<EventEnvelope>> {
            let tx = conn.transaction()?;
            let mut out = Vec::with_capacity(events.len());
            for (task_id, kind, payload) in events {
                out.push(emit_event_tx(
                    &tx,
                    task_id.as_deref(),
                    None,
                    &kind,
                    payload,
                )?);
            }
            tx.commit()?;
            Ok(out)
        })
        .await
        .map_err(RpcError::internal)
    }
}

#[cfg(test)]
mod pagination_tests {
    use super::*;
    use crate::db::Db;
    use crate::hub::Hub;
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test]
    async fn recent_events_page_supports_before_seq_cursor_and_has_more() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        let hub = Arc::new(Hub::new());
        let store = Store::new(db, hub);

        let req1: LaunchRequest = serde_json::from_value(json!({
            "goal": "pagination test task 1",
            "cwd": dir.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let (t1, _) = store.create_task(&req1, "autonomy").await.unwrap();

        let req2: LaunchRequest = serde_json::from_value(json!({
            "goal": "pagination test task 2",
            "cwd": dir.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let (t2, _) = store.create_task(&req2, "autonomy").await.unwrap();

        for i in 1..=10 {
            store
                .append_event(
                    Some(t1.id.clone()),
                    None,
                    "agent_message",
                    json!({ "text": format!("msg-{i}") }),
                )
                .await
                .unwrap();
        }
        // Interleave another task's events to verify task_id scoping.
        store
            .append_event(
                Some(t2.id.clone()),
                None,
                "agent_message",
                json!({ "text": "other" }),
            )
            .await
            .unwrap();

        // Tail page (no beforeSeq): last 4 events of t1 -> msgs 7..=10, has_more = true
        let (page1, has_more1) = store.recent_events_page(Some(t1.id.clone()), None, 4).await;
        assert_eq!(page1.len(), 4);
        assert!(has_more1);
        let texts1: Vec<&str> = page1
            .iter()
            .map(|e| e.payload["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts1, vec!["msg-7", "msg-8", "msg-9", "msg-10"]);
        assert!(page1.windows(2).all(|w| w[0].seq < w[1].seq));

        // Second page with beforeSeq = oldest seq of page1 -> msgs 3..=6, has_more = true
        let cursor1 = page1[0].seq;
        let (page2, has_more2) = store
            .recent_events_page(Some(t1.id.clone()), Some(cursor1), 4)
            .await;
        assert_eq!(page2.len(), 4);
        assert!(has_more2);
        let texts2: Vec<&str> = page2
            .iter()
            .map(|e| e.payload["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts2, vec!["msg-3", "msg-4", "msg-5", "msg-6"]);

        // Final page with beforeSeq = oldest seq of page2 -> includes task_created + msgs 1..=2, has_more = false
        let cursor2 = page2[0].seq;
        let (page3, has_more3) = store
            .recent_events_page(Some(t1.id.clone()), Some(cursor2), 4)
            .await;
        assert_eq!(page3.len(), 3);
        assert!(!has_more3);
        assert_eq!(page3[0].kind, "task_created");
        assert_eq!(page3[1].payload["text"], "msg-1");
        assert_eq!(page3[2].payload["text"], "msg-2");

        // Forward events_after_page backward compatibility
        let (fwd, fwd_more) = store
            .events_after_page(Some(t1.id.clone()), 0, 6)
            .await
            .unwrap();
        assert_eq!(fwd.len(), 6);
        assert!(fwd_more);
        assert_eq!(fwd[0].kind, "task_created");
        assert_eq!(fwd[1].payload["text"], "msg-1");
        assert_eq!(fwd[5].payload["text"], "msg-5");
    }

    #[tokio::test]
    async fn fts5_search_indexes_events_escapes_queries_filters_secrets_and_cleans_on_delete() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("fts_test.db")).await.unwrap();
        let hub = Arc::new(Hub::new());
        let store = Store::new(db.clone(), hub);

        let req: LaunchRequest = serde_json::from_value(json!({
            "goal": "Investigate checkout timeout regression",
            "cwd": dir.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let (task, _) = store.create_task(&req, "autonomy").await.unwrap();

        let seeded = store
            .seed_events_for_test(vec![
                (
                    Some(task.id.clone()),
                    "agent_message".to_string(),
                    json!({
                        "text": "Found ECONNREFUSED in PaymentGateway.swift during retry loop"
                    }),
                ),
                // Secret tokens and base64 screenshots must not be indexed in plaintext.
                (
                    Some(task.id.clone()),
                    "agent_message".to_string(),
                    json!({
                        "text": "Authorization: Bearer sk-live-secret-999999999999 and ghp_supersecrettoken12345"
                    }),
                ),
                (
                    Some(task.id.clone()),
                    "tool_result".to_string(),
                    json!({
                        "text": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAUA"
                    }),
                ),
                (
                    Some(task.id.clone()),
                    "gate_opened".to_string(),
                    json!({
                        "title": "Approve production deploy gate",
                        "isSecret": false
                    }),
                ),
            ])
            .await
            .unwrap();
        let ev_hit = seeded[0].clone();

        db.reset_read_count();
        let res = store
            .search_tasks_and_events("ECONNREFUSED".to_string(), Some(20), true, true)
            .await
            .unwrap();
        assert!(db.read_count() >= 1, "task.search must use Db::read pool");
        assert_eq!(res.events.len(), 1);
        assert_eq!(res.events[0].task_id, task.id);
        assert_eq!(res.events[0].seq, ev_hit.seq);
        assert_eq!(res.events[0].kind, "agent_message");
        assert!(res.events[0].snippet.contains("ECONNREFUSED"));

        // Secrets and base64 blobs must not match.
        let secret_res = store
            .search_tasks_and_events("sk-live-secret".to_string(), Some(20), true, true)
            .await
            .unwrap();
        assert!(secret_res.events.is_empty());
        let ghp_res = store
            .search_tasks_and_events("ghp_supersecrettoken".to_string(), Some(20), true, true)
            .await
            .unwrap();
        assert!(ghp_res.events.is_empty());
        let b64_res = store
            .search_tasks_and_events("iVBORw0KGgo".to_string(), Some(20), true, true)
            .await
            .unwrap();
        assert!(b64_res.events.is_empty());

        // Visibility flags must hide gate events when include_gates=false.
        let with_gates = store
            .search_tasks_and_events("production deploy".to_string(), Some(20), true, true)
            .await
            .unwrap();
        assert_eq!(with_gates.events.len(), 1);
        let without_gates = store
            .search_tasks_and_events("production deploy".to_string(), Some(20), false, true)
            .await
            .unwrap();
        assert!(without_gates.events.is_empty());

        // Punctuation, unbalanced quotes, and bare FTS5 operators must never error.
        for tricky in [
            "\"unbalanced quote",
            "AND OR NOT NEAR () * ^ :",
            "??? !!! ---",
            "PaymentGateway.swift:42",
            "",
            "   ",
        ] {
            let r = store
                .search_tasks_and_events(tricky.to_string(), Some(100), true, true)
                .await;
            assert!(r.is_ok(), "query {tricky:?} failed: {:?}", r.err());
        }

        // Deleting the event row must trigger events_fts_ad and remove it from FTS5.
        let seq_to_delete = ev_hit.seq;
        db.run(move |conn| {
            conn.execute("DELETE FROM events WHERE seq = ?1", [seq_to_delete])?;
            Ok(())
        })
        .await
        .unwrap();
        let after_delete = store
            .search_tasks_and_events("ECONNREFUSED".to_string(), Some(20), true, true)
            .await
            .unwrap();
        assert!(
            after_delete.events.is_empty(),
            "AFTER DELETE trigger must remove deleted event from events_fts"
        );
    }

    #[tokio::test]
    async fn task_search_rpc_enforces_task_read_scope() {
        use crate::AppState;
        use crate::server::registry::{RpcRouter, local_test_auth, remote_test_auth};

        let (dir, state) = AppState::for_test().await;
        let (task, _) = state
            .store
            .create_task(
                &crate::store::test_launch_req("Searchable task", dir.path()),
                "autonomy",
            )
            .await
            .unwrap();
        state
            .store
            .seed_events_for_test(vec![(
                Some(task.id.clone()),
                "agent_message".to_string(),
                json!({ "text": "UniqueTranscriptNeedle42 in parser.rs" }),
            )])
            .await
            .unwrap();

        let router = RpcRouter::with_builtins();
        let auth = local_test_auth();
        let found = router
            .dispatch(
                &state,
                "task.search",
                json!({
                    "query": "UniqueTranscriptNeedle42",
                    "limit": 10
                }),
                &auth,
            )
            .await
            .unwrap();
        assert_eq!(found["events"].as_array().unwrap().len(), 1);
        assert_eq!(found["events"][0]["taskId"], task.id);

        let denied_auth = remote_test_auth(&[]);
        let err = router
            .dispatch(
                &state,
                "task.search",
                json!({
                    "query": "UniqueTranscriptNeedle42"
                }),
                &denied_auth,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
    }
}
