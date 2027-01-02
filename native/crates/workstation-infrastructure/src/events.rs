mod fts;
mod queries;
mod repo;
mod search;

pub use fts::{
    backfill_events_fts_conn, extract_searchable_event_text, index_event_fts_tx,
    sanitize_fts5_query,
};
pub use queries::{
    event_from_row, events_after_page_conn, last_agent_message_conn, recent_events_page_conn,
};
pub use repo::SqliteEventRepo;
pub use search::{clamp_search_limit, search_tasks_and_events_conn};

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

    #[tokio::test]
    async fn recent_events_page_before_seq_cursor_and_events_after_compat() {
        // 覆盖原 server store/events 门面：before_seq 翻页与 events_after 前向兼容。
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("page.db")).await.unwrap();
        db.run(|conn| {
            for (id, title) in [("t1", "task1"), ("t2", "task2")] {
                conn.execute(
                    "INSERT INTO tasks(id, title, objective, status, mode, driver_kind, cwd, effective_cwd, workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at) \
                     VALUES (?1, ?2, 'obj', 'running', 'autonomy', 'omp-rpc', '/tmp', '/tmp', 'shared', 'none', 'A2', 100, 100)",
                    rusqlite::params![id, title],
                )?;
            }
            let tx = conn.transaction()?;
            // 模拟 task_created + 10 条 agent_message，供 before_seq 翻页。
            emit_event_tx(&tx, Some("t1"), None, "task_created", json!({}))?;
            for i in 1..=10 {
                emit_event_tx(
                    &tx,
                    Some("t1"),
                    None,
                    "agent_message",
                    json!({ "text": format!("msg-{i}") }),
                )?;
            }
            emit_event_tx(
                &tx,
                Some("t2"),
                None,
                "agent_message",
                json!({ "text": "other" }),
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

        let (page1, has_more1) = db
            .read(|conn| Ok(recent_events_page_conn(conn, Some("t1"), None, 4)?))
            .await
            .unwrap();
        assert_eq!(page1.len(), 4);
        assert!(has_more1);
        let texts1: Vec<&str> = page1
            .iter()
            .map(|e| e.payload["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts1, vec!["msg-7", "msg-8", "msg-9", "msg-10"]);
        assert!(page1.windows(2).all(|w| w[0].seq < w[1].seq));

        let cursor1 = page1[0].seq;
        let (page2, has_more2) = db
            .read(move |conn| Ok(recent_events_page_conn(conn, Some("t1"), Some(cursor1), 4)?))
            .await
            .unwrap();
        assert_eq!(page2.len(), 4);
        assert!(has_more2);
        let texts2: Vec<&str> = page2
            .iter()
            .map(|e| e.payload["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts2, vec!["msg-3", "msg-4", "msg-5", "msg-6"]);

        let cursor2 = page2[0].seq;
        let (page3, has_more3) = db
            .read(move |conn| Ok(recent_events_page_conn(conn, Some("t1"), Some(cursor2), 4)?))
            .await
            .unwrap();
        assert_eq!(page3.len(), 3);
        assert!(!has_more3);
        assert_eq!(page3[0].kind, "task_created");
        assert_eq!(page3[1].payload["text"], "msg-1");
        assert_eq!(page3[2].payload["text"], "msg-2");

        let (fwd, fwd_more) = db
            .read(|conn| Ok(events_after_page_conn(conn, Some("t1"), 0, 6)?))
            .await
            .unwrap();
        assert_eq!(fwd.len(), 6);
        assert!(fwd_more);
        assert_eq!(fwd[0].kind, "task_created");
        assert_eq!(fwd[1].payload["text"], "msg-1");
        assert_eq!(fwd[5].payload["text"], "msg-5");
    }

    #[tokio::test]
    async fn fts5_search_escapes_queries_filters_secrets_and_gate_visibility() {
        // 覆盖原 server store/events 门面：密钥/base64 过滤、gate 可见性与诡异查询转义。
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("fts_filter.db")).await.unwrap();
        db.run(|conn| {
            conn.execute(
                "INSERT INTO tasks(id, title, objective, status, mode, driver_kind, cwd, effective_cwd, workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at) \
                 VALUES ('t_fts', 'Investigate checkout timeout regression', 'obj', 'running', 'autonomy', 'omp-rpc', '/tmp', '/tmp', 'shared', 'none', 'A2', 100, 100)",
                [],
            )?;
            let tx = conn.transaction()?;
            emit_event_tx(
                &tx,
                Some("t_fts"),
                None,
                "agent_message",
                json!({ "text": "Found ECONNREFUSED in PaymentGateway.swift during retry loop" }),
            )?;
            emit_event_tx(
                &tx,
                Some("t_fts"),
                None,
                "agent_message",
                json!({ "text": "Authorization: Bearer sk-live-secret-999999999999 and ghp_supersecrettoken12345" }),
            )?;
            emit_event_tx(
                &tx,
                Some("t_fts"),
                None,
                "tool_result",
                json!({ "text": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAUA" }),
            )?;
            emit_event_tx(
                &tx,
                Some("t_fts"),
                None,
                "gate_opened",
                json!({ "title": "Approve production deploy gate", "isSecret": false }),
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

        let hit = db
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
        assert_eq!(hit.events.len(), 1);
        assert!(hit.events[0].snippet.contains("ECONNREFUSED"));

        for needle in ["sk-live-secret", "ghp_supersecrettoken", "iVBORw0KGgo"] {
            let res = db
                .read(|conn| {
                    Ok(search_tasks_and_events_conn(
                        conn,
                        needle,
                        Some(20),
                        true,
                        true,
                    )?)
                })
                .await
                .unwrap();
            assert!(res.events.is_empty(), "{needle} must not be indexed");
        }

        let with_gates = db
            .read(|conn| {
                Ok(search_tasks_and_events_conn(
                    conn,
                    "production deploy",
                    Some(20),
                    true,
                    true,
                )?)
            })
            .await
            .unwrap();
        assert_eq!(with_gates.events.len(), 1);
        let without_gates = db
            .read(|conn| {
                Ok(search_tasks_and_events_conn(
                    conn,
                    "production deploy",
                    Some(20),
                    false,
                    true,
                )?)
            })
            .await
            .unwrap();
        assert!(without_gates.events.is_empty());

        for tricky in [
            "\"unbalanced quote",
            "AND OR NOT NEAR () * ^ :",
            "??? !!! ---",
            "PaymentGateway.swift:42",
            "",
            "   ",
        ] {
            let r = db
                .read(|conn| {
                    Ok(search_tasks_and_events_conn(
                        conn,
                        tricky,
                        Some(100),
                        true,
                        true,
                    )?)
                })
                .await;
            assert!(r.is_ok(), "query {tricky:?} failed: {:?}", r.err());
        }
    }
}
