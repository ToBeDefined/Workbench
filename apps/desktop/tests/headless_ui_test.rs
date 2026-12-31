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

struct MockTransport;

fn shared_calls() -> &'static Mutex<Vec<(String, Value)>> {
    static CALLS: OnceLock<Mutex<Vec<(String, Value)>>> = OnceLock::new();
    CALLS.get_or_init(|| Mutex::new(Vec::new()))
}

impl RpcTransport for MockTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        shared_calls()
            .lock()
            .unwrap()
            .push((method.to_string(), params));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 1, "items": []},
                "missions": [{
                    "id": "task_headless_1",
                    "title": "无头驱动任务：支付幂等重构",
                    "objective": "验证 Store 与 Headless 驱动",
                    "status": "waiting_gate",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.12,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "updatedAt": 1000,
                    "cwd": "/tmp",
                    "effectiveCwd": "/tmp",
                    "phaseText": "等待审批"
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 1, "doneTasks": 0, "failedTasks": 0, "attentionCount": 1}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_headless_1",
                    "title": "无头驱动任务：支付幂等重构",
                    "objective": "验证 Store 与 Headless 驱动",
                    "status": "waiting_gate",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp",
                    "effectiveCwd": "/tmp",
                    "isolationMode": "in-place",
                    "verifyCommands": ["./verify.sh"],
                    "spentUsd": 0.12,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "createdAt": 900,
                    "updatedAt": 1000
                },
                "mode": "autonomy",
                "phaseText": "等待审批",
                "openGates": [{
                    "id": "gate_headless_1",
                    "taskId": "task_headless_1",
                    "kind": "permission",
                    "status": "open",
                    "title": "无头门禁：允许执行 xcodebuild test？",
                    "summary": "xcodebuild test -scheme Pay",
                    "riskClass": "high",
                    "actionDigest": "sha256:abcdef1234567890",
                    "choices": [
                        {"id": "allow_once", "label": "批准一次"},
                        {"id": "reject_once", "label": "拒绝"}
                    ],
                    "recommended": "allow_once",
                    "revision": 3,
                    "createdAt": 1000
                }],
                "plan": [], "workUnits": [], "hypotheses": [], "decisions": [], "verifications": [], "workflowNodes": [], "mobileRuns": []
            })),
            "context.events" => Ok(json!({"events": [
                {"type": "agent_message", "seq": 1, "ts": 1000, "payload": {"text": "无头时间线 Markdown 回复"}}
            ]})),
            "repo.diff" => Ok(
                json!({"files": [], "patch": "", "summary": {"additions": 0, "deletions": 0, "files": 0, "isGitRepo": true, "cwd": "/tmp"}}),
            ),
            "gate.list" => Ok(json!({"gates": []})),
            "gate.resolve" => Ok(json!({"ok": true, "status": "resolved"})),
            "prompt.submit" => Ok(json!({"status": "accepted"})),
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
        "mock://local".to_string()
    }
    fn close(&self) {}
}

#[component]
fn MockRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let mock = Arc::new(MockTransport);
    let st = Store::with_transport(mock);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

fn pump_until_banner(app: &mut Headless, needle: &str) -> bool {
    for _ in 0..40 {
        advance(app, 100);
        if app.shows(needle) {
            return true;
        }
    }
    false
}

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

#[test]
fn headless_offline_shell_modal_and_sidebar() {
    unsafe {
        std::env::set_var(
            "WORKSTATION_CORE_SOCKET",
            format!(
                "/tmp/workstation-nsh-offline-nonexistent-{}.sock",
                std::process::id()
            ),
        );
    }
    let mut config = EngineConfig::new(Root::of::<workstation_desktop::App>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start offline Headless");
    app.first_render().expect("first render");
    advance(&mut app, 300);

    assert!(app.shows("Workstation"), "titlebar brand rendered");
    app.press("id:btn-new-task")
        .expect("press sidebar new task");
    advance(&mut app, 400);
    assert!(app.shows("新建 Super-agent 任务"), "composer title visible");
    app.type_text("id:input-goal", "Headless 中文输入法目标测试")
        .expect("type Chinese into goal input");
    app.press("id:btn-cancel-composer")
        .expect("cancel composer");
    advance(&mut app, 500);
    assert!(!app.shows("新建 Super-agent 任务"), "composer closed");

    app.press("id:btn-toggle-sidebar")
        .expect("toggle sidebar off");
    advance(&mut app, 200);
    assert!(
        !app.shows("暂无匹配任务 · 点击「新建任务」派发自主任务"),
        "sidebar hidden"
    );
    app.press("id:btn-toggle-sidebar")
        .expect("toggle sidebar on");
    advance(&mut app, 200);
    assert!(
        app.shows("暂无匹配任务 · 点击「新建任务」派发自主任务"),
        "sidebar restored"
    );

    app.press("id:btn-omni").expect("open omni");
    advance(&mut app, 400);
    assert!(
        app.shows("一句话交给 Super-agent，自动进入自主验收闭环"),
        "omni modal visible"
    );
    app.press("id:btn-cancel-omni").expect("close omni");
    advance(&mut app, 500);
    assert!(
        !app.shows("一句话交给 Super-agent，自动进入自主验收闭环"),
        "omni modal closed"
    );
}

#[test]
fn headless_mock_gate_button_invokes_resolve_rpc() {
    shared_calls().lock().unwrap().clear();
    let mut config = EngineConfig::new(Root::of::<MockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start MockRoot Headless");
    app.first_render().expect("first render");

    let mut gate_visible = false;
    for _ in 0..50 {
        advance(&mut app, 120);
        if app.shows("无头门禁：允许执行 xcodebuild test？") {
            gate_visible = true;
            break;
        }
    }
    assert!(
        gate_visible,
        "Gate banner rendered; screen: {:?}",
        app.screen().texts()
    );

    assert!(
        pump_until_banner(&mut app, "◆ 1 个门禁待你裁决 · 一键聚焦"),
        "gate focus banner rendered with pending gate count"
    );
    app.press("id:btn-focus-gates")
        .expect("press gate focus banner");
    advance(&mut app, 150);
    assert!(
        app.shows("◆ 1 个门禁待你裁决 · 显示全部"),
        "banner toggles to show-all hint when filtered to gates"
    );

    app.press("role:button[批准一次]")
        .expect("press approve button in Gate banner");
    let mut issued = false;
    for _ in 0..40 {
        advance(&mut app, 80);
        if shared_calls()
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "gate.resolve")
        {
            issued = true;
            break;
        }
    }
    assert!(issued, "gate.resolve RPC issued from UI button click");

    let calls = shared_calls().lock().unwrap();
    let (_, params) = calls.iter().find(|(m, _)| m == "gate.resolve").unwrap();
    assert_eq!(params["gateId"], "gate_headless_1");
    assert_eq!(params["choice"], "allow_once");
    assert_eq!(params["actionDigest"], "sha256:abcdef1234567890");
    assert_eq!(params["expectedRevision"], 3);

    assert!(
        pump_until_banner(&mut app, "门禁已裁决（批准一次）"),
        "resolved gate toast displays localized Chinese label; screen: {:?}",
        app.screen().texts()
    );
    assert!(
        !app.shows("allow_once"),
        "raw protocol enum allow_once should not appear in UI"
    );
    assert!(
        app.shows("本地服务已连接"),
        "status strip renders concise local service status"
    );
    assert!(
        !app.shows("零 WebView"),
        "status strip should not show internal engine slogans"
    );
}

