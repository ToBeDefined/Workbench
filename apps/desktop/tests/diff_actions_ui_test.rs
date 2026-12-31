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
}

fn mock_state() -> &'static Mutex<DiffMockState> {
    static STATE: OnceLock<Mutex<DiffMockState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(DiffMockState {
            calls: Vec::new(),
            lib_staged: false,
            lib_unstaged: true,
            untracked_present: true,
        })
    })
}

fn reset_mock_state() {
    let mut s = mock_state().lock().unwrap();
    s.calls.clear();
    s.lib_staged = false;
    s.lib_unstaged = true;
    s.untracked_present = true;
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
                    "effectiveCwd": "/tmp/demo",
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
                    "effectiveCwd": "/tmp/demo",
                    "isolationMode": "in-place",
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
