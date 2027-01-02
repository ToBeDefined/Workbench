mod common;

use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::{DesktopPaths, Store};
use workstation_desktop::theme;
use workstation_desktop::views::shell::app_shell;

struct GithubMockState {
    calls: Vec<(String, Value)>,
    auth_error: Option<(&'static str, &'static str)>,
}

struct GithubFixture {
    state: Arc<Mutex<GithubMockState>>,
    paths: DesktopPaths,
}

struct GithubMockTransport {
    state: Arc<Mutex<GithubMockState>>,
}

impl RpcTransport for GithubMockTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 0, "items": []},
                "missions": [{
                    "id": "task_gh_1",
                    "title": "Auth middleware PR task",
                    "objective": "Verify GitHub PR CI & review steering",
                    "status": "running",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.12,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "updatedAt": 1000,
                    "cwd": "/tmp/workstation-demo",
                    "effectiveCwd": "/tmp/workstation-demo",
                    "phaseText": "执行中",
                    "prProvider": "github",
                    "prUrl": "https://github.com/ToBeDefined/Workstation/pull/142",
                    "prNumber": 142,
                    "prHeadSha": "abc123def",
                    "ciStatus": "fail"
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_gh_1",
                    "title": "Auth middleware PR task",
                    "objective": "Verify GitHub PR CI & review steering",
                    "status": "running",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp/workstation-demo",
                    "effectiveCwd": "/tmp/workstation-demo",
                    "isolationMode": "in-place",
                    "verifyCommands": [],
                    "spentUsd": 0.12,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "createdAt": 900,
                    "updatedAt": 1000,
                    "prProvider": "github",
                    "prUrl": "https://github.com/ToBeDefined/Workstation/pull/142",
                    "prNumber": 142,
                    "prHeadSha": "abc123def",
                    "ciStatus": "fail"
                },
                "mode": "autonomy",
                "phaseText": "执行中",
                "openGates": [],
                "plan": [],
                "workUnits": [],
                "hypotheses": [],
                "decisions": [],
                "verifications": [],
                "workflowNodes": [],
                "mobileRuns": []
            })),
            "context.events" => Ok(json!({"events": []})),
            "github.listPrs" => {
                if let Some((code, msg)) = s.auth_error {
                    return Err(RpcError::new(code, msg));
                }
                Ok(json!({
                    "repo": "ToBeDefined/Workstation",
                    "prs": [{
                        "number": 142,
                        "title": "feat: implement auth middleware",
                        "state": "open",
                        "draft": true,
                        "sourceBranch": "workstation/task-auth",
                        "targetBranch": "main",
                        "webUrl": "https://github.com/ToBeDefined/Workstation/pull/142",
                        "author": "alex_dev",
                        "headSha": "abc123def",
                        "updatedAt": "2026-06-01T10:00:00Z",
                        "ciStatus": "fail",
                        "checksPassed": 1,
                        "checksFailed": 1,
                        "checksPending": 0,
                        "checksTotal": 2
                    }]
                }))
            }
            "github.getPr" => Ok(json!({
                "number": 142,
                "title": "feat: implement auth middleware",
                "state": "open",
                "draft": true,
                "sourceBranch": "workstation/task-auth",
                "targetBranch": "main",
                "webUrl": "https://github.com/ToBeDefined/Workstation/pull/142",
                "author": "alex_dev",
                "headSha": "abc123def",
                "description": "Adds JWT middleware with unit tests",
                "ciStatus": "fail",
                "checksPassed": 1,
                "checksFailed": 1,
                "checksPending": 0,
                "checksTotal": 2
            })),
            "github.getPrDiff" => Ok(json!({
                "files": [{
                    "path": "src/auth/jwt.rs",
                    "oldPath": "src/auth/jwt.rs",
                    "status": "modified",
                    "oldContent": "pub fn verify() -> bool { false }\n",
                    "newContent": "pub fn verify() -> bool { true }\n",
                    "additions": 1,
                    "deletions": 1,
                    "staged": false,
                    "unstaged": false
                }],
                "count": 1,
                "patch": "diff --git a/src/auth/jwt.rs b/src/auth/jwt.rs\n--- a/src/auth/jwt.rs\n+++ b/src/auth/jwt.rs\n@@ -1 +1 @@\n-pub fn verify() -> bool { false }\n+pub fn verify() -> bool { true }\n",
                "summary": {
                    "files": 1,
                    "additions": 1,
                    "deletions": 1,
                    "truncated": false
                }
            })),
            "github.getPrChecks" => Ok(json!({
                "prNumber": 142,
                "ciStatus": "fail",
                "summary": {
                    "passed": 1,
                    "failed": 1,
                    "pending": 0,
                    "total": 2
                },
                "checks": [
                    {
                        "name": "cargo-test",
                        "status": "fail",
                        "state": "FAILURE",
                        "detailsUrl": "https://github.com/ToBeDefined/Workstation/actions/runs/999",
                        "workflow": "CI"
                    },
                    {
                        "name": "clippy",
                        "status": "pass",
                        "state": "SUCCESS",
                        "detailsUrl": "https://github.com/ToBeDefined/Workstation/actions/runs/998",
                        "workflow": "CI"
                    }
                ]
            })),
            "github.getPrComments" => Ok(json!({
                "prNumber": 142,
                "comments": [{
                    "id": "review:501",
                    "kind": "review",
                    "author": "sarah_dev",
                    "body": "Can we cache the JWT public key?",
                    "path": "src/auth/jwt.rs",
                    "line": 42,
                    "createdAt": "2026-06-01T10:15:00Z",
                    "url": "https://github.com/ToBeDefined/Workstation/pull/142#discussion_r501"
                }]
            })),
            "prompt.submit" => Ok(json!({"status": "steered"})),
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
        "mock://github".to_string()
    }

    fn close(&self) {}
}

#[component]
fn GithubMockRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture: GithubFixture = common::take_fixture();
    let mock = Arc::new(GithubMockTransport {
        state: fixture.state,
    });
    let st = Store::with_transport_and_paths(mock, fixture.paths);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

fn screen_contains(app: &Headless, needle: &str) -> bool {
    app.screen().texts().iter().any(|t| t.contains(needle))
}

#[test]
fn github_pr_ci_review_steering_and_auth_recovery_ui() {
    let guard = common::TestPathsGuard::new("github-pr");
    let state = Arc::new(Mutex::new(GithubMockState {
        calls: Vec::new(),
        auth_error: None,
    }));
    let mut config = EngineConfig::new(Root::of::<GithubMockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(
        config,
        GithubFixture {
            state: Arc::clone(&state),
            paths: guard.paths(),
        },
    );

    for _ in 0..25 {
        advance(&mut app, 100);
        if screen_contains(&app, "Auth middleware PR task") {
            break;
        }
    }
    assert!(
        screen_contains(&app, "PR #142"),
        "persisted PR badge must appear on task sidebar row; texts={:?}",
        app.screen().texts()
    );

    // Open Pull & Merge Requests tab (defaults to GitHub (gh CLI))
    app.press("id:nav-util-mr").expect("open MR tab");
    for _ in 0..25 {
        advance(&mut app, 100);
        if screen_contains(&app, "feat: implement auth middleware")
            && screen_contains(&app, "cargo-test")
            && screen_contains(&app, "Can we cache the JWT public key?")
        {
            break;
        }
    }

    assert!(
        screen_contains(&app, "Pull & Merge Requests"),
        "MR view heading visible"
    );
    assert!(
        screen_contains(&app, "feat: implement auth middleware"),
        "GitHub PR list populated; texts={:?}",
        app.screen().texts()
    );
    assert!(
        screen_contains(&app, "cargo-test"),
        "failing CI check rendered; texts={:?}",
        app.screen().texts()
    );
    assert!(
        screen_contains(&app, "Can we cache the JWT public key?"),
        "review comment rendered; texts={:?}",
        app.screen().texts()
    );

    // One-click Send to Agent on failing CI check
    app.press("id:btn-send-check-0")
        .expect("click Send to Agent on failing CI check");
    for _ in 0..20 {
        advance(&mut app, 100);
        if screen_contains(&app, "Sent failing check 'cargo-test' to agent") {
            break;
        }
    }

    // One-click Send to Agent on reviewer comment
    app.press("id:btn-send-comment-0")
        .expect("click Send to Agent on review comment");
    for _ in 0..20 {
        advance(&mut app, 100);
        if screen_contains(&app, "Sent @sarah_dev's comment to agent") {
            break;
        }
    }

    {
        let s = state.lock().unwrap();
        let prompts: Vec<&Value> = s
            .calls
            .iter()
            .filter(|(m, _)| m == "prompt.submit")
            .map(|(_, p)| p)
            .collect();
        assert_eq!(
            prompts.len(),
            2,
            "expected 2 prompt.submit calls: {prompts:?}"
        );
        let check_prompt = prompts[0]["text"].as_str().unwrap_or("");
        assert!(check_prompt.contains("#142"));
        assert!(check_prompt.contains("cargo-test"));
        assert_eq!(prompts[0]["taskId"], "task_gh_1");

        let comment_prompt = prompts[1]["text"].as_str().unwrap_or("");
        assert!(comment_prompt.contains("#142"));
        assert!(comment_prompt.contains("@sarah_dev"));
        assert!(comment_prompt.contains("src/auth/jwt.rs:42"));
        assert!(comment_prompt.contains("Can we cache the JWT public key?"));
        assert_eq!(prompts[1]["taskId"], "task_gh_1");
    }

    // Simulate GH_AUTH_REQUIRED and verify inline gh auth login recovery notice
    {
        let mut s = state.lock().unwrap();
        s.auth_error = Some(("GH_AUTH_REQUIRED", "gh auth status failed"));
    }
    let _ = app.press("关闭");
    advance(&mut app, 100);
    app.press("id:btn-load-mrs").expect("refresh GitHub PRs");
    for _ in 0..20 {
        advance(&mut app, 100);
        if screen_contains(&app, "GitHub CLI Setup Required") {
            break;
        }
    }
    assert!(
        screen_contains(&app, "GitHub CLI Setup Required")
            && screen_contains(&app, "gh auth login"),
        "expected inline gh auth login setup banner; texts={:?}",
        app.screen().texts()
    );
}
