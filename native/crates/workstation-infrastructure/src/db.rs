use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::sync::{Semaphore, mpsc, oneshot};

const READ_POOL_SIZE: usize = 4;

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

enum DbCommand {
    Job(Job),
    Close,
}

struct DbInner {
    tx: mpsc::Sender<DbCommand>,
    thread: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
    read_pool: parking_lot::Mutex<Vec<Connection>>,
    read_sem: Arc<Semaphore>,
    read_pool_size: usize,
    read_closed: AtomicBool,
    read_count: AtomicU64,
    run_count: AtomicU64,
    is_in_memory: bool,
    pub path: PathBuf,
}

enum DbMode {
    File(PathBuf),
    InMemory,
}

#[derive(Clone)]
pub struct Db {
    inner: Arc<DbInner>,
}

fn open_read_connection(path: &Path) -> anyhow::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute_batch(
        "PRAGMA query_only=ON;
         PRAGMA busy_timeout=5000;
         PRAGMA cache_size=-16384;
         PRAGMA mmap_size=67108864;",
    )?;
    Ok(conn)
}

impl Db {
    pub async fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Self::open_with_mode(DbMode::File(path.to_path_buf())).await
    }

    pub async fn open_in_memory() -> anyhow::Result<Self> {
        Self::open_with_mode(DbMode::InMemory).await
    }

    async fn open_with_mode(mode: DbMode) -> anyhow::Result<Self> {
        let is_in_memory = matches!(mode, DbMode::InMemory);
        let db_path = match &mode {
            DbMode::File(path) => path.clone(),
            DbMode::InMemory => PathBuf::from(":memory:"),
        };
        let (tx, mut rx) = mpsc::channel::<DbCommand>(1024);
        let (ready_tx, ready_rx) = oneshot::channel::<anyhow::Result<()>>();

        let handle = std::thread::Builder::new()
            .name("workstation-sqlite-writer".into())
            .spawn(move || {
                let init = (|| -> anyhow::Result<Connection> {
                    let conn = match &mode {
                        DbMode::File(thread_path) => {
                            let conn = Connection::open(thread_path)?;
                            conn.execute_batch(
                                "PRAGMA busy_timeout=5000;
                                 PRAGMA journal_mode=WAL;
                                 PRAGMA synchronous=NORMAL;
                                 PRAGMA foreign_keys=ON;
                                 PRAGMA cache_size=-32768;
                                 PRAGMA temp_store=FILE;
                                 PRAGMA mmap_size=67108864;
                                 PRAGMA wal_autocheckpoint=1000;
                                 PRAGMA journal_size_limit=16777216;",
                            )?;
                            conn
                        }
                        DbMode::InMemory => {
                            let conn = Connection::open_in_memory()?;
                            conn.execute_batch(
                                "PRAGMA busy_timeout=5000;
                                 PRAGMA foreign_keys=ON;",
                            )?;
                            conn
                        }
                    };
                    init_schema(&conn)?;
                    Ok(conn)
                })();
                let mut conn = match init {
                    Ok(c) => {
                        let _ = ready_tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(anyhow::anyhow!("{}", e)));
                        return;
                    }
                };
                while let Some(cmd) = rx.blocking_recv() {
                    match cmd {
                        DbCommand::Job(job) => job(&mut conn),
                        DbCommand::Close => break,
                    }
                }
                if !is_in_memory {
                    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
                }
                let _ = conn.close();
            })?;

        match ready_rx.await? {
            Ok(()) => {
                let (readers, read_pool_size) = if is_in_memory {
                    (Vec::new(), 0)
                } else {
                    let reader_path = db_path.clone();
                    let readers =
                        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Connection>> {
                            let mut conns = Vec::with_capacity(READ_POOL_SIZE);
                            for _ in 0..READ_POOL_SIZE {
                                conns.push(open_read_connection(&reader_path)?);
                            }
                            Ok(conns)
                        })
                        .await
                        .map_err(|e| {
                            anyhow::anyhow!("sqlite reader init task panicked: {}", e)
                        })??;
                    (readers, READ_POOL_SIZE)
                };

                Ok(Self {
                    inner: Arc::new(DbInner {
                        tx,
                        thread: parking_lot::Mutex::new(Some(handle)),
                        read_pool: parking_lot::Mutex::new(readers),
                        read_sem: Arc::new(Semaphore::new(read_pool_size)),
                        read_pool_size,
                        read_closed: AtomicBool::new(false),
                        read_count: AtomicU64::new(0),
                        run_count: AtomicU64::new(0),
                        is_in_memory,
                        path: db_path,
                    }),
                })
            }
            Err(e) => Err(e),
        }
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    pub fn read_count(&self) -> u64 {
        self.inner.read_count.load(Ordering::Relaxed)
    }

    pub fn reset_read_count(&self) {
        self.inner.read_count.store(0, Ordering::Relaxed);
    }

    pub fn run_count(&self) -> u64 {
        self.inner.run_count.load(Ordering::Relaxed)
    }

    pub fn reset_run_count(&self) {
        self.inner.run_count.store(0, Ordering::Relaxed);
    }

    pub(crate) async fn run<F, T>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        self.inner.run_count.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.inner
            .tx
            .send(DbCommand::Job(Box::new(move |conn| {
                let _ = tx.send(f(conn));
            })))
            .await
            .map_err(|_| anyhow::anyhow!("sqlite worker is closed"))?;
        rx.await
            .map_err(|_| anyhow::anyhow!("sqlite worker dropped reply"))?
    }

    pub(crate) async fn read<F, T>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        if self.inner.read_closed.load(Ordering::Acquire) {
            return Err(anyhow::anyhow!("sqlite read pool is closed"));
        }
        self.inner.read_count.fetch_add(1, Ordering::Relaxed);
        if self.inner.is_in_memory {
            return self.run(f).await;
        }
        let permit = self
            .inner
            .read_sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| anyhow::anyhow!("sqlite read pool is closed"))?;
        if self.inner.read_closed.load(Ordering::Acquire) {
            return Err(anyhow::anyhow!("sqlite read pool is closed"));
        }
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if inner.read_closed.load(Ordering::Acquire) {
                return Err(anyhow::anyhow!("sqlite read pool is closed"));
            }
            let mut conn = match inner.read_pool.lock().pop() {
                Some(c) => c,
                None => open_read_connection(&inner.path)?,
            };
            let res = f(&mut conn);
            if inner.read_closed.load(Ordering::Acquire) {
                let _ = conn.close();
            } else {
                inner.read_pool.lock().push(conn);
            }
            res
        })
        .await
        .map_err(|e| anyhow::anyhow!("sqlite read worker panicked: {}", e))?
    }

    pub async fn close(&self) {
        let handle = self.inner.thread.lock().take();
        if let Some(h) = handle {
            // Drain all in-flight read-pool queries and close every reader connection before
            // checkpointing the WAL so PRAGMA wal_checkpoint(TRUNCATE) does not hit SQLITE_BUSY.
            self.inner.read_closed.store(true, Ordering::SeqCst);
            let permits = if self.inner.read_pool_size > 0 {
                self.inner
                    .read_sem
                    .acquire_many(self.inner.read_pool_size as u32)
                    .await
                    .ok()
            } else {
                None
            };
            self.inner.read_sem.close();
            let conns = std::mem::take(&mut *self.inner.read_pool.lock());
            if !conns.is_empty() {
                let _ = tokio::task::spawn_blocking(move || {
                    for conn in conns {
                        let _ = conn.close();
                    }
                })
                .await;
            }
            drop(permits);

            // Signal the writer thread to exit so it runs a single WAL checkpoint,
            // closes the SQLite connection, and releases all file locks before close() returns.
            let _ = self.inner.tx.send(DbCommand::Close).await;
            let _ = tokio::task::spawn_blocking(move || {
                let _ = h.join();
            })
            .await;
        }
    }
}

fn init_schema(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT OR REPLACE INTO meta(key, value) VALUES ('schema_version', '1'), ('engine', 'rust-workstation-server');

CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    objective TEXT NOT NULL,
    status TEXT NOT NULL,
    mode TEXT NOT NULL,
    driver_kind TEXT NOT NULL,
    cwd TEXT NOT NULL,
    effective_cwd TEXT NOT NULL,
    workspace_mode TEXT NOT NULL,
    isolation_mode TEXT NOT NULL,
    autonomy_profile TEXT NOT NULL,
    verify_commands_json TEXT NOT NULL DEFAULT '[]',
    protected_paths_json TEXT NOT NULL DEFAULT '[]',
    budget_usd REAL,
    spent_usd REAL NOT NULL DEFAULT 0,
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 4,
    thread_id TEXT,
    active_run_id TEXT,
    pool_slot_id TEXT,
    parent_task_id TEXT,
    last_task_seq INTEGER NOT NULL DEFAULT 0,
    last_event_seq INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    failure_sig TEXT NOT NULL DEFAULT '',
    repeat_fail_count INTEGER NOT NULL DEFAULT 0,
    idempotency_key TEXT,
    workflow_graph_version INTEGER NOT NULL DEFAULT 1,
    archived_at INTEGER,
    model TEXT,
    reasoning_effort TEXT,
    plan_mode INTEGER NOT NULL DEFAULT 0,
    plan_phase TEXT,
    pr_provider TEXT,
    pr_url TEXT,
    pr_number INTEGER,
    pr_head_sha TEXT,
    ci_status TEXT,
    forked_from_task_id TEXT,
    forked_from_checkpoint_id TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_idem ON tasks(idempotency_key) WHERE idempotency_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_tasks_status_updated ON tasks(status, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_tasks_updated_keyset ON tasks(updated_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_tasks_thread ON tasks(thread_id) WHERE thread_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id, status) WHERE parent_task_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS runs (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    exit_code INTEGER,
    failure_sig TEXT NOT NULL DEFAULT '',
    verify_status TEXT,
    tree_hash TEXT NOT NULL DEFAULT '',
    cost_usd REAL NOT NULL DEFAULT 0,
    tokens INTEGER NOT NULL DEFAULT 0,
    summary TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_runs_task_started ON runs(task_id, started_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_runs_status ON runs(status) WHERE status IN ('running','verifying');

CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT,
    task_seq INTEGER NOT NULL DEFAULT 0,
    run_id TEXT,
    kind TEXT NOT NULL,
    ts INTEGER NOT NULL,
    payload_json TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_events_task_seq ON events(task_id, task_seq) WHERE task_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_events_task_global_seq ON events(task_id, seq) WHERE task_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_events_kind_ts ON events(kind, ts DESC);
CREATE INDEX IF NOT EXISTS idx_events_ts ON events(ts);
CREATE INDEX IF NOT EXISTS idx_events_null_task_ts ON events(ts) WHERE task_id IS NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(
    task_id UNINDEXED,
    kind UNINDEXED,
    body,
    tokenize='unicode61'
);
CREATE TRIGGER IF NOT EXISTS events_fts_ad AFTER DELETE ON events BEGIN
    DELETE FROM events_fts WHERE rowid = old.seq;
END;

CREATE TABLE IF NOT EXISTS hypotheses (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    statement TEXT NOT NULL,
    status TEXT NOT NULL,
    evidence TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_hyp_task ON hypotheses(task_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS decisions (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    title TEXT NOT NULL,
    rationale TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_dec_task ON decisions(task_id, created_at DESC);

CREATE TABLE IF NOT EXISTS work_units (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    title TEXT NOT NULL,
    status TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_wu_task ON work_units(task_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS verifications (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    run_id TEXT,
    attempt INTEGER NOT NULL,
    status TEXT NOT NULL,
    commands_json TEXT NOT NULL,
    tree_hash TEXT NOT NULL,
    baseline_tree_hash TEXT NOT NULL,
    protected_violations_json TEXT NOT NULL,
    log_digest_json TEXT NOT NULL,
    log_artifact_id TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ver_task ON verifications(task_id, created_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS gates (
    id TEXT PRIMARY KEY,
    task_id TEXT,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    risk_class TEXT NOT NULL DEFAULT 'medium',
    action_digest TEXT NOT NULL,
    choices_json TEXT NOT NULL,
    recommended TEXT,
    revision INTEGER NOT NULL DEFAULT 1,
    choice TEXT,
    context_json TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL,
    resolved_at INTEGER,
    idempotency_key TEXT
);
CREATE INDEX IF NOT EXISTS idx_gates_open ON gates(created_at ASC, id ASC) WHERE status = 'open';
CREATE INDEX IF NOT EXISTS idx_gates_closed_resolved ON gates(COALESCE(resolved_at, created_at)) WHERE status != 'open';
CREATE INDEX IF NOT EXISTS idx_gates_task ON gates(task_id, created_at DESC) WHERE task_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_gates_idem ON gates(idempotency_key) WHERE idempotency_key IS NOT NULL;

CREATE TABLE IF NOT EXISTS gate_notes (
    gate_id TEXT PRIMARY KEY,
    note TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS steer_items (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    text TEXT NOT NULL,
    mode TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    consumed_at INTEGER,
    attachments_json TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS idx_steer_queued ON steer_items(task_id, created_at ASC) WHERE status = 'queued';

CREATE TABLE IF NOT EXISTS writer_leases (
    scope TEXT PRIMARY KEY,
    holder_task_id TEXT NOT NULL,
    holder_run_id TEXT,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_wl_exp ON writer_leases(expires_at);

CREATE TABLE IF NOT EXISTS pool_slots (
    id TEXT PRIMARY KEY,
    root_path TEXT NOT NULL UNIQUE,
    label TEXT NOT NULL,
    state TEXT NOT NULL,
    holder_task_id TEXT,
    lease_expires_at INTEGER,
    project_mode TEXT NOT NULL DEFAULT 'directory-pool',
    reset_cmd TEXT
);
CREATE INDEX IF NOT EXISTS idx_pool_state ON pool_slots(state);

CREATE TABLE IF NOT EXISTS device_leases (
    device_id TEXT PRIMARY KEY,
    platform TEXT NOT NULL,
    name TEXT NOT NULL,
    state TEXT NOT NULL,
    holder_task_id TEXT,
    lease_expires_at INTEGER
);

CREATE TABLE IF NOT EXISTS capsules (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    from_driver TEXT NOT NULL,
    to_driver TEXT NOT NULL,
    summary_md TEXT NOT NULL,
    estimated_tokens INTEGER NOT NULL,
    omitted_count INTEGER NOT NULL,
    capsule_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_cap_task ON capsules(task_id, created_at DESC);

CREATE TABLE IF NOT EXISTS auth_tokens (
    token_hash TEXT PRIMARY KEY,
    principal_id TEXT NOT NULL,
    scopes_json TEXT NOT NULL,
    kind TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER,
    revoked INTEGER NOT NULL DEFAULT 0,
    jwk_thumbprint TEXT
);

CREATE TABLE IF NOT EXISTS dpop_jti (
    jti TEXT PRIMARY KEY,
    seen_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_jti_time ON dpop_jti(seen_at);

CREATE TABLE IF NOT EXISTS totp_last_counter (
    scope_key TEXT PRIMARY KEY,
    last_counter INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS task_specs (
    task_id TEXT PRIMARY KEY,
    mobile_spec_json TEXT,
    workflow_spec_json TEXT,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workflow_nodes (
    parent_task_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    title TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    child_task_id TEXT,
    attempt INTEGER NOT NULL DEFAULT 0,
    summary TEXT NOT NULL DEFAULT '',
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (parent_task_id, node_id)
);
CREATE INDEX IF NOT EXISTS idx_wfn_parent ON workflow_nodes(parent_task_id, status);
CREATE INDEX IF NOT EXISTS idx_wfn_active ON workflow_nodes(parent_task_id) WHERE status IN ('running', 'waiting_gate');

CREATE TABLE IF NOT EXISTS workflow_templates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT 'custom',
    tags_json TEXT NOT NULL DEFAULT '[]',
    builtin INTEGER NOT NULL DEFAULT 0,
    head_version INTEGER NOT NULL DEFAULT 0,
    published_spec_json TEXT,
    layout_json TEXT NOT NULL DEFAULT '{}',
    draft_json TEXT,
    archived INTEGER NOT NULL DEFAULT 0,
    use_count INTEGER NOT NULL DEFAULT 0,
    last_used_at INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_wft_list ON workflow_templates(archived, category, updated_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS workflow_template_versions (
    template_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    spec_json TEXT NOT NULL,
    layout_json TEXT NOT NULL DEFAULT '{}',
    note TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    PRIMARY KEY (template_id, version)
);
CREATE INDEX IF NOT EXISTS idx_wftv_time ON workflow_template_versions(template_id, created_at DESC);

CREATE TABLE IF NOT EXISTS workflow_graph_versions (
    task_id TEXT NOT NULL,
    graph_version INTEGER NOT NULL,
    previous_version INTEGER NOT NULL DEFAULT 1,
    spec_json TEXT NOT NULL,
    ops_json TEXT NOT NULL DEFAULT '[]',
    actor TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '',
    idempotency_key TEXT,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (task_id, graph_version)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_wfgv_idem
    ON workflow_graph_versions(task_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_wfgv_task_time
    ON workflow_graph_versions(task_id, created_at DESC);
CREATE TABLE IF NOT EXISTS workflow_idempotency (
    scope TEXT NOT NULL,
    task_id TEXT NOT NULL,
    idem_key TEXT NOT NULL,
    first_response_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (scope, task_id, idem_key)
);
CREATE INDEX IF NOT EXISTS idx_wfid_created ON workflow_idempotency(created_at);

CREATE TABLE IF NOT EXISTS mobile_runs (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    device_id TEXT NOT NULL,
    status TEXT NOT NULL,
    summary TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_mobile_runs_task ON mobile_runs(task_id, created_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS checkpoints (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    tree_oid TEXT NOT NULL,
    tree_hash TEXT NOT NULL,
    ref_name TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_checkpoints_task ON checkpoints(task_id, created_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS policy_rules (
    id TEXT PRIMARY KEY,
    scope TEXT NOT NULL,
    workspace_root TEXT NOT NULL DEFAULT '',
    program TEXT NOT NULL,
    prefix_tokens_json TEXT NOT NULL DEFAULT '[]',
    max_risk_class TEXT NOT NULL DEFAULT 'medium',
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL DEFAULT 'user'
);
CREATE INDEX IF NOT EXISTS idx_policy_rules_scope_ws ON policy_rules(scope, workspace_root, program);

PRAGMA user_version = 3;
COMMIT;
",
    )?;
    ensure_column(
        conn,
        "tasks",
        "workflow_graph_version",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    ensure_column(conn, "tasks", "archived_at", "INTEGER")?;
    ensure_column(conn, "tasks", "model", "TEXT")?;
    ensure_column(conn, "tasks", "reasoning_effort", "TEXT")?;
    ensure_column(conn, "tasks", "plan_mode", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "tasks", "plan_phase", "TEXT")?;
    ensure_column(conn, "tasks", "worktree_repo_root", "TEXT")?;
    ensure_column(conn, "tasks", "worktree_path", "TEXT")?;
    ensure_column(conn, "tasks", "pr_provider", "TEXT")?;
    ensure_column(conn, "tasks", "pr_url", "TEXT")?;
    ensure_column(conn, "tasks", "pr_number", "INTEGER")?;
    ensure_column(conn, "tasks", "pr_head_sha", "TEXT")?;
    ensure_column(conn, "tasks", "ci_status", "TEXT")?;
    ensure_column(conn, "tasks", "forked_from_task_id", "TEXT")?;
    ensure_column(conn, "tasks", "forked_from_checkpoint_id", "TEXT")?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_tasks_archived_updated ON tasks(archived_at, updated_at DESC);",
    )?;
    ensure_column(conn, "task_specs", "source_template_id", "TEXT")?;
    ensure_column(conn, "task_specs", "source_template_version", "INTEGER")?;
    ensure_column(
        conn,
        "task_specs",
        "layout_json",
        "TEXT NOT NULL DEFAULT '{}'",
    )?;
    ensure_column(conn, "gates", "consumed_at", "INTEGER")?;
    ensure_column(
        conn,
        "steer_items",
        "attachments_json",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    conn.execute("UPDATE gates SET consumed_at=COALESCE(resolved_at, 0) WHERE consumed_at IS NULL AND status != 'open'", [])?;
    conn.execute_batch(
        "
CREATE INDEX IF NOT EXISTS idx_gates_unconsumed ON gates(task_id, status, kind) WHERE consumed_at IS NULL;
DELETE FROM meta WHERE key LIKE 'wf_mut:%' OR key LIKE 'wf_budget_done:%' OR key LIKE 'wf_budget_last:%';
",
    )?;
    crate::events::backfill_events_fts_conn(conn)?;
    Ok(())
}

fn ensure_column(conn: &Connection, table: &str, col: &str, decl: &str) -> anyhow::Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", table))?;
    let names: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .flatten()
        .collect();
    if !names.iter().any(|n| n == col) {
        conn.execute_batch(&format!(
            "ALTER TABLE {} ADD COLUMN {} {}",
            table, col, decl
        ))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn table_columns(conn: &Connection, table: &str) -> HashSet<String> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({})", table))
            .expect("table_info");
        stmt.query_map([], |r| r.get::<_, String>(1))
            .expect("query columns")
            .flatten()
            .collect()
    }

    #[tokio::test]
    async fn open_in_memory_initializes_schema_pragmas_and_read_path() {
        let db = Db::open_in_memory().await.expect("open in-memory db");
        assert_eq!(db.path(), Path::new(":memory:"));

        let (fk, user_version, tables): (i64, i64, HashSet<String>) = db
            .run(|conn| {
                let fk: i64 = conn.query_row("PRAGMA foreign_keys;", [], |r| r.get(0))?;
                let user_version: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
                let mut stmt =
                    conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
                let tables: HashSet<String> = stmt
                    .query_map([], |r| r.get::<_, String>(0))?
                    .flatten()
                    .collect();
                Ok((fk, user_version, tables))
            })
            .await
            .expect("inspect schema");

        assert_eq!(fk, 1);
        assert_eq!(user_version, 3);
        for expected in [
            "meta",
            "tasks",
            "runs",
            "events",
            "gates",
            "task_specs",
            "workflow_nodes",
            "workflow_graph_versions",
            "workflow_idempotency",
            "checkpoints",
            "policy_rules",
        ] {
            assert!(tables.contains(expected), "missing table {expected}");
        }

        // Writes through `run` must be visible through `read` on the same in-memory connection.
        db.run(|conn| {
            conn.execute("INSERT INTO meta(key, value) VALUES ('probe', 'ok')", [])?;
            Ok(())
        })
        .await
        .expect("insert probe");

        let probe: String = db
            .read(|conn| {
                Ok(
                    conn.query_row("SELECT value FROM meta WHERE key = 'probe'", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .await
            .expect("read probe");
        assert_eq!(probe, "ok");

        db.close().await;
        assert!(db.read(|_| Ok(())).await.is_err());
    }

    #[tokio::test]
    async fn open_file_backed_db_in_tempdir_enables_wal_and_read_pool() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("nested").join("workstation.db");

        let db = Db::open(&db_path).await.expect("open file db");
        assert_eq!(db.path(), db_path.as_path());
        assert!(db_path.exists());

        let (journal_mode, user_version): (String, i64) = db
            .run(|conn| {
                let jm: String = conn.query_row("PRAGMA journal_mode;", [], |r| r.get(0))?;
                let uv: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
                conn.execute("INSERT INTO meta(key, value) VALUES ('disk', 'yes')", [])?;
                Ok((jm, uv))
            })
            .await
            .expect("check wal");

        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        assert_eq!(user_version, 3);

        let disk_val: String = db
            .read(|conn| {
                Ok(
                    conn.query_row("SELECT value FROM meta WHERE key = 'disk'", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .await
            .expect("read via pool");
        assert_eq!(disk_val, "yes");

        db.close().await;
    }

    #[test]
    fn init_schema_upgrades_legacy_tables_backfills_gates_and_cleans_meta() {
        let conn = Connection::open_in_memory().expect("open conn");

        // Create legacy schemas missing columns added via ensure_column.
        conn.execute_batch(
            "
            CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO meta(key, value) VALUES
                ('wf_mut:abc', '1'),
                ('wf_budget_done:t1', '1'),
                ('wf_budget_last:t1', '100'),
                ('keep_me', 'yes');

            CREATE TABLE tasks (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                objective TEXT NOT NULL,
                status TEXT NOT NULL,
                mode TEXT NOT NULL,
                driver_kind TEXT NOT NULL,
                cwd TEXT NOT NULL,
                effective_cwd TEXT NOT NULL,
                workspace_mode TEXT NOT NULL,
                isolation_mode TEXT NOT NULL,
                autonomy_profile TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                idempotency_key TEXT,
                thread_id TEXT,
                parent_task_id TEXT
            );
            INSERT INTO tasks(
                id, title, objective, status, mode, driver_kind, cwd, effective_cwd,
                workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at
            ) VALUES ('t1', 'legacy', 'obj', 'ready', 'workflow', 'codex', '/tmp', '/tmp', 'shared', 'none', 'balanced', 1, 2);

            CREATE TABLE task_specs (
                task_id TEXT PRIMARY KEY,
                mobile_spec_json TEXT,
                workflow_spec_json TEXT,
                updated_at INTEGER NOT NULL
            );
            INSERT INTO task_specs(task_id, workflow_spec_json, updated_at) VALUES ('t1', '{}', 2);

            CREATE TABLE gates (
                id TEXT PRIMARY KEY,
                task_id TEXT,
                kind TEXT NOT NULL,
                status TEXT NOT NULL,
                title TEXT NOT NULL,
                summary TEXT NOT NULL DEFAULT '',
                risk_class TEXT NOT NULL DEFAULT 'medium',
                action_digest TEXT NOT NULL,
                choices_json TEXT NOT NULL,
                recommended TEXT,
                revision INTEGER NOT NULL DEFAULT 1,
                choice TEXT,
                context_json TEXT NOT NULL DEFAULT '{}',
                created_at INTEGER NOT NULL,
                resolved_at INTEGER,
                idempotency_key TEXT
            );
            INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) VALUES
                ('g-open', 't1', 'workflow_approval', 'open', 'Open gate', 'd1', '[]', 10, NULL),
                ('g-resolved', 't1', 'workflow_approval', 'resolved', 'Resolved gate', 'd2', '[]', 11, 1234),
                ('g-cancelled', 't1', 'workflow_approval', 'cancelled', 'Cancelled gate', 'd3', '[]', 12, NULL);
            ",
        )
        .expect("seed legacy schema");

        init_schema(&conn).expect("run migration");

        let task_cols = table_columns(&conn, "tasks");
        assert!(task_cols.contains("workflow_graph_version"));
        assert!(task_cols.contains("archived_at"));
        assert!(task_cols.contains("model"));
        assert!(task_cols.contains("reasoning_effort"));
        assert!(task_cols.contains("worktree_repo_root"));
        assert!(task_cols.contains("worktree_path"));
        assert!(task_cols.contains("pr_provider"));
        assert!(task_cols.contains("pr_url"));
        assert!(task_cols.contains("pr_number"));
        assert!(task_cols.contains("pr_head_sha"));
        assert!(task_cols.contains("ci_status"));

        let spec_cols = table_columns(&conn, "task_specs");
        assert!(spec_cols.contains("source_template_id"));
        assert!(spec_cols.contains("source_template_version"));
        assert!(spec_cols.contains("layout_json"));

        let gate_cols = table_columns(&conn, "gates");
        assert!(gate_cols.contains("consumed_at"));

        let (gv, archived_at, model, reasoning_effort): (i64, Option<i64>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT workflow_graph_version, archived_at, model, reasoning_effort FROM tasks WHERE id = 't1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .expect("query migrated task");
        assert_eq!(gv, 1);
        assert_eq!(archived_at, None);
        assert_eq!(model, None);
        assert_eq!(reasoning_effort, None);

        let layout_json: String = conn
            .query_row(
                "SELECT layout_json FROM task_specs WHERE task_id = 't1'",
                [],
                |r| r.get(0),
            )
            .expect("query migrated task_specs");
        assert_eq!(layout_json, "{}");

        let gate_consumed = |id: &str| -> Option<i64> {
            conn.query_row(
                "SELECT consumed_at FROM gates WHERE id = ?1",
                rusqlite::params![id],
                |r| r.get(0),
            )
            .expect("query gate consumed_at")
        };
        assert_eq!(gate_consumed("g-open"), None);
        assert_eq!(gate_consumed("g-resolved"), Some(1234));
        assert_eq!(gate_consumed("g-cancelled"), Some(0));

        let mut stmt = conn
            .prepare("SELECT key FROM meta ORDER BY key ASC")
            .expect("query meta");
        let meta_keys: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .expect("map meta")
            .flatten()
            .collect();
        assert!(!meta_keys.iter().any(|k| k.starts_with("wf_mut:")));
        assert!(!meta_keys.iter().any(|k| k.starts_with("wf_budget_done:")));
        assert!(!meta_keys.iter().any(|k| k.starts_with("wf_budget_last:")));
        assert!(meta_keys.contains(&"keep_me".to_string()));
        assert!(meta_keys.contains(&"schema_version".to_string()));

        // Re-running init_schema on an already-migrated DB must be idempotent.
        init_schema(&conn).expect("idempotent second init_schema");
    }

    #[test]
    fn init_schema_backfills_legacy_events_into_events_fts_idempotently() {
        let conn = Connection::open_in_memory().expect("open conn");
        conn.execute_batch(
            "
            CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE tasks (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                objective TEXT NOT NULL,
                status TEXT NOT NULL,
                mode TEXT NOT NULL,
                driver_kind TEXT NOT NULL,
                cwd TEXT NOT NULL,
                effective_cwd TEXT NOT NULL,
                workspace_mode TEXT NOT NULL,
                isolation_mode TEXT NOT NULL,
                autonomy_profile TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                idempotency_key TEXT,
                thread_id TEXT,
                parent_task_id TEXT
            );
            INSERT INTO tasks(
                id, title, objective, status, mode, driver_kind, cwd, effective_cwd,
                workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at
            ) VALUES ('t-legacy', 'Legacy task', 'fix auth', 'done', 'autonomy', 'omp-rpc', '/tmp', '/tmp', 'shared', 'none', 'A2', 1, 2);
            CREATE TABLE events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT,
                task_seq INTEGER NOT NULL DEFAULT 0,
                run_id TEXT,
                kind TEXT NOT NULL,
                ts INTEGER NOT NULL,
                payload_json TEXT NOT NULL
            );
            INSERT INTO events(task_id, task_seq, run_id, kind, ts, payload_json)
            VALUES ('t-legacy', 1, NULL, 'agent_message', 100, '{\"text\":\"LegacyBackfillNeedle777\"}');
            ",
        )
        .expect("seed legacy events");

        init_schema(&conn).expect("upgrade and backfill");
        let res = crate::events::search_tasks_and_events_conn(
            &conn,
            "LegacyBackfillNeedle777",
            Some(10),
            true,
            true,
        )
        .expect("search backfilled events");
        assert_eq!(res.events.len(), 1);
        assert_eq!(res.events[0].task_id, "t-legacy");
        assert!(res.events[0].snippet.contains("LegacyBackfillNeedle777"));

        // Second init_schema is idempotent and does not duplicate FTS rows.
        init_schema(&conn).expect("second init_schema");
        let res2 = crate::events::search_tasks_and_events_conn(
            &conn,
            "LegacyBackfillNeedle777",
            Some(10),
            true,
            true,
        )
        .expect("search after second init");
        assert_eq!(res2.events.len(), 1);
    }
}
