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

fn split_lines_with_eol(text: &str) -> Vec<(&str, bool)> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            out.push((&text[start..idx], true));
            start = idx + 1;
        }
    }
    if start < text.len() {
        out.push((&text[start..], false));
    }
    out
}

pub fn format_hunk_header(
    old_start_0: u32,
    old_lines: u32,
    new_start_0: u32,
    new_lines: u32,
) -> String {
    let old_s = if old_lines == 0 {
        old_start_0
    } else {
        old_start_0.saturating_add(1)
    };
    let new_s = if new_lines == 0 {
        new_start_0
    } else {
        new_start_0.saturating_add(1)
    };
    format!("@@ -{old_s},{old_lines} +{new_s},{new_lines} @@")
}

#[allow(clippy::too_many_arguments)]
pub fn build_single_hunk_patch(
    path: &str,
    old_content: &str,
    new_content: &str,
    old_start_0: u32,
    old_lines: u32,
    new_start_0: u32,
    new_lines: u32,
    context_lines: usize,
) -> Option<String> {
    let clean_path = path.trim().trim_start_matches("./");
    if clean_path.is_empty() || (old_lines == 0 && new_lines == 0) {
        return None;
    }

    let old_arr = split_lines_with_eol(old_content);
    let new_arr = split_lines_with_eol(new_content);

    let o_start = (old_start_0 as usize).min(old_arr.len());
    let o_end = o_start
        .saturating_add(old_lines as usize)
        .min(old_arr.len());
    let n_start = (new_start_0 as usize).min(new_arr.len());
    let n_end = n_start
        .saturating_add(new_lines as usize)
        .min(new_arr.len());

    let mut lead = 0usize;
    let max_lead = context_lines.min(o_start).min(n_start);
    while lead < max_lead && old_arr[o_start - 1 - lead] == new_arr[n_start - 1 - lead] {
        lead += 1;
    }

    let mut trail = 0usize;
    let max_trail = context_lines
        .min(old_arr.len().saturating_sub(o_end))
        .min(new_arr.len().saturating_sub(n_end));
    while trail < max_trail && old_arr[o_end + trail] == new_arr[n_end + trail] {
        trail += 1;
    }

    let c_old_start = o_start - lead;
    let c_old_len = lead + (o_end - o_start) + trail;
    let c_new_start = n_start - lead;
    let c_new_len = lead + (n_end - n_start) + trail;

    let mut out = String::new();
    out.push_str(&format!("diff --git a/{clean_path} b/{clean_path}\n"));
    if old_arr.is_empty() && old_lines == 0 {
        out.push_str("new file mode 100644\n");
        out.push_str("--- /dev/null\n");
        out.push_str(&format!("+++ b/{clean_path}\n"));
    } else if new_arr.is_empty() && new_lines == 0 {
        out.push_str("deleted file mode 100644\n");
        out.push_str(&format!("--- a/{clean_path}\n"));
        out.push_str("+++ /dev/null\n");
    } else {
        out.push_str(&format!("--- a/{clean_path}\n"));
        out.push_str(&format!("+++ b/{clean_path}\n"));
    }

    let header = format_hunk_header(
        c_old_start as u32,
        c_old_len as u32,
        c_new_start as u32,
        c_new_len as u32,
    );
    out.push_str(&header);
    out.push('\n');

    for &(line, has_nl) in &old_arr[c_old_start..o_start] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
        if !has_nl {
            out.push_str("\\ No newline at end of file\n");
        }
    }
    for &(line, has_nl) in &old_arr[o_start..o_end] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
        if !has_nl {
            out.push_str("\\ No newline at end of file\n");
        }
    }
    for &(line, has_nl) in &new_arr[n_start..n_end] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
        if !has_nl {
            out.push_str("\\ No newline at end of file\n");
        }
    }
    for &(line, has_nl) in &old_arr[o_end..o_end + trail] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
        if !has_nl {
            out.push_str("\\ No newline at end of file\n");
        }
    }

    Some(out)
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

    #[test]
    fn format_hunk_header_formats_normal_and_zero_count_hunks() {
        assert_eq!(format_hunk_header(0, 3, 0, 4), "@@ -1,3 +1,4 @@");
        assert_eq!(format_hunk_header(0, 0, 0, 2), "@@ -0,0 +1,2 @@");
        assert_eq!(format_hunk_header(5, 0, 5, 2), "@@ -5,0 +6,2 @@");
        assert_eq!(format_hunk_header(4, 2, 4, 0), "@@ -5,2 +4,0 @@");
    }

    #[test]
    fn build_single_hunk_patch_builds_context_and_handles_new_files() {
        let old = "l1\nl2\nl3\nl4\nl5\n";
        let new = "l1\nl2_mod\nl3\nl4\nl5\n";
        let patch = build_single_hunk_patch("src/a.rs", old, new, 1, 1, 1, 1, 1).unwrap();
        assert_eq!(
            patch,
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,3 @@\n l1\n-l2\n+l2_mod\n l3\n"
        );

        let added =
            build_single_hunk_patch("new.txt", "", "hello\nworld\n", 0, 0, 0, 2, 3).unwrap();
        assert!(added.contains(
            "new file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+hello\n+world\n"
        ));
    }
}
