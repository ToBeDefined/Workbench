use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::sync::{Semaphore, mpsc, oneshot};

const READ_POOL_SIZE: usize = 4;

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

struct DbInner {
    tx: mpsc::Sender<Job>,
    thread: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
    read_pool: parking_lot::Mutex<Vec<Connection>>,
    read_sem: Arc<Semaphore>,
    read_pool_size: usize,
    read_closed: AtomicBool,
    read_count: AtomicU64,
    pub path: PathBuf,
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
        let db_path = path.to_path_buf();
        let (tx, mut rx) = mpsc::channel::<Job>(1024);
        let thread_path = db_path.clone();
        let (ready_tx, ready_rx) = oneshot::channel::<anyhow::Result<()>>();

        let handle = std::thread::Builder::new()
            .name("workstation-sqlite-writer".into())
            .spawn(move || {
                let init = (|| -> anyhow::Result<Connection> {
                    let conn = Connection::open(&thread_path)?;
                    conn.execute_batch(
                        "PRAGMA journal_mode=WAL;
                         PRAGMA synchronous=NORMAL;
                         PRAGMA foreign_keys=ON;
                         PRAGMA busy_timeout=5000;
                         PRAGMA cache_size=-32768;
                         PRAGMA temp_store=FILE;
                         PRAGMA mmap_size=67108864;
                         PRAGMA wal_autocheckpoint=1000;
                         PRAGMA journal_size_limit=16777216;",
                    )?;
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
                while let Some(job) = rx.blocking_recv() {
                    job(&mut conn);
                }
                let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
                let _ = conn.close();
            })?;

        match ready_rx.await? {
            Ok(()) => {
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
                    .map_err(|e| anyhow::anyhow!("sqlite reader init task panicked: {}", e))??;

                Ok(Self {
                    inner: Arc::new(DbInner {
                        tx,
                        thread: parking_lot::Mutex::new(Some(handle)),
                        read_pool: parking_lot::Mutex::new(readers),
                        read_sem: Arc::new(Semaphore::new(READ_POOL_SIZE)),
                        read_pool_size: READ_POOL_SIZE,
                        read_closed: AtomicBool::new(false),
                        read_count: AtomicU64::new(0),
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

    pub async fn run<F, T>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        self.inner
            .tx
            .send(Box::new(move |conn| {
                let _ = tx.send(f(conn));
            }))
            .await
            .map_err(|_| anyhow::anyhow!("sqlite worker is closed"))?;
        rx.await
            .map_err(|_| anyhow::anyhow!("sqlite worker dropped reply"))?
    }

    pub async fn read<F, T>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        self.inner.read_count.fetch_add(1, Ordering::Relaxed);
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
            let permits = self
                .inner
                .read_sem
                .acquire_many(self.inner.read_pool_size as u32)
                .await
                .ok();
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

            // Clone sender held by self.inner.tx keeps channel open until replaced: send nothing, drop only when last handle drops.
            // For explicit close we use a graceful barrier job that runs checkpoint; thread exits when all Arc clones drop.
            let (tx, rx) = oneshot::channel::<()>();
            let _ = self
                .inner
                .tx
                .send(Box::new(move |conn| {
                    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
                    let _ = tx.send(());
                }))
                .await;
            let _ = rx.await;
            if Arc::strong_count(&self.inner) == 1 {
                // Temporarily drop our sender by waiting for normal drop via placeholder channel not needed;
                // just join on blocking thread to avoid blocking tokio runtime.
                let _ = tokio::task::spawn_blocking(move || {
                    drop(h); // drop join handle; writer thread exits once sender Arc drops on Server drop
                })
                .await;
            }
        }
    }
}

fn init_schema(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "
BEGIN;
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
    archived_at INTEGER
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
    consumed_at INTEGER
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
    conn.execute("UPDATE gates SET consumed_at=COALESCE(resolved_at, 0) WHERE consumed_at IS NULL AND status != 'open'", [])?;
    conn.execute_batch(
        "
CREATE INDEX IF NOT EXISTS idx_gates_unconsumed ON gates(task_id, status, kind) WHERE consumed_at IS NULL;
DELETE FROM meta WHERE key LIKE 'wf_mut:%' OR key LIKE 'wf_budget_done:%' OR key LIKE 'wf_budget_last:%';
",
    )?;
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
