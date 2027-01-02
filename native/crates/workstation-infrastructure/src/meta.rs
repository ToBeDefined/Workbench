use crate::db::Db;
use crate::util::map_repo_anyhow;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Arc;
use workstation_application::{BoxFuture, MetaRepository};
use workstation_domain::model::truncate_chars;

pub struct SqliteMetaRepo {
    pub db: Db,
}

impl SqliteMetaRepo {
    pub fn new(db: Db) -> Arc<Self> {
        Arc::new(Self { db })
    }
}

impl MetaRepository for SqliteMetaRepo {
    fn meta_get(&self, key: &str) -> BoxFuture<'_, Option<String>> {
        let db = self.db.clone();
        let k = key.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(meta_get_conn(conn, &k)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn meta_set(&self, key: &str, value: &str) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let k = key.to_string();
        let v = value.to_string();
        Box::pin(async move {
            db.run(move |conn| {
                meta_set_conn(conn, &k, &v)?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn list_local_trusted_task_ids(&self) -> BoxFuture<'_, Vec<String>> {
        let db = self.db.clone();
        Box::pin(async move {
            db.read(|conn| Ok(list_local_trusted_task_ids_conn(conn)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }
}

pub fn meta_get_conn(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key=?1", params![key], |r| {
        r.get(0)
    })
    .optional()
}

pub fn meta_set_conn(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    let v = truncate_chars(value, 32 * 1024);
    conn.execute(
        "INSERT INTO meta(key, value) VALUES(?1,?2) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, v],
    )?;
    Ok(())
}

pub fn list_local_trusted_task_ids_conn(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut st = conn.prepare(
        "SELECT substr(key, 13) FROM meta WHERE key LIKE 'task_origin:%' AND value = 'local'",
    )?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[tokio::test]
    async fn meta_get_set_and_trusted_task_ids_work() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("meta.db")).await.unwrap();
        db.run(|conn| {
            meta_set_conn(conn, "ui.defaultTab", "missions")?;
            meta_set_conn(conn, "task_origin:t1", "local")?;
            meta_set_conn(conn, "task_origin:t2", "remote")?;
            Ok(())
        })
        .await
        .unwrap();

        let (tab, trusted) = db
            .read(|conn| {
                Ok((
                    meta_get_conn(conn, "ui.defaultTab")?,
                    list_local_trusted_task_ids_conn(conn)?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(tab.as_deref(), Some("missions"));
        assert_eq!(trusted, vec!["t1".to_string()]);
    }
}
