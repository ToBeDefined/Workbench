use super::*;
use workstation_desktop_core::{
    add_review_comment, clear_review_comments, format_diff_summary, prepare_review_submission,
    remove_review_comment, sort_diff_items_and_select,
};

impl Store {
    pub fn is_diff_surface_visible(&self) -> bool {
        self.windows.diff_window_open.get()
            || (self.nav.active_tab.get() == "task" && self.mission.detail_tab.get() == "changes")
    }

    pub fn open_diff_window(&self) {
        self.windows.diff_window_open.set(true);
        let tid = self.nav.selected_id.get();
        let needs_load = self.infra.diff_loaded_task_id.lock().unwrap().as_str() != tid.as_str()
            || self.diff.diff_files.get().is_empty();
        if needs_load {
            self.load_diff();
        }
    }

    pub fn load_diff(&self) {
        self.load_diff_for(&self.nav.selected_id.get());
    }

    pub fn load_diff_for(&self, task_id: &str) {
        self.load_diff_for_with_options(task_id, false);
    }

    fn load_diff_for_with_options(&self, task_id: &str, preserve_cached_contents: bool) {
        let mut p = json!({});
        if !task_id.is_empty() {
            p["taskId"] = json!(task_id);
        } else {
            let cwd = self.launch.launch_cwd.get();
            if cwd.trim().is_empty() {
                return;
            }
            p["cwd"] = json!(cwd);
        }
        let all_files = self.diff.diff_all_files.get();
        let mode = if all_files { "patch" } else { "summary" };
        p["mode"] = json!(mode);

        let same_task = self.infra.diff_loaded_task_id.lock().unwrap().as_str() == task_id;
        let requested_selected_path = if !all_files && same_task {
            let prev_files = self.diff.diff_files.get();
            prev_files
                .get(self.diff.diff_sel.get())
                .map(|f| f.path.clone())
        } else {
            None
        };
        if let Some(ref sp) = requested_selected_path {
            p["selectedPath"] = json!(sp);
        }

        let requested_tid = task_id.to_string();
        let req_seq = self.infra.diff_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.diff.diff_loading.set(true);
        self.diff.diff_error.set(String::new());
        self.rpc_silent::<DiffResponse, _>("repo.diff", p, 30, move |st, res| {
            if st.infra.diff_req_seq.load(Ordering::SeqCst) != req_seq {
                return;
            }
            st.diff.diff_loading.set(false);
            if !requested_tid.is_empty() && st.nav.selected_id.get() != requested_tid {
                return;
            }
            match res {
                Ok(d) => {
                    let prev_tid = st.infra.diff_loaded_task_id.lock().unwrap().clone();
                    let keep_cache = preserve_cached_contents && prev_tid == requested_tid;
                    let prev_files = st.diff.diff_files.get();
                    let prev_path = prev_files
                        .get(st.diff.diff_sel.get())
                        .map(|f| f.path.clone());
                    let prev_by_path: std::collections::HashMap<String, Arc<DiffFileEntry>> =
                        if keep_cache {
                            prev_files
                                .iter()
                                .map(|f| (f.path.clone(), f.clone()))
                                .collect()
                        } else {
                            std::collections::HashMap::new()
                        };

                    let mut loaded_paths = if keep_cache {
                        st.infra.diff_loaded_paths.lock().unwrap().clone()
                    } else {
                        std::collections::HashSet::new()
                    };

                    let mut files = d.files;
                    for f in &mut files {
                        let has_inline_content =
                            !f.old_content.is_empty() || !f.new_content.is_empty();
                        let was_requested = requested_selected_path.as_deref() == Some(&f.path);
                        if has_inline_content || was_requested {
                            loaded_paths.insert(f.path.clone());
                        } else if keep_cache
                            && loaded_paths.contains(&f.path)
                            && let Some(prev) = prev_by_path.get(&f.path)
                        {
                            f.old_content = prev.old_content.clone();
                            f.new_content = prev.new_content.clone();
                        }
                    }

                    let next_sel =
                        sort_diff_items_and_select(&mut files, prev_path.as_deref(), |f| {
                            f.path.as_str()
                        });
                    let is_empty = files.is_empty();
                    let selected_to_fetch = if !st.diff.diff_all_files.get() {
                        files
                            .get(next_sel)
                            .filter(|f| !loaded_paths.contains(&f.path))
                            .map(|f| f.path.clone())
                    } else {
                        None
                    };

                    let arc_files: Arc<Vec<Arc<DiffFileEntry>>> =
                        Arc::new(files.into_iter().map(Arc::new).collect());
                    st.diff.diff_sel.set(next_sel);
                    st.diff.diff_files.set(arc_files);
                    if all_files || !d.patch.is_empty() {
                        st.diff.diff_patch.set(Arc::new(d.patch));
                        st.infra.diff_patch_loaded.store(true, Ordering::SeqCst);
                    } else if !keep_cache {
                        st.diff.diff_patch.set(Arc::new(String::new()));
                        st.infra.diff_patch_loaded.store(false, Ordering::SeqCst);
                    }
                    st.diff.diff_summary.set(format_diff_summary(
                        is_empty,
                        d.summary.additions,
                        d.summary.deletions,
                    ));
                    st.diff.diff_error.set(String::new());
                    *st.infra.diff_loaded_task_id.lock().unwrap() = requested_tid;
                    *st.infra.diff_loaded_paths.lock().unwrap() = loaded_paths;

                    if let Some(path) = selected_to_fetch {
                        st.load_diff_file(&path);
                    }
                }
                Err(e) => {
                    st.diff.diff_error.set(e.to_string());
                    st.set_notice(format!("加载 Diff 失败: {e}"), "bad");
                }
            }
        });
    }

    pub fn select_diff_file(&self, idx: usize) {
        self.diff.diff_all_files.set(false);
        self.diff.diff_sel.set(idx);
        let path_opt = self.diff.diff_files.get().get(idx).map(|f| f.path.clone());
        if let Some(path) = path_opt {
            let already_loaded = self.infra.diff_loaded_paths.lock().unwrap().contains(&path);
            if !already_loaded {
                self.load_diff_file(&path);
            }
        }
    }

    pub fn load_diff_file(&self, path: &str) {
        if path.trim().is_empty() {
            return;
        }
        let Some(params) = self.diff_target_params(path) else {
            return;
        };
        let requested_tid = self.nav.selected_id.get();
        let requested_path = path.to_string();
        let req_seq = self.infra.diff_file_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.rpc_silent::<DiffFileEntry, _>("repo.diffFile", params, 20, move |st, res| {
            if !requested_tid.is_empty() && st.nav.selected_id.get() != requested_tid {
                return;
            }
            let current_active_path = st
                .diff
                .diff_files
                .get()
                .get(st.diff.diff_sel.get())
                .map(|f| f.path.clone());
            if st.infra.diff_file_req_seq.load(Ordering::SeqCst) != req_seq
                && current_active_path.as_deref() != Some(requested_path.as_str())
            {
                return;
            }
            match res {
                Ok(entry) => {
                    let prev_files = st.diff.diff_files.get();
                    let mut updated = Vec::with_capacity(prev_files.len());
                    let mut found = false;
                    for f in prev_files.iter() {
                        if f.path == entry.path || f.path == requested_path {
                            updated.push(Arc::new(entry.clone()));
                            found = true;
                        } else {
                            updated.push(f.clone());
                        }
                    }
                    if found {
                        st.diff.diff_files.set(Arc::new(updated));
                        st.infra
                            .diff_loaded_paths
                            .lock()
                            .unwrap()
                            .insert(requested_path);
                    }
                }
                Err(e) => {
                    st.set_notice(format!("加载文件 Diff 失败: {e}"), "bad");
                }
            }
        });
    }

    pub fn set_diff_all_files(&self, all: bool) {
        self.diff.diff_all_files.set(all);
        if all {
            let patch_loaded = self.infra.diff_patch_loaded.load(Ordering::SeqCst);
            if !patch_loaded && self.diff.diff_patch.get().is_empty() {
                self.load_diff_patch();
            }
        } else {
            let sel = self.diff.diff_sel.get();
            if let Some(path) = self.diff.diff_files.get().get(sel).map(|f| f.path.clone()) {
                let already_loaded = self.infra.diff_loaded_paths.lock().unwrap().contains(&path);
                if !already_loaded {
                    self.load_diff_file(&path);
                }
            }
        }
    }

    pub fn load_diff_patch(&self) {
        let task_id = self.nav.selected_id.get();
        let mut p = json!({ "mode": "patch" });
        if !task_id.is_empty() {
            p["taskId"] = json!(task_id);
        } else {
            let cwd = self.launch.launch_cwd.get();
            if cwd.trim().is_empty() {
                return;
            }
            p["cwd"] = json!(cwd);
        }
        let requested_tid = task_id;
        let req_seq = self.infra.diff_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.diff.diff_loading.set(true);
        self.rpc_silent::<DiffResponse, _>("repo.diff", p, 30, move |st, res| {
            if st.infra.diff_req_seq.load(Ordering::SeqCst) != req_seq {
                return;
            }
            st.diff.diff_loading.set(false);
            if !requested_tid.is_empty() && st.nav.selected_id.get() != requested_tid {
                return;
            }
            match res {
                Ok(d) => {
                    st.diff.diff_patch.set(Arc::new(d.patch));
                    st.infra.diff_patch_loaded.store(true, Ordering::SeqCst);
                }
                Err(e) => {
                    st.set_notice(format!("加载全量 Patch 失败: {e}"), "bad");
                }
            }
        });
    }

    fn diff_target_params(&self, path: &str) -> Option<Value> {
        let mut p = json!({ "path": path });
        let tid = self.nav.selected_id.get();
        if !tid.is_empty() {
            p["taskId"] = json!(tid);
            Some(p)
        } else {
            let cwd = self.launch.launch_cwd.get();
            if cwd.trim().is_empty() {
                None
            } else {
                p["cwd"] = json!(cwd);
                Some(p)
            }
        }
    }

    pub fn stage_diff_file(&self, path: &str) {
        if self.diff.diff_mutating.get() || path.trim().is_empty() {
            return;
        }
        let Some(params) = self.diff_target_params(path) else {
            self.set_notice("请先选择任务或设置工程目录", "warn");
            return;
        };
        let p_owned = path.to_string();
        self.diff.diff_mutating.set(true);
        self.rpc_silent::<Value, _>("repo.stage", params, 20, move |st, res| {
            st.diff.diff_mutating.set(false);
            match res {
                Ok(_) => st.set_notice(format!("已暂存: {p_owned}"), "ok"),
                Err(e) => st.set_notice(format!("暂存失败: {e}"), "bad"),
            }
            st.load_diff_for_with_options(&st.nav.selected_id.get(), true);
        });
    }

    pub fn unstage_diff_file(&self, path: &str) {
        if self.diff.diff_mutating.get() || path.trim().is_empty() {
            return;
        }
        let Some(params) = self.diff_target_params(path) else {
            self.set_notice("请先选择任务或设置工程目录", "warn");
            return;
        };
        let p_owned = path.to_string();
        self.diff.diff_mutating.set(true);
        self.rpc_silent::<Value, _>("repo.unstage", params, 20, move |st, res| {
            st.diff.diff_mutating.set(false);
            match res {
                Ok(_) => st.set_notice(format!("已取消暂存: {p_owned}"), "info"),
                Err(e) => st.set_notice(format!("取消暂存失败: {e}"), "bad"),
            }
            st.load_diff_for_with_options(&st.nav.selected_id.get(), true);
        });
    }

    pub fn request_discard_diff_file(&self, path: &str, untracked: bool) {
        if self.diff.diff_mutating.get() || path.trim().is_empty() {
            return;
        }
        self.diff.diff_discard_target.set(path.to_string());
        self.diff.diff_discard_untracked.set(untracked);
        self.diff.diff_discard_hunk_header.set(String::new());
        self.diff.diff_discard_hunk_patch.set(String::new());
    }

    pub fn stage_diff_hunk(&self, path: &str, patch: &str) {
        if self.diff.diff_mutating.get() || path.trim().is_empty() || patch.trim().is_empty() {
            return;
        }
        let Some(mut params) = self.diff_target_params(path) else {
            self.set_notice("请先选择任务或设置工程目录", "warn");
            return;
        };
        params["patch"] = json!(patch);
        let p_owned = path.to_string();
        self.diff.diff_mutating.set(true);
        self.rpc_silent::<Value, _>("repo.stageHunk", params, 20, move |st, res| {
            st.diff.diff_mutating.set(false);
            match res {
                Ok(_) => st.set_notice(format!("已暂存代码块: {p_owned}"), "ok"),
                Err(e) => st.set_notice(format!("暂存代码块失败: {e}"), "bad"),
            }
            st.load_diff();
        });
    }

    pub fn unstage_diff_hunk(&self, path: &str, patch: &str) {
        if self.diff.diff_mutating.get() || path.trim().is_empty() || patch.trim().is_empty() {
            return;
        }
        let Some(mut params) = self.diff_target_params(path) else {
            self.set_notice("请先选择任务或设置工程目录", "warn");
            return;
        };
        params["patch"] = json!(patch);
        let p_owned = path.to_string();
        self.diff.diff_mutating.set(true);
        self.rpc_silent::<Value, _>("repo.unstageHunk", params, 20, move |st, res| {
            st.diff.diff_mutating.set(false);
            match res {
                Ok(_) => st.set_notice(format!("已取消暂存代码块: {p_owned}"), "info"),
                Err(e) => st.set_notice(format!("取消暂存代码块失败: {e}"), "bad"),
            }
            st.load_diff();
        });
    }

    pub fn request_discard_diff_hunk(&self, path: &str, hunk_header: &str, patch: &str) {
        if self.diff.diff_mutating.get() || path.trim().is_empty() || patch.trim().is_empty() {
            return;
        }
        self.diff.diff_discard_target.set(path.to_string());
        self.diff.diff_discard_untracked.set(false);
        self.diff
            .diff_discard_hunk_header
            .set(hunk_header.to_string());
        self.diff.diff_discard_hunk_patch.set(patch.to_string());
    }

    pub fn cancel_discard_diff_file(&self) {
        self.diff.diff_discard_target.set(String::new());
        self.diff.diff_discard_untracked.set(false);
        self.diff.diff_discard_hunk_header.set(String::new());
        self.diff.diff_discard_hunk_patch.set(String::new());
    }

    pub fn confirm_discard_diff_file(&self) {
        if self.diff.diff_mutating.get() {
            return;
        }
        let path = self.diff.diff_discard_target.get();
        if path.trim().is_empty() {
            return;
        }
        let hunk_patch = self.diff.diff_discard_hunk_patch.get();
        self.diff.diff_discard_target.set(String::new());
        self.diff.diff_discard_untracked.set(false);
        self.diff.diff_discard_hunk_header.set(String::new());
        self.diff.diff_discard_hunk_patch.set(String::new());
        let Some(mut params) = self.diff_target_params(&path) else {
            self.set_notice("请先选择任务或设置工程目录", "warn");
            return;
        };
        let p_owned = path.clone();
        self.diff.diff_mutating.set(true);
        if !hunk_patch.trim().is_empty() {
            params["patch"] = json!(hunk_patch);
            self.rpc_silent::<Value, _>("repo.discardHunk", params, 20, move |st, res| {
                st.diff.diff_mutating.set(false);
                match res {
                    Ok(_) => st.set_notice(format!("已丢弃代码块改动: {p_owned}"), "ok"),
                    Err(e) => {
                        let tone = if e.reason_code == "protected_path" || e.code == "POLICY_DENIED"
                        {
                            "warn"
                        } else {
                            "bad"
                        };
                        st.set_notice(format!("丢弃代码块失败: {e}"), tone);
                    }
                }
                st.infra.diff_loaded_paths.lock().unwrap().clear();
                st.infra.diff_patch_loaded.store(false, Ordering::SeqCst);
                st.load_diff();
            });
        } else {
            self.rpc_silent::<Value, _>("repo.discard", params, 20, move |st, res| {
                st.diff.diff_mutating.set(false);
                match res {
                    Ok(_) => st.set_notice(format!("已丢弃改动: {p_owned}"), "ok"),
                    Err(e) => st.set_notice(format!("丢弃失败: {e}"), "bad"),
                }
                st.infra.diff_loaded_paths.lock().unwrap().clear();
                st.infra.diff_patch_loaded.store(false, Ordering::SeqCst);
                st.load_diff();
            });
        }
    }

    pub fn toggle_diff_review(&self) {
        let next = !self.diff.diff_review_open.get();
        self.diff.diff_review_open.set(next);
        self.diff.diff_review_confirm_clear.set(false);
    }

    pub fn set_diff_review_confirm_clear(&self, confirm: bool) {
        self.diff.diff_review_confirm_clear.set(confirm);
    }

    pub fn request_clear_diff_review_comments(&self) {
        if !self.diff.diff_review_queue.get().is_empty() {
            self.diff.diff_review_confirm_clear.set(true);
        }
    }

    pub fn cancel_clear_diff_review_comments(&self) {
        self.diff.diff_review_confirm_clear.set(false);
    }

    pub fn close_diff_review(&self) {
        self.diff.diff_review_open.set(false);
        self.diff.diff_review_confirm_clear.set(false);
    }

    pub fn add_diff_review_comment(&self, path: &str) {
        self.diff.diff_review_confirm_clear.set(false);
        let mut q = self.diff.diff_review_queue.get();
        let body = self.diff.diff_review_input.get();
        let line_range = self.diff.diff_review_line_range.get();
        if let Err(msg) = add_review_comment(&mut q, path, &body, &line_range, now_ms()) {
            self.set_notice(msg, "warn");
            return;
        }
        self.diff.diff_review_queue.set(q);
        self.diff.diff_review_input.set(String::new());
        self.diff.diff_review_line_range.set(String::new());
    }

    pub fn remove_diff_review_comment(&self, id: &str) {
        let mut q = self.diff.diff_review_queue.get();
        remove_review_comment(&mut q, id);
        self.diff.diff_review_queue.set(q);
    }

    pub fn clear_diff_review_comments(&self) {
        let mut q = self.diff.diff_review_queue.get();
        clear_review_comments(&mut q);
        self.diff.diff_review_queue.set(q);
        self.diff.diff_review_confirm_clear.set(false);
    }

    pub fn submit_diff_review_comments(&self, active_path: &str) {
        self.diff.diff_review_confirm_clear.set(false);
        if self.diff.diff_review_sending.get() {
            return;
        }
        let tid = self.nav.selected_id.get();
        let queue = self.diff.diff_review_queue.get();
        let draft_body = self.diff.diff_review_input.get();
        let draft_lines = self.diff.diff_review_line_range.get();
        let prepared = match prepare_review_submission(
            &tid,
            &queue,
            &draft_body,
            &draft_lines,
            active_path,
            now_ms(),
        ) {
            Ok(p) => p,
            Err(msg) => {
                self.set_notice(msg, "warn");
                return;
            }
        };
        let prompt_text = prepared.prompt_text;
        let note_count = prepared.note_count;
        let used_draft = prepared.used_draft;
        self.diff.diff_review_sending.set(true);
        self.rpc_silent::<Value, _>(
            "prompt.submit",
            json!({ "taskId": tid, "text": prompt_text, "mode": "auto" }),
            20,
            move |st, res| {
                st.diff.diff_review_sending.set(false);
                match res {
                    Ok(v) => {
                        let status = v.get("status").and_then(Value::as_str).unwrap_or("ok");
                        st.diff.diff_review_queue.set(Vec::new());
                        if used_draft {
                            st.diff.diff_review_input.set(String::new());
                            st.diff.diff_review_line_range.set(String::new());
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
        if self.code.code_root.get().is_empty() {
            self.open_code_root("");
        } else {
            self.load_code_tree(&self.code.code_subdir.get());
        }
    }

    pub fn open_code_root(&self, path: &str) {
        let mut p = path.trim().to_string();
        if p.is_empty() {
            let l = self.mission.ledger.get();
            p = if !l.task.effective_cwd.is_empty() {
                l.task.effective_cwd.clone()
            } else {
                l.task.cwd.clone()
            };
            if p.is_empty() {
                p = self.launch.launch_cwd.get();
            }
        }
        if p.is_empty() {
            self.set_notice("请输入要浏览的工程目录路径（或先选择一个任务）", "warn");
            return;
        }
        self.code.code_root.set(p.clone());
        self.code.code_root_input.set(p);
        self.code.code_subdir.set(String::new());
        self.code.code_sel_path.set(String::new());
        self.code.code_file_content.set(String::new());
        self.load_code_tree("");
    }

    pub fn load_code_tree(&self, subdir: &str) {
        let root = self.code.code_root.get();
        if root.is_empty() {
            return;
        }
        self.code.code_loading.set(true);
        let sub = subdir.to_string();
        self.rpc_silent::<RepoTree, _>(
            "repo.tree",
            json!({"cwd": root, "subdir": sub, "limit": 500}),
            20,
            |st, res| {
                st.code.code_loading.set(false);
                match res {
                    Ok(t) => {
                        st.code.code_err.set(String::new());
                        st.code.code_subdir.set(t.subdir.clone());
                        st.code.code_entries.set(t.entries);
                    }
                    Err(e) => {
                        st.code.code_err.set(e.to_string());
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
        let root = self.code.code_root.get();
        self.code.code_sel_path.set(rel_path.to_string());
        self.code.code_loading.set(true);
        let rel_check = rel_path.to_string();
        self.rpc_silent::<RepoFile, _>(
            "repo.file",
            json!({"cwd": root, "path": rel_path}),
            25,
            move |st, res| {
                st.code.code_loading.set(false);
                if st.code.code_sel_path.get() != rel_check {
                    return;
                }
                match res {
                    Ok(f) => {
                        let trunc = if f.truncated { "（已截断）" } else { "" };
                        st.code.code_file_info.set(format!(
                            "{} 行 · {} bytes {}",
                            f.lines, f.total_bytes, trunc
                        ));
                        st.code.code_file_content.set(f.content);
                        st.code.code_err.set(String::new());
                    }
                    Err(e) => st.set_notice(format!("读取文件失败: {e}"), "bad"),
                }
            },
        );
    }

    fn detect_editors(&self) -> Vec<crate::editor::DetectedEditor> {
        self.infra
            .detected_editors_override
            .clone()
            .unwrap_or_else(crate::editor::detect_installed_editors)
    }

    pub fn refresh_detected_editors(&self) {
        self.diff.detected_editors.set(self.detect_editors());
    }

    pub fn toggle_workspace_path_menu(&self) {
        let next = !self.diff.workspace_path_menu_open.get();
        if next {
            self.refresh_detected_editors();
            self.diff.code_path_menu_open.set(false);
        }
        self.diff.workspace_path_menu_open.set(next);
    }

    pub fn close_workspace_path_menu(&self) {
        self.diff.workspace_path_menu_open.set(false);
    }

    pub fn toggle_code_path_menu(&self) {
        let next = !self.diff.code_path_menu_open.get();
        if next {
            self.refresh_detected_editors();
            self.diff.workspace_path_menu_open.set(false);
        }
        self.diff.code_path_menu_open.set(next);
    }

    pub fn close_code_path_menu(&self) {
        self.diff.code_path_menu_open.set(false);
    }

    pub fn active_workspace_path(&self) -> String {
        let l = self.mission.ledger.get();
        if !l.task.effective_cwd.trim().is_empty() {
            return l.task.effective_cwd.clone();
        }
        if !l.task.cwd.trim().is_empty() {
            return l.task.cwd.clone();
        }
        self.launch.launch_cwd.get()
    }

    pub fn active_code_target_path(&self) -> String {
        let root = self.code.code_root.get();
        let sel = self.code.code_sel_path.get();
        if !root.trim().is_empty() {
            if !sel.trim().is_empty() {
                return std::path::Path::new(root.trim())
                    .join(sel.trim())
                    .to_string_lossy()
                    .into_owned();
            }
            return root;
        }
        self.active_workspace_path()
    }

    pub fn preferred_editor_label(&self) -> String {
        let editors = self.diff.detected_editors.get();
        editors
            .first()
            .map(|e| e.name.to_string())
            .unwrap_or_else(|| "Finder".to_string())
    }

    pub fn open_path_in_editor(&self, editor_id: &str, path: &str) {
        self.diff.workspace_path_menu_open.set(false);
        self.diff.code_path_menu_open.set(false);
        match crate::editor::open_in_editor(editor_id, path) {
            Ok(ed) => self.set_notice(format!("已在 {} 中打开: {}", ed.name, path), "ok"),
            Err(e) => self.set_notice(format!("打开编辑器失败: {e}"), "bad"),
        }
    }

    pub fn open_path_in_preferred_editor(&self, path: &str) {
        let editors = {
            let cur = self.diff.detected_editors.get();
            if cur.is_empty() {
                let fresh = self.detect_editors();
                self.diff.detected_editors.set(fresh.clone());
                fresh
            } else {
                cur
            }
        };
        if let Some(first) = editors.first() {
            self.open_path_in_editor(first.id, path);
        } else {
            self.reveal_path_in_finder(path);
        }
    }

    pub fn reveal_path_in_finder(&self, path: &str) {
        self.diff.workspace_path_menu_open.set(false);
        self.diff.code_path_menu_open.set(false);
        match crate::editor::reveal_in_finder(path) {
            Ok(_) => self.set_notice(format!("已在 Finder 中显示: {path}"), "ok"),
            Err(e) => self.set_notice(format!("在 Finder 中显示失败: {e}"), "bad"),
        }
    }

    pub fn copy_path_to_clipboard(&self, path: &str) {
        self.diff.workspace_path_menu_open.set(false);
        self.diff.code_path_menu_open.set(false);
        let p = path.trim().to_string();
        if p.is_empty() {
            self.set_notice("当前没有可复制的路径", "warn");
            return;
        }
        let notice_path = p.clone();
        spawn(async move {
            let _ = set_clipboard_text(p).await;
        });
        self.set_notice(format!("已复制路径: {notice_path}"), "ok");
    }

    pub fn is_active_task_worktree(&self) -> bool {
        let l = self.mission.ledger.get();
        let t = &l.task;
        if t.workspace_mode == "worktree" {
            return true;
        }
        t.workspace_mode.is_empty()
            && t.isolation_mode == "worktree"
            && !t.effective_cwd.trim().is_empty()
            && !t.cwd.trim().is_empty()
            && t.effective_cwd != t.cwd
    }

    pub fn clear_apply_feedback(&self) {
        self.diff.diff_apply_feedback.set(None);
    }

    pub fn apply_worktree_to_base(&self) {
        if self.diff.diff_apply_busy.get() {
            return;
        }
        let tid = self.nav.selected_id.get();
        if tid.trim().is_empty() {
            self.set_notice("请先选择一个 worktree 任务", "warn");
            return;
        }
        let wt_path = self.active_workspace_path();
        self.refresh_detected_editors();
        self.diff.diff_apply_busy.set(true);
        self.diff.diff_apply_feedback.set(None);
        let requested_tid = tid.clone();
        self.rpc_silent::<RepoApplyToBaseResp, _>(
            "repo.applyToBase",
            json!({ "taskId": tid }),
            60,
            move |st, res| {
                st.diff.diff_apply_busy.set(false);
                if st.nav.selected_id.get() != requested_tid {
                    return;
                }
                match res {
                    Ok(resp) => {
                        let count = resp.applied_files.len();
                        st.diff
                            .diff_apply_feedback
                            .set(Some(ApplyToBaseFeedback::Success {
                                file_count: count,
                                additions: resp.additions,
                                deletions: resp.deletions,
                                base_path: resp.base_path.clone(),
                                worktree_kept: resp.worktree_kept,
                            }));
                        st.set_notice(
                            format!("已应用 {count} 个文件到本地目录: {}", resp.base_path),
                            "ok",
                        );
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        st.diff
                            .diff_apply_feedback
                            .set(Some(ApplyToBaseFeedback::Error {
                                message: msg.clone(),
                                worktree_path: wt_path,
                            }));
                        st.set_notice(format!("应用到本地失败: {msg}"), "bad");
                    }
                }
            },
        );
    }
}
