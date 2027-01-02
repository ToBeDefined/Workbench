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

type CallsLog = Arc<Mutex<Vec<(String, Value)>>>;

struct MockGateTransport {
    calls: CallsLog,
}

impl RpcTransport for MockGateTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_string(), params));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {
                    "total": 1,
                    "items": [{
                        "id": "att_1",
                        "kind": "gate",
                        "severity": "high",
                        "title": "允许推送 release/v2.4 分支到 origin 并触发发布？",
                        "summary": "将本地 release/v2.4 分支推送到远程仓库并触发发布，属于不可逆外部操作。",
                        "gateId": "gate_push_1",
                        "taskId": "task_push_1",
                        "actionDigest": "sha256:abcdef1234567890",
                        "revision": 1,
                        "riskClass": "high",
                        "choices": [
                            {"id": "allow_once", "label": "批准一次"},
                            {"id": "allow_for_task", "label": "本任务内同类自动允许"},
                            {"id": "deny", "label": "拒绝"}
                        ]
                    }]
                },
                "missions": [{
                    "id": "task_push_1",
                    "title": "发布 v2.4 支付网关分支",
                    "objective": "确认幂等并推送分支",
                    "status": "waiting_gate",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "updatedAt": 1000,
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo",
                    "phaseText": "待审批"
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 1, "doneTasks": 0, "failedTasks": 0, "attentionCount": 1}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_push_1",
                    "title": "发布 v2.4 支付网关分支",
                    "objective": "确认幂等并推送分支",
                    "status": "waiting_gate",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo",
                    "isolationMode": "in-place",
                    "workspaceMode": "git",
                    "verifyCommands": ["./verify.sh"],
                    "protectedPaths": [],
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "lastSeq": 1,
                    "createdAt": 900,
                    "updatedAt": 1000,
                    "failureSig": "",
                    "repeatFailCount": 0
                },
                "mode": "autonomy",
                "phaseText": "待审批",
                "openGates": [{
                    "id": "gate_push_1",
                    "taskId": "task_push_1",
                    "kind": "permission",
                    "status": "open",
                    "title": "允许推送 release/v2.4 分支到 origin 并触发发布？",
                    "summary": "将本地 release/v2.4 分支推送到远程仓库并触发发布，属于不可逆外部操作。",
                    "riskClass": "high",
                    "actionDigest": "sha256:abcdef1234567890",
                    "choices": [
                        {"id": "allow_once", "label": "批准一次"},
                        {"id": "allow_for_task", "label": "本任务内同类自动允许"},
                        {"id": "deny", "label": "拒绝"}
                    ],
                    "recommended": "allow_for_task",
                    "revision": 1,
                    "createdAt": 1000
                }],
                "plan": [],
                "workUnits": [],
                "hypotheses": [],
                "decisions": [],
                "verifications": [],
                "workflowNodes": [],
                "mobileRuns": []
            })),
            "context.events" => Ok(json!({
                "events": [
                    {
                        "type": "gate_resolved",
                        "seq": 1,
                        "ts": 1000,
                        "payload": {"gateId": "gate_prev_1", "choice": "allow_once"}
                    },
                    {
                        "type": "gate_resolved",
                        "seq": 2,
                        "ts": 1010,
                        "payload": {"gateId": "gate_prev_2", "choice": "allow_once", "choiceLabel": "仅本次放行"}
                    }
                ]
            })),
            "gitlab.listMrs" => Ok(json!({
                "items": [
                    {
                        "iid": 101,
                        "title": "feat: risk-tiered gate",
                        "state": "opened",
                        "sourceBranch": "feat/gate",
                        "targetBranch": "main",
                        "draft": false
                    },
                    {
                        "iid": 102,
                        "title": "fix: copy catalog",
                        "state": "merged",
                        "sourceBranch": "fix/copy",
                        "targetBranch": "main",
                        "draft": false
                    }
                ]
            })),
            "gate.resolve" => Ok(json!({"ok": true, "status": "resolved"})),
            _ => Ok(json!({})),
        }
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "uds".to_string()
    }
    fn endpoint_label(&self) -> String {
        "/tmp/mock-workstation.sock".to_string()
    }
    fn close(&self) {}
}

#[component]
fn MockGateRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let (calls, paths): (CallsLog, DesktopPaths) = common::take_fixture();
    let st = Store::with_transport_and_paths(Arc::new(MockGateTransport { calls }), paths);
    st.settings.dev_diagnostics.set(false);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

fn pump_until(app: &mut Headless, needle: &str) -> bool {
    for _ in 0..60 {
        advance(app, 100);
        if app.shows(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn all_screen_text(app: &Headless) -> String {
    app.screen().texts().join("\n")
}

#[test]
fn high_risk_gate_disclosure_technical_details_copy_and_dev_diagnostics() {
    let guard = common::TestPathsGuard::new("gate-risk-copy");
    let calls: CallsLog = Arc::new(Mutex::new(Vec::new()));

    let mut config = EngineConfig::new(Root::of::<MockGateRoot>());
    config.viewport = Size::new(px(1440.0), px(960.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(config, (calls.clone(), guard.paths()));

    assert!(
        pump_until(&mut app, "允许推送 release/v2.4 分支到 origin 并触发发布？"),
        "high-risk gate card should appear"
    );
    assert!(
        pump_until(&mut app, "选择：批准一次"),
        "resolved gate timeline should load"
    );

    let screen = all_screen_text(&app);

    // 1. High-risk gate card: immediate decision pair visible, broader auto-allow & tech details collapsed
    assert!(
        screen.contains("高风险操作"),
        "expected risk badge; screen={screen}"
    );
    assert!(
        screen.contains("批准一次"),
        "expected single-use approve; screen={screen}"
    );
    assert!(screen.contains("拒绝"), "expected deny; screen={screen}");
    assert!(
        screen.contains("更多授权选项"),
        "expected disclosure toggle; screen={screen}"
    );
    assert!(
        screen.contains("技术详情"),
        "expected tech details toggle; screen={screen}"
    );
    assert!(
        !screen.contains("本任务内同类自动允许"),
        "broad auto-allow must be hidden behind disclosure menu; screen={screen}"
    );
    assert!(
        !screen.contains("sha256:abcde"),
        "digest must stay collapsed under 技术详情; screen={screen}"
    );
    assert!(
        !screen.contains("rev 1"),
        "revision must stay collapsed under 技术详情; screen={screen}"
    );

    // 2. Resolved gate timeline uses localized labels and never leaks raw allow_once
    assert!(
        screen.contains("选择：批准一次"),
        "expected ui_copy fallback label; screen={screen}"
    );
    assert!(
        screen.contains("选择：仅本次放行"),
        "expected server choiceLabel; screen={screen}"
    );
    assert!(
        !screen.contains("allow_once"),
        "raw allow_once leaked to UI; screen={screen}"
    );

    // 3. Default surfaces have zero banned internal copy
    for banned in [
        "零 WebView",
        "零 QuickJS",
        "原生中文输入法组字安全",
        "中文组字安全",
        "FutuClient1",
        "/Users/tbd/Git/FutuClient1",
        "0700",
        "0600",
        "开启 FPS 性能面板",
    ] {
        assert!(
            !screen.contains(banned),
            "banned string {banned:?} leaked on default task screen"
        );
    }

    // 4. Expand 技术详情 and verify rev/digest appear
    app.press("id:gate-gate_push_1-tech-toggle")
        .expect("press tech details toggle");
    advance(&mut app, 150);
    let screen_tech = all_screen_text(&app);
    assert!(
        screen_tech.contains("修订版本：rev 1"),
        "expected rev 1 when expanded; screen={screen_tech}"
    );
    assert!(
        screen_tech.contains("操作摘要：sha256:abcde"),
        "expected digest when expanded; screen={screen_tech}"
    );

    // 5. Expand 更多授权选项 and select broader auto-allow
    app.press("id:gate-gate_push_1-more-options")
        .expect("press more options disclosure");
    advance(&mut app, 150);
    let screen_more = all_screen_text(&app);
    assert!(
        screen_more.contains("本任务内同类自动允许"),
        "expected broad choice in menu; screen={screen_more}"
    );
    assert!(
        screen_more.contains("在当前任务结束前"),
        "expected scope description; screen={screen_more}"
    );

    app.press("id:gate-gate_push_1-allow_for_task")
        .expect("select broad auto-allow from disclosure menu");
    assert!(
        pump_until(&mut app, "门禁已裁决（本任务内同类自动允许）"),
        "localized toast should appear; screen={}",
        all_screen_text(&app)
    );
    assert!(
        !all_screen_text(&app).contains("allow_for_task"),
        "raw allow_for_task must not appear in toast"
    );

    // Verify RPC payload kept exact choice ID, actionDigest, and expectedRevision
    let resolve_call = calls
        .lock()
        .unwrap()
        .iter()
        .find(|(m, _)| m == "gate.resolve")
        .cloned()
        .expect("expected gate.resolve RPC call");
    assert_eq!(resolve_call.1["gateId"], "gate_push_1");
    assert_eq!(resolve_call.1["choice"], "allow_for_task");
    assert_eq!(resolve_call.1["actionDigest"], "sha256:abcdef1234567890");
    assert_eq!(resolve_call.1["expectedRevision"], 1);

    // 6. Check MR tab shows localized Chinese MR state pills
    app.press("GitLab MR").expect("open MR tab");
    advance(&mut app, 150);
    app.press("id:mr-provider-gitlab")
        .expect("switch to GitLab provider");
    advance(&mut app, 150);
    app.type_text("id:input-mr-project", "123")
        .expect("enter project id");
    app.press("id:btn-load-mrs").expect("load MRs");
    assert!(
        pump_until(&mut app, "feat: risk-tiered gate"),
        "MR list should load"
    );
    let screen_mr = all_screen_text(&app);
    assert!(
        screen_mr.contains("进行中"),
        "expected localized opened MR state; screen={screen_mr}"
    );
    assert!(
        screen_mr.contains("已合并"),
        "expected localized merged MR state; screen={screen_mr}"
    );
    assert!(
        !screen_mr.contains("opened"),
        "raw MR state 'opened' leaked; screen={screen_mr}"
    );
    assert!(
        !screen_mr.contains("merged"),
        "raw MR state 'merged' leaked; screen={screen_mr}"
    );

    // 7. Check Pool tab has zero FutuClient1 / /Users/tbd paths
    app.press("资源与设备").expect("open pool tab");
    advance(&mut app, 150);
    let screen_pool = all_screen_text(&app);
    assert!(!screen_pool.contains("FutuClient1"));
    assert!(!screen_pool.contains("/Users/tbd/Git/FutuClient1"));

    // 8. Check Settings tab: FPS & engine details hidden by default, revealed when Developer Diagnostics enabled
    app.press("连接与设置").expect("open settings tab");
    advance(&mut app, 150);
    app.press("id:settings-nav-diagnostics")
        .expect("open diagnostics section");
    advance(&mut app, 150);
    let screen_settings_off = all_screen_text(&app);
    assert!(!screen_settings_off.contains("0700"));
    assert!(!screen_settings_off.contains("0600"));
    assert!(!screen_settings_off.contains("SQLite"));
    assert!(!screen_settings_off.contains("开启 FPS 性能面板"));
    assert!(!screen_settings_off.contains("workstation-desktop 1.0.0"));

    app.press("id:btn-toggle-dev-diagnostics")
        .expect("enable developer diagnostics");
    advance(&mut app, 150);
    let screen_settings_on = all_screen_text(&app);
    assert!(
        screen_settings_on.contains("开启 FPS 性能面板"),
        "expected FPS button when dev diagnostics enabled"
    );
    assert!(
        screen_settings_on.contains("workstation-desktop 1.0.0"),
        "expected engine build details when dev diagnostics enabled"
    );
    assert!(
        screen_settings_on.contains("本地 UDS 路径"),
        "expected UDS path row when dev diagnostics enabled"
    );
}
