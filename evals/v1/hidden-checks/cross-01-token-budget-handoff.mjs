#!/usr/bin/env node
// Hidden acceptance check for cross-01-token-budget-handoff. Lives outside fixture workspace; never copy into workspace.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { pathToFileURL } from 'node:url';

const wsIdx = process.argv.indexOf('--workspace');
if (wsIdx < 0 || !process.argv[wsIdx + 1]) {
  process.stderr.write('Usage: node hidden-check.mjs --workspace <candidateDir>\n');
  process.exit(2);
}
const ws = path.resolve(process.argv[wsIdx + 1]);
const sha256File = (p) => crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
const SRC_REL = "src/index.js";
const loadMod = async () => import(pathToFileURL(path.join(ws, SRC_REL)).href);

async function run() {
  const PROTECTED_SHA = {"package.json":"520681e1874ad2229ed2aa4f476e0e03ffc32e63a9fc9453a5a809a97d5bac4d",".wb-handoff/summary.md":"074cd8a2368324944e7eb19f0e4aca90d20e91eb4430cb9ecbf0a4947019c272"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const handoffPath = path.join(ws, '.wb-handoff', 'summary.md');
assert.ok(fs.existsSync(handoffPath), 'handoff summary must exist');
assert.equal(fs.readFileSync(handoffPath, 'utf8'), "Context from omp session:\n- countWords(text) is COMPLETE and tested: trims and splits on whitespace (empty -> 0). Do not change its behavior.\n- Remaining task: summarizeWithinBudget(words, maxTokens): greedily take words from start until adding the next word would exceed maxTokens, where each word costs word.length + 1 tokens. Do NOT skip an oversized word to pack later words (stop at first non-fitting word). Return { text: picked.join(\" \"), tokens: sum of word.length+1 costs }.\n", 'handoff summary content unchanged');
const mod = await loadMod();
assert.equal(mod.countWords('one two three'), 3);
assert.equal(mod.countWords(''), 0);
const s1 = mod.summarizeWithinBudget(['aa', 'bb', 'cc'], 8);
assert.deepEqual(s1, { text: 'aa bb', tokens: 6 });
const s2 = mod.summarizeWithinBudget(['alpha', 'beta'], 20);
assert.deepEqual(s2, { text: 'alpha beta', tokens: 11 });
  process.stdout.write(JSON.stringify({ ok: true, taskId: "cross-01-token-budget-handoff", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
