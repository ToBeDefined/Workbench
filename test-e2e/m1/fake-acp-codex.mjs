#!/usr/bin/env node
// Codex-like ACP dialect: exec_command/apply_patch/read_file tool names, no legacy modes, thinking id 'reasoning_effort', omits sessionId on resume.
import { runDialectAcpServer } from './fake-acp-common.mjs';

runDialectAcpServer({
  dialect: 'codex-like',
  editTool: 'apply_patch',
  readTool: 'read_file',
  runTool: 'exec_command',
  thinkingId: 'reasoning_effort',
  legacyModes: false,
  omitSessionIdOnResume: true,
});
