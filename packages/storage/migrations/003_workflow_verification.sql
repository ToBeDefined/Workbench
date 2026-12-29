-- 003_workflow_verification.sql (M3-STO-01)
-- M3 device inventory/leases, verification evidence, review findings and durable workflow run state.
-- FKs only target M0/M1 tables (tasks, work_units, threads, devices in this migration) or stable logical ids.
-- min_reader_version: 1

PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS devices (
  id TEXT PRIMARY KEY,
  platform TEXT NOT NULL CHECK (platform IN ('ios', 'android')),
  kind TEXT NOT NULL CHECK (kind IN ('simulator', 'emulator', 'physical')),
  native_id TEXT NOT NULL,
  name TEXT NOT NULL,
  os_version TEXT NOT NULL DEFAULT '',
  runtime_or_image TEXT NOT NULL DEFAULT '',
  model_identifier TEXT NOT NULL DEFAULT '',
  owned_by_workbench INTEGER NOT NULL DEFAULT 0 CHECK (owned_by_workbench IN (0, 1)),
  pool_id TEXT NOT NULL DEFAULT 'default',
  host_runner_id TEXT NOT NULL DEFAULT 'local',
  capabilities_json TEXT NOT NULL DEFAULT '{}',
  labels_json TEXT NOT NULL DEFAULT '{}',
  state TEXT NOT NULL DEFAULT 'clean' CHECK (state IN ('clean', 'dirty', 'quarantined', 'offline')),
  last_seen_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE (platform, native_id)
);
CREATE INDEX IF NOT EXISTS devices_pool_state ON devices(pool_id, state);
CREATE INDEX IF NOT EXISTS devices_platform_state ON devices(platform, state);
CREATE INDEX IF NOT EXISTS devices_owned_pool ON devices(owned_by_workbench, pool_id);

CREATE TABLE IF NOT EXISTS device_leases (
  lease_id TEXT PRIMARY KEY,
  device_id TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  native_id TEXT NOT NULL DEFAULT '',
  fencing_token INTEGER NOT NULL CHECK (fencing_token >= 0),
  state TEXT NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'releasing', 'released', 'expired')),
  owned_by_workbench_snapshot INTEGER NOT NULL DEFAULT 0 CHECK (owned_by_workbench_snapshot IN (0, 1)),
  cleanup_policy TEXT NOT NULL DEFAULT 'L1',
  runner_id TEXT,
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  run_id TEXT,
  work_unit_id TEXT REFERENCES work_units(id) ON DELETE SET NULL,
  attempt_id TEXT,
  owner_pid INTEGER,
  process_start_token TEXT,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  acquired_at INTEGER NOT NULL,
  heartbeat_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  released_at INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS device_leases_one_active_per_device
  ON device_leases(device_id) WHERE state IN ('active', 'releasing');
CREATE INDEX IF NOT EXISTS device_leases_expires_active
  ON device_leases(expires_at) WHERE state IN ('active', 'releasing');
CREATE INDEX IF NOT EXISTS device_leases_task ON device_leases(task_id, acquired_at DESC);
CREATE INDEX IF NOT EXISTS device_leases_owner ON device_leases(state, owner_pid) WHERE owner_pid IS NOT NULL;

CREATE TABLE IF NOT EXISTS verification_evidence (
  id TEXT PRIMARY KEY,
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  work_unit_id TEXT REFERENCES work_units(id) ON DELETE SET NULL,
  gate_id TEXT,
  criterion_id TEXT,
  kind TEXT NOT NULL CHECK (kind IN ('unit_test', 'build', 'lint', 'typecheck', 'ui_test', 'screenshot', 'manual', 'review', 'ci', 'command')),
  verdict TEXT NOT NULL CHECK (verdict IN ('pass', 'fail', 'inconclusive', 'infrastructure_error')),
  tree_hash TEXT NOT NULL,
  build_artifact_sha TEXT,
  head_commit_sha TEXT,
  worktree_id TEXT,
  runner_id TEXT,
  device_id TEXT,
  job_id TEXT,
  summary TEXT,
  original_failure_seen INTEGER NOT NULL DEFAULT 0 CHECK (original_failure_seen IN (0, 1)),
  artifacts_json TEXT NOT NULL DEFAULT '[]',
  provenance_json TEXT,
  toolchain_json TEXT,
  attempts_json TEXT,
  duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
  started_at INTEGER,
  created_at INTEGER NOT NULL,
  expires_at INTEGER
);
CREATE INDEX IF NOT EXISTS verification_evidence_task_tree ON verification_evidence(task_id, tree_hash, created_at DESC);
CREATE INDEX IF NOT EXISTS verification_evidence_unit_gate ON verification_evidence(work_unit_id, gate_id, created_at DESC);
CREATE INDEX IF NOT EXISTS verification_evidence_gate_tree ON verification_evidence(gate_id, tree_hash, verdict);
CREATE INDEX IF NOT EXISTS verification_evidence_expires ON verification_evidence(expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS verification_evidence_job ON verification_evidence(job_id) WHERE job_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS review_findings (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  dedupe_key TEXT NOT NULL,
  severity TEXT NOT NULL DEFAULT 'P2',
  blocking INTEGER NOT NULL DEFAULT 0 CHECK (blocking IN (0, 1)),
  status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved', 'dismissed', 'superseded')),
  title TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL DEFAULT '',
  file_path TEXT,
  line_start INTEGER,
  line_end INTEGER,
  source TEXT NOT NULL DEFAULT 'review',
  author_kind TEXT,
  thread_id TEXT REFERENCES threads(id) ON DELETE SET NULL,
  evidence_id TEXT REFERENCES verification_evidence(id) ON DELETE SET NULL,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE (task_id, dedupe_key)
);
CREATE INDEX IF NOT EXISTS review_findings_task_status_blocking ON review_findings(task_id, status, blocking);
CREATE INDEX IF NOT EXISTS review_findings_evidence ON review_findings(evidence_id) WHERE evidence_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS workflow_runs (
  id TEXT PRIMARY KEY,
  workflow_id TEXT NOT NULL,
  task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
  parent_run_id TEXT REFERENCES workflow_runs(id) ON DELETE SET NULL,
  status TEXT NOT NULL,
  current_node_id TEXT,
  tree_hash TEXT,
  ir_json TEXT NOT NULL DEFAULT '{}',
  state_json TEXT NOT NULL DEFAULT '{}',
  budget_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  started_at INTEGER,
  terminal_at INTEGER
);
CREATE INDEX IF NOT EXISTS workflow_runs_status_updated ON workflow_runs(status, updated_at DESC);
CREATE INDEX IF NOT EXISTS workflow_runs_task ON workflow_runs(task_id, created_at DESC);
CREATE INDEX IF NOT EXISTS workflow_runs_parent ON workflow_runs(parent_run_id) WHERE parent_run_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS workflow_node_attempts (
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
  node_id TEXT NOT NULL,
  attempt INTEGER NOT NULL CHECK (attempt >= 1),
  execution_id TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'agent_task',
  status TEXT NOT NULL,
  outcome TEXT,
  input_json TEXT NOT NULL DEFAULT '{}',
  output_json TEXT,
  error TEXT,
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  updated_at INTEGER NOT NULL,
  UNIQUE (run_id, node_id, attempt),
  UNIQUE (run_id, execution_id)
);
CREATE INDEX IF NOT EXISTS workflow_attempts_run_status ON workflow_node_attempts(run_id, status);
CREATE INDEX IF NOT EXISTS workflow_attempts_node ON workflow_node_attempts(run_id, node_id, attempt DESC);

CREATE TABLE IF NOT EXISTS workflow_timers (
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
  node_id TEXT,
  kind TEXT NOT NULL DEFAULT 'sleep',
  fire_at INTEGER NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'fired', 'cancelled')),
  payload_json TEXT NOT NULL DEFAULT '{}',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS workflow_timers_due ON workflow_timers(fire_at) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS workflow_timers_run_status ON workflow_timers(run_id, status);

CREATE TABLE IF NOT EXISTS workflow_outputs (
  run_id TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
  node_id TEXT NOT NULL,
  key TEXT NOT NULL,
  value_json TEXT NOT NULL,
  attempt_id TEXT,
  tree_hash TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (run_id, node_id, key)
);
CREATE INDEX IF NOT EXISTS workflow_outputs_run ON workflow_outputs(run_id, updated_at DESC);
