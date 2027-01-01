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
    workspace_mode: String,
    effective_cwd: String,
    apply_error: Option<String>,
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
            workspace_mode: "in-place".to_string(),
            effective_cwd: "/tmp/demo".to_string(),
            apply_error: None,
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
    s.workspace_mode = "in-place".to_string();
    s.effective_cwd = "/tmp/demo".to_string();
    s.apply_error = None;
}

struct DiffMockTransport;

impl RpcTransport for DiffMockTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        let mut s = mock_state().lock().unwrap();
        s.calls.push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 0, "items": []},
                "missions": [{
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
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_diff_1",
                    "title": "Diff 审阅测试任务",
                    "objective": "验证 Diff 暂存、丢弃与评审抽屉",
                    "status": "running",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp/demo",
                    "effectiveCwd": s.effective_cwd,
                    "isolationMode": s.workspace_mode,
                    "workspaceMode": s.workspace_mode,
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
            })),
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
            "repo.branchInfo" => Ok(json!({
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
                "suggestedBranch": "workstation/task_diff_1"
            })),
            "repo.commit" => Ok(json!({
                "ok": true,
                "branch": params["createBranch"].as_str().unwrap_or("workstation/task_diff_1"),
                "commitSha": "def5678",
                "createdBranch": true,
                "filesCommitted": 2
            })),
            "repo.push" => Ok(json!({
                "ok": true,
                "remote": params["remote"].as_str().unwrap_or("origin"),
                "branch": params["branch"].as_str().unwrap_or("workstation/task_diff_1"),
                "upstreamSet": true,
                "summary": "Everything pushed"
            })),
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
            "prompt.submit" => Ok(json!({"status": "steered"})),
            "gitlab.getConfig" => Ok(
                json!({"baseUrl": "https://gitlab.example.com", "hasToken": true, "tokenSource": "env"}),
            ),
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
            "gitlab.getMrDiff" => Ok(json!({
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
            })),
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
