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
    let diff_stat = crate::verify::run_shell_capture(
        "git diff --stat HEAD 2>/dev/null || true",
        std::path::Path::new(&task.effective_cwd),
        8000,
    )
    .await;
    render_capsule(task, inputs, target_driver_kind, &diff_stat.stdout)
}

pub(crate) fn render_capsule(
    task: &TaskRecord,
    inputs: crate::store::CapsuleInputs,
    target_driver_kind: &str,
    diff_stat_stdout: &str,
) -> CapsuleBuild {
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

    if !diff_stat_stdout.trim().is_empty() {
        lines.push(format!(
            "\n## 当前工作区变更\n```\n{}\n```",
            truncate_chars(diff_stat_stdout, 4000)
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

pub(crate) fn estimate_tokens(text: &str) -> i64 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::CapsuleInputs;

    fn sample_task(objective: &str) -> TaskRecord {
        TaskRecord {
            id: "task-123".into(),
            title: "Sample".into(),
            objective: objective.into(),
            status: "running".into(),
            mode: "autonomy".into(),
            driver_kind: "omp-rpc".into(),
            cwd: "/tmp/repo".into(),
            effective_cwd: "/tmp/repo".into(),
            workspace_mode: "auto".into(),
            isolation_mode: "auto".into(),
            autonomy_profile: "A2".into(),
            verify_commands: vec![],
            protected_paths: vec![],
            budget_usd: None,
            spent_usd: 0.0,
            attempt: 2,
            max_attempts: 4,
            thread_id: None,
            active_run_id: None,
            pool_slot_id: None,
            parent_task_id: None,
            last_seq: 0,
            created_at: 1000,
            updated_at: 2000,
            failure_sig: String::new(),
            repeat_fail_count: 0,
            archived_at: None,
            model: None,
            reasoning_effort: None,
            plan_mode: false,
            plan_phase: None,
            worktree_repo_root: None,
            worktree_path: None,
            pr_provider: None,
            pr_url: None,
            pr_number: None,
            pr_head_sha: None,
            ci_status: None,
        }
    }

    #[test]
    fn estimate_tokens_handles_ascii_non_ascii_and_mixed_text() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcdefgh"), 2);
        assert_eq!(estimate_tokens("中文测试测试"), 4);
        assert_eq!(estimate_tokens("abcd中文测试测试"), 5);
    }

    #[test]
    fn render_capsule_formats_sections_omitted_count_and_diff_stat() {
        let task = sample_task("Refactor capsule builder");
        let inputs = CapsuleInputs {
            hypotheses: vec![
                HypothesisRecord {
                    id: "h1".into(),
                    task_id: task.id.clone(),
                    statement: "Avoid global mutable state".into(),
                    status: "supported".into(),
                    evidence: "tests pass".into(),
                    created_at: 1,
                    updated_at: 2,
                },
                HypothesisRecord {
                    id: "h2".into(),
                    task_id: task.id.clone(),
                    statement: "Shell out to git in unit tests".into(),
                    status: "rejected".into(),
                    evidence: "slow and flaky".into(),
                    created_at: 1,
                    updated_at: 2,
                },
            ],
            decisions: vec![DecisionRecord {
                id: "d1".into(),
                task_id: task.id.clone(),
                title: "Extract render_capsule".into(),
                rationale: "Enables pure unit tests".into(),
                created_at: 1,
            }],
            work_units: vec![
                WorkUnitRecord {
                    id: "w2".into(),
                    task_id: task.id.clone(),
                    title: "Second step".into(),
                    status: "in_progress".into(),
                    updated_at: 2,
                },
                WorkUnitRecord {
                    id: "w1".into(),
                    task_id: task.id.clone(),
                    title: "First step".into(),
                    status: "done".into(),
                    updated_at: 1,
                },
            ],
            verifications: vec![VerificationRecord {
                id: "v1".into(),
                task_id: task.id.clone(),
                run_id: Some("r1".into()),
                attempt: 2,
                status: "passed".into(),
                commands: vec!["cargo test".into()],
                tree_hash: "1234567890abcdef".into(),
                baseline_tree_hash: "0000".into(),
                protected_violations: vec![],
                log_digest: json!({ "summary": "ok" }),
                log_artifact_id: None,
                created_at: 1,
            }],
            runs: vec![RunRecord {
                id: "r1".into(),
                task_id: task.id.clone(),
                attempt: 2,
                kind: "agent".into(),
                status: "done".into(),
                started_at: 1,
                ended_at: Some(2),
                exit_code: Some(0),
                failure_sig: String::new(),
                verify_status: Some("passed".into()),
                tree_hash: "1234".into(),
                cost_usd: 0.1,
                tokens: 100,
                summary: "Implemented pure helper".into(),
                verification: None,
            }],
            event_count: 55,
        };

        let built = render_capsule(&task, inputs, "codex-rpc", " src/capsule.rs | 10 ++++\n");
        assert_eq!(built.omitted_count, 15);
        assert_eq!(
            built.estimated_tokens,
            estimate_tokens(&built.summary_markdown)
        );
        assert!(built.summary_markdown.contains("Refactor capsule builder"));
        assert!(built.summary_markdown.contains("- [done] First step"));
        assert!(
            built
                .summary_markdown
                .contains("- [in_progress] Second step")
        );
        let first_idx = built.summary_markdown.find("First step").unwrap();
        let second_idx = built.summary_markdown.find("Second step").unwrap();
        assert!(
            first_idx < second_idx,
            "work units should be rendered in reverse order"
        );
        assert!(
            built
                .summary_markdown
                .contains("~~Shell out to git in unit tests~~")
        );
        assert!(
            built
                .summary_markdown
                .contains("Avoid global mutable state")
        );
        assert!(
            built
                .summary_markdown
                .contains("**Extract render_capsule**")
        );
        assert!(built.summary_markdown.contains("1234567890ab"));
        assert!(built.summary_markdown.contains("Implemented pure helper"));
        assert!(built.summary_markdown.contains("src/capsule.rs | 10 ++++"));
        assert_eq!(built.capsule["targetDriverKind"], "codex-rpc");
        assert_eq!(built.capsule["omittedCount"], 15);
    }

    #[test]
    fn render_capsule_truncates_large_markdown_and_clamps_omitted_count() {
        let huge_goal = "a".repeat(35_000);
        let task = sample_task(&huge_goal);
        let inputs = CapsuleInputs {
            hypotheses: vec![],
            decisions: vec![],
            work_units: vec![],
            verifications: vec![],
            runs: vec![],
            event_count: 12,
        };

        let built = render_capsule(&task, inputs, "codex-rpc", "   ");
        assert_eq!(built.omitted_count, 0);
        assert!(!built.summary_markdown.contains("## 当前工作区变更"));
        assert!(built.summary_markdown.chars().count() <= 28_003);
    }
}
