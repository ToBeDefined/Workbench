use crate::store::Store;
use crate::types::*;
use serde_json::{Value, json};

pub struct CapsuleBuild {
    pub summary_markdown: String,
    pub estimated_tokens: i64,
    pub omitted_count: i64,
    pub capsule: Value,
}

pub async fn build_capsule(
    store: &Store,
    task: &TaskRecord,
    target_driver_kind: &str,
) -> CapsuleBuild {
    let inputs = store
        .get_capsule_inputs(&task.id)
        .await
        .unwrap_or_else(|_| crate::store::CapsuleInputs {
            hypotheses: Vec::new(),
            decisions: Vec::new(),
            work_units: Vec::new(),
            verifications: Vec::new(),
            runs: Vec::new(),
            event_count: 0,
        });
    let hyps = inputs.hypotheses;
    let decs = inputs.decisions;
    let wus = inputs.work_units;
    let vers = inputs.verifications;
    let runs = inputs.runs;
    let event_count = inputs.event_count;

    let mut lines = Vec::new();
    lines.push(format!(
        "# 跨 Harness 上下文交接胶囊\n\n## 原始目标\n{}\n",
        task.objective
    ));
    lines.push(format!(
        "- 任务 ID: `{}`\n- 原驱动: `{}` → 目标驱动: `{}`\n- 自治级别: `{}`\n- 当前尝试轮次: {}\n",
        task.id, task.driver_kind, target_driver_kind, task.autonomy_profile, task.attempt
    ));

    if !wus.is_empty() {
        lines.push("## 工作单元".into());
        for w in wus.iter().rev() {
            lines.push(format!("- [{}] {}", w.status, w.title));
        }
    }

    let rejected: Vec<&HypothesisRecord> = hyps.iter().filter(|h| h.status == "rejected").collect();
    if !rejected.is_empty() {
        lines.push("\n## 已证伪方案（禁止重走）".into());
        for h in rejected.iter().take(30) {
            lines.push(format!(
                "- ~~{}~~ — 证伪证据: {}",
                h.statement,
                truncate_chars(&h.evidence, 400)
            ));
        }
    }
    let supported: Vec<&HypothesisRecord> =
        hyps.iter().filter(|h| h.status == "supported").collect();
    if !supported.is_empty() {
        lines.push("\n## 已证实有效方向".into());
        for h in supported.iter().take(20) {
            lines.push(format!("- {}", h.statement));
        }
    }

    if !decs.is_empty() {
        lines.push("\n## 关键决策".into());
        for d in decs.iter().take(15) {
            lines.push(format!(
                "- **{}**: {}",
                d.title,
                truncate_chars(&d.rationale, 300)
            ));
        }
    }

    if !vers.is_empty() {
        lines.push("\n## 最近独立验收结果".into());
        for v in vers.iter().take(5) {
            lines.push(format!(
                "- 第 {} 轮: {} (treeHash `{}`) {}",
                v.attempt,
                v.status,
                truncate_chars(&v.tree_hash, 12),
                v.log_digest
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("")
            ));
        }
    }

    if !runs.is_empty() {
        lines.push("\n## 最近执行摘要".into());
        for r in runs.iter().take(5) {
            if !r.summary.is_empty() {
                lines.push(format!(
                    "- 轮次 {} ({}, {}): {}",
                    r.attempt,
                    r.kind,
                    r.status,
                    truncate_chars(&r.summary, 500)
                ));
            }
        }
    }

    let diff_stat = crate::verify::run_shell_capture(
        "git diff --stat HEAD 2>/dev/null || true",
        std::path::Path::new(&task.effective_cwd),
        8000,
    )
    .await;
    if !diff_stat.stdout.trim().is_empty() {
        lines.push(format!(
            "\n## 当前工作区变更\n```\n{}\n```",
            truncate_chars(&diff_stat.stdout, 4000)
        ));
    }

    let kept_count = 40i64.min(event_count);
    let omitted_count = (event_count - kept_count).max(0);
    let summary_markdown = truncate_chars(&lines.join("\n"), 28_000);
    let estimated_tokens = estimate_tokens(&summary_markdown);

    let capsule = json!({
        "schemaVersion": 1,
        "taskId": task.id,
        "fromDriver": task.driver_kind,
        "targetDriverKind": target_driver_kind,
        "goal": task.objective,
        "summaryMarkdown": summary_markdown,
        "estimatedTokens": estimated_tokens,
        "omittedCount": omitted_count,
        "rejectedHypotheses": rejected.iter().map(|h| json!({ "statement": h.statement.clone(), "evidence": h.evidence.clone() })).collect::<Vec<_>>(),
        "supportedHypotheses": supported.iter().map(|h| h.statement.clone()).collect::<Vec<_>>(),
    });

    CapsuleBuild {
        summary_markdown,
        estimated_tokens,
        omitted_count,
        capsule,
    }
}

pub fn estimate_tokens(text: &str) -> i64 {
    let mut ascii = 0i64;
    let mut non_ascii = 0i64;
    for c in text.chars() {
        if (c as u32) < 128 {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    ascii / 4 + non_ascii * 2 / 3
}
