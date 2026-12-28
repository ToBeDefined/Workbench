#!/usr/bin/env node
// Claude-like ACP dialect: Bash/Edit/Read tool names, legacy modes present, thinking config id 'thinking'.
import { runDialectAcpServer } from './fake-acp-common.mjs';

runDialectAcpServer({
  dialect: 'claude-like',
  editTool: 'Edit',
  readTool: 'Read',
  runTool: 'Bash',
  thinkingId: 'thinking',
  legacyModes: true,
  omitSessionIdOnResume: false,
});
