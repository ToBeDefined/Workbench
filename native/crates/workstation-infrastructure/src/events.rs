use crate::db::Db;
use crate::outbox::emit_event_tx;
use crate::util::map_repo_anyhow;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;
use std::sync::Arc;
use workstation_application::{BoxFuture, EventBroadcaster, EventRepository, OutboxEvent};
use workstation_protocol::EventEnvelope;

pub struct SqliteEventRepo {
    pub db: Db,
    pub bus: Arc<dyn EventBroadcaster>,
}

impl SqliteEventRepo {
    pub fn new(db: Db, bus: Arc<dyn EventBroadcaster>) -> Arc<Self> {
        Arc::new(Self { db, bus })
    }
}

impl EventRepository for SqliteEventRepo {
    fn append_event(
        &self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &str,
        payload: Value,
    ) -> BoxFuture<'_, EventEnvelope> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let k = kind.to_string();
        Box::pin(async move {
            let ev = db
                .run(move |conn| -> anyhow::Result<EventEnvelope> {
                    let tx = conn.transaction()?;
                    let ev =
                        emit_event_tx(&tx, task_id.as_deref(), run_id.as_deref(), &k, payload)?;
                    tx.commit()?;
                    Ok(ev)
                })
                .await
                .map_err(map_repo_anyhow)?;
            bus.broadcast(&ev);
            Ok(ev)
        })
    }

    fn append_events_batch(
        &self,
        events: Vec<OutboxEvent>,
        broadcast: bool,
    ) -> BoxFuture<'_, Vec<EventEnvelope>> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        Box::pin(async move {
            if events.is_empty() {
                return Ok(Vec::new());
            }
            let envelopes = db
                .run(move |conn| -> anyhow::Result<Vec<EventEnvelope>> {
                    let tx = conn.transaction()?;
                    let mut out = Vec::with_capacity(events.len());
                    for ev in events {
                        out.push(emit_event_tx(
                            &tx,
                            ev.task_id.as_deref(),
                            ev.run_id.as_deref(),
                            &ev.kind,
                            ev.payload,
                        )?);
                    }
                    tx.commit()?;
                    Ok(out)
                })
                .await
                .map_err(map_repo_anyhow)?;
            if broadcast {
                for ev in &envelopes {
                    bus.broadcast(ev);
                }
            }
            Ok(envelopes)
        })
    }

    fn events_after_page(
        &self,
        task_id: Option<String>,
        after_seq: i64,
        limit: i64,
    ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)> {
        let db = self.db.clone();
        Box::pin(async move {
            db.read(move |conn| {
                Ok(events_after_page_conn(
                    conn,
                    task_id.as_deref(),
                    after_seq,
                    limit,
                )?)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn recent_events_page(
        &self,
        task_id: Option<String>,
        before_seq: Option<i64>,
        limit: i64,
    ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)> {
        let db = self.db.clone();
        Box::pin(async move {
            db.read(move |conn| {
                Ok(recent_events_page_conn(
                    conn,
                    task_id.as_deref(),
                    before_seq,
                    limit,
                )?)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn last_agent_message(&self, task_id: &str) -> BoxFuture<'_, Option<String>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(last_agent_message_conn(conn, &tid)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }
}

pub fn event_from_row(r: &Row) -> rusqlite::Result<EventEnvelope> {
    let pj: String = r.get(6)?;
    Ok(EventEnvelope {
        seq: r.get(0)?,
        task_id: r.get(1)?,
        task_seq: r.get(2)?,
        run_id: r.get(3)?,
        kind: r.get(4)?,
        ts: r.get(5)?,
        schema_version: workstation_protocol::event::default_event_schema_version(),
        payload: serde_json::from_str(&pj).unwrap_or(Value::Null),
    })
}

pub fn events_after_page_conn(
    conn: &Connection,
    task_id: Option<&str>,
    after_seq: i64,
    limit: i64,
) -> rusqlite::Result<(Vec<EventEnvelope>, bool)> {
    let lim = limit.clamp(1, 500);
    let fetch = lim + 1;
    let mut out = Vec::new();
    if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
        let mut stmt = conn.prepare(
            "SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json \
             FROM events WHERE task_id=? AND seq > ? ORDER BY seq ASC LIMIT ?",
        )?;
        let rows = stmt.query_map(params![tid, after_seq, fetch], event_from_row)?;
        for r in rows {
            out.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json \
             FROM events WHERE seq > ? ORDER BY seq ASC LIMIT ?",
        )?;
        let rows = stmt.query_map(params![after_seq, fetch], event_from_row)?;
        for r in rows {
            out.push(r?);
        }
    }
    let has_more = out.len() as i64 > lim;
    if has_more {
        out.truncate(lim as usize);
    }
    Ok((out, has_more))
}

pub fn recent_events_page_conn(
    conn: &Connection,
    task_id: Option<&str>,
    before_seq: Option<i64>,
    limit: i64,
) -> rusqlite::Result<(Vec<EventEnvelope>, bool)> {
    let lim = limit.clamp(1, 500);
    let fetch = lim + 1;
    let before = before_seq.filter(|&s| s > 0);
    let mut out = Vec::new();
    if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
        if let Some(bseq) = before {
            let mut stmt = conn.prepare(
                "SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json \
                 FROM events WHERE task_id=?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![tid, bseq, fetch], event_from_row)?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json \
                 FROM events WHERE task_id=?1 ORDER BY seq DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![tid, fetch], event_from_row)?;
            for r in rows {
                out.push(r?);
            }
        }
    } else if let Some(bseq) = before {
        let mut stmt = conn.prepare(
            "SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json \
             FROM events WHERE seq < ?1 ORDER BY seq DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![bseq, fetch], event_from_row)?;
        for r in rows {
            out.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json \
             FROM events ORDER BY seq DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![fetch], event_from_row)?;
        for r in rows {
            out.push(r?);
        }
    }
    let has_more = out.len() as i64 > lim;
    if has_more {
        out.truncate(lim as usize);
    }
    out.reverse();
    Ok((out, has_more))
}

pub fn last_agent_message_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Option<String>> {
    let pj: Option<String> = conn
        .query_row(
            "SELECT payload_json FROM events WHERE task_id=?1 AND kind='agent_message' ORDER BY seq DESC LIMIT 1",
            params![task_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(pj.and_then(|s| {
        let v: Value = serde_json::from_str(&s).ok()?;
        v.get("text").and_then(Value::as_str).map(|t| t.to_string())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::outbox::emit_event_tx;
    use serde_json::json;

    #[tokio::test]
    async fn event_pagination_and_last_agent_message_work() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("events.db")).await.unwrap();
        db.run(|conn| {
            conn.execute(
                "INSERT INTO tasks(id, title, objective, status, mode, driver_kind, cwd, effective_cwd, workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at) \
                 VALUES ('t1', 't', 'obj', 'running', 'autonomy', 'omp-rpc', '/tmp', '/tmp', 'shared', 'none', 'A2', 100, 100)",
                [],
            )?;
            let tx = conn.transaction()?;
            for i in 1..=5 {
                emit_event_tx(
                    &tx,
                    Some("t1"),
                    None,
                    "agent_message",
                    json!({ "text": format!("m{i}") }),
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

        let (page, has_more, last) = db
            .read(|conn| {
                let (p, more) = recent_events_page_conn(conn, Some("t1"), None, 3)?;
                let last = last_agent_message_conn(conn, "t1")?;
                Ok((p, more, last))
            })
            .await
            .unwrap();
        assert_eq!(page.len(), 3);
        assert!(has_more);
        assert_eq!(page[0].payload["text"], "m3");
        assert_eq!(page[2].payload["text"], "m5");
        assert_eq!(last.as_deref(), Some("m5"));
    }
}
