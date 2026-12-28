-- 006_hot_query_indexes.sql
-- Additive hot-path indexes for workbenchd RunService session/worktree lookups.
-- Version 6 is used because versions 2, 3, 4, and 5 are preassigned in plan/tasks
-- (002_context.sql, 003_workflow_verification.sql, 004_forge.sql, 005_remote.sql).
-- Additive indexes only; creates no tables and changes no existing columns.
-- min_reader_version: 1

CREATE INDEX IF NOT EXISTS session_bindings_task_updated
  ON session_bindings(task_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS worktrees_owner_updated
  ON worktrees(owner_task_id, updated_at DESC);
