use super::*;

impl Store {
    pub fn load_gitlab_config_and_mrs(&self) {
        self.load_gitlab_settings();
        if self.mr_project_id.get().is_empty() {
            self.rpc_silent::<Value, _>(
                "settings.get",
                json!({"key": "gitlab.projectId"}),
                10,
                |st, res| {
                    if let Ok(v) = res
                        && let Some(s) = v.get("value").and_then(Value::as_str)
                        && !s.is_empty()
                        && st.mr_project_id.get().is_empty()
                    {
                        st.mr_project_id.set(s.to_string());
                    }
                },
            );
        }
    }

    pub fn load_gitlab_mrs(&self) {
        if self.mr_loading.get() {
            return;
        }
        let pid = self.mr_project_id.get().trim().to_string();
        if pid.is_empty() {
            self.set_notice("请先输入 GitLab 项目 ID（可用「搜索项目」查找）", "warn");
            return;
        }
        let st_clone = self.clone();
        self.rpc_do::<Value, _>(
            "settings.set",
            json!({"key": "gitlab.projectId", "value": pid}),
            10,
            move |_s, _| {
                let _ = &st_clone;
            },
        );
        let state_f = self.mr_state_filter.get();
        self.mr_loading.set(true);
        self.mr_state.set(LoadState::Loading);
        let pid_check = pid.clone();
        self.rpc_silent::<MRListResponse, _>(
            "gitlab.listMrs",
            json!({"projectId": pid, "state": state_f}),
            40,
            move |st, res| {
                st.mr_loading.set(false);
                if st.mr_project_id.get().trim() != pid_check {
                    return;
                }
                match res {
                    Ok(r) => {
                        let cur_sel = st.mr_sel.get();
                        let next_iid = if cur_sel != 0 && r.mrs.iter().any(|m| m.iid == cur_sel) {
                            Some(cur_sel)
                        } else {
                            r.mrs.first().map(|m| m.iid)
                        };
                        let is_empty = r.mrs.is_empty();
                        st.mr_list.set(r.mrs);
                        st.mr_state.set(if is_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        });
                        if let Some(iid) = next_iid {
                            st.select_mr(iid);
                        } else {
                            st.mr_sel.set(0);
                            st.mr_files.set(Vec::new());
                            st.mr_patch.set(String::new());
                            st.mr_summary.set(String::new());
                            st.mr_detail.set(MRItem::default());
                        }
                    }
                    Err(e) => {
                        st.mr_state.set(LoadState::Error(e.to_string()));
                        st.set_notice(format!("获取 MR 列表失败: {e}"), "bad");
                    }
                }
            },
        );
    }

    pub fn search_gitlab_projects(&self) {
        if self.mr_loading.get() {
            return;
        }
        let q = self.mr_search.get();
        self.mr_loading.set(true);
        self.rpc_silent::<GitLabProjectsResponse, _>(
            "gitlab.listProjects",
            json!({"search": q}),
            40,
            |st, res| {
                st.mr_loading.set(false);
                match res {
                    Ok(r) => {
                        if r.projects.is_empty() {
                            st.set_notice(
                                "未找到相关项目（检查 GitLab 地址与 Token 配置）",
                                "info",
                            );
                        }
                        st.mr_projects.set(r.projects);
                    }
                    Err(e) => st.set_notice(format!("搜索 GitLab 项目失败: {e}"), "bad"),
                }
            },
        );
    }

    pub fn select_mr(&self, iid: i64) {
        let pid = self.mr_project_id.get().trim().to_string();
        self.mr_sel.set(iid);
        self.mr_diff_sel.set(0);
        self.mr_patch.set(String::new());
        self.mr_summary.set(String::new());
        let pid_for_detail = pid.clone();
        self.rpc_silent::<MRItem, _>(
            "gitlab.getMr",
            json!({"projectId": pid, "iid": iid}),
            35,
            move |st, res| {
                if st.mr_sel.get() == iid
                    && st.mr_project_id.get() == pid_for_detail
                    && let Ok(m) = res
                {
                    st.mr_detail.set(m);
                }
            },
        );
        self.rpc_silent::<Value, _>(
            "gitlab.getMrDiff",
            json!({"projectId": pid, "iid": iid}),
            60,
            move |st, res| {
                if st.mr_sel.get() != iid || st.mr_project_id.get() != pid {
                    return;
                }
                if let Ok(v) = res {
                    let files: Vec<DiffFile> =
                        serde_json::from_value(v.get("files").cloned().unwrap_or(json!([])))
                            .unwrap_or_default();
                    let patch = v
                        .get("patch")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let adds = v
                        .get("summary")
                        .and_then(|s| s.get("additions"))
                        .and_then(Value::as_i64)
                        .unwrap_or_else(|| files.iter().map(|f| f.additions).sum());
                    let dels = v
                        .get("summary")
                        .and_then(|s| s.get("deletions"))
                        .and_then(Value::as_i64)
                        .unwrap_or_else(|| files.iter().map(|f| f.deletions).sum());
                    let summary_txt = if files.is_empty() {
                        "无文件差异".to_string()
                    } else {
                        format!("+{adds}   -{dels}")
                    };
                    st.mr_files.set(files);
                    st.mr_patch.set(patch);
                    st.mr_summary.set(summary_txt);
                    st.mr_diff_sel.set(0);
                }
            },
        );
    }

    pub fn open_draft_mr(&self) {
        self.mr_draft_result.set(String::new());
        if self.mr_draft_source.get().is_empty()
            && let Some(sel) = self
                .mr_list
                .get()
                .into_iter()
                .find(|m| m.iid == self.mr_sel.get())
        {
            self.mr_draft_source.set(sel.source_branch);
        }
        self.mr_draft_open.set(true);
    }

    pub fn create_draft_mr(&self) {
        if self.mr_draft_busy.get() {
            return;
        }
        let pid = self.mr_project_id.get().trim().to_string();
        let sb = self.mr_draft_source.get().trim().to_string();
        if pid.is_empty() || sb.is_empty() {
            self.mr_draft_result
                .set("项目 ID 与源分支不能为空".to_string());
            return;
        }
        self.mr_draft_busy.set(true);
        let p = json!({
            "projectId": pid,
            "sourceBranch": sb,
            "targetBranch": self.mr_draft_target.get(),
            "title": self.mr_draft_title.get(),
            "description": self.mr_draft_desc.get(),
        });
        self.rpc_silent::<Value, _>("gitlab.createDraftMr", p, 40, |st, res| {
            st.mr_draft_busy.set(false);
            match res {
                Ok(v) => {
                    let iid = v.get("iid").and_then(Value::as_i64).unwrap_or(0);
                    let url = v.get("webUrl").and_then(Value::as_str).unwrap_or("");
                    st.mr_draft_result
                        .set(format!("已创建 Draft MR !{iid}  {url}"));
                    st.load_gitlab_mrs();
                }
                Err(e) => st.mr_draft_result.set(format!("创建失败: {e}")),
            }
        });
    }
}
