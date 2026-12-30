use super::*;

impl Store {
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
        self.rpc_silent::<DiffResponse, _>("repo.diff", p, 30, move |st, res| {
            st.diff_loading.set(false);
            if !requested_tid.is_empty() && st.selected_id.get() != requested_tid {
                return;
            }
            match res {
                Ok(d) => {
                    let mut files = d.files;
                    let prev_path = st
                        .diff_files
                        .get()
                        .get(st.diff_sel.get())
                        .map(|f| f.path.clone());
                    files.sort_by(|a, b| {
                        let a_dot = a.path.rsplit('/').next().unwrap_or("").starts_with('.');
                        let b_dot = b.path.rsplit('/').next().unwrap_or("").starts_with('.');
                        a_dot.cmp(&b_dot).then_with(|| a.path.cmp(&b.path))
                    });
                    let next_sel = prev_path
                        .and_then(|p| files.iter().position(|f| f.path == p))
                        .unwrap_or(0);
                    let is_empty = files.is_empty();
                    st.diff_sel.set(next_sel);
                    st.diff_files.set(files);
                    st.diff_patch.set(d.patch);
                    st.diff_summary.set(if is_empty {
                        "工作区干净 · 无未提交差异".to_string()
                    } else {
                        format!("+{}   -{}", d.summary.additions, d.summary.deletions)
                    });
                }
                Err(e) => st.set_notice(format!("加载 Diff 失败: {e}"), "bad"),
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
        let sub = subdir.to_string();
        self.rpc_silent::<RepoTree, _>(
            "repo.tree",
            json!({"cwd": root, "subdir": sub, "limit": 500}),
            20,
            |st, res| {
                st.code_loading.set(false);
                match res {
                    Ok(t) => {
                        st.code_err.set(String::new());
                        st.code_subdir.set(t.subdir.clone());
                        st.code_parent.set(t.parent.unwrap_or_default());
                        st.code_entries.set(t.entries);
                    }
                    Err(e) => st.code_err.set(e.to_string()),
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
