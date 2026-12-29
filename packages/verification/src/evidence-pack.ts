import type { VerificationEvidence, ArtifactRef } from '@wb/contracts/evidence';

export const EVIDENCE_PACK_CSP =
  "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; script-src 'none'; connect-src 'none'; font-src 'none'; media-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

export type EvidencePackVerdict = 'pass' | 'fail' | 'inconclusive' | 'skipped';

export interface EvidencePackCriterion {
  id: string;
  title?: string | undefined;
  description?: string | undefined;
  required?: boolean | undefined;
}

export interface EvidencePackSkippedItem {
  criterionId?: string | undefined;
  title: string;
  reason: string;
}

export interface EvidencePackStep {
  stepIndex?: number | undefined;
  action?: unknown;
  verdict?: string | undefined;
  uiSummaryBefore?: string | undefined;
  uiSummaryAfter?: string | undefined;
  screenshotArtifactId?: string | undefined;
  beforeScreenshotRef?: ArtifactRef | string | undefined;
  afterScreenshotRef?: ArtifactRef | string | undefined;
  screenshotRef?: ArtifactRef | string | undefined;
}

export interface EvidencePackEvidenceItem extends VerificationEvidence {
  steps?: EvidencePackStep[] | undefined;
  failureLogTail?: string | undefined;
  beforeArtifact?: ArtifactRef | string | undefined;
  afterArtifact?: ArtifactRef | string | undefined;
}

export interface EvidencePackReportInput {
  title?: string | undefined;
  goal?: string | undefined;
  objective?: string | undefined;
  treeHash?: string | undefined;
  evidence: EvidencePackEvidenceItem[];
  criteria?: EvidencePackCriterion[] | undefined;
  skippedItems?: Array<EvidencePackSkippedItem | string> | undefined;
  failureLogTail?: string | undefined;
  steps?: EvidencePackStep[] | undefined;
  generatedAt?: number | undefined;
  notes?: string[] | undefined;
}

export type ArtifactResolverInput = ArtifactRef | string;
export type ArtifactResolver = (ref: ArtifactResolverInput) => string | undefined;

export function escapeHtml(input: unknown): string {
  const s = String(input ?? '');
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function isSafeImageSrc(src: string | undefined): src is string {
  if (!src || typeof src !== 'string') return false;
  const s = src.trim();
  if (s.length > 4 * 1024 * 1024) return false;
  if (/^data:image\/(?:jpeg|jpg|png|webp);base64,[A-Za-z0-9+/=\r\n]+$/i.test(s)) return true;
  if (/^[A-Za-z0-9][A-Za-z0-9._-]{0,200}$/.test(s) && !s.includes('..')) return true;
  return false;
}

function safeResolveImage(ref: ArtifactResolverInput | undefined, resolver: ArtifactResolver | undefined): string | undefined {
  if (ref === undefined || !resolver) return undefined;
  try {
    const out = resolver(ref);
    if (typeof out === 'string' && isSafeImageSrc(out)) return out.trim();
  } catch {
    // Resolver failure falls back to non-image placeholder text.
  }
  return undefined;
}

function renderThumb(src: string | undefined, label: string): string {
  if (!src) {
    return `<div class="thumb thumb-empty"><span>${escapeHtml(label)} (无内嵌图像)</span></div>`;
  }
  return `<figure class="thumb"><img src="${escapeHtml(src)}" alt="${escapeHtml(label)}" loading="lazy" /><figcaption>${escapeHtml(label)}</figcaption></figure>`;
}

function normalizeSkipped(items: EvidencePackReportInput['skippedItems']): EvidencePackSkippedItem[] {
  if (!Array.isArray(items)) return [];
  const out: EvidencePackSkippedItem[] = [];
  for (const it of items) {
    if (typeof it === 'string') out.push({ title: it, reason: 'marked untested / skipped by verifier' });
    else if (it && typeof it === 'object') {
      out.push({
        ...(it.criterionId !== undefined ? { criterionId: it.criterionId } : {}),
        title: String(it.title ?? '未测项'),
        reason: String(it.reason ?? ''),
      });
    }
  }
  return out;
}

function statusLabel(v: EvidencePackVerdict): string {
  if (v === 'pass') return 'PASS';
  if (v === 'fail') return 'FAIL';
  if (v === 'inconclusive') return 'INCONCLUSIVE';
  return 'SKIPPED (未测)';
}

function evidenceDisplayVerdict(ev: EvidencePackEvidenceItem): EvidencePackVerdict {
  const extra = ev as unknown as { skipped?: boolean; untested?: boolean };
  if (extra.skipped === true || extra.untested === true) return 'skipped';
  if (ev.verdict === 'pass') return 'pass';
  if (ev.verdict === 'fail') return 'fail';
  return 'inconclusive';
}

function overallVerdict(counts: Record<EvidencePackVerdict, number>, criteriaUnmet: number): EvidencePackVerdict {
  if (counts.fail > 0) return 'fail';
  if (counts.inconclusive > 0 || counts.skipped > 0 || criteriaUnmet > 0) return 'inconclusive';
  if (counts.pass > 0) return 'pass';
  return 'inconclusive';
}

export function buildEvidencePackHtml(
  evidenceList: readonly EvidencePackEvidenceItem[] | EvidencePackReportInput,
  artifactsResolver?: ArtifactResolver,
): string {
  const input: EvidencePackReportInput = Array.isArray(evidenceList)
    ? { evidence: [...evidenceList] }
    : (evidenceList as EvidencePackReportInput);
  const evidence = input.evidence ?? [];
  const skipped = normalizeSkipped(input.skippedItems);
  const generatedAt = input.generatedAt ?? evidence[0]?.createdAt ?? 0;
  const treeHash = input.treeHash ?? evidence.find((e) => e.treeHash)?.treeHash ?? 'n/a';
  const goal = input.goal ?? input.objective ?? input.title ?? 'Mobile UI Verification EvidencePack';

  const counts: Record<EvidencePackVerdict, number> = { pass: 0, fail: 0, inconclusive: 0, skipped: 0 };
  for (const ev of evidence) counts[evidenceDisplayVerdict(ev)] += 1;
  counts.skipped += skipped.length;

  // Criteria mapping (explicit criteria list if given, else each evidence criterionId/id).
  const criteriaRows: Array<{ id: string; title: string; verdict: EvidencePackVerdict; reason: string }> = [];
  if (input.criteria && input.criteria.length > 0) {
    for (const c of input.criteria) {
      const related = evidence.filter((e) => e.criterionId === c.id || e.id === c.id);
      const skippedRelated = skipped.filter((s) => s.criterionId === c.id);
      let v: EvidencePackVerdict = 'inconclusive';
      let reason = 'no bound evidence';
      if (related.some((e) => evidenceDisplayVerdict(e) === 'pass')) {
        v = 'pass';
        reason = 'fresh bound evidence verdict pass';
      } else if (related.some((e) => evidenceDisplayVerdict(e) === 'fail')) {
        v = 'fail';
        reason = 'bound evidence verdict fail';
      } else if (related.some((e) => evidenceDisplayVerdict(e) === 'inconclusive')) {
        v = 'inconclusive';
        reason = related[0]?.summary ?? 'inconclusive evidence';
      } else if (skippedRelated.length > 0 || related.length === 0) {
        v = 'skipped';
        reason = skippedRelated[0]?.reason ?? 'not tested (skipped / missing evidence)';
        if (v === 'skipped') counts.skipped += 0;
      }
      criteriaRows.push({
        id: c.id,
        title: c.title ?? c.description ?? c.id,
        verdict: v,
        reason,
      });
    }
  } else {
    for (let i = 0; i < evidence.length; i++) {
      const ev = evidence[i];
      const v = evidenceDisplayVerdict(ev);
      criteriaRows.push({
        id: ev.criterionId ?? ev.id,
        title: ev.summary?.slice(0, 160) || `Evidence ${i + 1}`,
        verdict: v,
        reason: ev.summary ?? ev.verdict,
      });
    }
  }

  const overall = overallVerdict(counts, criteriaRows.filter((r) => r.verdict !== 'pass' && r.verdict !== 'skipped').length);

  // Collect screenshots for before/after comparison and steps timeline.
  const screenshotRefs: Array<ArtifactRef | string> = [];
  for (const ev of evidence) {
    if (ev.beforeArtifact) screenshotRefs.push(ev.beforeArtifact);
    if (ev.afterArtifact) screenshotRefs.push(ev.afterArtifact);
    for (const a of ev.artifacts ?? []) {
      if (a.kind !== 'logs' && a.kind !== 'crash') screenshotRefs.push(a);
    }
    for (const st of ev.steps ?? []) {
      if (st.screenshotRef) screenshotRefs.push(st.screenshotRef);
      if (st.screenshotArtifactId) screenshotRefs.push(st.screenshotArtifactId);
    }
  }
  const inputSteps = input.steps ?? evidence.flatMap((e) => e.steps ?? []);
  for (const st of inputSteps) {
    if (st.beforeScreenshotRef) screenshotRefs.push(st.beforeScreenshotRef);
    if (st.afterScreenshotRef) screenshotRefs.push(st.afterScreenshotRef);
  }

  const beforeRef = evidence.find((e) => e.beforeArtifact)?.beforeArtifact
    ?? (inputSteps.find((s) => s.beforeScreenshotRef)?.beforeScreenshotRef)
    ?? screenshotRefs[0];
  const afterRef = evidence.find((e) => e.afterArtifact)?.afterArtifact
    ?? (inputSteps.find((s) => s.afterScreenshotRef)?.afterScreenshotRef)
    ?? (screenshotRefs.length > 1 ? screenshotRefs[screenshotRefs.length - 1] : undefined);

  const beforeSrc = safeResolveImage(beforeRef, artifactsResolver);
  const afterSrc = safeResolveImage(afterRef, artifactsResolver);

  const stepsHtml: string[] = [];
  for (let i = 0; i < inputSteps.length; i++) {
    const st = inputSteps[i];
    const actionText = typeof st.action === 'string' ? st.action : JSON.stringify(st.action ?? {});
    const imgSrc = safeResolveImage(st.screenshotRef ?? st.afterScreenshotRef ?? st.screenshotArtifactId, artifactsResolver);
    stepsHtml.push(`<li class="step">
      <div class="step-head"><span class="step-idx">#${escapeHtml(st.stepIndex ?? i + 1)}</span> <code>${escapeHtml(actionText.slice(0, 300))}</code> <span class="badge verdict-${escapeHtml(stepBadgeClass(st.verdict))}">${escapeHtml(st.verdict ?? 'n/a')}</span></div>
      <div class="step-summaries"><div><strong>前:</strong> ${escapeHtml(st.uiSummaryBefore ?? '—')}</div><div><strong>后:</strong> ${escapeHtml(st.uiSummaryAfter ?? '—')}</div></div>
      ${imgSrc ? renderThumb(imgSrc, `step-${i + 1}`) : ''}
    </li>`);
  }

  // Fallback step timeline from evidence items when no explicit step records provided.
  const evidenceCards = evidence
    .map((ev) => {
      const v = evidenceDisplayVerdict(ev);
      const arts = (ev.artifacts ?? [])
        .map((a) => {
          const src = safeResolveImage(a, artifactsResolver);
          return src ? renderThumb(src, a.kind ?? 'artifact') : `<li class="artifact-ref">${escapeHtml(a.kind ?? 'artifact')}: sha256=${escapeHtml(a.sha256.slice(0, 16))}… (${escapeHtml(a.sizeBytes)}B)</li>`;
        })
        .join('');
      return `<article class="evidence-card verdict-border-${v}">
        <header><strong>${escapeHtml(ev.criterionId ?? ev.id)}</strong> <span class="badge verdict-${v}">${statusLabel(v)}</span> <span class="muted">treeHash=${escapeHtml(ev.treeHash.slice(0, 12))}… device=${escapeHtml(ev.deviceId ?? 'n/a')}</span></header>
        <p>${escapeHtml(ev.summary ?? '')}</p>
        ${ev.failureLogTail ? `<pre>${escapeHtml(ev.failureLogTail.slice(-4000))}</pre>` : ''}
        <div class="thumbs">${arts}</div>
      </article>`;
    })
    .join('\n');

  const failLogs: string[] = [];
  for (const ev of evidence) {
    const v = evidenceDisplayVerdict(ev);
    if (v === 'fail' || v === 'inconclusive') {
      if (ev.failureLogTail) failLogs.push(`[${ev.criterionId ?? ev.id}] ${ev.failureLogTail}`);
      else if (v === 'fail') failLogs.push(`[${ev.criterionId ?? ev.id}] ${ev.summary ?? ''}`);
    }
  }
  if (input.failureLogTail) failLogs.push(input.failureLogTail);
  const combinedFailLog = failLogs.join('\n\n').slice(-12_000);

  const criteriaHtml = criteriaRows
    .map(
      (r) => `<tr class="verdict-row-${r.verdict}"><td><code>${escapeHtml(r.id)}</code></td><td>${escapeHtml(r.title)}</td><td><span class="badge verdict-${r.verdict}">${statusLabel(r.verdict)}</span></td><td>${escapeHtml(r.reason)}</td></tr>`,
    )
    .join('\n');

  const skippedHtml = skipped.length
    ? skipped
        .map((s) => `<li><span class="badge verdict-skipped">${statusLabel('skipped')}</span> <strong>${escapeHtml(s.criterionId ?? s.title)}</strong> — ${escapeHtml(s.reason)}</li>`)
        .join('\n')
    : '<li class="muted">无显式 skipped 未测项声明（详见验收逐条状态）。</li>';

  const stepsSection = stepsHtml.length
    ? `<ol class="timeline">${stepsHtml.join('\n')}</ol>`
    : `<div class="evidence-list">${evidenceCards}</div>`;

  const html = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<meta http-equiv="Content-Security-Policy" content="${EVIDENCE_PACK_CSP}" />
<title>${escapeHtml(input.title ?? 'Workbench Mobile EvidencePack')}</title>
<style>
  :root { color-scheme: light; --bg:#f6f8fa; --card:#ffffff; --fg:#1f2328; --muted:#656d76; --border:#d0d7de; --pass:#1a7f37; --fail:#cf222e; --inc:#9a6700; --skip:#57606a; }
  * { box-sizing: border-box; }
  body { margin:0; padding:24px; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC",sans-serif; background:var(--bg); color:var(--fg); line-height:1.5; }
  main { max-width:1120px; margin:0 auto; }
  h1 { font-size:24px; margin:0 0 8px; }
  h2 { font-size:18px; margin:0 0 12px; border-bottom:1px solid var(--border); padding-bottom:6px; }
  section, .card { background:var(--card); border:1px solid var(--border); border-radius:10px; padding:16px 18px; margin-bottom:16px; }
  .banner { padding:14px 18px; border-radius:10px; color:#fff; font-weight:700; font-size:18px; margin-bottom:16px; }
  .banner.verdict-pass { background:var(--pass); }
  .banner.verdict-fail { background:var(--fail); }
  .banner.verdict-inconclusive { background:var(--inc); }
  .banner.verdict-skipped { background:var(--skip); }
  .badge { display:inline-block; padding:2px 8px; border-radius:999px; font-size:12px; font-weight:700; color:#fff; }
  .badge.verdict-pass { background:var(--pass); }
  .badge.verdict-fail { background:var(--fail); }
  .badge.verdict-inconclusive { background:var(--inc); }
  .badge.verdict-skipped { background:var(--skip); }
  table { width:100%; border-collapse:collapse; font-size:14px; }
  th, td { text-align:left; border-bottom:1px solid var(--border); padding:8px; vertical-align:top; }
  th { background:#f0f3f6; }
  .muted { color:var(--muted); font-size:12px; }
  pre { background:#0d1117; color:#e6edf3; padding:12px; border-radius:8px; overflow:auto; white-space:pre-wrap; word-break:break-word; font-size:12px; }
  .thumbs, .compare-grid { display:flex; flex-wrap:wrap; gap:12px; margin-top:8px; }
  .thumb { margin:0; border:1px solid var(--border); border-radius:8px; overflow:hidden; max-width:320px; background:#fff; }
  .thumb img { display:block; max-width:320px; max-height:420px; }
  .thumb figcaption { font-size:12px; padding:4px 8px; color:var(--muted); }
  .thumb-empty { padding:20px; color:var(--muted); font-size:13px; }
  .timeline { padding-left:22px; }
  .step { margin-bottom:12px; padding:10px 12px; border:1px solid var(--border); border-radius:8px; background:#fff; }
  .step-head { display:flex; align-items:center; gap:8px; flex-wrap:wrap; margin-bottom:6px; }
  .step-idx { font-weight:700; color:var(--muted); }
  .step-summaries { font-size:13px; display:grid; gap:2px; }
  .evidence-card { border:1px solid var(--border); border-left-width:5px; border-radius:8px; padding:12px; margin-bottom:10px; }
  .verdict-border-pass { border-left-color:var(--pass); }
  .verdict-border-fail { border-left-color:var(--fail); }
  .verdict-border-inconclusive { border-left-color:var(--inc); }
  .verdict-border-skipped { border-left-color:var(--skip); }
</style>
</head>
<body>
<main>
  <h1>${escapeHtml(input.title ?? 'Mobile Verification EvidencePack')}</h1>
  <div class="muted">treeHash: <code>${escapeHtml(treeHash)}</code> · generatedAt: ${escapeHtml(generatedAt)} · 单文件自包含报告（CSP 禁用一切脚本与外网连接）</div>

  <div class="banner verdict-${overall}">总体结论：${statusLabel(overall)} — pass ${counts.pass} / fail ${counts.fail} / inconclusive ${counts.inconclusive} / skipped(未测) ${counts.skipped}（inconclusive 与 skipped 均不计入通过）</div>

  <section id="goal">
    <h2>1. 目标 (Goal)</h2>
    <p>${escapeHtml(goal)}</p>
  </section>

  <section id="criteria">
    <h2>2. 验收标准逐条 (Acceptance Criteria)</h2>
    <table>
      <thead><tr><th>ID</th><th>验收项</th><th>判定</th><th>依据 / 原因</th></tr></thead>
      <tbody>${criteriaHtml || '<tr><td colspan="4">无证据项</td></tr>'}</tbody>
    </table>
  </section>

  <section id="timeline">
    <h2>3. 步骤时间线 (Step Timeline)</h2>
    ${stepsSection}
  </section>

  <section id="compare">
    <h2>4. 前后对比图 (Before / After Screenshots)</h2>
    <div class="compare-grid">
      ${renderThumb(beforeSrc, 'Before (执行前)')}
      ${renderThumb(afterSrc, 'After (执行后)')}
    </div>
  </section>

  <section id="failure-logs">
    <h2>5. 失败与异常日志尾部 (Failure Log Tail)</h2>
    ${combinedFailLog ? `<pre>${escapeHtml(combinedFailLog)}</pre>` : '<p class="muted">未记录失败日志尾部（全部通过或无 fail 证据）。</p>'}
  </section>

  <section id="untested">
    <h2>6. 未测项声明 (Untested / Skipped Declaration)</h2>
    <p>本报告严格区分 <strong>pass</strong>、<strong>fail</strong>、<strong>inconclusive</strong> 与 <strong>skipped(未测)</strong>。任何 inconclusive 或未执行项均不得视为验证通过。</p>
    <ul>${skippedHtml}</ul>
    ${(input.notes ?? []).length > 0 ? `<ul>${(input.notes ?? []).map((n) => `<li>${escapeHtml(n)}</li>`).join('')}</ul>` : ''}
  </section>
</main>
</body>
</html>`;

  return html;
}

function stepBadgeClass(v: string | undefined): string {
  const s = (v ?? '').toLowerCase();
  if (s === 'confirmed' || s === 'pass') return 'pass';
  if (s === 'fail' || s === 'crash_detected' || s === 'failed') return 'fail';
  return 'inconclusive';
}
