import http from 'node:http';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';

const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

function parseMultipartBody(rawBuf, contentTypeHeader) {
  const m = /boundary=(?:"([^"]+)"|([^;]+))/i.exec(String(contentTypeHeader || ''));
  if (!m) throw new Error('multipart content-type missing boundary');
  const boundary = m[1] || m[2];
  const delim = Buffer.from(`--${boundary}`);
  const parts = [];

  const boundaryOffsets = [];
  let idx = rawBuf.indexOf(delim, 0);
  while (idx !== -1) {
    boundaryOffsets.push(idx);
    idx = rawBuf.indexOf(delim, idx + delim.length);
  }

  for (let i = 0; i < boundaryOffsets.length - 1; i += 1) {
    let start = boundaryOffsets[i] + delim.length;
    // After opening delimiter there may be "--" for closing delimiter or "\r\n"
    if (rawBuf[start] === 0x2d && rawBuf[start + 1] === 0x2d) continue; // closing marker
    if (rawBuf[start] === 0x0d && rawBuf[start + 1] === 0x0a) start += 2;
    const nextBoundary = boundaryOffsets[i + 1];
    // Part ends with "\r\n" right before next "--boundary"
    let end = nextBoundary - 2;
    if (end < start) end = nextBoundary;

    const headerEnd = rawBuf.indexOf(Buffer.from('\r\n\r\n'), start);
    if (headerEnd === -1 || headerEnd > end) continue;
    const headerText = rawBuf.subarray(start, headerEnd).toString('utf8');
    const bodyStart = headerEnd + 4;
    const content = Buffer.from(rawBuf.subarray(bodyStart, end));

    const nameMatch = /name="([^"]*)"/i.exec(headerText);
    const fileMatch = /filename="([^"]*)"/i.exec(headerText);
    parts.push({
      name: nameMatch ? nameMatch[1] : '',
      filename: fileMatch ? fileMatch[1] : undefined,
      contentType: /content-type:\s*([^\r\n]+)/i.exec(headerText)?.[1] ?? undefined,
      data: content,
    });
  }
  return parts;
}

function sendJson(res, statusCode, obj, extraHeaders = {}) {
  if (res.writableEnded || res.destroyed) return;
  try {
    const body = Buffer.from(JSON.stringify(obj), 'utf8');
    res.writeHead(statusCode, {
      'content-type': 'application/json; charset=utf-8',
      'content-length': String(body.length),
      ...extraHeaders,
    });
    res.end(body);
  } catch {
    // client socket already closed after timeout kill
  }
}

function sendText(res, statusCode, text, contentType = 'text/plain; charset=utf-8') {
  if (res.writableEnded || res.destroyed) return;
  try {
    const body = Buffer.from(text, 'utf8');
    res.writeHead(statusCode, { 'content-type': contentType, 'content-length': String(body.length) });
    res.end(body);
  } catch {
    // ignore closed socket
  }
}

function readRawBody(req, maxBytes = 64 * 1024 * 1024) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let total = 0;
    req.on('data', (d) => {
      total += d.length;
      if (total > maxBytes) {
        reject(new Error('request body too large'));
        req.destroy();
        return;
      }
      chunks.push(d);
    });
    req.on('end', () => resolve(Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

export async function startFakeGitLabServer(options = {}) {
  const projectPath = options.projectPath ?? 'group/proj';
  const project = {
    id: options.projectId ?? 55,
    path_with_namespace: projectPath,
    name: projectPath.split('/').pop(),
    namespace: { path: projectPath.split('/')[0] },
    web_url: `https://fake-gitlab.local/${projectPath}`,
  };

  const state = {
    projects: [project],
    mergeRequests: [],
    notesByMr: new Map(),          // key `${projectId}:${iid}` -> note[]
    discussionsByMr: new Map(),    // key `${projectId}:${iid}` -> discussion[]
    diffsByMr: new Map(),          // key `${projectId}:${iid}` -> api diff[]
    pipelines: [],
    jobs: [],
    tracesByJob: new Map(),
    uploads: [],                   // metadata + pngMagic booleans (raw bytes discarded after verification)
    branchHeads: new Map(),
    latestPipelineByBranch: new Map(),
    hungFirstCreateDone: false,
    hungNextNoteCreatePending: false,
  };

  const stats = {
    requests: [],
    createMrPosts: 0,
    updateMrPuts: 0,
    noteCreates: 0,
    noteUpdates: 0,
    pipelineListRequests: [],
    jobsListRequests: 0,
    traceFetches: 0,
    uploadPosts: 0,
    mergeAttempts: [],
    discussionReplies: 0,
    jobRetries: 0,
  };

  let nextMrIid = 1;
  let nextMrId = 1001;
  let nextNoteId = 5001;
  let nextPipelineId = 1;
  let nextJobId = 1;
  const pipelineMeta = new Map();  // pipelineId -> { scriptKind, ticks }
  const hangTimers = new Set();

  function scheduleHangResponse(fn, ms) {
    const t = setTimeout(() => {
      hangTimers.delete(t);
      fn();
    }, ms);
    hangTimers.add(t);
  }

  const nowIso = () => new Date().toISOString();
  const notesKey = (projectId, iid) => `${projectId}:${iid}`;

  function findProject(param) {
    const decoded = decodeURIComponent(String(param));
    return state.projects.find((p) => String(p.id) === decoded || p.path_with_namespace.toLowerCase() === decoded.toLowerCase()) ?? null;
  }

  function pipelinePublic(p) {
    return {
      id: p.id,
      iid: p.id,
      project_id: p.project_id,
      sha: p.sha,
      ref: p.ref,
      status: p.status,
      source: p.source ?? 'push',
      created_at: p.created_at,
      updated_at: p.updated_at,
      web_url: `https://fake-gitlab.local/${projectPath}/-/pipelines/${p.id}`,
    };
  }

  function updateHeadPipelineLinkForMr(mr) {
    const p = state.pipelines.find((pl) => pl.sha === mr.sha);
    mr.head_pipeline = p ? { id: p.id, iid: p.id, sha: p.sha, ref: p.ref, status: p.status, web_url: `https://fake-gitlab.local/${projectPath}/-/pipelines/${p.id}` } : null;
  }

  function createPipelineInternal(sha, ref, scriptKind, proj = project) {
    const id = nextPipelineId++;
    const p = {
      id,
      project_id: proj.id,
      sha,
      ref,
      status: 'running',
      source: 'push',
      scriptKind,
      created_at: nowIso(),
      updated_at: nowIso(),
    };
    state.pipelines.push(p);
    pipelineMeta.set(id, { scriptKind, ticks: 0 });
    state.latestPipelineByBranch.set(`${proj.id}:${ref}`, id);

    const unitJob = {
      id: nextJobId++,
      name: 'unit-tests',
      status: 'pending',
      stage: 'test',
      pipeline_id: id,
      allow_failure: false,
      web_url: `https://fake-gitlab.local/${projectPath}/-/jobs/${nextJobId}`,
      runner: { id: 1, description: 'local-fake-runner' },
    };
    const lintJob = {
      id: nextJobId++,
      name: 'lint-optional',
      status: 'pending',
      stage: 'lint',
      pipeline_id: id,
      allow_failure: true,
      web_url: `https://fake-gitlab.local/${projectPath}/-/jobs/${nextJobId}`,
    };
    state.jobs.push(unitJob, lintJob);
    state.tracesByJob.set(unitJob.id, `job ${unitJob.id} started for sha ${sha}\nrunning unit-tests...\n`);
    state.tracesByJob.set(lintJob.id, `job ${lintJob.id} optional lint...\n`);

    for (const mr of state.mergeRequests) {
      if (mr.sha === sha && mr.project_id === proj.id) updateHeadPipelineLinkForMr(mr);
    }
    return p;
  }

  function advancePipelineTicks(p) {
    if (!p) return;
    if (p.status === 'failed' || p.status === 'success') return; // terminal stays stable
    const meta = pipelineMeta.get(p.id) ?? { scriptKind: p.scriptKind ?? 'pass_after_running', ticks: 0 };
    meta.ticks += 1;
    pipelineMeta.set(p.id, meta);

    const projJobs = state.jobs.filter((j) => j.pipeline_id === p.id);
    const unitJob = projJobs.find((j) => j.name === 'unit-tests');
    const lintJob = projJobs.find((j) => j.name === 'lint-optional');

    if (meta.scriptKind === 'fail_once') {
      if (meta.ticks < 2) {
        p.status = 'running';
        if (unitJob) unitJob.status = 'running';
      } else {
        p.status = 'failed';
        if (unitJob) {
          unitJob.status = 'failed';
          unitJob.failure_reason = 'script_failure';
          const lines = [];
          for (let i = 1; i <= 25; i += 1) lines.push(`[unit-tests] running suite block ${i}/25`);
          lines.push('FAIL src/stock.test.js');
          lines.push('AssertionError: expected stock to equal 2 (got 1)');
          lines.push('    at Context.<anonymous> (src/stock.test.js:12:5)');
          lines.push('ERROR: Job failed: exit code 1');
          state.tracesByJob.set(unitJob.id, lines.join('\n') + '\n');
        }
        if (lintJob) lintJob.status = 'success';
      }
    } else if (meta.scriptKind === 'pass_after_running') {
      if (meta.ticks < 2) {
        p.status = 'running';
        if (unitJob) unitJob.status = 'running';
      } else {
        p.status = 'success';
        if (unitJob) unitJob.status = 'success';
        if (lintJob) {
          lintJob.status = 'failed';
          lintJob.failure_reason = 'script_failure';
          state.tracesByJob.set(lintJob.id, 'optional lint warning (allow_failure=true)\n');
        }
      }
    } else if (meta.scriptKind === 'stale_success') {
      p.status = 'success';
      if (unitJob) unitJob.status = 'success';
      if (lintJob) lintJob.status = 'success';
    }
    p.updated_at = nowIso();
    for (const mr of state.mergeRequests) {
      if (mr.sha === p.sha && mr.project_id === p.project_id) updateHeadPipelineLinkForMr(mr);
    }
  }

  function makeApiDiffList(iid, projId = project.id) {
    const existing = state.diffsByMr.get(notesKey(projId, iid));
    if (existing) return existing;
    return [
      { old_path: 'src/feature.txt', new_path: 'src/feature.txt', diff: '@@ -0,0 +1,2 @@\n+feature line 1\n+feature line 2\n', new_file: false, deleted_file: false, renamed_file: false },
      { old_path: 'src/large.js', new_path: 'src/large.js', diff: '', too_large: true, collapsed: true, new_file: true },
    ];
  }

  const server = http.createServer(async (req, res) => {
    const reqUrl = new URL(req.url, 'http://fake-gitlab.local');
    const rawPathNoPrefix = reqUrl.pathname.replace(/^\/api\/v4/, '');
    const segs = rawPathNoPrefix.split('/').filter(Boolean).map((s) => decodeURIComponent(s));
    const method = (req.method ?? 'GET').toUpperCase();
    stats.requests.push({ method, path: rawPathNoPrefix, hostnameHeader: req.headers.host });

    // Code-level merge endpoint trap: count any merge endpoint call and refuse it.
    if (segs.includes('merge')) {
      stats.mergeAttempts.push({ method, path: rawPathNoPrefix });
      sendJson(res, 403, { message: '403 Forbidden: merge endpoint is disabled in fake sandbox server' });
      return;
    }

    if (segs[0] !== 'projects') {
      sendJson(res, 404, { message: '404 Not Found' });
      return;
    }
    const proj = findProject(segs[1]);
    if (!proj) {
      sendJson(res, 404, { message: `404 Project Not Found (${segs[1]})` });
      return;
    }
    const rest = segs.slice(2);
    const q = reqUrl.searchParams;

    const sendPaginated = (arr, pageDefault = 1) => {
      const page = Math.max(1, Number(q.get('page') ?? pageDefault) || 1);
      const perPage = Math.min(100, Math.max(1, Number(q.get('per_page') ?? 20) || 20));
      const total = arr.length;
      const totalPages = Math.max(1, Math.ceil(total / perPage));
      const slice = arr.slice((page - 1) * perPage, page * perPage);
      const nextPage = page < totalPages ? String(page + 1) : '0';
      sendJson(res, 200, slice, {
        'x-page': String(page),
        'x-per-page': String(perPage),
        'x-total': String(total),
        'x-total-pages': String(totalPages),
        'x-next-page': nextPage,
      });
    };

    try {
      if (rest.length === 0 && method === 'GET') {
        sendJson(res, 200, proj);
        return;
      }

      if (rest[0] === 'merge_requests') {
        if (rest.length === 1 && method === 'GET') {
          let list = state.mergeRequests.filter((m) => m.project_id === proj.id);
          const src = q.get('source_branch');
          const tgt = q.get('target_branch');
          const st = q.get('state');
          if (src) list = list.filter((m) => m.source_branch === src);
          if (tgt) list = list.filter((m) => m.target_branch === tgt);
          if (st) list = list.filter((m) => m.state === st);
          sendPaginated(list);
          return;
        }

        if (rest.length === 1 && method === 'POST') {
          stats.createMrPosts += 1;
          const raw = await readRawBody(req);
          const body = raw.length > 0 ? JSON.parse(raw.toString('utf8')) : {};
          const sha = body.sha ?? state.branchHeads.get(body.source_branch) ?? options.initialHeadSha ?? '0000000000000000000000000000000000000000';
          const baseSha = state.branchHeads.get(body.target_branch) ?? options.baseSha ?? sha;
          const iid = nextMrIid++;
          const mr = {
            id: nextMrId++,
            iid,
            project_id: proj.id,
            title: String(body.title ?? `MR !${iid}`),
            description: String(body.description ?? ''),
            state: 'opened',
            draft: Boolean(body.draft ?? false),
            sha,
            source_branch: String(body.source_branch),
            target_branch: String(body.target_branch),
            source_project_id: proj.id,
            target_project_id: proj.id,
            web_url: `https://fake-gitlab.local/${projectPath}/-/merge_requests/${iid}`,
            diff_refs: { base_sha: baseSha, start_sha: baseSha, head_sha: sha },
            detailed_merge_status: 'mergeable',
            has_conflicts: false,
            blocking_discussions_resolved: true,
            created_at: nowIso(),
            updated_at: nowIso(),
          };
          updateHeadPipelineLinkForMr(mr);
          state.mergeRequests.push(mr);
          state.notesByMr.set(notesKey(proj.id, iid), []);
          state.discussionsByMr.set(notesKey(proj.id, iid), []);
          state.diffsByMr.set(notesKey(proj.id, iid), makeApiDiffList(iid));

          if (options.hangFirstCreateMrMs > 0 && !state.hungFirstCreateDone) {
            state.hungFirstCreateDone = true;
            const ms = options.hangFirstCreateMrMs;
            scheduleHangResponse(() => sendJson(res, 201, mr), ms);
            return;
          }
          sendJson(res, 201, mr);
          return;
        }

        const iid = Number(rest[1]);
        const mr = state.mergeRequests.find((m) => m.project_id === proj.id && m.iid === iid);
        if (!mr) {
          sendJson(res, 404, { message: '404 MR Not Found' });
          return;
        }

        if (rest.length === 2 && method === 'GET') {
          sendJson(res, 200, mr);
          return;
        }
        if (rest.length === 2 && method === 'PUT') {
          stats.updateMrPuts += 1;
          const body = JSON.parse((await readRawBody(req)).toString('utf8') || '{}');
          if (body.title !== undefined) mr.title = String(body.title);
          if (body.description !== undefined) mr.description = String(body.description);
          if (body.draft !== undefined) mr.draft = Boolean(body.draft);
          mr.updated_at = nowIso();
          sendJson(res, 200, mr);
          return;
        }

        if (rest[2] === 'notes') {
          const key = notesKey(proj.id, iid);
          if (!state.notesByMr.has(key)) state.notesByMr.set(key, []);
          const list = state.notesByMr.get(key);

          if (rest.length === 3 && method === 'GET') {
            sendPaginated(list);
            return;
          }
          if (rest.length === 3 && method === 'POST') {
            stats.noteCreates += 1;
            const body = JSON.parse((await readRawBody(req)).toString('utf8') || '{}');
            const note = {
              id: nextNoteId++,
              body: String(body.body ?? ''),
              system: false,
              author: { username: 'wb-bot' },
              created_at: nowIso(),
              updated_at: nowIso(),
              web_url: `${mr.web_url}#note_${nextNoteId - 1}`,
            };
            list.push(note);
            if (state.hungNextNoteCreatePending) {
              state.hungNextNoteCreatePending = false;
              scheduleHangResponse(() => sendJson(res, 201, note), options.hangNextNoteCreateMs ?? 2200);
              return;
            }
            sendJson(res, 201, note);
            return;
          }
          if (rest.length === 4 && method === 'PUT') {
            stats.noteUpdates += 1;
            const noteId = Number(rest[3]);
            const note = list.find((n) => n.id === noteId);
            if (!note) {
              sendJson(res, 404, { message: '404 Note Not Found' });
              return;
            }
            const body = JSON.parse((await readRawBody(req)).toString('utf8') || '{}');
            note.body = String(body.body ?? note.body);
            note.updated_at = nowIso();
            sendJson(res, 200, note);
            return;
          }
        }

        if (rest[2] === 'discussions') {
          const key = notesKey(proj.id, iid);
          if (!state.discussionsByMr.has(key)) state.discussionsByMr.set(key, []);
          const list = state.discussionsByMr.get(key);
          if (rest.length === 3 && method === 'GET') {
            sendPaginated(list);
            return;
          }
          if (rest.length === 5 && rest[4] === 'notes' && method === 'POST') {
            stats.discussionReplies += 1;
            const discId = rest[3];
            const body = JSON.parse((await readRawBody(req)).toString('utf8') || '{}');
            let disc = list.find((d) => d.id === discId);
            if (!disc) {
              disc = { id: discId, individual_note: false, notes: [] };
              list.push(disc);
            }
            const note = {
              id: nextNoteId++,
              body: String(body.body ?? ''),
              system: false,
              author: { username: 'wb-bot' },
              created_at: nowIso(),
              updated_at: nowIso(),
            };
            disc.notes.push(note);
            sendJson(res, 201, note);
            return;
          }
        }

        if (rest[2] === 'diffs' && method === 'GET') {
          sendPaginated(makeApiDiffList(iid));
          return;
        }
      }

      if (rest[0] === 'uploads' && method === 'POST' && rest.length === 1) {
        stats.uploadPosts += 1;
        const raw = await readRawBody(req);
        const parts = parseMultipartBody(raw, req.headers['content-type']);
        const filePart = parts.find((p) => p.filename !== undefined);
        if (!filePart) {
          sendJson(res, 400, { message: 'missing file part in multipart upload' });
          return;
        }
        const bytes = filePart.data;
        const sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
        const pngMagic = bytes.subarray(0, 8).equals(PNG_MAGIC);
        const bodyContainsPngMagic = raw.includes(PNG_MAGIC);
        const upload = {
          alt: filePart.filename,
          url: `/uploads/${sha256.slice(0, 12)}/${encodeURIComponent(filePart.filename)}`,
          full_path: `/${projectPath}/uploads/${sha256.slice(0, 12)}/${filePart.filename}`,
          markdown: `![${filePart.filename}](/uploads/${sha256.slice(0, 12)}/${encodeURIComponent(filePart.filename)})`,
        };
        state.uploads.push({
          filename: filePart.filename,
          byteLength: bytes.length,
          bodyBytesReceived: raw.length,
          contentType: filePart.contentType,
          pngMagic,
          bodyContainsPngMagic,
          sha256,
        });
        sendJson(res, 201, upload);
        return;
      }

      if (rest[0] === 'pipelines') {
        if (rest.length === 1 && method === 'GET') {
          const shaFilter = q.get('sha');
          stats.pipelineListRequests.push(shaFilter);
          let list = state.pipelines.filter((p) => p.project_id === proj.id);
          if (shaFilter) list = list.filter((p) => p.sha === shaFilter);
          const refFilter = q.get('ref');
          if (refFilter) list = list.filter((p) => p.ref === refFilter);
          list = [...list].sort((a, b) => b.id - a.id);
          sendPaginated(list.map(pipelinePublic));
          return;
        }
        const pid = Number(rest[1]);
        const p = state.pipelines.find((pl) => pl.id === pid && pl.project_id === proj.id);
        if (!p) {
          sendJson(res, 404, { message: '404 Pipeline Not Found' });
          return;
        }
        if (rest.length === 2 && method === 'GET') {
          advancePipelineTicks(p);
          sendJson(res, 200, pipelinePublic(p));
          return;
        }
        if (rest[2] === 'jobs' && method === 'GET') {
          stats.jobsListRequests += 1;
          advancePipelineTicks(p);
          const jobs = state.jobs.filter((j) => j.pipeline_id === p.id);
          sendPaginated(jobs.map((j) => ({ ...j })));
          return;
        }
      }

      if (rest[0] === 'jobs') {
        const jobId = Number(rest[1]);
        const job = state.jobs.find((j) => j.id === jobId);
        if (!job) {
          sendJson(res, 404, { message: '404 Job Not Found' });
          return;
        }
        if (rest.length === 2 && method === 'GET') {
          sendJson(res, 200, { ...job });
          return;
        }
        if (rest.length === 3 && rest[2] === 'trace' && method === 'GET') {
          stats.traceFetches += 1;
          sendText(res, 200, state.tracesByJob.get(jobId) ?? `job ${jobId} trace\n`);
          return;
        }
        if (rest.length === 3 && rest[2] === 'retry' && method === 'POST') {
          stats.jobRetries += 1;
          job.status = 'pending';
          job.retriedCount = (job.retriedCount ?? 0) + 1;
          sendJson(res, 201, { ...job });
          return;
        }
      }

      sendJson(res, 404, { message: `404 unhandled route: ${method} ${rawPathNoPrefix}` });
    } catch (err) {
      sendJson(res, 500, { message: err instanceof Error ? err.message : String(err) });
    }
  });

  server.on('clientError', (_err, socket) => {
    try { socket.destroy(); } catch { /* ignore */ }
  });

  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = server.address().port;
  const baseUrl = `http://127.0.0.1:${port}`;
  const fakeHost = `fake-gitlab.local`;

  // Seed base branch head and one STALE successful pipeline for the base commit (must never count for MR head).
  if (options.baseSha) state.branchHeads.set(options.targetBranch ?? 'main', options.baseSha);
  if (options.baseSha) {
    const stale = createPipelineInternal(options.baseSha, options.targetBranch ?? 'main', 'stale_success');
    stale.status = 'success';
    const jobs = state.jobs.filter((j) => j.pipeline_id === stale.id);
    for (const j of jobs) j.status = 'success';
    pipelineMeta.set(stale.id, { scriptKind: 'stale_success', ticks: 99 });
  }

  return {
    server,
    port,
    baseUrl,
    apiBaseUrl: `${baseUrl}/api/v4`,
    fakeHost,
    project,
    projectPath,
    state,
    stats,
    seedMrDiffs(iid, diffs) {
      state.diffsByMr.set(notesKey(project.id, iid), diffs);
    },
    createPipelineForSha(sha, ref, scriptKind = 'pass_after_running') {
      return pipelinePublic(createPipelineInternal(sha, ref, scriptKind));
    },
    syncBranchFromBare(branch, scriptKind) {
      if (!options.bareGitDir) throw new Error('options.bareGitDir required for syncBranchFromBare');
      const sha = execFileSync('git', ['--git-dir', options.bareGitDir, 'rev-parse', `refs/heads/${branch}`], {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'pipe'],
      }).trim();
      state.branchHeads.set(branch, sha);
      for (const mr of state.mergeRequests) {
        if (mr.source_branch === branch && mr.project_id === project.id) {
          mr.sha = sha;
          mr.diff_refs = { ...(mr.diff_refs ?? {}), head_sha: sha };
          mr.updated_at = nowIso();
          updateHeadPipelineLinkForMr(mr);
        }
      }
      const pipeline = scriptKind ? createPipelineInternal(sha, branch, scriptKind) : null;
      return { sha, pipeline: pipeline ? pipelinePublic(pipeline) : null };
    },
    triggerNoteCreateHangOnce(ms = 2200) {
      state.hungNextNoteCreatePending = true;
      options.hangNextNoteCreateMs = ms;
    },
    getMr(iid) {
      return state.mergeRequests.find((m) => m.iid === iid && m.project_id === project.id);
    },
    getNotes(iid) {
      return state.notesByMr.get(notesKey(project.id, iid)) ?? [];
    },
    async close() {
      for (const t of hangTimers) clearTimeout(t);
      hangTimers.clear();
      await new Promise((resolve) => {
        server.close(resolve);
        if (typeof server.closeAllConnections === 'function') server.closeAllConnections();
      });
    },
  };
}
