-- 004_forge.sql (M4-GLB-02)
-- Forge/GitLab API read cache with TTL expiry and head_sha/fingerprint binding.
-- Pure additive table, no foreign keys so hole-filling after 005/006 is always safe.
-- min_reader_version: 1

PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS forge_cache (
  kind TEXT NOT NULL,
  cache_key TEXT NOT NULL,
  head_sha TEXT NOT NULL DEFAULT '',
  payload_json TEXT NOT NULL,
  fetched_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  PRIMARY KEY (kind, cache_key)
);

CREATE INDEX IF NOT EXISTS forge_cache_expires ON forge_cache(expires_at);
CREATE INDEX IF NOT EXISTS forge_cache_kind_head ON forge_cache(kind, head_sha);
