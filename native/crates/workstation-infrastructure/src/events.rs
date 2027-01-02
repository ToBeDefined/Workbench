use crate::db::Db;
use crate::outbox::emit_event_tx;
use crate::util::map_repo_anyhow;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;
use std::sync::Arc;
use workstation_application::{BoxFuture, EventBroadcaster, EventRepository, OutboxEvent};
use workstation_protocol::{
    EventEnvelope, TaskSearchEventHit, TaskSearchResponse, TaskSearchTaskHit,
};

const FTS_MAX_BODY_CHARS: usize = 2048;
const FTS_MAX_QUERY_TOKENS: usize = 8;
const SEARCH_DEFAULT_LIMIT: i64 = 20;
const SEARCH_MAX_LIMIT: i64 = 50;

pub fn clamp_search_limit(limit: Option<i64>) -> i64 {
    limit
        .unwrap_or(SEARCH_DEFAULT_LIMIT)
        .clamp(1, SEARCH_MAX_LIMIT)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    s.chars().take(max_chars).collect()
}

fn looks_like_base64_blob(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if lower.contains("data:image/")
        || lower.contains("data:application/")
        || lower.contains(";base64,")
    {
        return true;
    }
    let mut run = 0usize;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '_' | '-') {
            run += 1;
            if run >= 128 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn looks_like_secret_token(word: &str) -> bool {
    let trimmed = word.trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | ',' | ';' | ')' | '(' | '[' | ']' | '{' | '}'
        )
    });
    if trimmed.len() < 8 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("sk-")
        || lower.starts_with("ghp_")
        || lower.starts_with("gho_")
        || lower.starts_with("ghu_")
        || lower.starts_with("glpat-")
        || lower.starts_with("xoxb-")
        || lower.starts_with("xoxp-")
        || lower.starts_with("akia")
        || lower.starts_with("eyj") && trimmed.matches('.').count() == 2 && trimmed.len() >= 32
    {
        return true;
    }
    if let Some((k, v)) = trimmed.split_once('=') {
        let kl = k.to_ascii_lowercase();
        if !v.is_empty()
            && (kl.contains("token")
                || kl.contains("secret")
                || kl.contains("password")
                || kl.contains("passwd")
                || kl.contains("api_key")
                || kl.contains("apikey")
                || kl.contains("authorization"))
        {
            return true;
        }
    }
    false
}

fn sanitize_excerpt_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || looks_like_base64_blob(trimmed) {
        return None;
    }
    if trimmed.contains("-----BEGIN ") && trimmed.contains("PRIVATE KEY-----") {
        return None;
    }
    let mut out = Vec::new();
    let mut redact_next = false;
    for token in trimmed.split_whitespace() {
        if redact_next {
            redact_next = false;
            out.push("[redacted]");
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower == "bearer" || lower == "authorization:" {
            out.push(token);
            redact_next = true;
            continue;
        }
        if looks_like_secret_token(token) {
            out.push("[redacted]");
        } else {
            out.push(token);
        }
    }
    let joined = out.join(" ");
    let clean = joined.trim();
    if clean.is_empty() {
        None
    } else {
        Some(truncate_chars(clean, FTS_MAX_BODY_CHARS))
    }
}

fn is_secret_payload(payload: &Value) -> bool {
    if payload
        .get("isSecret")
        .or_else(|| payload.get("secret"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return true;
    }
    if let Some(gate) = payload.get("gate")
        && gate
            .get("isSecret")
            .or_else(|| gate.get("secret"))
            .and_then(Value::as_bool)
            == Some(true)
    {
        return true;
    }
    false
}

/// Extracts a sanitized, whitelisted, bounded plain-text summary from an event payload
/// suitable for indexing in `events_fts`. Never indexes secret payloads, raw tokens,
/// binary blobs, or base64 screenshots.
pub fn extract_searchable_event_text(kind: &str, payload: &Value) -> Option<String> {
    if matches!(kind, "text_delta" | "thought_delta") || is_secret_payload(payload) {
        return None;
    }
    let obj = payload.as_object()?;
    const WHITELIST: &[&str] = &[
        "title",
        "objective",
        "goal",
        "text",
        "message",
        "prompt",
        "summary",
        "error",
        "reason",
        "tool",
        "toolName",
        "name",
        "command",
        "statement",
        "rationale",
    ];
    let mut parts: Vec<String> = Vec::new();
    for key in WHITELIST {
        if let Some(val) = obj.get(*key).and_then(Value::as_str)
            && let Some(clean) = sanitize_excerpt_text(val)
            && !parts.iter().any(|p| p == &clean)
        {
            parts.push(clean);
        }
    }
    if let Some(gate_obj) = obj.get("gate").and_then(Value::as_object) {
        for key in ["title", "summary", "reason"] {
            if let Some(val) = gate_obj.get(key).and_then(Value::as_str)
                && let Some(clean) = sanitize_excerpt_text(val)
                && !parts.iter().any(|p| p == &clean)
            {
                parts.push(clean);
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(truncate_chars(&parts.join(" · "), FTS_MAX_BODY_CHARS))
}

/// Indexes a single event row into `events_fts` using `rowid = seq`.
pub fn index_event_fts_tx(
    conn: &Connection,
    seq: i64,
    task_id: Option<&str>,
    kind: &str,
    payload: &Value,
) -> rusqlite::Result<()> {
    let Some(body) = extract_searchable_event_text(kind, payload) else {
        return Ok(());
    };
    conn.execute(
        "INSERT OR REPLACE INTO events_fts(rowid, task_id, kind, body) VALUES (?1, ?2, ?3, ?4)",
        params![seq, task_id.unwrap_or(""), kind, body],
    )?;
    Ok(())
}

/// Idempotently backfills `events_fts` for any existing `events` rows not yet indexed.
pub fn backfill_events_fts_conn(conn: &Connection) -> rusqlite::Result<usize> {
    let already_done: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'events_fts_backfilled_v1'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if already_done.as_deref() == Some("1") {
        return Ok(0);
    }

    let rows: Vec<(i64, Option<String>, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT seq, task_id, kind, payload_json FROM events \
             WHERE seq NOT IN (SELECT rowid FROM events_fts) \
             ORDER BY seq ASC",
        )?;
        let mapped = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };

    let mut indexed = 0usize;
    for (seq, task_id, kind, payload_json) in rows {
        let payload: Value = serde_json::from_str(&payload_json).unwrap_or(Value::Null);
        if let Some(body) = extract_searchable_event_text(&kind, &payload) {
            conn.execute(
                "INSERT OR IGNORE INTO events_fts(rowid, task_id, kind, body) VALUES (?1, ?2, ?3, ?4)",
                params![seq, task_id.as_deref().unwrap_or(""), kind, body],
            )?;
            indexed += 1;
        }
    }

    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('events_fts_backfilled_v1', '1')",
        [],
    )?;
    Ok(indexed)
}

/// Sanitizes arbitrary user input into a safe SQLite FTS5 MATCH expression.
/// Punctuation, unbalanced quotes, and bare FTS5 operators never produce SQL syntax errors.
pub fn sanitize_fts5_query(raw: &str) -> Option<String> {
    let mut terms = Vec::new();
    for raw_tok in raw.split_whitespace() {
        let cleaned: String = raw_tok
            .chars()
            .filter(|c| *c != '\0' && *c != '"')
            .collect();
        let trimmed = cleaned.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '/');
        if trimmed.is_empty() || !trimmed.chars().any(char::is_alphanumeric) {
            continue;
        }
        let escaped = trimmed.replace('"', "\"\"");
        terms.push(format!("\"{escaped}\"*"));
        if terms.len() >= FTS_MAX_QUERY_TOKENS {
            break;
        }
    }
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

fn escape_sql_like(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn event_kind_visible(kind: &str, include_gates: bool, include_evidence: bool) -> bool {
    match kind {
        "gate_opened" | "gate_resolved" | "gate_cancelled" | "workflow_approval_requested" => {
            include_gates
        }
        "mobile_verify_completed" => include_evidence,
        _ => true,
    }
}

/// Searches persisted tasks and full-text event transcripts using the read-only connection pool.
pub fn search_tasks_and_events_conn(
    conn: &Connection,
    raw_query: &str,
    limit: Option<i64>,
    include_gates: bool,
    include_evidence: bool,
) -> rusqlite::Result<TaskSearchResponse> {
    let trimmed = raw_query.trim();
    let lim = clamp_search_limit(limit);
    if trimmed.is_empty() {
        return Ok(TaskSearchResponse {
            query: String::new(),
            tasks: Vec::new(),
            events: Vec::new(),
        });
    }

    let like_pat = format!("%{}%", escape_sql_like(&trimmed.to_lowercase()));
    let tasks = {
        let mut stmt = conn.prepare(
            "SELECT id, title, objective, status, cwd, updated_at \
             FROM tasks \
             WHERE lower(title) LIKE ?1 ESCAPE '\\' \
                OR lower(objective) LIKE ?1 ESCAPE '\\' \
                OR lower(cwd) LIKE ?1 ESCAPE '\\' \
             ORDER BY \
                CASE WHEN lower(title) LIKE ?1 ESCAPE '\\' THEN 0 ELSE 1 END ASC, \
                updated_at DESC \
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![like_pat, lim], |r| {
            let title: String = r.get(1)?;
            let objective: String = r.get(2)?;
            let snippet = if !objective.is_empty() {
                truncate_chars(&objective, 160)
            } else {
                truncate_chars(&title, 160)
            };
            Ok(TaskSearchTaskHit {
                task_id: r.get(0)?,
                title,
                objective,
                status: r.get(3)?,
                cwd: r.get(4)?,
                updated_at: r.get(5)?,
                snippet,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let mut events = Vec::new();
    if let Some(fts_query) = sanitize_fts5_query(trimmed) {
        // Fetch slightly more than `lim` if visibility filtering might drop rows.
        let fetch_limit = if include_gates && include_evidence {
            lim
        } else {
            (lim * 2).min(SEARCH_MAX_LIMIT * 2)
        };
        let mut stmt = conn.prepare(
            "SELECT e.task_id, COALESCE(t.title, ''), e.seq, e.task_seq, e.kind, e.ts, \
                    snippet(events_fts, 2, '', '', '…', 24) \
             FROM events_fts \
             JOIN events e ON e.seq = events_fts.rowid \
             LEFT JOIN tasks t ON t.id = e.task_id \
             WHERE events_fts MATCH ?1 \
             ORDER BY bm25(events_fts) ASC, e.seq DESC \
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![fts_query, fetch_limit], |r| {
            let tid: Option<String> = r.get(0)?;
            Ok(TaskSearchEventHit {
                task_id: tid.unwrap_or_default(),
                task_title: r.get(1)?,
                seq: r.get(2)?,
                task_seq: r.get(3)?,
                kind: r.get(4)?,
                ts: r.get(5)?,
                snippet: r.get(6)?,
            })
        })?;
        for row in rows {
            let hit = row?;
            if hit.task_id.is_empty() {
                continue;
            }
            if !event_kind_visible(&hit.kind, include_gates, include_evidence) {
                continue;
            }
            events.push(hit);
            if events.len() as i64 >= lim {
                break;
            }
        }
    }

    Ok(TaskSearchResponse {
        query: trimmed.to_string(),
        tasks,
        events,
    })
}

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

    fn search_tasks_and_events(
        &self,
        query: String,
        limit: Option<i64>,
        include_gates: bool,
        include_evidence: bool,
    ) -> BoxFuture<'_, TaskSearchResponse> {
        let db = self.db.clone();
        Box::pin(async move {
            db.read(move |conn| {
                Ok(search_tasks_and_events_conn(
                    conn,
                    &query,
                    limit,
                    include_gates,
                    include_evidence,
                )?)
            })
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

    #[tokio::test]
    async fn events_fts_after_delete_trigger_removes_deleted_event() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("fts_delete.db")).await.unwrap();
        let seq_to_delete = db
            .run(|conn| {
                conn.execute(
                    "INSERT INTO tasks(id, title, objective, status, mode, driver_kind, cwd, effective_cwd, workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at) \
                     VALUES ('t_del', 'Delete FTS task', 'obj', 'running', 'autonomy', 'omp-rpc', '/tmp', '/tmp', 'shared', 'none', 'A2', 100, 100)",
                    [],
                )?;
                let tx = conn.transaction()?;
                let ev = emit_event_tx(
                    &tx,
                    Some("t_del"),
                    None,
                    "agent_message",
                    json!({ "text": "ECONNREFUSED unique delete trigger needle" }),
                )?;
                tx.commit()?;
                Ok(ev.seq)
            })
            .await
            .unwrap();

        let before = db
            .read(|conn| {
                Ok(search_tasks_and_events_conn(
                    conn,
                    "ECONNREFUSED",
                    Some(20),
                    true,
                    true,
                )?)
            })
            .await
            .unwrap();
        assert_eq!(before.events.len(), 1);
        assert_eq!(before.events[0].seq, seq_to_delete);

        db.run(move |conn| {
            conn.execute("DELETE FROM events WHERE seq = ?1", [seq_to_delete])?;
            Ok(())
        })
        .await
        .unwrap();

        let after = db
            .read(|conn| {
                Ok(search_tasks_and_events_conn(
                    conn,
                    "ECONNREFUSED",
                    Some(20),
                    true,
                    true,
                )?)
            })
            .await
            .unwrap();
        assert!(
            after.events.is_empty(),
            "AFTER DELETE trigger must remove deleted event from events_fts"
        );
    }
}
