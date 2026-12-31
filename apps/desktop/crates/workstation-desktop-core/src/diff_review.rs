use serde::{Deserialize, Deserializer, Serialize};

pub fn null_to_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffReviewComment {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub path: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub line_range: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedReviewSubmission {
    pub prompt_text: String,
    pub note_count: usize,
    pub used_draft: bool,
}

pub fn sort_diff_items_and_select<T, F>(
    files: &mut [T],
    prev_path: Option<&str>,
    path_of: F,
) -> usize
where
    F: Fn(&T) -> &str,
{
    files.sort_by(|a, b| {
        let a_path = path_of(a);
        let b_path = path_of(b);
        let a_dot = a_path.rsplit('/').next().unwrap_or("").starts_with('.');
        let b_dot = b_path.rsplit('/').next().unwrap_or("").starts_with('.');
        a_dot.cmp(&b_dot).then_with(|| a_path.cmp(b_path))
    });
    prev_path
        .and_then(|p| files.iter().position(|f| path_of(f) == p))
        .unwrap_or(0)
}

pub fn format_diff_summary(is_empty: bool, additions: i64, deletions: i64) -> String {
    if is_empty {
        "工作区干净 · 无未提交差异".to_string()
    } else {
        format!("+{}   -{}", additions, deletions)
    }
}

pub fn add_review_comment(
    queue: &mut Vec<DiffReviewComment>,
    path: &str,
    body: &str,
    line_range: &str,
    now_ms: u64,
) -> Result<(), &'static str> {
    let p = path.trim();
    let trimmed_body = body.trim().to_string();
    if p.is_empty() {
        return Err("请先在左侧选择要批注的文件");
    }
    if trimmed_body.is_empty() {
        return Err("请输入评审意见后再加入队列");
    }
    let trimmed_range = line_range.trim().to_string();
    let id = format!("rc-{}-{}", now_ms, queue.len());
    queue.push(DiffReviewComment {
        id,
        path: p.to_string(),
        line_range: trimmed_range,
        body: trimmed_body,
    });
    Ok(())
}

pub fn remove_review_comment(queue: &mut Vec<DiffReviewComment>, id: &str) -> bool {
    let before = queue.len();
    queue.retain(|c| c.id != id);
    queue.len() != before
}

pub fn clear_review_comments(queue: &mut Vec<DiffReviewComment>) {
    queue.clear();
}

pub fn prepare_review_submission(
    task_id: &str,
    queue: &[DiffReviewComment],
    draft_body: &str,
    draft_line_range: &str,
    active_path: &str,
    now_ms: u64,
) -> Result<PreparedReviewSubmission, &'static str> {
    if task_id.is_empty() {
        return Err("发送评审前请先选择一个任务");
    }
    let mut notes = queue.to_vec();
    let trimmed_body = draft_body.trim().to_string();
    let trimmed_lines = draft_line_range.trim().to_string();
    let mut used_draft = false;
    if !trimmed_body.is_empty() && !active_path.trim().is_empty() {
        notes.push(DiffReviewComment {
            id: format!("rc-draft-{}", now_ms),
            path: active_path.trim().to_string(),
            line_range: trimmed_lines,
            body: trimmed_body,
        });
        used_draft = true;
    }
    if notes.is_empty() {
        return Err("请先添加至少一条评审批注");
    }
    let prompt_text = format_review_comments_prompt(&notes);
    let note_count = notes.len();
    Ok(PreparedReviewSubmission {
        prompt_text,
        note_count,
        used_draft,
    })
}

pub fn format_review_comments_prompt(comments: &[DiffReviewComment]) -> String {
    let mut out = String::from(
        "[Diff Code Review Feedback]\nPlease address the following review comments:\n",
    );
    for (idx, c) in comments.iter().enumerate() {
        let loc = if c.line_range.trim().is_empty() {
            format!("`{}`", c.path)
        } else {
            format!("`{}` (lines {})", c.path, c.line_range.trim())
        };
        out.push_str(&format!("\n{}. {}:\n   {}\n", idx + 1, loc, c.body.trim()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_diff_items_places_dotfiles_last_and_preserves_selection() {
        let mut items = vec![
            ".env".to_string(),
            "src/z.rs".to_string(),
            "src/.hidden".to_string(),
            "src/a.rs".to_string(),
            "Cargo.toml".to_string(),
        ];
        let sel = sort_diff_items_and_select(&mut items, Some("src/z.rs"), |s| s.as_str());
        assert_eq!(
            items,
            vec!["Cargo.toml", "src/a.rs", "src/z.rs", ".env", "src/.hidden",]
        );
        assert_eq!(sel, 2);

        // Missing previous path falls back to index 0
        let fallback = sort_diff_items_and_select(&mut items, Some("deleted.rs"), |s| s.as_str());
        assert_eq!(fallback, 0);
    }

    #[test]
    fn format_diff_summary_handles_empty_and_non_empty() {
        assert_eq!(format_diff_summary(true, 0, 0), "工作区干净 · 无未提交差异");
        assert_eq!(format_diff_summary(false, 12, 4), "+12   -4");
    }

    #[test]
    fn review_comment_queue_add_remove_clear_and_validation() {
        let mut q = Vec::new();
        assert_eq!(
            add_review_comment(&mut q, "  ", "fix it", "", 100),
            Err("请先在左侧选择要批注的文件")
        );
        assert_eq!(
            add_review_comment(&mut q, "src/lib.rs", "   ", "", 100),
            Err("请输入评审意见后再加入队列")
        );

        add_review_comment(&mut q, " src/lib.rs ", " check null ", " 10-14 ", 500).unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].id, "rc-500-0");
        assert_eq!(q[0].path, "src/lib.rs");
        assert_eq!(q[0].line_range, "10-14");
        assert_eq!(q[0].body, "check null");

        add_review_comment(&mut q, "src/main.rs", "rename var", "", 501).unwrap();
        assert_eq!(q.len(), 2);
        assert_eq!(q[1].id, "rc-501-1");

        assert!(remove_review_comment(&mut q, "rc-500-0"));
        assert!(!remove_review_comment(&mut q, "missing"));
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].id, "rc-501-1");

        clear_review_comments(&mut q);
        assert!(q.is_empty());
    }

    #[test]
    fn prepare_review_submission_handles_draft_and_errors() {
        let empty: Vec<DiffReviewComment> = Vec::new();
        assert_eq!(
            prepare_review_submission("", &empty, "note", "", "a.rs", 1),
            Err("发送评审前请先选择一个任务")
        );
        assert_eq!(
            prepare_review_submission("t1", &empty, "   ", "", "a.rs", 1),
            Err("请先添加至少一条评审批注")
        );
        // Draft with empty active_path is ignored
        assert_eq!(
            prepare_review_submission("t1", &empty, "note", "1-2", "  ", 1),
            Err("请先添加至少一条评审批注")
        );

        // Draft-only submission succeeds
        let sub =
            prepare_review_submission("t1", &empty, "handle err", "12-18", "src/a.rs", 99).unwrap();
        assert_eq!(sub.note_count, 1);
        assert!(sub.used_draft);
        assert!(sub.prompt_text.contains("`src/a.rs` (lines 12-18):"));
        assert!(sub.prompt_text.contains("handle err"));

        // Queue + no draft
        let queue = vec![DiffReviewComment {
            id: "rc-1-0".into(),
            path: "src/b.rs".into(),
            line_range: String::new(),
            body: "add test".into(),
        }];
        let sub2 = prepare_review_submission("t1", &queue, "", "", "src/b.rs", 100).unwrap();
        assert_eq!(sub2.note_count, 1);
        assert!(!sub2.used_draft);
        assert_eq!(
            sub2.prompt_text,
            "[Diff Code Review Feedback]\nPlease address the following review comments:\n\n1. `src/b.rs`:\n   add test\n"
        );
    }

    #[test]
    fn format_review_comments_prompt_numbers_comments_with_and_without_lines() {
        let comments = vec![
            DiffReviewComment {
                id: "1".into(),
                path: "a.rs".into(),
                line_range: "".into(),
                body: " first ".into(),
            },
            DiffReviewComment {
                id: "2".into(),
                path: "b.rs".into(),
                line_range: " 42 ".into(),
                body: "second".into(),
            },
        ];
        assert_eq!(
            format_review_comments_prompt(&comments),
            "[Diff Code Review Feedback]\nPlease address the following review comments:\n\n1. `a.rs`:\n   first\n\n2. `b.rs` (lines 42):\n   second\n"
        );
    }
}
