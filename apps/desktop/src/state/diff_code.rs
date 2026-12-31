use super::*;

impl Store {
    pub fn is_diff_surface_visible(&self) -> bool {
        self.diff_window_open.get()
            || (self.active_tab.get() == "task" && self.detail_tab.get() == "changes")
    }

    pub fn open_diff_window(&self) {
        self.diff_window_open.set(true);
        let tid = self.selected_id.get();
        let needs_load = self.infra.diff_loaded_task_id.lock().unwrap().as_str() != tid.as_str()
            || self.diff_files.get().is_empty();
        if needs_load {
            self.load_diff();
        }
    }

    pub fn load_diff(&self) {
        self.load_diff_for(&self.selected_id.get());
    }

    pub fn load_diff_for(&self, task_id: &str) {
        let mut p = json!({});
        if !task_id.is_empty() {
            p["taskId"] = json!(task_id);
        } else {
            let cwd = self.launch_cwd.get();
            if cwd.trim().is_empty() {
                return;
            }
            p["cwd"] = json!(cwd);
        }
        let requested_tid = task_id.to_string();
        self.diff_loading.set(true);
        self.diff_state.set(LoadState::Loading);
        self.rpc_silent::<DiffResponse, _>("repo.diff", p, 30, move |st, res| {
            st.diff_loading.set(false);
            if !requested_tid.is_empty() && st.selected_id.get() != requested_tid {
                return;
            }
            match res {
                Ok(d) => {
                    let mut files = d.files;
                    let prev_files = st.diff_files.get();
                    let prev_path = prev_files.get(st.diff_sel.get()).map(|f| f.path.clone());
                    files.sort_by(|a, b| {
                        let a_dot = a.path.rsplit('/').next().unwrap_or("").starts_with('.');
                        let b_dot = b.path.rsplit('/').next().unwrap_or("").starts_with('.');
                        a_dot.cmp(&b_dot).then_with(|| a.path.cmp(&b.path))
                    });
                    let next_sel = prev_path
                        .and_then(|p| files.iter().position(|f| f.path == p))
                        .unwrap_or(0);
                    let is_empty = files.is_empty();
                    let arc_files: Arc<Vec<Arc<DiffFile>>> =
                        Arc::new(files.into_iter().map(Arc::new).collect());
                    st.diff_sel.set(next_sel);
                    st.diff_files.set(arc_files);
                    st.diff_patch.set(Arc::new(d.patch));
                    st.diff_summary.set(if is_empty {
                        "工作区干净 · 无未提交差异".to_string()
                    } else {
                        format!("+{}   -{}", d.summary.additions, d.summary.deletions)
                    });
                    st.diff_state.set(if is_empty {
                        LoadState::Empty
                    } else {
                        LoadState::Ready(())
                    });
                    *st.infra.diff_loaded_task_id.lock().unwrap() = requested_tid;
                }
                Err(e) => {
                    st.diff_state.set(LoadState::Error(e.to_string()));
                    st.set_notice(format!("加载 Diff 失败: {e}"), "bad");
                }
            }
        });
    }

    pub fn open_diff_for_task(&self, task_id: &str) {
        if !task_id.is_empty() {
            self.selected_id.set(task_id.to_string());
        }
        self.active_tab.set("task".to_string());
        self.detail_tab.set("changes".to_string());
        self.load_diff_for(&self.selected_id.get());
    }

    fn diff_target_params(&self, path: &str) -> Option<Value> {
        let mut p = json!({ "path": path });
        let tid = self.selected_id.get();
        if !tid.is_empty() {
            p["taskId"] = json!(tid);
            Some(p)
        } else {
            let cwd = self.launch_cwd.get();
            if cwd.trim().is_empty() {
                None
            } else {
                p["cwd"] = json!(cwd);
                Some(p)
            }
        }
    }

    pub fn stage_diff_file(&self, path: &str) {
        if self.diff_mutating.get() || path.trim().is_empty() {
            return;
        }
        let Some(params) = self.diff_target_params(path) else {
            self.set_notice("请先选择任务或设置工程目录", "warn");
            return;
        };
        let p_owned = path.to_string();
        self.diff_mutating.set(true);
        self.rpc_silent::<Value, _>("repo.stage", params, 20, move |st, res| {
            st.diff_mutating.set(false);
            match res {
                Ok(_) => st.set_notice(format!("已暂存: {p_owned}"), "ok"),
                Err(e) => st.set_notice(format!("暂存失败: {e}"), "bad"),
            }
            st.load_diff();
        });
    }

    pub fn unstage_diff_file(&self, path: &str) {
        if self.diff_mutating.get() || path.trim().is_empty() {
            return;
        }
        let Some(params) = self.diff_target_params(path) else {
            self.set_notice("请先选择任务或设置工程目录", "warn");
            return;
        };
        let p_owned = path.to_string();
        self.diff_mutating.set(true);
        self.rpc_silent::<Value, _>("repo.unstage", params, 20, move |st, res| {
            st.diff_mutating.set(false);
            match res {
                Ok(_) => st.set_notice(format!("已取消暂存: {p_owned}"), "info"),
                Err(e) => st.set_notice(format!("取消暂存失败: {e}"), "bad"),
            }
            st.load_diff();
        });
    }

    pub fn request_discard_diff_file(&self, path: &str, untracked: bool) {
        if self.diff_mutating.get() || path.trim().is_empty() {
            return;
        }
        self.diff_discard_target.set(path.to_string());
        self.diff_discard_untracked.set(untracked);
    }

    pub fn cancel_discard_diff_file(&self) {
        self.diff_discard_target.set(String::new());
        self.diff_discard_untracked.set(false);
    }

    pub fn confirm_discard_diff_file(&self) {
        if self.diff_mutating.get() {
            return;
        }
        let path = self.diff_discard_target.get();
        if path.trim().is_empty() {
            return;
        }
        self.diff_discard_target.set(String::new());
        self.diff_discard_untracked.set(false);
        let Some(params) = self.diff_target_params(&path) else {
            self.set_notice("请先选择任务或设置工程目录", "warn");
            return;
        };
        let p_owned = path.clone();
        self.diff_mutating.set(true);
        self.rpc_silent::<Value, _>("repo.discard", params, 20, move |st, res| {
            st.diff_mutating.set(false);
            match res {
                Ok(_) => st.set_notice(format!("已丢弃改动: {p_owned}"), "ok"),
                Err(e) => st.set_notice(format!("丢弃失败: {e}"), "bad"),
            }
            st.load_diff();
        });
    }

    pub fn toggle_diff_review(&self) {
        self.diff_review_open.set(!self.diff_review_open.get());
    }

    pub fn add_diff_review_comment(&self, path: &str) {
        let p = path.trim();
        let body = self.diff_review_input.get().trim().to_string();
        if p.is_empty() {
            self.set_notice("请先在左侧选择要批注的文件", "warn");
            return;
        }
        if body.is_empty() {
            self.set_notice("请输入评审意见后再加入队列", "warn");
            return;
        }
        let line_range = self.diff_review_line_range.get().trim().to_string();
        let mut q = self.diff_review_queue.get();
        let id = format!("rc-{}-{}", now_ms(), q.len());
        q.push(DiffReviewComment {
            id,
            path: p.to_string(),
            line_range,
            body,
        });
        self.diff_review_queue.set(q);
        self.diff_review_input.set(String::new());
        self.diff_review_line_range.set(String::new());
    }

    pub fn remove_diff_review_comment(&self, id: &str) {
        let mut q = self.diff_review_queue.get();
        q.retain(|c| c.id != id);
        self.diff_review_queue.set(q);
    }

    pub fn clear_diff_review_comments(&self) {
        self.diff_review_queue.set(Vec::new());
    }

    pub fn submit_diff_review_comments(&self, active_path: &str) {
        if self.diff_review_sending.get() {
            return;
        }
        let tid = self.selected_id.get();
        if tid.is_empty() {
            self.set_notice("发送评审前请先选择一个任务", "warn");
            return;
        }
        let mut notes = self.diff_review_queue.get();
        let draft_body = self.diff_review_input.get().trim().to_string();
        let draft_lines = self.diff_review_line_range.get().trim().to_string();
        let mut used_draft = false;
        if !draft_body.is_empty() && !active_path.trim().is_empty() {
            notes.push(DiffReviewComment {
                id: format!("rc-draft-{}", now_ms()),
                path: active_path.trim().to_string(),
                line_range: draft_lines,
                body: draft_body,
            });
            used_draft = true;
        }
        if notes.is_empty() {
            self.set_notice("请先添加至少一条评审批注", "warn");
            return;
        }
        let prompt_text = format_review_comments_prompt(&notes);
        let note_count = notes.len();
        self.diff_review_sending.set(true);
        self.rpc_silent::<Value, _>(
            "prompt.submit",
            json!({ "taskId": tid, "text": prompt_text, "mode": "auto" }),
            20,
            move |st, res| {
                st.diff_review_sending.set(false);
                match res {
                    Ok(v) => {
                        let status = v.get("status").and_then(Value::as_str).unwrap_or("ok");
                        st.diff_review_queue.set(Vec::new());
                        if used_draft {
                            st.diff_review_input.set(String::new());
                            st.diff_review_line_range.set(String::new());
                        }
                        st.set_notice(
                            format!("已发送 {note_count} 条 Diff 评审意见到任务（{status}）"),
                            "ok",
                        );
                        st.refresh_ledger();
                        st.load_timeline();
                    }
                    Err(e) => st.set_notice(format!("发送评审失败: {e}"), "bad"),
                }
            },
        );
    }

    pub fn ensure_code_loaded(&self) {
        if self.code_root.get().is_empty() {
            self.open_code_root("");
        } else {
            self.load_code_tree(&self.code_subdir.get());
        }
    }

    pub fn open_code_root(&self, path: &str) {
        let mut p = path.trim().to_string();
        if p.is_empty() {
            let t = self.ledger.get().task;
            p = if !t.effective_cwd.is_empty() {
                t.effective_cwd
            } else {
                t.cwd
            };
            if p.is_empty() {
                p = self.launch_cwd.get();
            }
        }
        if p.is_empty() {
            self.set_notice("请输入要浏览的工程目录路径（或先选择一个任务）", "warn");
            return;
        }
        self.code_root.set(p.clone());
        self.code_root_input.set(p);
        self.code_subdir.set(String::new());
        self.code_sel_path.set(String::new());
        self.code_file_content.set(String::new());
        self.load_code_tree("");
    }

    pub fn load_code_tree(&self, subdir: &str) {
        let root = self.code_root.get();
        if root.is_empty() {
            return;
        }
        self.code_loading.set(true);
        self.code_state.set(LoadState::Loading);
        let sub = subdir.to_string();
        self.rpc_silent::<RepoTree, _>(
            "repo.tree",
            json!({"cwd": root, "subdir": sub, "limit": 500}),
            20,
            |st, res| {
                st.code_loading.set(false);
                match res {
                    Ok(t) => {
                        let is_empty = t.entries.is_empty();
                        st.code_err.set(String::new());
                        st.code_subdir.set(t.subdir.clone());
                        st.code_parent.set(t.parent.unwrap_or_default());
                        st.code_entries.set(t.entries);
                        st.code_state.set(if is_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        });
                    }
                    Err(e) => {
                        let err_s = e.to_string();
                        st.code_err.set(err_s.clone());
                        st.code_state.set(LoadState::Error(err_s));
                    }
                }
            },
        );
    }

    pub fn enter_code_entry(&self, e: &RepoEntry) {
        if e.is_dir {
            self.load_code_tree(&e.path);
        } else {
            self.select_code_file(&e.path);
        }
    }

    pub fn select_code_file(&self, rel_path: &str) {
        let root = self.code_root.get();
        self.code_sel_path.set(rel_path.to_string());
        self.code_loading.set(true);
        let rel_check = rel_path.to_string();
        self.rpc_silent::<RepoFile, _>(
            "repo.file",
            json!({"cwd": root, "path": rel_path}),
            25,
            move |st, res| {
                st.code_loading.set(false);
                if st.code_sel_path.get() != rel_check {
                    return;
                }
                match res {
                    Ok(f) => {
                        let trunc = if f.truncated { "（已截断）" } else { "" };
                        st.code_file_info.set(format!(
                            "{} 行 · {} bytes {}",
                            f.lines, f.total_bytes, trunc
                        ));
                        st.code_file_content.set(f.content);
                        st.code_err.set(String::new());
                    }
                    Err(e) => st.set_notice(format!("读取文件失败: {e}"), "bad"),
                }
            },
        );
    }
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
