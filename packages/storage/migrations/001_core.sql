-- Pre-authored by the architecture plan and verified against Node 24 node:sqlite.
-- Executed inside a single BEGIN IMMEDIATE ... COMMIT transaction by @wb/storage.

PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS schema_migrations (
  version INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  checksum TEXT NOT NULL,
  applied_at INTEGER NOT NULL,
  min_reader_version INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS command_receipts (
  command_id TEXT PRIMARY KEY,
  principal_id TEXT NOT NULL,
  payload_hash TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('received', 'committed', 'failed')),
  result_json TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  objective TEXT NOT NULL,
  status TEXT NOT NULL,
  autonomy_profile TEXT NOT NULL,
  budget_json TEXT NOT NULL,
  spec_json TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  terminal_at INTEGER
);
CREATE INDEX IF NOT EXISTS tasks_status_updated ON tasks(status, updated_at DESC);

CREATE TABLE IF NOT EXISTS threads (
  id TEXT PRIMARY KEY,
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  title TEXT,
  parent_thread_id TEXT REFERENCES threads(id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS threads_task ON threads(task_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  event_id TEXT NOT NULL UNIQUE,
  epoch TEXT NOT NULL,
  thread_id TEXT REFERENCES threads(id) ON DELETE SET NULL,
  run_id TEXT,
  work_unit_id TEXT,
  type TEXT NOT NULL,
  schema_version INTEGER NOT NULL,
  dedupe_key TEXT,
  causation_id TEXT,
  tree_hash TEXT,
  occurred_at INTEGER NOT NULL,
  payload_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS events_thread_seq ON events(thread_id, seq);
CREATE INDEX IF NOT EXISTS events_run_seq ON events(run_id, seq);
CREATE UNIQUE INDEX IF NOT EXISTS events_dedupe_unique
  ON events(dedupe_key) WHERE dedupe_key IS NOT NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(
  event_id UNINDEXED,
  thread_id,
  body,
  tokenize = 'unicode61'
);
-- Insert into events_fts with explicit rowid = events.seq; DELETE on events cascades by trigger to prevent FTS leakage.
CREATE TRIGGER IF NOT EXISTS events_fts_ad AFTER DELETE ON events BEGIN
  DELETE FROM events_fts WHERE rowid = old.seq;
END;

CREATE TABLE IF NOT EXISTS thread_heads (
  thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
  epoch TEXT NOT NULL,
  last_seq INTEGER NOT NULL DEFAULT 0,
  context_boundary_seq INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS work_units (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  parent_id TEXT REFERENCES work_units(id) ON DELETE SET NULL,
  title TEXT NOT NULL,
  kind TEXT NOT NULL,
  status TEXT NOT NULL,
  depends_on_json TEXT NOT NULL,
  outcome TEXT,
  generation INTEGER NOT NULL DEFAULT 0,
  tree_hash TEXT,
  spec_json TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS work_units_task_status ON work_units(task_id, status);

CREATE TABLE IF NOT EXISTS outbox (
  id TEXT PRIMARY KEY,
  lane TEXT NOT NULL,
  kind TEXT NOT NULL,
  run_id TEXT,
  work_unit_id TEXT,
  generation INTEGER NOT NULL,
  dedupe_key TEXT NOT NULL UNIQUE,
  payload_json TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('pending', 'leased', 'done', 'failed', 'cancelled', 'orphaned')),
  lease_owner TEXT,
  lease_expires_at INTEGER,
  attempts INTEGER NOT NULL DEFAULT 0,
  not_before INTEGER NOT NULL,
  last_error TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS outbox_poll ON outbox(lane, status, not_before, lease_expires_at);

CREATE TABLE IF NOT EXISTS inbox_dedup (
  source TEXT NOT NULL,
  external_id TEXT NOT NULL,
  received_at INTEGER NOT NULL,
  PRIMARY KEY (source, external_id)
);

CREATE TABLE IF NOT EXISTS artifacts (
  sha256 TEXT PRIMARY KEY,
  bytes INTEGER NOT NULL CHECK (bytes >= 0),
  mime_type TEXT NOT NULL,
  rel_path TEXT NOT NULL,
  keep_until INTEGER,
  created_at INTEGER NOT NULL
);

-- GC reachability is computed from links, never from drift-prone mutable ref_count counters.
CREATE TABLE IF NOT EXISTS artifact_links (
  sha256 TEXT NOT NULL REFERENCES artifacts(sha256),
  owner_kind TEXT NOT NULL,
  owner_id TEXT NOT NULL,
  PRIMARY KEY (sha256, owner_kind, owner_id)
);
CREATE INDEX IF NOT EXISTS artifact_links_owner ON artifact_links(owner_kind, owner_id);

CREATE TABLE IF NOT EXISTS worktrees (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  runner_id TEXT NOT NULL,
  root_path TEXT NOT NULL UNIQUE,
  branch TEXT NOT NULL,
  base_sha TEXT NOT NULL,
  status TEXT NOT NULL,
  owner_task_id TEXT,
  fencing_generation INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS checkpoints (
  id TEXT PRIMARY KEY,
  worktree_id TEXT NOT NULL REFERENCES worktrees(id) ON DELETE CASCADE,
  tree_oid TEXT NOT NULL,
  commit_oid TEXT,
  ref_name TEXT,
  parent_id TEXT REFERENCES checkpoints(id) ON DELETE SET NULL,
  meta_json TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS checkpoints_worktree_time ON checkpoints(worktree_id, created_at DESC);

CREATE TABLE IF NOT EXISTS session_bindings (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  driver_kind TEXT NOT NULL,
  driver_instance_id TEXT NOT NULL,
  runner_id TEXT NOT NULL,
  native_session_id TEXT,
  session_file_path TEXT,
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,
  workspace_set_id TEXT REFERENCES workspace_sets(id) ON DELETE SET NULL,
  pool_slot_id TEXT REFERENCES pool_slots(id) ON DELETE SET NULL,
  pid INTEGER,
  pgid INTEGER,
  status TEXT NOT NULL,
  -- Set ONLY while holding the live writer lease; cleared to NULL on release/close/park.
  -- NULL values do not collide in SQLite unique indexes, preserving historical bindings.
  active_writer_key TEXT,
  fencing_generation INTEGER NOT NULL DEFAULT 1,
  capabilities_json TEXT NOT NULL,
  config_json TEXT NOT NULL,
  last_native_seq INTEGER NOT NULL DEFAULT 0,
  last_delivered_event_seq INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS session_bindings_active_writer_unique
  ON session_bindings(active_writer_key) WHERE active_writer_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS session_bindings_thread ON session_bindings(thread_id, created_at DESC);
CREATE INDEX IF NOT EXISTS session_bindings_native ON session_bindings(driver_kind, native_session_id);

CREATE TABLE IF NOT EXISTS prompt_deliveries (
  delivery_id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  binding_id TEXT NOT NULL REFERENCES session_bindings(id) ON DELETE CASCADE,
  logical_turn_key TEXT NOT NULL UNIQUE,
  marker TEXT NOT NULL,
  payload_hash TEXT NOT NULL,
  capsule_hash TEXT NOT NULL,
  event_from_seq INTEGER NOT NULL,
  event_to_seq INTEGER NOT NULL,
  constraint_version INTEGER NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('prepared', 'sent_awaiting_ack', 'delivered', 'uncertain', 'superseded')),
  last_error TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS prompt_deliveries_recovery ON prompt_deliveries(binding_id, status);

CREATE TABLE IF NOT EXISTS gates (
  id TEXT PRIMARY KEY,
  task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
  run_id TEXT,
  work_unit_key TEXT NOT NULL DEFAULT '',
  gate_key TEXT NOT NULL,
  kind TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('open', 'resolved', 'expired', 'cancelled')),
  title TEXT NOT NULL,
  summary TEXT,
  choices_json TEXT NOT NULL,
  recommended TEXT,
  timeout_policy_json TEXT NOT NULL,
  expires_at INTEGER,
  resolution_json TEXT,
  opened_at INTEGER NOT NULL,
  resolved_at INTEGER
);
-- work_unit_key uses '' instead of NULL so the partial unique index always applies.
CREATE UNIQUE INDEX IF NOT EXISTS gates_one_open_per_key
  ON gates(work_unit_key, gate_key) WHERE status = 'open';
CREATE INDEX IF NOT EXISTS gates_status_expiry ON gates(status, expires_at);

CREATE TABLE IF NOT EXISTS jobs (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  lane TEXT NOT NULL,
  status TEXT NOT NULL,
  pid INTEGER,
  pgid INTEGER,
  process_start_token TEXT,
  cwd TEXT NOT NULL,
  argv_json TEXT NOT NULL,
  timeout_ms INTEGER NOT NULL,
  started_at INTEGER,
  ended_at INTEGER,
  exit_code INTEGER,
  signal TEXT,
  tree_hash_before TEXT,
  tree_hash_after TEXT,
  stdout_sha256 TEXT,
  stderr_sha256 TEXT,
  error_json TEXT,
  owner_task_id TEXT,
  owner_binding_id TEXT
);
CREATE INDEX IF NOT EXISTS jobs_status_lane ON jobs(status, lane);

CREATE TABLE IF NOT EXISTS managed_processes (
  id TEXT PRIMARY KEY,
  pid INTEGER NOT NULL,
  pgid INTEGER NOT NULL,
  process_start_token TEXT NOT NULL,
  kind TEXT NOT NULL,
  cwd TEXT NOT NULL,
  argv_json TEXT NOT NULL,
  owner_task_id TEXT,
  owner_job_id TEXT,
  owner_binding_id TEXT,
  status TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  ended_at INTEGER
);
CREATE INDEX IF NOT EXISTS managed_processes_live_pid ON managed_processes(status, pid);

-- Multi-repo / workspace-set extension (verified with node:sqlite; additive only).
CREATE TABLE IF NOT EXISTS workspace_sets (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  runner_id TEXT NOT NULL,
  root_dir TEXT NOT NULL,
  topology TEXT NOT NULL,
  isolation_policy TEXT NOT NULL,
  project_key TEXT NOT NULL,
  state TEXT NOT NULL,
  baseline_json TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  released_at INTEGER
);
-- At most one non-released workspace set per (task_id, runner_id); released history kept.
CREATE UNIQUE INDEX IF NOT EXISTS workspace_sets_active_task_unique
  ON workspace_sets(task_id, runner_id) WHERE released_at IS NULL;
CREATE INDEX IF NOT EXISTS workspace_sets_project ON workspace_sets(project_key, state);

CREATE TABLE IF NOT EXISTS workspace_set_repos (
  id TEXT PRIMARY KEY,
  workspace_set_id TEXT NOT NULL REFERENCES workspace_sets(id) ON DELETE CASCADE,
  repo_id TEXT NOT NULL,
  rel_path TEXT NOT NULL,
  original_root TEXT NOT NULL,
  isolated_dir TEXT NOT NULL,
  mode TEXT NOT NULL,
  base_sha TEXT NOT NULL,
  branch_name TEXT,
  baseline_tree_hash TEXT NOT NULL,
  current_tree_hash TEXT,
  has_changes INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE(workspace_set_id, repo_id),
  UNIQUE(workspace_set_id, rel_path)
);
CREATE INDEX IF NOT EXISTS workspace_set_repos_set ON workspace_set_repos(workspace_set_id, repo_id);

CREATE TABLE IF NOT EXISTS changesets (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  project_key TEXT NOT NULL,
  branch_slug TEXT NOT NULL,
  title TEXT NOT NULL,
  status TEXT NOT NULL,
  loops INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  terminal_at INTEGER
);
CREATE INDEX IF NOT EXISTS changesets_task ON changesets(task_id, status);

CREATE TABLE IF NOT EXISTS changeset_mrs (
  id TEXT PRIMARY KEY,
  changeset_id TEXT NOT NULL REFERENCES changesets(id) ON DELETE CASCADE,
  repo_id TEXT NOT NULL,
  project_path TEXT NOT NULL,
  source_branch TEXT NOT NULL,
  target_branch TEXT NOT NULL,
  base_sha TEXT NOT NULL,
  head_sha TEXT,
  mr_iid INTEGER,
  mr_url TEXT,
  state TEXT NOT NULL,
  ci_status TEXT NOT NULL DEFAULT 'pending',
  pipeline_id TEXT,
  updated_at INTEGER NOT NULL,
  UNIQUE(changeset_id, repo_id)
);
CREATE INDEX IF NOT EXISTS changeset_mrs_sha ON changeset_mrs(project_path, head_sha);

-- Directory pool & unified resource mutex leases (additive; verified with node:sqlite).
CREATE TABLE IF NOT EXISTS directory_pools (
  id TEXT PRIMARY KEY,
  project_key TEXT NOT NULL,
  runner_id TEXT NOT NULL,
  name TEXT NOT NULL,
  parent_dir TEXT NOT NULL,
  ownership TEXT NOT NULL CHECK (ownership IN ('dedicated', 'borrowed')),
  default_enabled INTEGER NOT NULL DEFAULT 0 CHECK (default_enabled IN (0, 1)),
  config_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE(runner_id, parent_dir)
);
CREATE INDEX IF NOT EXISTS directory_pools_project ON directory_pools(project_key, runner_id);

CREATE TABLE IF NOT EXISTS pool_slots (
  id TEXT PRIMARY KEY,
  pool_id TEXT NOT NULL REFERENCES directory_pools(id),
  runner_id TEXT NOT NULL,
  canonical_path TEXT NOT NULL UNIQUE,
  display_name TEXT NOT NULL,
  ownership TEXT NOT NULL CHECK (ownership IN ('dedicated', 'borrowed')),
  state TEXT NOT NULL CHECK (state IN ('admission_pending', 'available', 'reserved', 'active', 'releasing', 'quarantined', 'disabled')),
  enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
  drain_after_release INTEGER NOT NULL DEFAULT 0 CHECK (drain_after_release IN (0, 1)),
  fencing_generation INTEGER NOT NULL DEFAULT 0,
  current_lease_id TEXT,
  tags_json TEXT NOT NULL DEFAULT '[]',
  modules_json TEXT NOT NULL DEFAULT '[]',
  baseline_json TEXT NOT NULL DEFAULT '{}',
  cache_hint_json TEXT NOT NULL DEFAULT '{}',
  last_health_json TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS pool_slots_pool_state ON pool_slots(pool_id, state, enabled);
CREATE INDEX IF NOT EXISTS pool_slots_runner_state ON pool_slots(runner_id, state);
CREATE INDEX IF NOT EXISTS pool_slots_lease ON pool_slots(current_lease_id);

-- Leases are released explicitly by LeaseCoordinator only; FK actions never cascade-delete a live lease.
CREATE TABLE IF NOT EXISTS resource_leases (
  id TEXT PRIMARY KEY,
  resource_key TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('dir-slot', 'project-root', 'in-place', 'path-overlap', 'git-common-meta', 'ftc-user-config', 'ftc-cli-latest', 'build-permit', 'custom')),
  runner_id TEXT NOT NULL,
  owner_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  workspace_set_id TEXT REFERENCES workspace_sets(id) ON DELETE SET NULL,
  pool_slot_id TEXT REFERENCES pool_slots(id),
  canonical_path TEXT,
  fencing_token INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('held', 'releasing', 'released')),
  meta_json TEXT NOT NULL DEFAULT '{}',
  acquired_at INTEGER NOT NULL,
  heartbeat_at INTEGER NOT NULL,
  released_at INTEGER,
  CHECK (kind NOT IN ('dir-slot', 'project-root', 'in-place') OR canonical_path IS NOT NULL),
  CHECK ((state = 'released') = (released_at IS NOT NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS resource_leases_active_key_unique
  ON resource_leases(resource_key) WHERE released_at IS NULL;
CREATE INDEX IF NOT EXISTS resource_leases_active_paths
  ON resource_leases(canonical_path) WHERE released_at IS NULL AND canonical_path IS NOT NULL;
CREATE INDEX IF NOT EXISTS resource_leases_task ON resource_leases(owner_task_id, released_at);
CREATE INDEX IF NOT EXISTS resource_leases_slot ON resource_leases(pool_slot_id, released_at);
CREATE INDEX IF NOT EXISTS resource_leases_runner_state ON resource_leases(runner_id, released_at);

-- Data lifecycle & pool backup retention metadata (additive; verified with node:sqlite).
CREATE INDEX IF NOT EXISTS session_bindings_workspace_set ON session_bindings(workspace_set_id);
CREATE INDEX IF NOT EXISTS session_bindings_pool_slot ON session_bindings(pool_slot_id);

CREATE TABLE IF NOT EXISTS pool_backups (
  id TEXT PRIMARY KEY,
  pool_slot_id TEXT NOT NULL REFERENCES pool_slots(id),
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  lease_id TEXT,
  backup_kind TEXT NOT NULL CHECK (backup_kind IN ('release', 'acquire-pre', 'quarantine', 'manual')),
  tier TEXT NOT NULL CHECK (tier IN ('rolling', 'pinned')),
  manifest_json TEXT NOT NULL,
  keep_until INTEGER,
  cleaned_at INTEGER,
  created_at INTEGER NOT NULL,
  CHECK (tier <> 'pinned' OR keep_until IS NULL)
);
CREATE INDEX IF NOT EXISTS pool_backups_slot_tier_time ON pool_backups(pool_slot_id, tier, created_at DESC);
CREATE INDEX IF NOT EXISTS pool_backups_keep_until ON pool_backups(keep_until) WHERE cleaned_at IS NULL AND tier = 'rolling';

-- Performance & bounded-scan indexes for live outbox polling, TTL sweeps, and CAS GC (verified via EXPLAIN QUERY PLAN).
CREATE INDEX IF NOT EXISTS outbox_live_pending ON outbox(lane, not_before) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS outbox_live_leased ON outbox(lane, lease_expires_at) WHERE status = 'leased';
CREATE INDEX IF NOT EXISTS outbox_status_updated ON outbox(status, updated_at);
CREATE INDEX IF NOT EXISTS inbox_dedup_received ON inbox_dedup(received_at);
CREATE INDEX IF NOT EXISTS command_receipts_status_updated ON command_receipts(status, updated_at) WHERE status IN ('committed', 'failed');
CREATE INDEX IF NOT EXISTS managed_processes_ended ON managed_processes(ended_at) WHERE ended_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS resource_leases_released ON resource_leases(released_at) WHERE released_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS artifacts_created ON artifacts(created_at);
