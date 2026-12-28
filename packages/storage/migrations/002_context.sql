-- 002_context.sql (M1-CTX-01)
-- L2 structured Context Store: versioned controlled blocks, ADR chain, hypotheses, artifact annotations.
-- Inline content_json bounded by maxBytes (no default CAS link ownership). FKs only to M0 `threads` (or self-table).
-- min_reader_version: 1

CREATE TABLE IF NOT EXISTS context_blocks (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  version INTEGER NOT NULL CHECK (version >= 1),
  status TEXT NOT NULL CHECK (status IN ('active', 'superseded', 'archived')),
  content_json TEXT NOT NULL,
  provenance_json TEXT NOT NULL,
  size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
  read_only INTEGER NOT NULL DEFAULT 0 CHECK (read_only IN (0, 1)),
  created_at INTEGER NOT NULL,
  UNIQUE (thread_id, kind, version)
);
CREATE UNIQUE INDEX IF NOT EXISTS context_blocks_one_active
  ON context_blocks(thread_id, kind) WHERE status = 'active';
CREATE INDEX IF NOT EXISTS context_blocks_thread_status
  ON context_blocks(thread_id, status);

CREATE TABLE IF NOT EXISTS adr_records (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  decision TEXT NOT NULL,
  rationale TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('proposed', 'accepted', 'superseded')),
  supersedes_id TEXT REFERENCES adr_records(id) ON DELETE SET NULL,
  superseded_by_id TEXT REFERENCES adr_records(id) ON DELETE SET NULL,
  provenance_json TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS adr_records_thread_status ON adr_records(thread_id, status);
CREATE INDEX IF NOT EXISTS adr_records_supersedes ON adr_records(supersedes_id);

CREATE TABLE IF NOT EXISTS hypothesis_records (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  statement TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('open', 'confirmed', 'ruled_out')),
  evidence_artifact_ids_json TEXT NOT NULL,
  note TEXT,
  provenance_json TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS hypothesis_records_thread_status ON hypothesis_records(thread_id, status);

CREATE TABLE IF NOT EXISTS artifact_annotations (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  artifact_id TEXT NOT NULL,
  annotation TEXT NOT NULL,
  line_start INTEGER,
  line_end INTEGER,
  provenance_json TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS artifact_annotations_thread_artifact ON artifact_annotations(thread_id, artifact_id);
