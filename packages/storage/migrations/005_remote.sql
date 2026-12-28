-- Pre-authored remote security, principals/scopes/sessions/pairing/WebAuthn/audit schema.
-- Verified against Node 24 node:sqlite on top of 001_core.sql; executed inside a single BEGIN IMMEDIATE ... COMMIT by @wb/storage.
-- FK discipline: references ONLY principals/remote_sessions created in this file (or earlier tables); never references later 006+ tables.
-- Deleting principals/sessions physically is forbidden (NO ACTION): revoke via revoked_at / revocation_epoch / authz_version.

CREATE TABLE IF NOT EXISTS principals (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('device', 'runner', 'service', 'human')),
  display_name TEXT NOT NULL,
  public_key_fingerprint TEXT UNIQUE,
  public_key_jwk_json TEXT,
  credential_kinds_json TEXT NOT NULL DEFAULT '[]',
  scopes_json TEXT NOT NULL DEFAULT '[]',
  authz_version INTEGER NOT NULL DEFAULT 1 CHECK (authz_version >= 1),
  revocation_epoch INTEGER NOT NULL DEFAULT 0 CHECK (revocation_epoch >= 0),
  created_at INTEGER NOT NULL,
  last_authenticated_at INTEGER,
  revoked_at INTEGER
);
CREATE INDEX IF NOT EXISTS principals_account ON principals(account_id);
CREATE INDEX IF NOT EXISTS principals_active_kind ON principals(kind) WHERE revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS pairing_invites (
  token_hash TEXT PRIMARY KEY,
  created_by TEXT NOT NULL REFERENCES principals(id),
  account_id TEXT NOT NULL,
  kind_for TEXT NOT NULL DEFAULT 'device' CHECK (kind_for IN ('device', 'human')),
  default_scopes_json TEXT NOT NULL DEFAULT '[]',
  expires_at INTEGER NOT NULL,
  attempt_count INTEGER NOT NULL DEFAULT 0 CHECK (attempt_count >= 0),
  max_attempts INTEGER NOT NULL DEFAULT 5 CHECK (max_attempts >= 1),
  used_at INTEGER,
  used_by TEXT,
  revoked_at INTEGER,
  created_ip_prefix TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS pairing_invites_creator ON pairing_invites(created_by, created_at DESC);
CREATE INDEX IF NOT EXISTS pairing_invites_live_expiry ON pairing_invites(expires_at) WHERE used_at IS NULL AND revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS remote_sessions (
  id TEXT PRIMARY KEY,
  principal_id TEXT NOT NULL REFERENCES principals(id),
  account_id TEXT NOT NULL,
  token_hash TEXT NOT NULL UNIQUE,
  csrf_secret_hash TEXT NOT NULL,
  cnf_jkt TEXT,
  auth_method TEXT NOT NULL CHECK (auth_method IN ('pair-invite', 'webauthn', 'device-challenge', 'step-up-webauthn', 'local-owner')),
  authz_version INTEGER NOT NULL,
  scopes_json TEXT NOT NULL DEFAULT '[]',
  auth_time INTEGER NOT NULL,
  last_step_up_at INTEGER,
  step_up_method TEXT,
  expires_at INTEGER NOT NULL,
  idle_expires_at INTEGER NOT NULL,
  last_seen_at INTEGER NOT NULL,
  revoked_at INTEGER,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS remote_sessions_principal ON remote_sessions(principal_id);
CREATE INDEX IF NOT EXISTS remote_sessions_active_exp ON remote_sessions(expires_at) WHERE revoked_at IS NULL;
CREATE INDEX IF NOT EXISTS remote_sessions_active_idle ON remote_sessions(idle_expires_at) WHERE revoked_at IS NULL;
CREATE INDEX IF NOT EXISTS remote_sessions_cnf ON remote_sessions(cnf_jkt) WHERE cnf_jkt IS NOT NULL;

-- Short-lived (<=30s) one-time WebSocket upgrade tickets minted over authenticated HTTPS/UDS; raw token never goes in URL query.
CREATE TABLE IF NOT EXISTS ws_tickets (
  ticket_hash TEXT PRIMARY KEY,
  principal_id TEXT NOT NULL REFERENCES principals(id),
  session_id TEXT NOT NULL REFERENCES remote_sessions(id),
  cnf_jkt TEXT,
  scopes_json TEXT NOT NULL DEFAULT '[]',
  expires_at INTEGER NOT NULL,
  used_at INTEGER,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS ws_tickets_session ON ws_tickets(session_id);
CREATE INDEX IF NOT EXISTS ws_tickets_live_exp ON ws_tickets(expires_at) WHERE used_at IS NULL;

-- DPoP jti replay store: written ONLY after all cryptographic/claim checks pass (prevents attacker pre-burning valid jti).
CREATE TABLE IF NOT EXISTS dpop_replay_proofs (
  replay_key TEXT PRIMARY KEY,
  expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS dpop_replay_expiry ON dpop_replay_proofs(expires_at);

CREATE TABLE IF NOT EXISTS webauthn_credentials (
  credential_id TEXT PRIMARY KEY,
  principal_id TEXT NOT NULL REFERENCES principals(id),
  public_key_jwk_json TEXT NOT NULL,
  sign_count INTEGER NOT NULL DEFAULT 0 CHECK (sign_count >= 0),
  transports_json TEXT NOT NULL DEFAULT '[]',
  aaguid TEXT,
  created_at INTEGER NOT NULL,
  last_used_at INTEGER,
  revoked_at INTEGER
);
CREATE INDEX IF NOT EXISTS webauthn_credentials_principal ON webauthn_credentials(principal_id) WHERE revoked_at IS NULL;

-- Object-level BOLA ownership at account granularity: owner's Mac + owner's phone share account_id; teammates get separate account_ids.
CREATE TABLE IF NOT EXISTS remote_resource_owners (
  resource_kind TEXT NOT NULL CHECK (resource_kind IN ('task', 'gate', 'evidence', 'thread', 'session_binding')),
  resource_id TEXT NOT NULL,
  owner_account_id TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (resource_kind, resource_id)
);
CREATE INDEX IF NOT EXISTS remote_resource_owners_account ON remote_resource_owners(owner_account_id, resource_kind);

CREATE TABLE IF NOT EXISTS remote_object_grants (
  resource_kind TEXT NOT NULL CHECK (resource_kind IN ('task', 'gate', 'evidence', 'thread', 'session_binding')),
  resource_id TEXT NOT NULL,
  grantee_account_id TEXT NOT NULL,
  scopes_json TEXT NOT NULL DEFAULT '[]',
  expires_at INTEGER,
  created_by TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (resource_kind, resource_id, grantee_account_id)
);
CREATE INDEX IF NOT EXISTS remote_object_grants_grantee ON remote_object_grants(grantee_account_id, resource_kind);

CREATE TABLE IF NOT EXISTS remote_runners (
  principal_id TEXT PRIMARY KEY REFERENCES principals(id),
  labels_json TEXT NOT NULL DEFAULT '{}',
  capabilities_json TEXT NOT NULL DEFAULT '{}',
  endpoint_info_json TEXT NOT NULL DEFAULT '{}',
  allowed_projects_json TEXT NOT NULL DEFAULT '[]',
  runner_generation INTEGER NOT NULL DEFAULT 1,
  status TEXT NOT NULL CHECK (status IN ('online', 'draining', 'quarantined', 'offline', 'reconciling')),
  last_heartbeat_at INTEGER,
  last_seq INTEGER NOT NULL DEFAULT 0,
  epoch INTEGER NOT NULL DEFAULT 1,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS remote_runners_status ON remote_runners(status, last_heartbeat_at);

-- Tamper-evident hash-chained audit log: entry_hash = sha256(prev_hash || '\n' || canonicalJson(entryWithoutHashes)), genesis prev_hash = 64 zeros.
CREATE TABLE IF NOT EXISTS remote_audit_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts INTEGER NOT NULL,
  actor_principal_id TEXT,
  actor_account_id TEXT,
  auth_method TEXT,
  remote_ip TEXT,
  risk_class TEXT NOT NULL DEFAULT 'low' CHECK (risk_class IN ('low', 'medium', 'high')),
  action TEXT NOT NULL,
  target_kind TEXT,
  target_id TEXT,
  outcome TEXT NOT NULL CHECK (outcome IN ('allow', 'deny', 'error')),
  detail_json TEXT NOT NULL DEFAULT '{}',
  prev_hash TEXT NOT NULL,
  entry_hash TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS remote_audit_log_ts ON remote_audit_log(ts);
CREATE INDEX IF NOT EXISTS remote_audit_log_actor_ts ON remote_audit_log(actor_principal_id, ts);
CREATE INDEX IF NOT EXISTS remote_audit_log_risk_ts ON remote_audit_log(risk_class, ts) WHERE outcome != 'allow';

-- Distributed writer leases owned by M5-SCH-02 (distinct from local resource_leases in 001_core.sql).
CREATE TABLE IF NOT EXISTS distributed_leases (
  resource_key TEXT PRIMARY KEY,
  holder_principal TEXT NOT NULL,
  holder_generation TEXT NOT NULL,
  fencing_token INTEGER NOT NULL DEFAULT 1,
  state TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS distributed_leases_expires ON distributed_leases(expires_at);
