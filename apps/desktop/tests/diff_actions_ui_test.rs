use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::Store;
use workstation_desktop::theme;
use workstation_desktop::views::shell::app_shell;

struct DiffMockState {
    calls: Vec<(String, Value)>,
    lib_staged: bool,
    lib_unstaged: bool,
    untracked_present: bool,
    github_pr_error: Option<String>,
    discard_hunk_protected_error: bool,
    workspace_mode: String,
    effective_cwd: String,
    apply_error: Option<String>,
    include_second_task: bool,
    branch_clean_ahead: bool,
    push_hold: Option<Arc<std::sync::Barrier>>,
    mr_diff_error: Option<String>,
    mr_diff_empty: bool,
    mr_diff_hold: Option<Arc<std::sync::Barrier>>,
    prompt_submit_hold: Option<Arc<std::sync::Barrier>>,
}

fn serial_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn mock_state() -> &'static Mutex<DiffMockState> {
    static STATE: OnceLock<Mutex<DiffMockState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(DiffMockState {
            calls: Vec::new(),
            lib_staged: false,
            lib_unstaged: true,
            untracked_present: true,
            github_pr_error: None,
            discard_hunk_protected_error: false,
            workspace_mode: "in-place".to_string(),
            effective_cwd: "/tmp/demo".to_string(),
            apply_error: None,
            include_second_task: false,
            branch_clean_ahead: false,
            push_hold: None,
            mr_diff_error: None,
            mr_diff_empty: false,
            mr_diff_hold: None,
            prompt_submit_hold: None,
        })
    })
}

fn reset_mock_state() {
    let mut s = mock_state().lock().unwrap();
    s.calls.clear();
    s.lib_staged = false;
    s.lib_unstaged = true;
    s.untracked_present = true;
    s.github_pr_error = None;
    s.discard_hunk_protected_error = false;
    s.workspace_mode = "in-place".to_string();
    s.effective_cwd = "/tmp/demo".to_string();
    s.apply_error = None;
    s.include_second_task = false;
    s.branch_clean_ahead = false;
    s.push_hold = None;
    s.mr_diff_error = None;
    s.mr_diff_empty = false;
    s.mr_diff_hold = None;
    s.prompt_submit_hold = None;
}

struct DiffMockTransport;

impl RpcTransport for DiffMockTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        let mut s = mock_state().lock().unwrap();
        s.calls.push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => {
                let mut missions = vec![json!({
                    "id": "task_diff_1",
                    "title": "Diff 审阅测试任务",
                    "objective": "验证 Diff 暂存、丢弃与评审抽屉",
                    "status": "running",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.05,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "updatedAt": 1000,
                    "cwd": "/tmp/demo",
                    "effectiveCwd": s.effective_cwd,
                    "phaseText": "执行中"
                })];
                if s.include_second_task {
                    missions.push(json!({
                        "id": "task_diff_2",
                        "title": "任务 B 修复",
                        "objective": "验证切换任务清空 Draft PR 状态",
                        "status": "running",
                        "mode": "autonomy",
                        "driverKind": "omp-rpc",
                        "autonomyProfile": "A2",
                        "spentUsd": 0.02,
                        "attempt": 1,
                        "maxAttempts": 4,
                        "updatedAt": 950,
                        "cwd": "/tmp/demo-b",
                        "effectiveCwd": "/tmp/demo-b",
                        "phaseText": "执行中"
                    }));
                }
                Ok(json!({
                    "attention": {"total": 0, "items": []},
                    "missions": missions,
                    "openGates": [],
                    "stats": {"activeTasks": missions.len(), "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
                }))
            }
            "workstation.mission" => {
                let tid = params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .unwrap_or("task_diff_1");
                let (title, cwd, effective_cwd, workspace_mode) = if tid == "task_diff_2" {
                    ("任务 B 修复", "/tmp/demo-b", "/tmp/demo-b", "in-place")
                } else {
                    (
                        "Diff 审阅测试任务",
                        "/tmp/demo",
                        s.effective_cwd.as_str(),
                        s.workspace_mode.as_str(),
                    )
                };
                Ok(json!({
                    "task": {
                        "id": tid,
                        "title": title,
                        "objective": "验证 Diff 暂存、丢弃与评审抽屉",
                        "status": "running",
                        "mode": "autonomy",
                        "driverKind": "omp-rpc",
                        "autonomyProfile": "A2",
                        "cwd": cwd,
                        "effectiveCwd": effective_cwd,
                        "isolationMode": workspace_mode,
                        "workspaceMode": workspace_mode,
                        "verifyCommands": [],
                        "spentUsd": 0.05,
                        "attempt": 1,
                        "maxAttempts": 4,
                        "createdAt": 900,
                        "updatedAt": 1000
                    },
                    "mode": "autonomy",
                    "phaseText": "执行中",
                    "openGates": [],
                    "plan": [], "workUnits": [], "hypotheses": [], "decisions": [], "verifications": [], "workflowNodes": [], "mobileRuns": []
                }))
            }
            "context.events" => Ok(json!({"events": []})),
            "repo.diff" => {
                let mut files = vec![json!({
                    "path": "src/lib.rs",
                    "oldPath": "src/lib.rs",
                    "status": "modified",
                    "oldContent": "pub fn x() -> i32 { 1 }\n",
                    "newContent": "pub fn x() -> i32 { 2 }\n",
                    "additions": 1,
                    "deletions": 1,
                    "staged": s.lib_staged,
                    "unstaged": s.lib_unstaged
                })];
                let mut patch = String::from(
                    "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-pub fn x() -> i32 { 1 }\n+pub fn x() -> i32 { 2 }\n",
                );
                if s.untracked_present {
                    files.push(json!({
                        "path": "notes.txt",
                        "oldPath": "",
                        "status": "added",
                        "oldContent": "",
                        "newContent": "hello\nworld\n",
                        "additions": 2,
                        "deletions": 0,
                        "staged": false,
                        "unstaged": true
                    }));
                    patch.push_str(
                        "diff --git a/notes.txt b/notes.txt\nnew file mode 100644\n--- /dev/null\n+++ b/notes.txt\n@@ -0,0 +1,2 @@\n+hello\n+world\n",
                    );
                }
                Ok(json!({
                    "files": files,
                    "patch": patch,
                    "summary": {
                        "additions": if s.untracked_present { 3 } else { 1 },
                        "deletions": 1,
                        "files": files.len(),
                        "isGitRepo": true,
                        "cwd": "/tmp/demo"
                    }
                }))
            }
            "repo.stage" => {
                if params["path"] == "src/lib.rs" {
                    s.lib_staged = true;
                    s.lib_unstaged = false;
                }
                Ok(json!({"ok": true, "action": "stage"}))
            }
            "repo.unstage" => {
                if params["path"] == "src/lib.rs" {
                    s.lib_staged = false;
                    s.lib_unstaged = true;
                }
                Ok(json!({"ok": true, "action": "unstage"}))
            }
            "repo.discard" => {
                if params["path"] == "notes.txt" {
                    s.untracked_present = false;
                }
                Ok(json!({"ok": true, "action": "discard"}))
            }
            "repo.stageHunk" => {
                if params["path"] == "src/lib.rs" {
                    s.lib_staged = true;
                    s.lib_unstaged = true;
                }
                Ok(json!({"ok": true, "action": "stageHunk"}))
            }
            "repo.unstageHunk" => {
                if params["path"] == "src/lib.rs" {
                    s.lib_staged = false;
                    s.lib_unstaged = true;
                }
                Ok(json!({"ok": true, "action": "unstageHunk"}))
            }
            "repo.discardHunk" => {
                if s.discard_hunk_protected_error {
                    return Err(RpcError::new(
                        "POLICY_DENIED",
                        "受保护路径不允许丢弃: src/lib.rs",
                    ));
                }
                Ok(json!({"ok": true, "action": "discardHunk"}))
            }
            "repo.applyToBase" => {
                if let Some(err) = s.apply_error.clone() {
                    return Err(RpcError::new("APPLY_CONFLICT", err));
                }
                Ok(json!({
                    "ok": true,
                    "baseCwd": "/tmp/demo",
                    "worktreeCwd": s.effective_cwd,
                    "appliedFiles": ["src/lib.rs", "notes.txt"],
                    "additions": 3,
                    "deletions": 1,
                    "worktreeKept": true
                }))
            }
            "repo.tree" => Ok(json!({
                "root": s.effective_cwd,
                "subdir": "",
                "entries": [{
                    "name": "src",
                    "path": "src",
                    "isDir": true,
                    "size": 0
                }]
            })),
            "repo.branchInfo" => {
                let tid = params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .unwrap_or("task_diff_1");
                if s.branch_clean_ahead {
                    Ok(json!({
                        "isGitRepo": true,
                        "branch": format!("workstation/{tid}"),
                        "detached": false,
                        "defaultTargetBranch": "main",
                        "dirtyCount": 0,
                        "stagedCount": 0,
                        "unstagedCount": 0,
                        "ahead": 2,
                        "behind": 0,
                        "remoteName": "origin",
                        "remoteUrl": "https://github.com/ToBeDefined/Workstation.git",
                        "provider": "github",
                        "repoSlug": "ToBeDefined/Workstation",
                        "suggestedBranch": format!("workstation/{tid}")
                    }))
                } else {
                    Ok(json!({
                        "isGitRepo": true,
                        "branch": Value::Null,
                        "detached": true,
                        "defaultTargetBranch": "main",
                        "dirtyCount": 2,
                        "stagedCount": 0,
                        "unstagedCount": 2,
                        "ahead": 0,
                        "behind": 0,
                        "remoteName": "origin",
                        "remoteUrl": "https://github.com/ToBeDefined/Workstation.git",
                        "provider": "github",
                        "repoSlug": "ToBeDefined/Workstation",
                        "suggestedBranch": format!("workstation/{tid}")
                    }))
                }
            }
            "repo.commit" => Ok(json!({
                "ok": true,
                "branch": params["createBranch"].as_str().unwrap_or("workstation/task_diff_1"),
                "commitSha": "def5678",
                "createdBranch": true,
                "filesCommitted": 2
            })),
            "repo.push" => {
                let hold = s.push_hold.clone();
                drop(s);
                if let Some(b) = hold {
                    b.wait();
                }
                Ok(json!({
                    "ok": true,
                    "remote": params["remote"].as_str().unwrap_or("origin"),
                    "branch": params["branch"].as_str().unwrap_or("workstation/task_diff_1"),
                    "upstreamSet": true,
                    "summary": "Everything pushed"
                }))
            }
            "github.createDraftPr" => {
                if let Some(err) = s.github_pr_error.clone() {
                    return Err(RpcError::new("GH_NOT_AUTHENTICATED", err));
                }
                Ok(json!({
                    "ok": true,
                    "draft": true,
                    "url": "https://github.com/ToBeDefined/Workstation/pull/123",
                    "number": 123,
                    "head": params["head"].as_str().unwrap_or("workstation/task_diff_1"),
                    "base": params["base"].as_str().unwrap_or("main"),
                    "title": params["title"].as_str().unwrap_or("Draft: Diff 审阅测试任务")
                }))
            }
            "gitlab.createDraftMr" => Ok(json!({
                "iid": 99,
                "webUrl": "https://gitlab.example.com/p/r/-/merge_requests/99",
                "draft": true
            })),
            "prompt.submit" => {
                let hold = s.prompt_submit_hold.clone();
                drop(s);
                if let Some(b) = hold {
                    b.wait();
                }
                Ok(json!({"status": "steered"}))
            }
            "gitlab.getConfig" => Ok(
                json!({"baseUrl": "https://gitlab.example.com", "hasToken": true, "tokenSource": "env"}),
            ),
            "gitlab.listProjects" => Ok(json!({
                "projects": (1..=7).map(|i| json!({
                    "id": 100 + i,
                    "name": format!("proj-{i}"),
                    "pathWithNamespace": format!("org/team/project-{i}"),
                    "webUrl": format!("https://gitlab.example.com/org/team/project-{i}")
                })).collect::<Vec<_>>()
            })),
            "gitlab.listMrs" => Ok(json!({
                "mrs": [{
                    "iid": 42,
                    "title": "feat: mr full patch",
                    "state": "opened",
                    "sourceBranch": "feat/patch",
                    "targetBranch": "main",
                    "webUrl": "https://gitlab.example.com/p/r/-/merge_requests/42",
                    "author": "dev",
                    "draft": false,
                    "description": "MR body"
                }]
            })),
            "gitlab.getMr" => Ok(json!({
                "iid": 42,
                "title": "feat: mr full patch",
                "state": "opened",
                "sourceBranch": "feat/patch",
                "targetBranch": "main",
                "webUrl": "https://gitlab.example.com/p/r/-/merge_requests/42",
                "author": "dev",
                "draft": false,
                "description": "MR body"
            })),
            "gitlab.getMrDiff" => {
                let hold = s.mr_diff_hold.clone();
                let err = s.mr_diff_error.clone();
                let empty = s.mr_diff_empty;
                drop(s);
                if let Some(b) = hold {
                    b.wait();
                }
                if let Some(msg) = err {
                    return Err(RpcError::new("GITLAB_DIFF_ERROR", msg));
                }
                if empty {
                    return Ok(json!({
                        "files": [],
                        "count": 0,
                        "patch": "",
                        "summary": {"files": 0, "additions": 0, "deletions": 0, "truncated": false}
                    }));
                }
                Ok(json!({
                    "files": [{
                        "path": "src/mr.rs",
                        "oldPath": "src/mr.rs",
                        "status": "modified",
                        "oldContent": "let a = 1;\n",
                        "newContent": "let a = 2;\nlet b = 3;\n",
                        "additions": 2,
                        "deletions": 1,
                        "staged": false,
                        "unstaged": false
                    }],
                    "count": 1,
                    "patch": "diff --git a/src/mr.rs b/src/mr.rs\n--- a/src/mr.rs\n+++ b/src/mr.rs\n@@ -1 +1,2 @@\n-let a = 1;\n+let a = 2;\n+let b = 3;\n",
                    "summary": {
                        "files": 1,
                        "additions": 2,
                        "deletions": 1,
                        "truncated": false
                    }
                }))
            }
            _ => Ok(json!({})),
        }
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "mock".to_string()
    }
    fn endpoint_label(&self) -> String {
        "mock://diff".to_string()
    }
    fn close(&self) {}
}

#[component]
fn DiffMockRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let mock = Arc::new(DiffMockTransport);
    let st = Store::with_transport(mock);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

#[test]
fn local_diff_panel_git_actions_discard_confirm_and_review_drawer() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    reset_mock_state();
    let mut config = EngineConfig::new(Root::of::<DiffMockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start DiffMockRoot");
    app.first_render().expect("first render");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("Diff 审阅测试任务") {
            break;
        }
    }

    // Switch to Changes tab
    app.press("id:tab-changes").expect("open changes tab");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("lib.rs") && app.shows("notes.txt") {
            break;
        }
    }
    assert!(app.shows("未暂存"), "unstaged badge visible");
    assert!(app.shows("未跟踪"), "untracked badge visible");

    // Stage selected file (notes.txt or src/lib.rs - sorted alphabetically, notes.txt is idx 0, src/lib.rs is idx 1)
    // Click Stage on src/lib.rs row (idx 1)
    app.press("id:local-row-stage-1").expect("stage src/lib.rs");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("已暂存") {
            break;
        }
    }
    assert!(
        app.shows("已暂存"),
        "staged badge should appear after repo.stage + refresh"
    );
    {
        let s = mock_state().lock().unwrap();
        assert!(
            s.calls
                .iter()
                .any(|(m, p)| m == "repo.stage" && p["path"] == "src/lib.rs"),
            "repo.stage must be invoked for src/lib.rs"
        );
    }

    // Unstage src/lib.rs row (idx 1)
    app.press("id:local-row-unstage-1")
        .expect("unstage src/lib.rs");
    advance(&mut app, 300);
    {
        let s = mock_state().lock().unwrap();
        assert!(
            s.calls
                .iter()
                .any(|(m, p)| m == "repo.unstage" && p["path"] == "src/lib.rs"),
            "repo.unstage must be invoked for src/lib.rs"
        );
    }

    // Discard notes.txt (idx 0): must require confirmation first
    app.press("id:local-row-discard-0")
        .expect("click discard on notes.txt");
    advance(&mut app, 200);
    assert!(
        app.shows("确认丢弃文件改动"),
        "discard confirmation modal must appear"
    );
    {
        let s = mock_state().lock().unwrap();
        assert!(
            !s.calls.iter().any(|(m, _)| m == "repo.discard"),
            "repo.discard must NOT be called before user confirms"
        );
    }

    // Confirm discard
    app.press("id:local-btn-discard-confirm")
        .expect("confirm discard");
    for _ in 0..20 {
        advance(&mut app, 100);
        if !app.shows("notes.txt") {
            break;
        }
    }
    {
        let s = mock_state().lock().unwrap();
        assert!(
            s.calls
                .iter()
                .any(|(m, p)| m == "repo.discard" && p["path"] == "notes.txt"),
            "repo.discard must be invoked after confirmation"
        );
    }

    // Open review comment drawer, queue comment with line range, and submit to prompt.submit
    app.press("id:local-btn-toggle-review")
        .expect("open review drawer");
    advance(&mut app, 200);
    assert!(app.shows("Diff 评审批注"), "review drawer visible");
    assert!(
        app.shows("锚定文件: src/lib.rs"),
        "drawer anchored to selected file"
    );

    app.type_text("id:local-input-review-lines", "12-18")
        .expect("type line range");
    app.type_text(
        "id:local-input-review-comment",
        "Please handle error path instead of unwrap",
    )
    .expect("type comment");
    app.press("id:local-btn-add-review-comment")
        .expect("add comment to queue");
    advance(&mut app, 200);
    assert!(
        app.shows("src/lib.rs:12-18"),
        "queued comment with file and line range displayed"
    );

    app.press("id:local-btn-send-review").expect("send review");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("已发送 1 条 Diff 评审意见到任务（steered）") {
            break;
        }
    }
    assert!(
        app.shows("已发送 1 条 Diff 评审意见到任务（steered）"),
        "confirmation toast must be shown; screen: {:?}",
        app.screen().texts()
    );
    {
        let s = mock_state().lock().unwrap();
        let prompt_call = s
            .calls
            .iter()
            .find(|(m, _)| m == "prompt.submit")
            .expect("prompt.submit must be called");
        let text = prompt_call.1["text"].as_str().unwrap();
        assert!(
            text.contains("src/lib.rs"),
            "prompt must include file path: {text}"
        );
        assert!(
            text.contains("12-18"),
            "prompt must include line range: {text}"
        );
        assert!(
            text.contains("Please handle error path instead of unwrap"),
            "prompt must include comment body: {text}"
        );
        assert_eq!(prompt_call.1["taskId"], "task_diff_1");
    }

    // Switch to MR view: verify read-only (no mutating buttons) and non-empty summary + full-patch mode
    app.press("GitLab MR").expect("open MR tab");
    advance(&mut app, 200);
    app.press("id:mr-provider-gitlab")
        .expect("switch to GitLab provider");
    advance(&mut app, 150);
    app.type_text("id:input-mr-project", "42")
        .expect("type project id");
    app.press("id:btn-load-mrs").expect("load MRs");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("mr.rs") {
            break;
        }
    }
    assert!(app.shows("+2   -1"), "MR diff summary must be non-empty");
    app.press("id:mr-diff-all")
        .expect("switch MR to full-patch mode");
    advance(&mut app, 200);
    assert!(
        app.press("id:mr-btn-stage-file").is_err(),
        "mutating Stage button must be hidden in read-only GitLab MR diff"
    );
    assert!(
        app.press("id:mr-btn-discard-file").is_err(),
        "mutating Discard button must be hidden in read-only GitLab MR diff"
    );
    assert!(
        app.press("id:mr-btn-toggle-review").is_err(),
        "review drawer toggle must be hidden in read-only GitLab MR diff"
    );
}

#[test]
fn unified_draft_pr_modal_commits_pushes_and_creates_github_and_gitlab_drafts() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    reset_mock_state();
    let mut config = EngineConfig::new(Root::of::<DiffMockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start DiffMockRoot");
    app.first_render().expect("first render");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("Diff 审阅测试任务") {
            break;
        }
    }

    // Open Changes tab and click "提交 & Draft PR/MR"
    app.press("id:tab-changes").expect("open changes tab");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("lib.rs") {
            break;
        }
    }
    app.press("id:local-btn-open-deliver-modal")
        .expect("open unified draft PR/MR modal");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("创建 GitHub Draft PR") {
            break;
        }
    }
    assert!(
        app.shows("交付变更 · 创建 Draft PR / MR"),
        "unified modal title must be visible; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("创建 GitHub Draft PR"),
        "GitHub provider should be auto-selected from repo.branchInfo"
    );
    {
        let s = mock_state().lock().unwrap();
        assert!(
            s.calls
                .iter()
                .any(|(m, p)| m == "repo.branchInfo" && p["taskId"] == "task_diff_1"),
            "repo.branchInfo must be called with taskId"
        );
    }

    // Submit GitHub Commit -> Push -> Draft PR flow
    app.press("id:btn-create-draft-mr")
        .expect("submit GitHub draft PR");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app
            .screen()
            .texts()
            .iter()
            .any(|t| t.contains("https://github.com/ToBeDefined/Workstation/pull/123"))
        {
            break;
        }
    }
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("https://github.com/ToBeDefined/Workstation/pull/123")),
        "created GitHub Draft PR URL must be shown; texts: {:?}",
        app.screen().texts()
    );
    {
        let s = mock_state().lock().unwrap();
        let seq: Vec<&str> = s
            .calls
            .iter()
            .map(|(m, _)| m.as_str())
            .filter(|m| {
                matches!(
                    *m,
                    "repo.commit" | "repo.push" | "github.createDraftPr" | "gitlab.createDraftMr"
                )
            })
            .collect();
        assert_eq!(
            seq,
            vec!["repo.commit", "repo.push", "github.createDraftPr"],
            "pipeline must execute commit -> push -> github.createDraftPr in order"
        );
        let commit_call = s
            .calls
            .iter()
            .find(|(m, _)| m == "repo.commit")
            .expect("repo.commit called");
        assert_eq!(commit_call.1["branch"], "workstation/task_diff_1");
        let pr_call = s
            .calls
            .iter()
            .find(|(m, _)| m == "github.createDraftPr")
            .expect("github.createDraftPr called");
        assert_eq!(pr_call.1["targetBranch"], "main");
        assert_eq!(pr_call.1["sourceBranch"], "workstation/task_diff_1");
    }

    // Verify gh auth error is surfaced cleanly
    {
        let mut s = mock_state().lock().unwrap();
        s.github_pr_error = Some("gh CLI 未登录，请先在终端运行 `gh auth login`".to_string());
    }
    app.press("id:btn-create-draft-mr")
        .expect("submit GitHub draft PR with auth error");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app
            .screen()
            .texts()
            .iter()
            .any(|t| t.contains("gh auth login"))
        {
            break;
        }
    }
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("gh auth login")),
        "gh auth login guidance must be displayed on failure; texts: {:?}",
        app.screen().texts()
    );

    // Switch to GitLab provider, enter project ID, and create Draft MR
    app.press("id:draft-provider-gitlab")
        .expect("switch to GitLab provider");
    advance(&mut app, 200);
    assert!(
        app.shows("创建 Draft MR"),
        "submit button should switch to GitLab Draft MR label"
    );
    app.type_text("id:input-mr-project-modal", "42")
        .expect("type GitLab project ID");
    app.press("id:btn-create-draft-mr")
        .expect("submit GitLab draft MR");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app
            .screen()
            .texts()
            .iter()
            .any(|t| t.contains("https://gitlab.example.com/p/r/-/merge_requests/99"))
        {
            break;
        }
    }
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("https://gitlab.example.com/p/r/-/merge_requests/99")),
        "created GitLab Draft MR URL must be shown; texts: {:?}",
        app.screen().texts()
    );
    {
        let s = mock_state().lock().unwrap();
        let mr_call = s
            .calls
            .iter()
            .find(|(m, _)| m == "gitlab.createDraftMr")
            .expect("gitlab.createDraftMr called");
        assert_eq!(mr_call.1["projectId"], "42");
        assert_eq!(mr_call.1["sourceBranch"], "workstation/task_diff_1");
        assert_eq!(mr_call.1["targetBranch"], "main");
    }
}

struct EnvGuard {
    key: &'static str,
    prev: Option<String>,
}

impl EnvGuard {
    fn set(key: &'static str, val: &str) -> Self {
        let prev = std::env::var(key).ok();
        unsafe {
            std::env::set_var(key, val);
        }
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

#[test]
fn worktree_path_launcher_menu_and_apply_to_local_flow() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let _env_guard = EnvGuard::set("WORKSTATION_DETECTED_EDITORS", "cursor,vscode,zed");
    reset_mock_state();

    // 1. Verify Apply to Local button is hidden when workspace_mode is in-place.
    {
        let mut config = EngineConfig::new(Root::of::<DiffMockRoot>());
        config.viewport = Size::new(px(1440.0), px(900.0));
        config.clock = Clock::manual(SystemTime::now());
        let mut app = Headless::start(config).expect("start in-place DiffMockRoot");
        app.first_render().expect("first render");
        for _ in 0..20 {
            advance(&mut app, 100);
            if app.shows("Diff 审阅测试任务") {
                break;
            }
        }
        app.press("id:tab-changes").expect("open changes tab");
        for _ in 0..20 {
            advance(&mut app, 100);
            if app.shows("lib.rs") {
                break;
            }
        }
        assert!(
            app.press("id:local-btn-apply-to-local").is_err(),
            "Apply to Local button must be hidden for in-place tasks"
        );
    }

    // 2. Verify worktree task: path launcher menu in workspace header & code view,
    //    plus Apply to Local success and error feedback banners.
    reset_mock_state();
    {
        let mut s = mock_state().lock().unwrap();
        s.workspace_mode = "worktree".to_string();
        s.effective_cwd = "/tmp/worktrees/task_diff_1".to_string();
    }

    let mut config = EngineConfig::new(Root::of::<DiffMockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start worktree DiffMockRoot");
    app.first_render().expect("first render");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("Diff 审阅测试任务") {
            break;
        }
    }

    // Open path launcher menu in workspace header
    app.press("id:workspace-btn-path-menu")
        .expect("open workspace path launcher menu");
    advance(&mut app, 200);
    assert!(
        app.shows("Open in Cursor"),
        "detected Cursor editor must appear in path menu; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("Open in VS Code"),
        "detected VS Code editor must appear in path menu"
    );
    assert!(
        app.shows("Open in Zed"),
        "detected Zed editor must appear in path menu"
    );
    assert!(
        app.shows("Reveal in Finder"),
        "Reveal in Finder must appear in path menu"
    );
    assert!(app.shows("Copy Path"), "Copy Path must appear in path menu");

    // Close path launcher menu
    app.press("id:workspace-btn-path-menu")
        .expect("close workspace path launcher menu");
    advance(&mut app, 100);

    // Open Changes tab and click Apply to Local
    app.press("id:tab-changes").expect("open changes tab");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("Apply to Local") {
            break;
        }
    }
    assert!(
        app.shows("Apply to Local"),
        "Apply to Local button must be visible for worktree tasks"
    );

    app.press("id:local-btn-apply-to-local")
        .expect("click Apply to Local");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app
            .screen()
            .texts()
            .iter()
            .any(|t| t.contains("Applied 2 files (+3 -1)"))
        {
            break;
        }
    }
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("Applied 2 files (+3 -1)") && t.contains("Worktree kept intact")),
        "inline success banner must show applied summary and worktree intact notice; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("Open Base Repo in Cursor ↗"),
        "success banner must include quick action to open base repo in preferred editor"
    );
    {
        let s = mock_state().lock().unwrap();
        assert!(
            s.calls
                .iter()
                .any(|(m, p)| m == "repo.applyToBase" && p["taskId"] == "task_diff_1"),
            "repo.applyToBase must be called with taskId"
        );
    }

    // Dismiss banner
    app.press("id:local-btn-apply-dismiss")
        .expect("dismiss apply feedback banner");
    advance(&mut app, 150);

    // Simulate dirty base / conflict error
    {
        let mut s = mock_state().lock().unwrap();
        s.apply_error = Some("Base checkout has uncommitted changes".to_string());
    }
    app.press("id:local-btn-apply-to-local")
        .expect("click Apply to Local with error");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app
            .screen()
            .texts()
            .iter()
            .any(|t| t.contains("Base checkout has uncommitted changes"))
        {
            break;
        }
    }
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("Base checkout has uncommitted changes")),
        "inline error banner must surface server error message; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("Open Worktree in Cursor ↗"),
        "error banner must include quick action to open worktree in preferred editor"
    );

    // Switch to Code view and open path launcher menu
    app.press("代码浏览").expect("open Code tab");
    advance(&mut app, 250);
    app.press("id:code-btn-path-menu")
        .expect("open code view path launcher menu");
    advance(&mut app, 200);
    assert!(
        app.shows("Open in Cursor"),
        "code view path menu must show detected Cursor editor"
    );
    assert!(
        app.shows("Reveal in Finder"),
        "code view path menu must show Reveal in Finder"
    );
    assert!(
        app.shows("Copy Path"),
        "code view path menu must show Copy Path"
    );
}

#[test]
fn draft_pr_modal_resets_across_tasks_blocks_dismiss_while_busy_and_renders_inline_actions() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    reset_mock_state();
    let push_barrier = Arc::new(std::sync::Barrier::new(2));
    {
        let mut s = mock_state().lock().unwrap();
        s.include_second_task = true;
        s.branch_clean_ahead = true;
        s.push_hold = Some(push_barrier.clone());
    }

    let mut config = EngineConfig::new(Root::of::<DiffMockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start DiffMockRoot");
    app.first_render().expect("first render");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("Diff 审阅测试任务") && app.shows("任务 B 修复") {
            break;
        }
    }

    // Open draft PR modal on Task A, type custom description, then close and switch to Task B
    app.press("id:tab-changes").expect("open changes tab");
    advance(&mut app, 200);
    app.press("id:local-btn-open-deliver-modal")
        .expect("open draft modal on task A");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("创建 GitHub Draft PR") {
            break;
        }
    }
    app.type_text("id:input-mr-desc", "STALE_TASK_A_DESCRIPTION")
        .expect("type custom desc on task A");
    advance(&mut app, 100);
    app.press_key("escape").expect("close modal on task A");
    advance(&mut app, 100);
    assert!(
        !app.shows("交付变更 · 创建 Draft PR / MR"),
        "modal should close on Escape when idle"
    );

    // Switch to Task B and reopen modal: stale Task A description must be gone and Task B defaults seeded
    app.press("任务 B 修复").expect("select task B");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("任务 B 修复") {
            break;
        }
    }
    app.press("id:tab-changes")
        .expect("open changes tab on task B");
    advance(&mut app, 200);
    app.press("id:local-btn-open-deliver-modal")
        .expect("open draft modal on task B");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("创建 GitHub Draft PR") {
            break;
        }
    }
    assert!(
        !app.shows("STALE_TASK_A_DESCRIPTION"),
        "stale description from Task A must not leak into Task B; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        !app.shows("在浏览器打开"),
        "stale success banner must not appear when opening modal on Task B"
    );

    // Submit with need_commit=false, need_push=true -> step 1/2 while repo.push is held
    app.press("id:btn-create-draft-mr")
        .expect("submit 2-step draft PR");
    for _ in 0..15 {
        advance(&mut app, 50);
        if app.shows("创建中…") {
            break;
        }
    }
    assert!(
        app.shows("创建中…"),
        "submit button must display active loading copy while busy; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("步骤 1/2：正在推送分支")),
        "push step must be numbered 1/2 when commit is skipped; texts: {:?}",
        app.screen().texts()
    );

    // All four dismissal paths must be blocked while mr_draft_busy is true
    let _ = app.press("id:modal-draft-mr-backdrop");
    advance(&mut app, 50);
    assert!(
        app.shows("交付变更 · 创建 Draft PR / MR"),
        "backdrop click must not close modal while busy"
    );
    let _ = app.press("id:btn-close-draft-mr");
    advance(&mut app, 50);
    assert!(
        app.shows("交付变更 · 创建 Draft PR / MR"),
        "header close must not close modal while busy"
    );
    let _ = app.press("id:btn-close-draft-mr-2");
    advance(&mut app, 50);
    assert!(
        app.shows("交付变更 · 创建 Draft PR / MR"),
        "footer close must not close modal while busy"
    );
    app.press_key("escape").expect("press escape while busy");
    advance(&mut app, 50);
    assert!(
        app.shows("交付变更 · 创建 Draft PR / MR"),
        "Escape must not close modal while busy"
    );

    // Release push barrier and let createDraftPr finish
    push_barrier.wait();
    for _ in 0..25 {
        advance(&mut app, 100);
        if app.shows("在浏览器打开") && app.shows("复制链接") {
            break;
        }
    }
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("步骤 2/2 已完成")),
        "completion banner must report step 2/2; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("在浏览器打开") && app.shows("复制链接"),
        "inline success banner must expose open-in-browser and copy-link buttons; texts: {:?}",
        app.screen().texts()
    );

    // Verify the RPC payload used Task B's freshly seeded title and cleared Task A's description
    {
        let s = mock_state().lock().unwrap();
        let (_, last_pr) = s
            .calls
            .iter()
            .rev()
            .find(|(m, _)| m == "github.createDraftPr")
            .expect("github.createDraftPr must have been called for Task B");
        assert_eq!(
            last_pr.get("title").and_then(|v| v.as_str()),
            Some("Draft: 任务 B 修复"),
            "Task B default title must be freshly seeded after task switch"
        );
        let body = last_pr
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        assert!(
            !body.contains("STALE_TASK_A_DESCRIPTION"),
            "Task A stale description must be cleared on task switch, got: {body}"
        );
    }

    // Copy link button triggers confirmation toast
    app.press("id:btn-draft-copy-url").expect("click copy link");
    advance(&mut app, 100);
    assert!(
        app.shows("已复制链接到剪贴板"),
        "copy link button must display toast confirmation"
    );

    // Now Escape closes the modal cleanly
    app.press_key("escape").expect("press escape after finish");
    advance(&mut app, 100);
    assert!(
        !app.shows("交付变更 · 创建 Draft PR / MR"),
        "modal should close via Escape once busy is false"
    );
}

#[test]
fn mr_diff_panel_loading_error_retry_empty_copy_chips_and_disabled_url() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    reset_mock_state();
    let mr_hold = Arc::new(std::sync::Barrier::new(2));
    {
        let mut s = mock_state().lock().unwrap();
        s.mr_diff_hold = Some(mr_hold.clone());
        s.mr_diff_error = Some("GitLab 502 Bad Gateway".to_string());
    }

    let mut config = EngineConfig::new(Root::of::<DiffMockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start DiffMockRoot");
    app.first_render().expect("first render");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("Diff 审阅测试任务") {
            break;
        }
    }

    // Open GitLab MR tab and switch provider to GitLab
    app.press("GitLab MR").expect("open MR tab");
    advance(&mut app, 200);
    app.press("id:mr-provider-gitlab")
        .expect("switch to GitLab provider");
    advance(&mut app, 200);

    // Before selecting any MR, remote empty copy is shown and local workspace copy is NOT shown
    assert!(
        app.shows("该 Merge Request 暂无文件差异"),
        "MR view must show remote-specific empty copy"
    );
    assert!(
        !app.shows("工作区干净 · 暂无文件差异"),
        "MR view must never show local clean workspace copy"
    );
    assert!(
        app.screen().id("nsh-diff-view").is_err(),
        "diff_view must not mount beneath empty state"
    );

    // Search projects -> 7 chips rendered inside horizontal scroll strip
    app.type_text("id:input-mr-search", "project")
        .expect("type project search");
    app.press("id:btn-search-projects")
        .expect("search projects");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("org/team/project-7 (107)") {
            break;
        }
    }
    assert!(
        app.screen().id("mr-project-chips-scroll").is_ok(),
        "project chips must be wrapped in horizontal scroll container"
    );
    assert!(
        app.shows("org/team/project-7 (107)"),
        "all 7 project chips should be present"
    );

    // Load MRs while gitlab.getMrDiff is held -> loading indicator must show (not local empty copy)
    app.type_text("id:input-mr-project", "42")
        .expect("type project id");
    app.press("id:btn-load-mrs").expect("load MRs");
    for _ in 0..20 {
        advance(&mut app, 50);
        if app.shows("正在加载文件差异…") {
            break;
        }
    }
    assert!(
        app.shows("正在加载文件差异…"),
        "MR diff loading state must be shown during gitlab.getMrDiff; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        !app.shows("工作区干净 · 暂无文件差异"),
        "loading state must never flash local clean workspace copy"
    );
    assert!(
        app.screen().id("nsh-diff-view").is_err(),
        "diff_view must not mount while loading"
    );

    // Release barrier -> RPC error renders inline error card with retry button
    {
        let mut s = mock_state().lock().unwrap();
        s.mr_diff_hold = None;
    }
    mr_hold.wait();
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("加载差异失败") {
            break;
        }
    }
    assert!(
        app.shows("加载差异失败")
            && app
                .screen()
                .texts()
                .iter()
                .any(|t| t.contains("GitLab 502 Bad Gateway")),
        "RPC error must render inline error state; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.screen().id("nsh-diff-view").is_err(),
        "diff_view must not mount on error state"
    );

    // Switch mock to return 0 files and click inline Retry button
    {
        let mut s = mock_state().lock().unwrap();
        s.mr_diff_error = None;
        s.mr_diff_empty = true;
    }
    app.press("id:mr-btn-retry-diff")
        .expect("click inline retry button");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("该 Merge Request 暂无文件差异") {
            break;
        }
    }
    assert!(
        app.shows("该 Merge Request 暂无文件差异"),
        "completed zero-file MR diff must show remote empty copy"
    );
    assert!(
        app.screen().id("nsh-diff-view").is_err(),
        "diff_view must stay unmounted when MR diff has zero files"
    );
}

#[test]
fn discard_modal_escape_and_review_drawer_guardrails() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    reset_mock_state();
    let send_barrier = Arc::new(std::sync::Barrier::new(2));
    {
        let mut s = mock_state().lock().unwrap();
        s.prompt_submit_hold = Some(send_barrier.clone());
    }

    let mut config = EngineConfig::new(Root::of::<DiffMockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start DiffMockRoot");
    app.first_render().expect("first render");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("Diff 审阅测试任务") {
            break;
        }
    }

    app.press("id:tab-changes").expect("open changes tab");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("lib.rs") && app.shows("notes.txt") {
            break;
        }
    }

    // Pressing Escape dismisses discard_confirm_modal without calling repo.discard
    app.press("id:local-row-discard-0")
        .expect("open discard confirm modal");
    advance(&mut app, 150);
    assert!(
        app.shows("确认丢弃文件改动"),
        "discard confirm modal must open"
    );
    app.press_key("escape")
        .expect("press Escape on discard confirm modal");
    advance(&mut app, 150);
    assert!(
        !app.shows("确认丢弃文件改动"),
        "Escape must close discard_confirm_modal"
    );

    // Open review drawer and test full-patch mode banner
    app.press("id:local-btn-toggle-review")
        .expect("open review drawer");
    advance(&mut app, 150);
    assert!(
        app.shows("锚定文件: notes.txt"),
        "single-file mode shows anchored file"
    );
    app.press("id:local-diff-all")
        .expect("switch to full-patch mode");
    advance(&mut app, 150);
    assert!(
        app.shows("全量 Patch 模式（切换「单文件」可精准锚定文件）"),
        "full-patch mode must replace stale file anchor banner; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        !app.shows("锚定文件: notes.txt"),
        "stale anchored file banner must be hidden in full-patch mode"
    );

    // Queue a comment and test two-step inline clear confirmation
    app.press("id:local-diff-single")
        .expect("switch back to single-file mode");
    advance(&mut app, 100);
    app.type_text("id:local-input-review-comment", "Check edge case")
        .expect("type review comment");
    app.press("id:local-btn-add-review-comment")
        .expect("queue comment");
    advance(&mut app, 150);
    assert!(app.shows("1 条"), "1 comment queued");

    // First click on clear must prompt inline confirmation without clearing
    app.press("id:local-btn-clear-review")
        .expect("first click on clear");
    advance(&mut app, 150);
    assert!(
        app.shows("确认清空?") && app.shows("1 条"),
        "first clear click must ask for inline confirmation without wiping queue"
    );
    // Cancel keeps the queue intact
    app.press("id:local-btn-clear-review-cancel")
        .expect("cancel clear");
    advance(&mut app, 150);
    assert!(app.shows("1 条"), "cancel must preserve queued comment");

    // Confirm clears the queue
    app.press("id:local-btn-clear-review")
        .expect("click clear again");
    advance(&mut app, 100);
    app.press("id:local-btn-clear-review-confirm")
        .expect("confirm clear");
    advance(&mut app, 150);
    assert!(
        app.shows("0 条"),
        "second confirmation click must clear queue"
    );

    // Queue another comment and verify btn-send-review displays "发送中…" while sending
    app.type_text("id:local-input-review-comment", "Verify loading state")
        .expect("type second comment");
    app.press("id:local-btn-add-review-comment")
        .expect("queue second comment");
    advance(&mut app, 100);
    app.press("id:local-btn-send-review")
        .expect("send review comments");
    for _ in 0..15 {
        advance(&mut app, 50);
        if app.shows("发送中…") {
            break;
        }
    }
    assert!(
        app.shows("发送中…"),
        "send button must show 发送中… while diff_review_sending is true; texts: {:?}",
        app.screen().texts()
    );
    send_barrier.wait();
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("已发送 1 条 Diff 评审意见到任务（steered）") {
            break;
        }
    }
    assert!(
        app.shows("已发送 1 条 Diff 评审意见到任务（steered）"),
        "toast must confirm submission after barrier release"
    );
}

#[test]
fn diff_hunk_actions_stage_unstage_discard_in_split_and_unified_layouts() {
    let _guard = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    reset_mock_state();
    let mut config = EngineConfig::new(Root::of::<DiffMockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start DiffMockRoot");
    app.first_render().expect("first render");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("Diff 审阅测试任务") {
            break;
        }
    }

    // Open Changes tab and select src/lib.rs
    app.press("id:tab-changes").expect("open changes tab");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app.shows("lib.rs") {
            break;
        }
    }
    app.press("lib.rs").expect("select src/lib.rs");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app.shows("暂存块") {
            break;
        }
    }
    assert!(
        app.shows("暂存块"),
        "per-hunk Stage button must appear in Split layout; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("丢弃块"),
        "per-hunk Discard button must appear in Split layout"
    );

    // 1. Stage hunk in Split layout -> calls repo.stageHunk with patch and shows staged badge + Unstage button
    app.press("id:local-hunk-stage-0")
        .expect("press stage hunk");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app.shows("取消暂存块") {
            break;
        }
    }
    assert!(
        app.shows("取消暂存块"),
        "per-hunk Unstage button must appear after staging hunk"
    );
    {
        let s = mock_state().lock().unwrap();
        let call = s
            .calls
            .iter()
            .find(|(m, _)| m == "repo.stageHunk")
            .expect("repo.stageHunk must be called");
        assert_eq!(call.1["path"], "src/lib.rs");
        let patch = call.1["patch"].as_str().unwrap_or("");
        assert!(
            patch.contains("diff --git a/src/lib.rs b/src/lib.rs") && patch.contains("@@ "),
            "repo.stageHunk must include unified diff patch: {patch}"
        );
    }

    // 2. Switch to Unified layout and verify hunk controls remain mounted and functional
    app.press("id:local-diff-unified")
        .expect("switch to unified layout");
    for _ in 0..20 {
        advance(&mut app, 100);
        if app.shows("取消暂存块") {
            break;
        }
    }
    assert!(
        app.shows("取消暂存块"),
        "per-hunk Unstage button must appear in Unified layout"
    );
    app.press("id:local-hunk-unstage-0")
        .expect("press unstage hunk in unified layout");
    for _ in 0..25 {
        advance(&mut app, 100);
        if mock_state()
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(m, _)| m == "repo.unstageHunk")
        {
            break;
        }
    }
    {
        let s = mock_state().lock().unwrap();
        assert!(
            s.calls
                .iter()
                .any(|(m, p)| m == "repo.unstageHunk" && p["path"] == "src/lib.rs"),
            "repo.unstageHunk must be invoked for src/lib.rs"
        );
    }

    // 3. Click Discard Hunk -> opens confirmation modal with file path AND hunk header; does NOT call RPC yet
    app.press("id:local-hunk-discard-0")
        .expect("press discard hunk");
    advance(&mut app, 200);
    assert!(
        app.shows("确认丢弃代码块改动"),
        "hunk discard confirmation modal must open; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("@@ -1,1 +1,1 @@")),
        "discard modal must display hunk header line range; texts: {:?}",
        app.screen().texts()
    );
    {
        let s = mock_state().lock().unwrap();
        assert!(
            !s.calls.iter().any(|(m, _)| m == "repo.discardHunk"),
            "repo.discardHunk must NOT be called before confirmation"
        );
    }

    // 4. Confirm discard -> calls repo.discardHunk
    app.press("id:local-btn-discard-confirm")
        .expect("confirm hunk discard");
    for _ in 0..25 {
        advance(&mut app, 100);
        if mock_state()
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(m, _)| m == "repo.discardHunk")
        {
            break;
        }
    }
    {
        let s = mock_state().lock().unwrap();
        assert!(
            s.calls
                .iter()
                .any(|(m, p)| m == "repo.discardHunk" && p["path"] == "src/lib.rs"),
            "repo.discardHunk must be invoked after confirmation"
        );
    }

    // 5. Protected-path rejection surfaces clear warning notice
    {
        mock_state().lock().unwrap().discard_hunk_protected_error = true;
    }
    app.press("id:local-hunk-discard-0")
        .expect("press discard hunk for protected error");
    advance(&mut app, 200);
    app.press("id:local-btn-discard-confirm")
        .expect("confirm protected hunk discard");
    for _ in 0..25 {
        advance(&mut app, 100);
        if app
            .screen()
            .texts()
            .iter()
            .any(|t| t.contains("受保护路径不允许丢弃"))
        {
            break;
        }
    }
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("受保护路径不允许丢弃")),
        "protected path warning must be shown; texts: {:?}",
        app.screen().texts()
    );
}
