use super::{Store, emit_event_tx, event_from_row};
use crate::types::*;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

impl Store {
    pub async fn append_event(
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

    pub async fn events_after(
        &self,
        task_id: Option<String>,
        after_seq: i64,
        limit: i64,
    ) -> RpcResult<Vec<EventEnvelope>> {
        Ok(self.events_after_page(task_id, after_seq, limit).await?.0)
    }

    pub async fn events_after_page(
        &self,
        task_id: Option<String>,
        after_seq: i64,
        limit: i64,
    ) -> RpcResult<(Vec<EventEnvelope>, bool)> {
        let lim = limit.clamp(1, 500);
        let fetch = lim + 1;
        self.db.read(move |conn| -> anyhow::Result<(Vec<EventEnvelope>, bool)> {
            let mut out = Vec::new();
            if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE task_id=? AND seq > ? ORDER BY seq ASC LIMIT ?")?;
                let rows = stmt.query_map(params![tid, after_seq, fetch], event_from_row)?;
                for r in rows { out.push(r?); }
            } else {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE seq > ? ORDER BY seq ASC LIMIT ?")?;
                let rows = stmt.query_map(params![after_seq, fetch], event_from_row)?;
                for r in rows { out.push(r?); }
            }
            let has_more = out.len() as i64 > lim;
            if has_more {
                out.truncate(lim as usize);
            }
            Ok((out, has_more))
        }).await.map_err(RpcError::internal)
    }

    pub async fn recent_events(&self, task_id: &str, limit: i64) -> Vec<EventEnvelope> {
        self.recent_events_page(Some(task_id.to_string()), None, limit)
            .await
            .0
    }

    pub async fn recent_events_page(
        &self,
        task_id: Option<String>,
        before_seq: Option<i64>,
        limit: i64,
    ) -> (Vec<EventEnvelope>, bool) {
        let lim = limit.clamp(1, 500);
        let fetch = lim + 1;
        let before = before_seq.filter(|&s| s > 0);
        self.db.read(move |conn| -> anyhow::Result<(Vec<EventEnvelope>, bool)> {
            let mut out = Vec::new();
            if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
                if let Some(bseq) = before {
                    let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE task_id=?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3")?;
                    let rows = stmt.query_map(params![tid, bseq, fetch], event_from_row)?;
                    for r in rows { out.push(r?); }
                } else {
                    let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE task_id=?1 ORDER BY seq DESC LIMIT ?2")?;
                    let rows = stmt.query_map(params![tid, fetch], event_from_row)?;
                    for r in rows { out.push(r?); }
                }
            } else if let Some(bseq) = before {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE seq < ?1 ORDER BY seq DESC LIMIT ?2")?;
                let rows = stmt.query_map(params![bseq, fetch], event_from_row)?;
                for r in rows { out.push(r?); }
            } else {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events ORDER BY seq DESC LIMIT ?1")?;
                let rows = stmt.query_map(params![fetch], event_from_row)?;
                for r in rows { out.push(r?); }
            }
            let has_more = out.len() as i64 > lim;
            if has_more {
                out.truncate(lim as usize);
            }
            out.reverse(); // chronological ascending after backward keyset fetch
            Ok((out, has_more))
        }).await.unwrap_or_else(|_| (Vec::new(), false))
    }

    pub async fn last_agent_message(&self, task_id: &str) -> Option<String> {
        let tid = task_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<Option<String>> {
            let pj: Option<String> = conn.query_row("SELECT payload_json FROM events WHERE task_id=?1 AND kind='agent_message' ORDER BY seq DESC LIMIT 1", params![tid], |r| r.get(0)).optional()?;
            Ok(pj)
        }).await.ok().flatten().and_then(|s| {
            let v: Value = serde_json::from_str(&s).ok()?;
            v.get("text").and_then(Value::as_str).map(|t| t.to_string())
        })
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
