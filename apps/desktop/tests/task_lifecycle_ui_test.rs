use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::Store;
use workstation_desktop::theme;
use workstation_desktop::views::shell::app_shell;

#[derive(Clone)]
struct MockTask {
    id: String,
    title: String,
    status: String,
    archived_at: Option<i64>,
}

struct LifecycleMockTransport {
    tasks: Mutex<Vec<MockTask>>,
    calls: Mutex<Vec<(String, Value)>>,
}

impl LifecycleMockTransport {
    fn new(tasks: Vec<MockTask>) -> Self {
        Self {
            tasks: Mutex::new(tasks),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
}

fn phase_text_for(status: &str) -> &'static str {
    match status {
        "running" => "执行中",
        "paused" => "已暂停",
        "done" => "已完成",
        "failed" => "失败",
        "cancelled" => "已取消",
        _ => "进行中",
    }
}

impl RpcTransport for LifecycleMockTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_string(), params.clone()));

        match method {
            "workstation.overview" => {
                let include_archived = params
                    .get("includeArchived")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let tasks = self.tasks.lock().unwrap();
                let missions: Vec<Value> = tasks
                    .iter()
                    .filter(|t| include_archived || t.archived_at.is_none())
                    .map(|t| {
                        json!({
                            "id": t.id,
                            "title": t.title,
                            "objective": format!("Objective for {}", t.title),
                            "status": t.status,
                            "mode": "autonomy",
                            "driverKind": "omp-rpc",
                            "autonomyProfile": "A2",
                            "spentUsd": 0.02,
                            "attempt": 1,
                            "maxAttempts": 3,
                            "updatedAt": 2000,
                            "archivedAt": t.archived_at,
                            "cwd": "/tmp/repo",
                            "effectiveCwd": "/tmp/repo",
                            "phaseText": phase_text_for(&t.status)
                        })
                    })
                    .collect();
                Ok(json!({
                    "attention": {"total": 0, "items": []},
                    "missions": missions,
                    "openGates": [],
                    "stats": {
                        "activeTasks": tasks.iter().filter(|t| t.status == "running" && t.archived_at.is_none()).count(),
                        "openGates": 0,
                        "doneTasks": tasks.iter().filter(|t| t.status == "done" && t.archived_at.is_none()).count(),
                        "failedTasks": tasks.iter().filter(|t| t.status == "failed" && t.archived_at.is_none()).count(),
                        "attentionCount": 0
                    }
                }))
            }
            "workstation.mission" => {
                let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
                let tasks = self.tasks.lock().unwrap();
                let t = tasks
                    .iter()
                    .find(|t| t.id == tid)
                    .or_else(|| tasks.first())
                    .expect("mock task exists");
                Ok(json!({
                    "task": {
                        "id": t.id,
                        "title": t.title,
                        "objective": format!("Objective for {}", t.title),
                        "status": t.status,
                        "mode": "autonomy",
                        "driverKind": "omp-rpc",
                        "autonomyProfile": "A2",
                        "cwd": "/tmp/repo",
                        "effectiveCwd": "/tmp/repo",
                        "isolationMode": "in-place",
                        "verifyCommands": ["./verify.sh"],
                        "spentUsd": 0.02,
                        "attempt": 1,
                        "maxAttempts": 3,
                        "archivedAt": t.archived_at,
                        "createdAt": 1000,
                        "updatedAt": 2000
                    },
                    "mode": "autonomy",
                    "phaseText": phase_text_for(&t.status),
                    "isGitRepo": true,
                    "checkpoints": [],
                    "openGates": [],
                    "plan": [],
                    "workUnits": [],
                    "hypotheses": [],
                    "decisions": [],
                    "verifications": [],
                    "workflowNodes": [],
                    "mobileRuns": []
                }))
            }
            "turn.interrupt" => {
                let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
                if let Some(t) = self.tasks.lock().unwrap().iter_mut().find(|t| t.id == tid) {
                    t.status = "paused".into();
                }
                Ok(json!({"ok": true, "taskId": tid, "status": "paused"}))
            }
            "task.pause" => {
                let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
                if let Some(t) = self.tasks.lock().unwrap().iter_mut().find(|t| t.id == tid) {
                    t.status = "paused".into();
                }
                Ok(json!({"ok": true, "taskId": tid, "status": "paused"}))
            }
            "task.resume" => {
                let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
                if let Some(t) = self.tasks.lock().unwrap().iter_mut().find(|t| t.id == tid) {
                    t.status = "running".into();
                }
                Ok(json!({"ok": true, "taskId": tid, "status": "running"}))
            }
            "task.retry" => {
                let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
                if let Some(t) = self.tasks.lock().unwrap().iter_mut().find(|t| t.id == tid) {
                    t.status = "running".into();
                }
                Ok(json!({"ok": true, "taskId": tid, "status": "running"}))
            }
            "task.cancel" => {
                let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
                if let Some(t) = self.tasks.lock().unwrap().iter_mut().find(|t| t.id == tid) {
                    t.status = "cancelled".into();
                }
                Ok(json!({"ok": true, "taskId": tid, "status": "cancelled"}))
            }
            "verify.run" => Ok(json!({
                "ok": true,
                "status": "passed",
                "summary": "all checks green"
            })),
            "task.archive" => {
                let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
                let archived = params
                    .get("archived")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                if let Some(t) = self.tasks.lock().unwrap().iter_mut().find(|t| t.id == tid) {
                    t.archived_at = if archived { Some(3000) } else { None };
                }
                Ok(json!({
                    "ok": true,
                    "taskId": tid,
                    "archived": archived,
                    "archivedAt": if archived { json!(3000) } else { Value::Null }
                }))
            }
            "context.events" => Ok(json!({"events": []})),
            "repo.diff" => Ok(json!({
                "files": [],
                "patch": "",
                "summary": {"additions": 0, "deletions": 0, "files": 0, "isGitRepo": true, "cwd": "/tmp/repo"}
            })),
            "gate.list" => Ok(json!({"gates": []})),
            _ => Ok(json!({})),
        }
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "mock-lifecycle".into()
    }
    fn endpoint_label(&self) -> String {
        "mock://lifecycle".into()
    }
    fn close(&self) {}
}

static ACTIVE_TRANSPORT: std::sync::OnceLock<Arc<LifecycleMockTransport>> =
    std::sync::OnceLock::new();
static MULTI_TRANSPORT: std::sync::OnceLock<Arc<LifecycleMockTransport>> =
    std::sync::OnceLock::new();

#[component]
fn ActiveTaskRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let mock = ACTIVE_TRANSPORT
        .get()
        .expect("ACTIVE_TRANSPORT initialized")
        .clone();
    let st = Store::with_transport(mock);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

#[component]
fn MultiStateRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let mock = MULTI_TRANSPORT
        .get()
        .expect("MULTI_TRANSPORT initialized")
        .clone();
    let st = Store::with_transport(mock);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

fn pump_until_id(app: &mut Headless, id: &str) -> bool {
    let sel = format!("id:{}", id);
    for _ in 0..60 {
        advance(app, 80);
        if app.screen().matches(&sel).unwrap_or(false) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn pump_until_call<F>(app: &mut Headless, tr: &LifecycleMockTransport, pred: F) -> bool
where
    F: Fn(&str, &Value) -> bool,
{
    for _ in 0..60 {
        advance(app, 80);
        if tr.calls().iter().any(|(m, p)| pred(m, p)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn headless_active_controls_and_cancel_confirmation_modal() {
    let tr = Arc::new(LifecycleMockTransport::new(vec![MockTask {
        id: "task_active_1".into(),
        title: "运行中生命周期测试任务".into(),
        status: "running".into(),
        archived_at: None,
    }]));
    let _ = ACTIVE_TRANSPORT.set(tr.clone());

    let mut config = EngineConfig::new(Root::of::<ActiveTaskRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start ActiveTaskRoot Headless");
    app.first_render().expect("first render");

    assert!(
        pump_until_id(&mut app, "btn-interrupt-turn"),
        "active task must show Stop Turn button; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.screen().matches("id:btn-pause-task").unwrap_or(false),
        "active task must show Pause button"
    );
    assert!(
        app.screen().matches("id:btn-cancel-task").unwrap_or(false),
        "active task must show Cancel button"
    );

    // Clicking Cancel opens confirmation modal without calling task.cancel yet
    app.press("id:btn-cancel-task")
        .expect("press cancel button");
    advance(&mut app, 200);
    assert!(
        app.screen()
            .matches("id:modal-cancel-confirm")
            .unwrap_or(false),
        "cancel confirmation modal must open; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        !tr.calls().iter().any(|(m, _)| m == "task.cancel"),
        "task.cancel must NOT be called before confirmation"
    );

    // Dismissing via Escape closes modal without cancelling
    app.press_key("escape").expect("press escape");
    advance(&mut app, 200);
    assert!(
        !app.screen()
            .matches("id:modal-cancel-confirm")
            .unwrap_or(false),
        "escape must dismiss cancel confirmation modal"
    );
    assert!(
        !tr.calls().iter().any(|(m, _)| m == "task.cancel"),
        "task.cancel must still not be called after Escape"
    );

    // Clicking Stop Turn invokes turn.interrupt and transitions to paused controls
    app.press("id:btn-interrupt-turn").expect("press stop turn");
    assert!(
        pump_until_call(&mut app, &tr, |m, p| {
            m == "turn.interrupt" && p["taskId"] == "task_active_1"
        }),
        "turn.interrupt RPC must be called"
    );
    assert!(
        pump_until_id(&mut app, "btn-resume-task"),
        "paused task must show Resume button after interrupt"
    );

    // Confirming Cancel via modal invokes task.cancel
    app.press("id:btn-cancel-task")
        .expect("press cancel button again");
    advance(&mut app, 200);
    assert!(
        app.screen()
            .matches("id:modal-cancel-confirm")
            .unwrap_or(false),
        "cancel modal opens for paused task"
    );
    app.press("id:btn-confirm-cancel-task")
        .expect("confirm cancel");
    assert!(
        pump_until_call(&mut app, &tr, |m, p| {
            m == "task.cancel" && p["taskId"] == "task_active_1"
        }),
        "task.cancel RPC must be called after confirming modal"
    );
}

#[test]
fn headless_paused_terminal_verify_and_archived_filter_controls() {
    let tr = Arc::new(LifecycleMockTransport::new(vec![
        MockTask {
            id: "task_paused_1".into(),
            title: "已暂停任务".into(),
            status: "paused".into(),
            archived_at: None,
        },
        MockTask {
            id: "task_failed_1".into(),
            title: "失败待重试任务".into(),
            status: "failed".into(),
            archived_at: None,
        },
        MockTask {
            id: "task_archived_1".into(),
            title: "历史归档任务".into(),
            status: "done".into(),
            archived_at: Some(1500),
        },
    ]));
    let _ = MULTI_TRANSPORT.set(tr.clone());

    let mut config = EngineConfig::new(Root::of::<MultiStateRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start MultiStateRoot Headless");
    app.first_render().expect("first render");

    // 1. Paused task shows Resume + Verify + Cancel; archived task is hidden by default
    assert!(
        pump_until_id(&mut app, "btn-resume-task"),
        "paused task must show Resume button; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.screen().matches("id:btn-verify-task").unwrap_or(false),
        "paused task must show Verify button"
    );
    assert!(
        !app.shows("历史归档任务"),
        "archived task must be hidden in default task list"
    );

    // Click Verify -> calls verify.run
    app.press("id:btn-verify-task").expect("press verify");
    assert!(
        pump_until_call(&mut app, &tr, |m, p| {
            m == "verify.run" && p["taskId"] == "task_paused_1"
        }),
        "verify.run RPC must be called"
    );

    // 2. Select failed task -> shows Retry + Verify + Archive
    app.press("id:task-row-task_failed_1")
        .expect("select failed task");
    assert!(
        pump_until_id(&mut app, "btn-retry-task"),
        "failed task must show Retry button"
    );
    assert!(
        app.screen().matches("id:btn-archive-task").unwrap_or(false),
        "terminal task must show Archive button"
    );

    // Click Archive -> calls task.archive(archived: true)
    app.press("id:btn-archive-task").expect("press archive");
    assert!(
        pump_until_call(&mut app, &tr, |m, p| {
            m == "task.archive" && p["taskId"] == "task_failed_1" && p["archived"] == json!(true)
        }),
        "task.archive(archived: true) RPC must be called"
    );

    // 3. Switch to Archived filter pill -> fetches includeArchived and shows Restore button
    app.press("id:filter-task-archived")
        .expect("press archived filter pill");
    assert!(
        pump_until_call(&mut app, &tr, |m, p| {
            m == "workstation.overview" && p["includeArchived"] == json!(true)
        }),
        "archived filter must query workstation.overview with includeArchived: true"
    );
    assert!(
        pump_until_id(&mut app, "task-row-task_archived_1"),
        "archived task must appear under Archived filter; texts: {:?}",
        app.screen().texts()
    );
    app.press("id:task-row-task_archived_1")
        .expect("select archived task");
    assert!(
        pump_until_id(&mut app, "btn-restore-task"),
        "archived task must show Restore button"
    );
    app.press("id:btn-restore-task").expect("press restore");
    assert!(
        pump_until_call(&mut app, &tr, |m, p| {
            m == "task.archive" && p["taskId"] == "task_archived_1" && p["archived"] == json!(false)
        }),
        "task.archive(archived: false) RPC must be called"
    );
}
