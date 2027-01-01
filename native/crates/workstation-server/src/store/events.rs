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
}
