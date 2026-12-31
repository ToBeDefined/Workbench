use rusqlite::{Connection, params};
use serde_json::Value;
use workstation_protocol::event::{EventEnvelope, default_event_schema_version};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn emit_event_tx(
    conn: &Connection,
    task_id: Option<&str>,
    run_id: Option<&str>,
    kind: &str,
    payload: Value,
) -> rusqlite::Result<EventEnvelope> {
    let ts = now_ms();
    let mut task_seq = 0i64;
    if let Some(tid) = task_id {
        conn.execute(
            "UPDATE tasks SET last_task_seq = last_task_seq + 1 WHERE id = ?",
            params![tid],
        )?;
        task_seq = conn.query_row(
            "SELECT last_task_seq FROM tasks WHERE id = ?",
            params![tid],
            |r| r.get(0),
        )?;
    }
    let pj = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
    conn.execute(
        "INSERT INTO events(task_id, task_seq, run_id, kind, ts, payload_json) VALUES (?,?,?,?,?,?)",
        params![task_id, task_seq, run_id, kind, ts, pj],
    )?;
    let seq = conn.last_insert_rowid();
    if let Some(tid) = task_id {
        conn.execute(
            "UPDATE tasks SET last_event_seq = ? WHERE id = ?",
            params![seq, tid],
        )?;
    }
    Ok(EventEnvelope {
        seq,
        task_seq,
        task_id: task_id.map(|s| s.to_string()),
        run_id: run_id.map(|s| s.to_string()),
        kind: kind.to_string(),
        ts,
        schema_version: default_event_schema_version(),
        payload,
    })
}
