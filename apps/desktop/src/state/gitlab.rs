use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum DraftStepStatus {
    #[default]
    Idle,
    InProgress(String),
    Succeeded(String),
    Failed(String),
}

impl DraftStepStatus {
    pub fn message(&self) -> &str {
        match self {
            Self::Idle => "",
            Self::InProgress(msg) | Self::Succeeded(msg) | Self::Failed(msg) => msg.as_str(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum DraftMrResult {
    #[default]
    Idle,
    Succeeded(String),
    Failed(String),
}

impl DraftMrResult {
    pub fn message(&self) -> &str {
        match self {
            Self::Idle => "",
            Self::Succeeded(msg) | Self::Failed(msg) => msg.as_str(),
        }
    }
}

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
                        st.mr_list.set(r.mrs);
                        if let Some(iid) = next_iid {
                            st.select_mr(iid);
                        } else {
                            st.mr_sel.set(0);
                            st.mr_files.set(Arc::new(Vec::new()));
                            st.mr_patch.set(Arc::new(String::new()));
                            st.mr_summary.set(String::new());
                            st.mr_detail.set(MRItem::default());
                            st.mr_diff_loading.set(false);
                            st.mr_diff_error.set(String::new());
                        }
                    }
                    Err(e) => {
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
        self.mr_files.set(Arc::new(Vec::new()));
        self.mr_patch.set(Arc::new(String::new()));
        self.mr_summary.set(String::new());
        self.mr_detail.set(MRItem::default());
        self.mr_diff_loading.set(true);
        self.mr_diff_error.set(String::new());
        let pid_for_detail = pid.clone();
        self.rpc_silent::<MRItem, _>(
            "gitlab.getMr",
            json!({"projectId": pid, "iid": iid}),
            35,
            move |st, res| {
                if st.mr_sel.get() != iid || st.mr_project_id.get().trim() != pid_for_detail {
                    return;
                }
                match res {
                    Ok(m) => st.mr_detail.set(m),
                    Err(e) => {
                        let msg = format!("获取 MR 详情失败: {e}");
                        st.mr_diff_error.set(msg.clone());
                        st.set_notice(msg, "bad");
                    }
                }
            },
        );
        self.rpc_silent::<Value, _>(
            "gitlab.getMrDiff",
            json!({"projectId": pid, "iid": iid}),
            60,
            move |st, res| {
                if st.mr_sel.get() != iid || st.mr_project_id.get().trim() != pid {
                    return;
                }
                st.mr_diff_loading.set(false);
                match res {
                    Ok(v) => {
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
                        let arc_files: Arc<Vec<Arc<DiffFile>>> =
                            Arc::new(files.into_iter().map(Arc::new).collect());
                        st.mr_files.set(arc_files);
                        st.mr_patch.set(Arc::new(patch));
                        st.mr_summary.set(summary_txt);
                        st.mr_diff_sel.set(0);
                    }
                    Err(e) => {
                        let msg = format!("获取 MR Diff 失败: {e}");
                        st.mr_diff_error.set(msg.clone());
                        st.set_notice(msg, "bad");
                    }
                }
            },
        );
    }

    pub fn reset_draft_pr_state(&self) {
        self.mr_draft_open.set(false);
        self.mr_draft_provider.set("gitlab".to_string());
        self.mr_draft_branch_loading.set(false);
        self.mr_draft_detached.set(false);
        self.mr_draft_dirty_count.set(0);
        self.mr_draft_ahead.set(0);
        self.mr_draft_behind.set(0);
        self.mr_draft_remote_url.set(String::new());
        self.mr_draft_source.set(String::new());
        self.mr_draft_target.set("main".to_string());
        self.mr_draft_commit_msg.set(String::new());
        self.mr_draft_do_commit.set(true);
        self.mr_draft_do_push.set(true);
        self.mr_draft_title.set(String::new());
        self.mr_draft_desc.set(String::new());
        self.mr_draft_busy.set(false);
        self.mr_draft_step_status.set(DraftStepStatus::Idle);
        self.mr_draft_url.set(String::new());
        self.mr_draft_result.set(DraftMrResult::Idle);
    }

    pub fn close_draft_pr_modal(&self) {
        if self.mr_draft_busy.get() {
            return;
        }
        self.mr_draft_open.set(false);
    }

    fn draft_repo_target_params(&self) -> Option<Value> {
        let tid = self.selected_id.get();
        if !tid.trim().is_empty() {
            return Some(json!({ "taskId": tid }));
        }
        let ledger_cwd = self.ledger.get().task.effective_cwd.clone();
        if !ledger_cwd.trim().is_empty() {
            return Some(json!({ "cwd": ledger_cwd }));
        }
        let cwd = self.launch_cwd.get();
        if !cwd.trim().is_empty() {
            return Some(json!({ "cwd": cwd }));
        }
        None
    }

    pub fn open_draft_pr_modal_from_local(&self) {
        if self.mr_draft_busy.get() {
            self.mr_draft_open.set(true);
            return;
        }
        self.reset_draft_pr_state();
        let task_title = self.ledger.get().task.title.trim().to_string();
        if !task_title.is_empty() {
            self.mr_draft_title.set(format!("Draft: {task_title}"));
            self.mr_draft_commit_msg.set(task_title);
        }
        self.mr_draft_open.set(true);
        self.refresh_draft_branch_info(None);
    }

    pub fn open_draft_mr(&self) {
        if self.mr_draft_busy.get() {
            self.mr_draft_open.set(true);
            return;
        }
        self.reset_draft_pr_state();
        self.mr_draft_provider.set("gitlab".to_string());
        if let Some(sel) = self
            .mr_list
            .get()
            .into_iter()
            .find(|m| m.iid == self.mr_sel.get())
        {
            if !sel.source_branch.trim().is_empty() {
                self.mr_draft_source.set(sel.source_branch);
            }
            if !sel.target_branch.trim().is_empty() {
                self.mr_draft_target.set(sel.target_branch);
            }
        }
        self.mr_draft_do_commit.set(false);
        self.mr_draft_do_push.set(false);
        self.mr_draft_open.set(true);
        if self.draft_repo_target_params().is_some() {
            self.refresh_draft_branch_info(Some("gitlab"));
        }
    }

    pub fn refresh_draft_branch_info(&self, fallback_provider: Option<&str>) {
        let Some(params) = self.draft_repo_target_params() else {
            self.mr_draft_branch_loading.set(false);
            return;
        };
        let fallback = fallback_provider.map(str::to_string);
        self.mr_draft_branch_loading.set(true);
        self.rpc_silent::<RepoBranchInfo, _>("repo.branchInfo", params, 15, move |st, res| {
            st.mr_draft_branch_loading.set(false);
            match res {
                Ok(info) => {
                    st.mr_draft_detached.set(info.detached);
                    st.mr_draft_dirty_count.set(info.dirty_count);
                    st.mr_draft_ahead.set(info.ahead);
                    st.mr_draft_behind.set(info.behind);
                    st.mr_draft_remote_url
                        .set(info.remote_url.unwrap_or_default());

                    let provider = if info.provider == "github" || info.provider == "gitlab" {
                        info.provider
                    } else {
                        fallback.unwrap_or_else(|| "github".to_string())
                    };
                    st.mr_draft_provider.set(provider.clone());

                    if !info.default_target_branch.trim().is_empty() {
                        st.mr_draft_target.set(info.default_target_branch);
                    }
                    if let Some(src) = info
                        .branch
                        .filter(|b| !b.trim().is_empty())
                        .or_else(|| info.suggested_branch.filter(|b| !b.trim().is_empty()))
                    {
                        st.mr_draft_source.set(src);
                    }
                    if provider == "gitlab"
                        && st.mr_project_id.get().trim().is_empty()
                        && let Some(slug) = info.repo_slug.filter(|s| !s.trim().is_empty())
                    {
                        st.mr_project_id.set(slug);
                    }
                    st.mr_draft_do_commit.set(info.dirty_count > 0);
                    st.mr_draft_do_push
                        .set(info.dirty_count > 0 || info.ahead > 0 || info.detached);
                }
                Err(e) => {
                    st.mr_draft_step_status.set(DraftStepStatus::Failed(format!(
                        "分支检测失败（可手动填写）: {e}"
                    )));
                }
            }
        });
    }

    pub fn create_draft_mr(&self) {
        if self.mr_draft_busy.get() {
            return;
        }
        let provider = self.mr_draft_provider.get();
        let sb = self.mr_draft_source.get().trim().to_string();
        let tb = self.mr_draft_target.get().trim().to_string();
        let title_raw = self.mr_draft_title.get().trim().to_string();
        let desc = self.mr_draft_desc.get();
        let commit_msg = self.mr_draft_commit_msg.get().trim().to_string();
        let detached = self.mr_draft_detached.get();
        let dirty_count = self.mr_draft_dirty_count.get();
        let need_commit = self.mr_draft_do_commit.get() && (dirty_count > 0 || detached);
        let need_push = self.mr_draft_do_push.get();

        if sb.is_empty() {
            self.mr_draft_result.set(DraftMrResult::Failed(
                "创建失败: 源分支不能为空".to_string(),
            ));
            return;
        }
        let target = if tb.is_empty() {
            "main".to_string()
        } else {
            tb
        };
        let title = if title_raw.is_empty() {
            if !commit_msg.is_empty() {
                format!("Draft: {commit_msg}")
            } else {
                format!("Draft: {sb}")
            }
        } else {
            title_raw
        };
        if need_commit && commit_msg.is_empty() {
            self.mr_draft_result.set(DraftMrResult::Failed(
                "创建失败: 请填写提交信息 Commit Message".to_string(),
            ));
            return;
        }
        let pid = self.mr_project_id.get().trim().to_string();
        if provider == "gitlab" && pid.is_empty() {
            self.mr_draft_result.set(DraftMrResult::Failed(
                "创建失败: GitLab 项目 ID 不能为空".to_string(),
            ));
            return;
        }
        let repo_target = self.draft_repo_target_params();
        if (need_commit || need_push || provider == "github") && repo_target.is_none() {
            self.mr_draft_result.set(DraftMrResult::Failed(
                "创建失败: 请先选择任务或设置本地工程目录".to_string(),
            ));
            return;
        }

        let steps = draft_delivery_steps(need_commit, need_push);
        self.mr_draft_busy.set(true);
        self.mr_draft_result.set(DraftMrResult::Idle);
        self.mr_draft_url.set(String::new());

        if let Some(commit_step) = steps.commit_step {
            let mut p = repo_target.clone().unwrap_or_else(|| json!({}));
            p["message"] = json!(commit_msg);
            p["stageAll"] = json!(true);
            if detached {
                p["branch"] = json!(sb);
            }
            self.mr_draft_step_status
                .set(DraftStepStatus::InProgress(format!(
                    "步骤 {commit_step}/{}：正在提交本地改动…",
                    steps.total_steps
                )));
            let sb_next = sb.clone();
            let target_next = target.clone();
            let title_next = title.clone();
            let desc_next = desc.clone();
            let provider_next = provider.clone();
            let pid_next = pid.clone();
            let repo_next = repo_target.clone();
            self.rpc_silent::<Value, _>("repo.commit", p, 35, move |st, res| match res {
                Ok(v) => {
                    let committed_branch = v
                        .get("branch")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&sb_next)
                        .to_string();
                    st.mr_draft_detached.set(false);
                    st.mr_draft_dirty_count.set(0);
                    st.mr_draft_source.set(committed_branch.clone());
                    st.load_diff();
                    st.deliver_push_and_create_pr(
                        repo_next,
                        provider_next,
                        pid_next,
                        committed_branch,
                        target_next,
                        title_next,
                        desc_next,
                        steps,
                    );
                }
                Err(e) => {
                    st.mr_draft_busy.set(false);
                    st.mr_draft_step_status.set(DraftStepStatus::Failed(format!(
                        "步骤 {commit_step}/{} 失败（提交改动）",
                        steps.total_steps
                    )));
                    st.mr_draft_result
                        .set(DraftMrResult::Failed(format!("创建失败: 提交失败: {e}")));
                }
            });
        } else {
            self.deliver_push_and_create_pr(
                repo_target,
                provider,
                pid,
                sb,
                target,
                title,
                desc,
                steps,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_push_and_create_pr(
        &self,
        repo_target: Option<Value>,
        provider: String,
        pid: String,
        sb: String,
        target: String,
        title: String,
        desc: String,
        steps: DraftDeliverySteps,
    ) {
        if let Some(push_step) = steps.push_step {
            let mut p = repo_target.clone().unwrap_or_else(|| json!({}));
            p["remote"] = json!("origin");
            p["branch"] = json!(sb);
            self.mr_draft_step_status
                .set(DraftStepStatus::InProgress(format!(
                    "步骤 {push_step}/{}：正在推送分支 {sb} 到 origin…",
                    steps.total_steps
                )));
            let repo_next = repo_target.clone();
            let sb_next = sb.clone();
            self.rpc_silent::<Value, _>("repo.push", p, 65, move |st, res| match res {
                Ok(_) => {
                    st.deliver_create_remote_draft(
                        repo_next, provider, pid, sb_next, target, title, desc, steps,
                    );
                }
                Err(e) => {
                    st.mr_draft_busy.set(false);
                    st.mr_draft_step_status.set(DraftStepStatus::Failed(format!(
                        "步骤 {push_step}/{} 失败（推送分支）",
                        steps.total_steps
                    )));
                    st.mr_draft_result
                        .set(DraftMrResult::Failed(format!("创建失败: 推送失败: {e}")));
                }
            });
        } else {
            self.deliver_create_remote_draft(
                repo_target,
                provider,
                pid,
                sb,
                target,
                title,
                desc,
                steps,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_create_remote_draft(
        &self,
        repo_target: Option<Value>,
        provider: String,
        pid: String,
        sb: String,
        target: String,
        title: String,
        desc: String,
        steps: DraftDeliverySteps,
    ) {
        let create_step = steps.create_step;
        let total_steps = steps.total_steps;
        if provider == "github" {
            let mut p = repo_target.unwrap_or_else(|| json!({}));
            p["sourceBranch"] = json!(sb);
            p["targetBranch"] = json!(target);
            p["title"] = json!(title);
            p["body"] = json!(desc);
            self.mr_draft_step_status
                .set(DraftStepStatus::InProgress(format!(
                    "步骤 {create_step}/{total_steps}：正在通过 gh CLI 创建 GitHub Draft PR…"
                )));
            self.rpc_silent::<Value, _>("github.createDraftPr", p, 65, move |st, res| {
                st.mr_draft_busy.set(false);
                match res {
                    Ok(v) => {
                        let num = v.get("number").and_then(Value::as_i64);
                        let url = v.get("url").and_then(Value::as_str).unwrap_or("");
                        st.mr_draft_url.set(url.to_string());
                        let done_status = match num {
                            Some(n) => format!(
                                "✓ 步骤 {create_step}/{total_steps} 已完成 · GitHub Draft PR #{n}"
                            ),
                            None => format!(
                                "✓ 步骤 {create_step}/{total_steps} 已完成 · GitHub Draft PR"
                            ),
                        };
                        st.mr_draft_step_status
                            .set(DraftStepStatus::Succeeded(done_status));
                        let label = match num {
                            Some(n) => format!("已创建 GitHub Draft PR #{n}  {url}"),
                            None => format!("已创建 GitHub Draft PR  {url}"),
                        };
                        st.mr_draft_result
                            .set(DraftMrResult::Succeeded(label.clone()));
                        st.set_notice(label, "ok");
                    }
                    Err(e) => {
                        st.mr_draft_step_status.set(DraftStepStatus::Failed(format!(
                            "步骤 {create_step}/{total_steps} 失败（创建 GitHub Draft PR）"
                        )));
                        st.mr_draft_result
                            .set(DraftMrResult::Failed(format!("创建失败: {e}")));
                    }
                }
            });
        } else {
            let p = json!({
                "projectId": pid,
                "sourceBranch": sb,
                "targetBranch": target,
                "title": title,
                "description": desc,
            });
            self.mr_draft_step_status
                .set(DraftStepStatus::InProgress(format!(
                    "步骤 {create_step}/{total_steps}：正在创建 GitLab Draft MR…"
                )));
            self.rpc_silent::<Value, _>("gitlab.createDraftMr", p, 45, move |st, res| {
                st.mr_draft_busy.set(false);
                match res {
                    Ok(v) => {
                        let iid = v.get("iid").and_then(Value::as_i64).unwrap_or(0);
                        let url = v.get("webUrl").and_then(Value::as_str).unwrap_or("");
                        st.mr_draft_url.set(url.to_string());
                        st.mr_draft_step_status
                            .set(DraftStepStatus::Succeeded(format!(
                                "✓ 步骤 {create_step}/{total_steps} 已完成 · GitLab Draft MR !{iid}"
                            )));
                        let label = format!("已创建 Draft MR !{iid}  {url}");
                        st.mr_draft_result
                            .set(DraftMrResult::Succeeded(label.clone()));
                        st.set_notice(label, "ok");
                        st.load_gitlab_mrs();
                    }
                    Err(e) => {
                        st.mr_draft_step_status.set(DraftStepStatus::Failed(format!(
                            "步骤 {create_step}/{total_steps} 失败（创建 GitLab Draft MR）"
                        )));
                        st.mr_draft_result
                            .set(DraftMrResult::Failed(format!("创建失败: {e}")));
                    }
                }
            });
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DraftDeliverySteps {
    pub commit_step: Option<u8>,
    pub push_step: Option<u8>,
    pub create_step: u8,
    pub total_steps: u8,
}

pub(crate) fn draft_delivery_steps(need_commit: bool, need_push: bool) -> DraftDeliverySteps {
    let mut step = 0_u8;
    let commit_step = if need_commit {
        step += 1;
        Some(step)
    } else {
        None
    };
    let push_step = if need_push {
        step += 1;
        Some(step)
    } else {
        None
    };
    step += 1;
    DraftDeliverySteps {
        commit_step,
        push_step,
        create_step: step,
        total_steps: step,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_delivery_steps_computes_dynamic_step_counts() {
        assert_eq!(
            draft_delivery_steps(false, false),
            DraftDeliverySteps {
                commit_step: None,
                push_step: None,
                create_step: 1,
                total_steps: 1,
            }
        );
        assert_eq!(
            draft_delivery_steps(false, true),
            DraftDeliverySteps {
                commit_step: None,
                push_step: Some(1),
                create_step: 2,
                total_steps: 2,
            }
        );
        assert_eq!(
            draft_delivery_steps(true, false),
            DraftDeliverySteps {
                commit_step: Some(1),
                push_step: None,
                create_step: 2,
                total_steps: 2,
            }
        );
        assert_eq!(
            draft_delivery_steps(true, true),
            DraftDeliverySteps {
                commit_step: Some(1),
                push_step: Some(2),
                create_step: 3,
                total_steps: 3,
            }
        );
    }
}
