mod common;

use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};
use workstation_desktop::notify::RecordingNotifier;
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::{DesktopPaths, Store};
use workstation_desktop::theme;
use workstation_desktop::views::shell::app_shell;

/// Process-wide theme palette guard: tests asserting `theme::current().focus_ring`
/// hold a shared read lock so they run concurrently, while the porcelain palette
/// switching test takes an exclusive write lock while mutating the global palette.
static THEME_LOCK: RwLock<()> = RwLock::new(());

type CallLog = Arc<Mutex<Vec<(String, Value)>>>;

struct MockTransport {
    calls: CallLog,
}

impl RpcTransport for MockTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_string(), params.clone()));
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
                    "workspaceMode": "git",
                    "verifyCommands": ["./verify.sh"],
                    "protectedPaths": [],
                    "spentUsd": 0.12,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "lastSeq": 2,
                    "createdAt": 900,
                    "updatedAt": 1000,
                    "failureSig": "",
                    "repeatFailCount": 0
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
                {"type": "agent_message", "seq": 1, "ts": 1000, "payload": {"text": "无头时间线 Markdown 回复"}},
                {"type": "tool_call", "seq": 2, "ts": 1010, "payload": {"tool": "bash", "callId": "call_1", "status": "done", "summary": "cargo test --workspace", "output": "ok: 12 passed"}}
            ]})),
            "repo.tree" => Ok(json!({
                "entries": [
                    {"path": "src/pay.rs", "kind": "file", "isDir": false},
                    {"path": "src/main.rs", "kind": "file", "isDir": false},
                    {"path": "README.md", "kind": "file", "isDir": false}
                ]
            })),
            "repo.diff" => Ok(json!({
                "files": [{
                    "path": "src/pay.rs",
                    "oldPath": null,
                    "status": "modified",
                    "oldContent": "fn pay() {}\n",
                    "newContent": "fn pay() { /* idempotent */ }\n",
                    "additions": 1,
                    "deletions": 1
                }],
                "patch": "--- a/src/pay.rs\n+++ b/src/pay.rs\n@@ -1 +1 @@\n-fn pay() {}\n+fn pay() { /* idempotent */ }\n",
                "summary": {"additions": 1, "deletions": 1, "files": 1, "isGitRepo": true, "cwd": "/tmp"}
            })),
            "gate.list" => Ok(json!({"gates": []})),
            "gate.resolve" => Ok(json!({"ok": true, "status": "resolved"})),
            "prompt.submit" => Ok(json!({"status": "accepted"})),
            "workstation.launch" => Ok(json!({
                "taskId": "task_launched_1",
                "mode": "autonomy",
                "status": "running",
                "reused": false,
                "started": true
            })),
            "mobile.runs" => Ok(json!({
                "runs": [{
                    "id": "mrun_a11y_1",
                    "taskId": "task_headless_1",
                    "platform": "ios",
                    "deviceId": "sim-1",
                    "status": "passed",
                    "passed": true,
                    "summary": "登录页断言通过",
                    "steps": [],
                    "screenshots": ["/tmp/shot-1.png", "/tmp/shot-2.png"],
                    "durationMs": 1200,
                    "createdAt": 1000
                }]
            })),
            "mobile.artifact" => Ok(json!({
                "path": params["path"].as_str().unwrap_or("/tmp/shot-1.png"),
                "base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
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
        "mock://local".to_string()
    }
    fn close(&self) {}
}

struct MockFixture {
    calls: CallLog,
    paths: DesktopPaths,
}

fn start_mock_root<C: nsh_core::prelude::Component>(
    config: EngineConfig,
    label: &str,
) -> (Headless, CallLog, common::TestPathsGuard)
where
    C::Props: Default,
{
    let paths = common::TestPathsGuard::new(label);
    let calls: CallLog = Arc::new(Mutex::new(Vec::new()));
    let app = common::start_with_fixture(
        config,
        MockFixture {
            calls: Arc::clone(&calls),
            paths: paths.paths(),
        },
    );
    (app, calls, paths)
}

#[component]
fn PathsAppRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let paths = common::take_fixture::<DesktopPaths>();
    let st = Store::from_paths(paths);
    st.start_engine_loops();
    app_shell(st)
}

#[component]
fn MockRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture = common::take_fixture::<MockFixture>();
    let mock = Arc::new(MockTransport {
        calls: fixture.calls,
    });
    let st = Store::with_transport_and_paths(mock, fixture.paths);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

fn pump_until(
    app: &mut Headless,
    timeout: Duration,
    mut pred: impl FnMut(&mut Headless) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        advance(app, 50);
        if pred(app) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn pump_until_banner(app: &mut Headless, needle: &str) -> bool {
    for _ in 0..60 {
        advance(app, 100);
        if app.shows(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

#[test]
fn headless_offline_shell_modal_and_sidebar() {
    let paths = common::TestPathsGuard::new("headless-offline");
    let mut config = EngineConfig::new(Root::of::<PathsAppRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(
        config,
        paths.paths().with_socket_override(paths.socket_path()),
    );
    advance(&mut app, 300);

    assert!(app.shows("Workstation"), "titlebar brand rendered");
    assert!(
        app.shows("○") && app.shows("本地 UDS · 未连接"),
        "offline badge-connection shows non-color symbol and explicit disconnected text; texts: {:?}",
        app.screen().texts()
    );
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
    assert!(app.shows("⌘K 命令面板"), "omni command palette visible");
    app.press("id:btn-omni-switch-dispatch")
        .expect("switch to quick dispatch mode");
    advance(&mut app, 200);
    assert!(
        app.shows("一句话交给 Super-agent，自动进入自主验收闭环（Esc 返回命令面板）"),
        "quick dispatch mode visible"
    );
    app.press("id:btn-cancel-omni").expect("close omni");
    advance(&mut app, 500);
    assert!(!app.shows("⌘K 命令面板"), "omni modal closed");
}

#[test]
fn headless_mock_gate_button_invokes_resolve_rpc() {
    let mut config = EngineConfig::new(Root::of::<MockRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let (mut app, calls_log, _paths) = start_mock_root::<MockRoot>(config, "mock-gate-resolve");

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
        app.shows("●") && app.shows("本地 UDS · 已连接"),
        "connected badge-connection shows non-color symbol and explicit connected text; texts: {:?}",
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
        if calls_log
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

    let calls = calls_log.lock().unwrap();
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

fn desktop_config<C: nsh_core::prelude::Component>() -> EngineConfig
where
    C::Props: Default,
{
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<C>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.environment.os = nsh_core::platform::Os::MacOs;
    config.environment.idiom = nsh_core::platform::Idiom::Desktop;
    config.clock = Clock::manual(SystemTime::now());
    config
}

fn has_focus_ring_color(border_colors: &[u32; 4]) -> bool {
    border_colors
        .iter()
        .any(|&c| (c >> 8) == theme::current().focus_ring)
}

fn tab_until_focused_has_ring(app: &mut Headless, selector: &str, max_tabs: usize) -> bool {
    for _ in 0..max_tabs {
        app.press_key("tab").expect("press tab");
        advance(app, 250);
        if let Ok(Some(style)) = app.screen().view_style(selector)
            && has_focus_ring_color(&style.border_colors)
        {
            return true;
        }
    }
    false
}

#[test]
fn headless_keyboard_navigation_roles_focus_rings_and_activation() {
    let _theme = THEME_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let (mut app, _calls, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "keyboard-nav");
    assert!(
        pump_until_banner(&mut app, "无头驱动任务：支付幂等重构"),
        "mock task rendered; texts: {:?}",
        app.screen().texts()
    );

    // 1. Icon-only sidebar toggle has native button role, accessible label, focus ring, and Space activation.
    assert!(
        app.screen()
            .matches("role:button[切换任务侧栏]")
            .expect("query sidebar toggle a11y label"),
        "btn-toggle-sidebar must expose button role and accessible label"
    );
    assert!(
        tab_until_focused_has_ring(&mut app, "id:btn-toggle-sidebar", 5),
        "btn-toggle-sidebar should receive focus and display a visible focus ring"
    );
    app.press_key("space").expect("space toggles sidebar off");
    advance(&mut app, 150);
    assert!(
        !app.shows("工具与资源"),
        "pressing Space on focused btn-toggle-sidebar hides sidebar"
    );
    app.press_key("return")
        .expect("return toggles sidebar back on");
    advance(&mut app, 150);
    assert!(
        app.shows("工具与资源"),
        "pressing Return on focused btn-toggle-sidebar restores sidebar"
    );

    // 2. Migrated task row and sidebar utility row have button role and keyboard focus ring.
    assert!(
        tab_until_focused_has_ring(&mut app, "id:task-row-task_headless_1", 30),
        "task row should be keyboard focusable with a visible focus ring"
    );
    app.press_key("return")
        .expect("activate task row via Return");
    advance(&mut app, 200);

    // 3. Migrated workspace sub-tab has tab role, focus ring, and switches to diff tab via keyboard.
    assert!(
        app.screen()
            .matches("role:tab[代码改动 Diff]")
            .expect("query diff sub-tab role"),
        "workspace sub-tabs should expose tab role"
    );
    assert!(
        tab_until_focused_has_ring(&mut app, "id:tab-changes", 40),
        "tab-changes should be keyboard focusable with a visible focus ring"
    );
    app.press_key("return")
        .expect("activate subtab-changes via Return");
    advance(&mut app, 200);
    assert!(
        app.shows("全部改动 (Patch)"),
        "diff panel rendered after keyboard sub-tab activation"
    );

    // 4. toggle_btn exposes native button role, pressed state, focus ring, and toggles via Space.
    let before = app
        .screen()
        .accessibility_state("id:local-diff-all")
        .expect("local-diff-all a11y state");
    assert_eq!(before.pressed, Some(nsh_core::Checked::False));
    assert!(
        tab_until_focused_has_ring(&mut app, "id:local-diff-all", 25),
        "toggle_btn local-diff-all should be keyboard focusable with a visible focus ring"
    );
    app.press_key("space")
        .expect("toggle local-diff-all via Space");
    advance(&mut app, 150);
    let after = app
        .screen()
        .accessibility_state("id:local-diff-all")
        .expect("local-diff-all a11y state after toggle");
    assert_eq!(after.pressed, Some(nsh_core::Checked::True));

    // 5. Sidebar utility row activates via keyboard to switch to Board view.
    assert!(
        tab_until_focused_has_ring(&mut app, "id:nav-util-board", 50),
        "nav-util-board should be keyboard focusable with a visible focus ring"
    );
    app.press_key("return")
        .expect("activate nav-util-board via Return");
    advance(&mut app, 200);
    assert!(
        app.shows("任务看板 · 全局态势与门禁审批"),
        "board view rendered via keyboard navigation"
    );
}

#[test]
fn headless_light_palette_focus_ring_uses_porcelain_token() {
    struct PaletteRestore(&'static str);
    impl Drop for PaletteRestore {
        fn drop(&mut self) {
            theme::select_by_id(self.0);
        }
    }

    let _theme = THEME_LOCK.write().unwrap_or_else(|e| e.into_inner());
    let _restore = PaletteRestore(theme::active_id());
    assert!(
        theme::select_by_id("porcelain"),
        "porcelain light palette should be selectable"
    );
    assert_eq!(
        theme::current().focus_ring,
        theme::PALETTE_PORCELAIN.focus_ring
    );

    let (mut app, _calls, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "porcelain-palette");
    assert!(
        pump_until_banner(&mut app, "无头驱动任务：支付幂等重构"),
        "mock task rendered under porcelain; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        tab_until_focused_has_ring(&mut app, "id:btn-toggle-sidebar", 5),
        "btn-toggle-sidebar should display porcelain focus ring (#4338CA) on light theme"
    );
}

#[component]
fn ModalLifecycleRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture = common::take_fixture::<MockFixture>();
    let mock = Arc::new(MockTransport {
        calls: fixture.calls,
    });
    let st = Store::with_transport_and_paths(mock, fixture.paths);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    // Seed a screenshot URI so shot_zoom_modal can be opened via keyboard.
    st.set_mobile_shot_uri_for_test("data:image/png;base64,iVBORw0KGgo=");
    let st_mr = st.clone();
    let st_su = st.clone();
    let st_sz = st.clone();
    view()
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .p(px(4.0))
                .child(workstation_desktop::ui_kit::btn_small(
                    "Open Draft MR",
                    workstation_desktop::ui_kit::BtnKind::Secondary,
                    "test-open-draft-mr",
                    move || st_mr.set_modal_open_for_test("mr_draft", true),
                ))
                .child(workstation_desktop::ui_kit::btn_small(
                    "Open Step Up",
                    workstation_desktop::ui_kit::BtnKind::Secondary,
                    "test-open-step-up",
                    move || st_su.set_modal_open_for_test("step_up", true),
                ))
                .child(workstation_desktop::ui_kit::btn_small(
                    "Open Shot Zoom",
                    workstation_desktop::ui_kit::BtnKind::Secondary,
                    "test-open-shot-zoom",
                    move || st_sz.set_modal_open_for_test("shot_zoom", true),
                )),
        )
        .child(app_shell(st))
}

#[test]
fn headless_modal_focus_initial_trap_and_restore_all_five_modals() {
    let _theme = THEME_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let (mut app, _calls, _paths) = start_mock_root::<ModalLifecycleRoot>(
        desktop_config::<ModalLifecycleRoot>(),
        "modal-focus-lifecycle",
    );
    advance(&mut app, 250);

    // --- 1. modal-omni: initial focus on input-omni-goal, Escape closes & restores focus to btn-omni ---
    assert!(
        tab_until_focused_has_ring(&mut app, "id:btn-omni", 20),
        "tab to btn-omni; style={:?}, omni_matches={:?}",
        app.screen().view_style("id:btn-omni"),
        app.screen().matches("id:btn-omni")
    );
    app.press_key("return").expect("open omni via Return");
    advance(&mut app, 300);
    assert!(app.shows("⌘K 命令面板"), "omni modal open");
    assert!(
        app.screen()
            .matches("role:button[关闭 ⌘K 命令面板]")
            .expect("modal close button has accessible label"),
        "modal_header close button must expose accessible label"
    );
    app.press_char("x")
        .expect("type into auto-focused omni goal");
    advance(&mut app, 50);
    assert_eq!(
        app.screen()
            .input_field_text("id:input-omni-goal")
            .expect("read omni goal"),
        Some("x"),
        "omni modal should place initial focus on input-omni-goal"
    );
    // Tabbing many times must remain trapped inside modal-omni (never reaching btn-toggle-sidebar).
    for _ in 0..12 {
        app.press_key("tab").expect("tab inside omni");
        advance(&mut app, 20);
        if let Ok(Some(style)) = app.screen().view_style("id:btn-toggle-sidebar") {
            assert!(
                !has_focus_ring_color(&style.border_colors),
                "Tab must not escape modal-omni to background btn-toggle-sidebar"
            );
        }
    }
    app.press_key("escape").expect("close omni via Escape");
    advance(&mut app, 300);
    assert!(!app.shows("⌘K 命令面板"), "omni modal closed on Escape");
    // Pressing Return immediately reopens omni, proving focus restored to btn-omni.
    app.press_key("return")
        .expect("Return reopens omni from restored trigger focus");
    advance(&mut app, 300);
    assert!(
        app.shows("⌘K 命令面板"),
        "closing modal-omni via Escape must restore focus to btn-omni"
    );
    app.press("id:btn-close-omni")
        .expect("close omni via header close button");
    advance(&mut app, 300);

    // --- 2. modal-new-task: initial focus on input-goal, Escape closes & restores focus to btn-new-task ---
    assert!(
        tab_until_focused_has_ring(&mut app, "id:btn-new-task", 20),
        "tab to btn-new-task"
    );
    app.press_key("return").expect("open new-task via Return");
    advance(&mut app, 300);
    assert!(app.shows("新建 Super-agent 任务"), "new-task modal open");
    app.press_char("g")
        .expect("type into auto-focused input-goal");
    advance(&mut app, 50);
    assert_eq!(
        app.screen()
            .input_field_text("id:input-goal")
            .expect("read input-goal"),
        Some("g"),
        "new_task_composer should place initial focus on input-goal"
    );
    app.press_key("escape").expect("close new-task via Escape");
    advance(&mut app, 300);
    assert!(!app.shows("新建 Super-agent 任务"), "new-task closed");
    app.press_key("return")
        .expect("Return reopens new-task from restored focus");
    advance(&mut app, 300);
    assert!(
        app.shows("新建 Super-agent 任务"),
        "closing modal-new-task must restore focus to btn-new-task"
    );
    app.press_key("escape").expect("close new-task");
    advance(&mut app, 300);

    // --- 3. modal-draft-mr: initial focus on input-mr-source, Tab trap, restore on header close ---
    assert!(
        tab_until_focused_has_ring(&mut app, "id:test-open-draft-mr", 80),
        "tab to test-open-draft-mr"
    );
    app.press_key("return").expect("open draft-mr via Return");
    advance(&mut app, 300);
    assert!(app.shows("创建 Draft MR"), "draft-mr modal open");
    app.press_char("f")
        .expect("type into auto-focused input-mr-source");
    advance(&mut app, 50);
    assert_eq!(
        app.screen()
            .input_field_text("id:input-mr-source")
            .expect("read input-mr-source"),
        Some("f"),
        "draft_mr_modal should place initial focus on input-mr-source"
    );
    // Shift+Tab from input-mr-source should reach btn-close-draft-mr (wrapping inside modal).
    app.press_key("shift+tab")
        .expect("shift+tab to close button");
    advance(&mut app, 50);
    app.press_key("return")
        .expect("activate header close button via Return");
    advance(&mut app, 300);
    assert!(!app.shows("创建 Draft MR"), "draft-mr modal closed");
    app.press_key("return")
        .expect("Return reopens draft-mr from restored focus");
    advance(&mut app, 300);
    assert!(
        app.shows("创建 Draft MR"),
        "closing modal-draft-mr must restore focus to trigger"
    );
    app.press_key("escape").expect("close draft-mr via Escape");
    advance(&mut app, 300);

    // --- 4. modal-step-up: initial focus on input-step-up-code, Escape closes & restores focus ---
    assert!(
        tab_until_focused_has_ring(&mut app, "id:test-open-step-up", 10),
        "tab to test-open-step-up"
    );
    app.press_key("return").expect("open step-up via Return");
    advance(&mut app, 300);
    assert!(app.shows("安全二次提权 (TOTP)"), "step-up modal open");
    app.press_char("1")
        .expect("type into auto-focused input-step-up-code");
    advance(&mut app, 50);
    assert_eq!(
        app.screen()
            .input_field_text("id:input-step-up-code")
            .expect("read input-step-up-code"),
        Some("1"),
        "step_up_modal should place initial focus on input-step-up-code"
    );
    app.press_key("escape").expect("close step-up via Escape");
    advance(&mut app, 300);
    assert!(!app.shows("安全二次提权 (TOTP)"), "step-up modal closed");
    app.press_key("return")
        .expect("Return reopens step-up from restored focus");
    advance(&mut app, 300);
    assert!(
        app.shows("安全二次提权 (TOTP)"),
        "closing modal-step-up must restore focus to trigger"
    );
    app.press_key("escape").expect("close step-up");
    advance(&mut app, 300);

    // --- 5. modal-shot-zoom: initial focus on btn-close-shot-zoom, Tab/Shift+Tab wrap, close restores focus ---
    assert!(
        tab_until_focused_has_ring(&mut app, "id:test-open-shot-zoom", 10),
        "tab to test-open-shot-zoom"
    );
    app.press_key("return").expect("open shot-zoom via Return");
    advance(&mut app, 300);
    assert!(app.shows("验证截图放大"), "shot-zoom modal open");
    // Tab and Shift+Tab inside modal-shot-zoom must wrap back to btn-close-shot-zoom without escaping.
    app.press_key("tab").expect("tab inside shot-zoom");
    advance(&mut app, 30);
    app.press_key("shift+tab")
        .expect("shift+tab inside shot-zoom");
    advance(&mut app, 30);
    app.press_key("return")
        .expect("Return activates initial/trapped btn-close-shot-zoom");
    advance(&mut app, 300);
    assert!(!app.shows("验证截图放大"), "shot-zoom modal closed");
    app.press_key("return")
        .expect("Return reopens shot-zoom from restored focus");
    advance(&mut app, 300);
    assert!(
        app.shows("验证截图放大"),
        "closing modal-shot-zoom must restore focus to trigger"
    );
    app.press_key("escape").expect("close shot-zoom");
    advance(&mut app, 300);
}

#[test]
fn headless_modal_backdrop_dismiss_and_card_click_isolation() {
    let (mut app, _calls, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "modal-backdrop");
    advance(&mut app, 250);

    // 1. Open Command Palette modal
    app.press("id:btn-omni").expect("open omni modal");
    advance(&mut app, 300);
    assert!(app.shows("⌘K 命令面板"), "omni modal should be open");

    // Clicking inside the modal card must NOT dismiss it
    app.press("id:btn-omni-switch-dispatch")
        .expect("click inside omni modal card to enter quick dispatch");
    advance(&mut app, 150);
    assert!(
        app.shows("⌘K 快速派发"),
        "clicking inside modal card must not dismiss modal"
    );

    // Clicking the backdrop corner outside the centered card MUST dismiss it
    app.press_at("id:modal-omni-backdrop", Point::new(px(20.0), px(20.0)))
        .expect("click omni modal backdrop");
    advance(&mut app, 300);
    assert!(
        !app.shows("⌘K 快速派发") && !app.shows("⌘K 命令面板"),
        "clicking backdrop must close omni modal"
    );

    // 2. Open Task Composer modal and verify backdrop dismiss as well
    app.press("id:btn-new-task").expect("open composer modal");
    advance(&mut app, 300);
    assert!(
        app.shows("新建 Super-agent 任务"),
        "composer modal should be open"
    );
    app.press("id:btn-composer-advanced")
        .expect("expand composer advanced options");
    advance(&mut app, 150);
    app.press("id:launch-auto-A3")
        .expect("click inside composer modal card");
    advance(&mut app, 150);
    assert!(
        app.shows("新建 Super-agent 任务"),
        "clicking inside composer card must not dismiss modal"
    );
    app.press_at("id:modal-new-task-backdrop", Point::new(px(20.0), px(20.0)))
        .expect("click composer modal backdrop");
    advance(&mut app, 300);
    assert!(
        !app.shows("新建 Super-agent 任务"),
        "clicking backdrop must close composer modal"
    );
}

#[test]
fn headless_composer_reset_omni_isolation_and_protected_paths() {
    let (mut app, calls_log, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "composer-reset");
    advance(&mut app, 250);

    // 1. Launch from Task Composer with verify, comma-separated protected paths, and mobile checks
    app.press("id:btn-new-task").expect("open composer");
    advance(&mut app, 300);
    assert!(
        app.type_text("id:input-verify", "should-be-hidden")
            .is_err(),
        "advanced verify input must be collapsed by default in composer"
    );
    app.press("id:btn-composer-advanced")
        .expect("expand composer advanced options");
    advance(&mut app, 150);
    app.type_text("id:input-goal", "Full composer task")
        .expect("type composer goal");
    app.type_text("id:input-verify", "cargo test --features a,b")
        .expect("type verify command");
    app.type_text("id:input-protected", "verify.sh, guard.spec")
        .expect("type comma-separated protected paths");
    app.press("id:toggle-launch-mobile")
        .expect("enable mobile verification");
    advance(&mut app, 150);

    app.press("id:btn-launch-submit")
        .expect("submit composer launch");
    assert!(
        pump_until(&mut app, Duration::from_secs(5), |app| {
            let launched = calls_log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, _)| m == "workstation.launch");
            let backdrop_open = app
                .screen()
                .matches("id:modal-new-task-backdrop")
                .unwrap_or(false);
            launched && !backdrop_open && !app.shows("新建 Super-agent 任务")
        }),
        "composer launch should emit workstation.launch and close modal; texts: {:?}",
        app.screen().texts()
    );

    let launch_calls: Vec<Value> = calls_log
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "workstation.launch")
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(launch_calls.len(), 1, "expected one composer launch RPC");
    assert_eq!(launch_calls[0]["goal"], "Full composer task");
    assert_eq!(
        launch_calls[0]["verifyCommands"],
        json!(["cargo test --features a,b"])
    );
    assert_eq!(
        launch_calls[0]["protectedPaths"],
        json!(["verify.sh", "guard.spec"])
    );
    assert!(
        launch_calls[0].get("mobile").is_some(),
        "composer launch should include mobile spec"
    );

    // Reopen composer and verify advanced section collapsed and fields were reset to defaults
    app.press("id:btn-new-task").expect("reopen composer");
    advance(&mut app, 300);
    assert!(
        app.type_text("id:input-verify", "still-hidden").is_err(),
        "advanced section must reset to collapsed when composer reopens"
    );
    app.press("id:btn-composer-advanced")
        .expect("re-expand advanced options");
    advance(&mut app, 150);
    assert_eq!(
        app.screen()
            .input_field_text("id:input-protected")
            .unwrap_or(None)
            .unwrap_or(""),
        "",
        "protected paths must be reset after composer launch"
    );
    assert_eq!(
        app.screen()
            .input_field_text("id:input-verify")
            .unwrap_or(None)
            .unwrap_or(""),
        "",
        "verify commands must be reset after composer launch"
    );
    assert!(
        !app.shows("✓ 已附带移动端构建与 UI 验证"),
        "mobile toggle must be reset after composer launch"
    );

    // Dirty composer fields WITHOUT submitting, then close composer and use Quick Dispatch
    app.type_text("id:input-verify", "./stale-verify.sh")
        .expect("dirty verify");
    app.type_text("id:input-protected", "stale.spec")
        .expect("dirty protected");
    app.press("id:toggle-launch-mobile")
        .expect("dirty mobile toggle");
    advance(&mut app, 100);
    app.press_key("escape").expect("close composer");
    advance(&mut app, 250);

    // 2. Launch via Quick Dispatch mode inside Command Palette and verify it omits all hidden composer fields
    calls_log.lock().unwrap().clear();
    app.press("id:btn-omni").expect("open omni");
    advance(&mut app, 300);
    app.press("id:btn-omni-switch-dispatch")
        .expect("switch to quick dispatch mode");
    advance(&mut app, 150);
    app.type_text("id:input-omni-goal", "Simple quick dispatch task")
        .expect("type omni goal");
    app.press_key("mod+enter")
        .expect("submit omni via mod+enter");
    assert!(
        pump_until(&mut app, Duration::from_secs(5), |app| {
            let launched = calls_log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, _)| m == "workstation.launch");
            let backdrop_open = app
                .screen()
                .matches("id:modal-omni-backdrop")
                .unwrap_or(false);
            launched && !backdrop_open && !app.shows("⌘K 快速派发")
        }),
        "omni launch should emit workstation.launch and close modal; texts: {:?}",
        app.screen().texts()
    );

    let omni_calls: Vec<Value> = calls_log
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "workstation.launch")
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(omni_calls.len(), 1, "expected one omni launch RPC");
    let obj = omni_calls[0].as_object().unwrap();
    assert_eq!(omni_calls[0]["goal"], "Simple quick dispatch task");
    for forbidden in [
        "verifyCommands",
        "protectedPaths",
        "driverKind",
        "isolationMode",
        "autonomyProfile",
        "maxAttempts",
        "budgetUsd",
        "templateId",
        "mobile",
    ] {
        assert!(
            !obj.contains_key(forbidden),
            "omni launch must not leak hidden composer field {forbidden}: {omni_calls:?}"
        );
    }
}

#[test]
fn headless_mod_enter_submits_composer_and_non_empty_steer_only() {
    let (mut app, calls_log, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "mod-enter-submit");
    assert!(
        pump_until_banner(&mut app, "无头门禁：允许执行 xcodebuild test？"),
        "wait for initial task selection"
    );

    // 1. Empty steer text + mod+enter must NOT submit prompt.submit
    calls_log.lock().unwrap().clear();
    app.press_key("mod+enter")
        .expect("press mod+enter with empty steer");
    advance(&mut app, 200);
    assert!(
        !calls_log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "prompt.submit"),
        "empty steer input must not submit on mod+enter"
    );

    // 2. Non-empty steer text + mod+enter MUST submit prompt.submit
    app.type_text("id:input-steer", "Please also add unit tests")
        .expect("type steer text");
    advance(&mut app, 100);
    app.press_key("mod+enter")
        .expect("submit steer via mod+enter");
    let mut steer_sent = false;
    for _ in 0..30 {
        advance(&mut app, 80);
        if calls_log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "prompt.submit")
        {
            steer_sent = true;
            break;
        }
    }
    assert!(steer_sent, "non-empty steer text must submit on mod+enter");

    // 3. Task Composer + mod+enter MUST submit workstation.launch
    calls_log.lock().unwrap().clear();
    app.press("id:btn-new-task").expect("open composer");
    advance(&mut app, 300);
    app.type_text("id:input-goal", "Shortcut composer launch")
        .expect("type composer goal");
    advance(&mut app, 100);
    app.press_key("mod+enter")
        .expect("submit composer via mod+enter");
    let mut composer_sent = false;
    for _ in 0..30 {
        advance(&mut app, 80);
        if calls_log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "workstation.launch")
        {
            composer_sent = true;
            break;
        }
    }
    assert!(
        composer_sent,
        "Task Composer must submit workstation.launch on mod+enter"
    );
}

struct LaunchGate {
    released: Mutex<bool>,
    cvar: Condvar,
}

impl LaunchGate {
    fn new() -> Self {
        Self {
            released: Mutex::new(true),
            cvar: Condvar::new(),
        }
    }

    fn arm(&self) {
        *self.released.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }

    fn release(&self) {
        *self.released.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cvar.notify_all();
    }

    fn wait_until_released(&self, timeout: Duration) {
        let guard = self.released.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self
            .cvar
            .wait_timeout_while(guard, timeout, |released| !*released);
    }
}

struct SlowLaunchTransport {
    gate: Arc<LaunchGate>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl RpcTransport for SlowLaunchTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        self.calls.lock().unwrap().push(method.to_string());
        if method == "workstation.launch" {
            self.gate.wait_until_released(Duration::from_secs(5));
            return Ok(json!({
                "taskId": "task_slow_1",
                "mode": "autonomy",
                "status": "running",
                "reused": false,
                "started": true
            }));
        }
        Ok(json!({}))
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "slow-mock".to_string()
    }
    fn endpoint_label(&self) -> String {
        "mock://slow".to_string()
    }
    fn close(&self) {}
}

struct SlowLaunchFixture {
    gate: Arc<LaunchGate>,
    calls: Arc<Mutex<Vec<String>>>,
    paths: DesktopPaths,
}

#[component]
fn SlowLaunchRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture = common::take_fixture::<SlowLaunchFixture>();
    let tr = Arc::new(SlowLaunchTransport {
        gate: fixture.gate,
        calls: fixture.calls,
    });
    let st = Store::with_transport_and_paths(tr, fixture.paths);
    app_shell(st)
}

#[test]
fn headless_launch_busy_blocks_double_submit_for_composer_and_omni() {
    let paths = common::TestPathsGuard::new("slow-launch");
    let gate = Arc::new(LaunchGate::new());
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut app = common::start_with_fixture(
        desktop_config::<SlowLaunchRoot>(),
        SlowLaunchFixture {
            gate: Arc::clone(&gate),
            calls: Arc::clone(&calls),
            paths: paths.paths(),
        },
    );
    advance(&mut app, 200);

    // 1. Rapid double-click on Task Composer submit button
    app.press("id:btn-new-task").expect("open composer");
    advance(&mut app, 250);
    app.type_text("id:input-goal", "Double submit composer")
        .expect("type composer goal");
    gate.arm();
    app.press("id:btn-launch-submit")
        .expect("first composer submit");
    assert!(
        app.shows("正在启动…"),
        "composer submit button must show busy label while launching"
    );
    assert!(
        app.press("id:btn-launch-submit").is_err(),
        "composer submit button must be disabled while launch_busy is true"
    );
    gate.release();
    assert!(
        pump_until(&mut app, Duration::from_secs(5), |app| {
            let backdrop_open = app
                .screen()
                .matches("id:modal-new-task-backdrop")
                .unwrap_or(false);
            !backdrop_open && !app.shows("正在启动…") && !app.shows("新建 Super-agent 任务")
        }),
        "composer modal should close and clear busy state after launch; texts: {:?}",
        app.screen().texts()
    );
    let composer_launches = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m.as_str() == "workstation.launch")
        .count();
    assert_eq!(
        composer_launches, 1,
        "rapid double-submit on composer must emit only one workstation.launch"
    );

    // 2. Rapid double-click on Quick Dispatch submit button
    calls.lock().unwrap().clear();
    app.press("id:btn-omni").expect("open omni");
    advance(&mut app, 250);
    app.press("id:btn-omni-switch-dispatch")
        .expect("switch to quick dispatch mode");
    advance(&mut app, 150);
    app.type_text("id:input-omni-goal", "Double submit omni")
        .expect("type omni goal");
    gate.arm();
    app.press("id:btn-launch-omni").expect("first omni submit");
    assert!(
        app.shows("派发中…"),
        "omni submit button must show busy label while launching"
    );
    assert!(
        app.press("id:btn-launch-omni").is_err(),
        "omni submit button must be disabled while launch_busy is true"
    );
    gate.release();
    assert!(
        pump_until(&mut app, Duration::from_secs(5), |app| {
            let backdrop_open = app
                .screen()
                .matches("id:modal-omni-backdrop")
                .unwrap_or(false);
            !backdrop_open && !app.shows("派发中…") && !app.shows("⌘K 快速派发")
        }),
        "omni modal should close and clear busy state after launch; texts: {:?}",
        app.screen().texts()
    );
    let omni_launches = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m.as_str() == "workstation.launch")
        .count();
    assert_eq!(
        omni_launches, 1,
        "rapid double-submit on Quick Dispatch must emit only one workstation.launch"
    );
}

struct DynamicGateTransport {
    open_gates: std::sync::atomic::AtomicI64,
}

impl RpcTransport for DynamicGateTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        let gates = self.open_gates.load(std::sync::atomic::Ordering::SeqCst);
        match method {
            "workstation.overview" => {
                let missions = if gates > 0 {
                    json!([
                        {
                            "id": "task_running_1",
                            "title": "常规运行任务",
                            "objective": "持续执行中",
                            "status": "running",
                            "mode": "autonomy",
                            "driverKind": "omp-rpc",
                            "autonomyProfile": "A2",
                            "spentUsd": 0.05,
                            "attempt": 1,
                            "maxAttempts": 4,
                            "updatedAt": 2000,
                            "cwd": "/tmp",
                            "effectiveCwd": "/tmp",
                            "phaseText": "编码中"
                        },
                        {
                            "id": "task_gate_1",
                            "title": "等待门禁审批任务",
                            "objective": "等待人工审批",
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
                        }
                    ])
                } else {
                    json!([
                        {
                            "id": "task_running_1",
                            "title": "常规运行任务",
                            "objective": "持续执行中",
                            "status": "running",
                            "mode": "autonomy",
                            "driverKind": "omp-rpc",
                            "autonomyProfile": "A2",
                            "spentUsd": 0.05,
                            "attempt": 1,
                            "maxAttempts": 4,
                            "updatedAt": 2000,
                            "cwd": "/tmp",
                            "effectiveCwd": "/tmp",
                            "phaseText": "编码中"
                        }
                    ])
                };
                Ok(json!({
                    "attention": {"total": gates, "items": []},
                    "missions": missions,
                    "openGates": if gates > 0 {
                        json!([{
                            "id": "gate_push_1",
                            "taskId": "task_gate_1",
                            "kind": "permission",
                            "status": "open",
                            "title": "允许执行 cargo publish？",
                            "summary": "cargo publish --dry-run",
                            "riskClass": "high",
                            "actionDigest": "sha256:1234",
                            "choices": [{"id": "allow_once", "label": "批准一次"}],
                            "revision": 1,
                            "createdAt": 1000
                        }])
                    } else {
                        json!([])
                    },
                    "stats": {
                        "activeTasks": 1,
                        "openGates": gates,
                        "doneTasks": 0,
                        "failedTasks": 0,
                        "attentionCount": gates
                    }
                }))
            }
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_gate_1",
                    "title": "等待门禁审批任务",
                    "objective": "等待人工审批",
                    "status": "waiting_gate",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp",
                    "effectiveCwd": "/tmp",
                    "isolationMode": "in-place",
                    "workspaceMode": "git",
                    "verifyCommands": [],
                    "protectedPaths": [],
                    "spentUsd": 0.12,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "lastSeq": 0,
                    "createdAt": 900,
                    "updatedAt": 1000,
                    "failureSig": "",
                    "repeatFailCount": 0
                },
                "mode": "autonomy",
                "phaseText": "等待审批",
                "openGates": [],
                "plan": [], "workUnits": [], "hypotheses": [], "decisions": [], "verifications": [], "workflowNodes": [], "mobileRuns": []
            })),
            "context.events" => Ok(json!({"events": []})),
            "repo.diff" => Ok(
                json!({"files": [], "patch": "", "summary": {"additions": 0, "deletions": 0, "files": 0, "isGitRepo": true, "cwd": "/tmp"}}),
            ),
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
        "mock://dynamic".to_string()
    }
    fn close(&self) {}
}

type PushTxSlot = Arc<Mutex<Option<std::sync::mpsc::Sender<(String, Value)>>>>;

struct NotifyFixture {
    transport: Arc<DynamicGateTransport>,
    notifier: Arc<RecordingNotifier>,
    push_tx_slot: PushTxSlot,
    paths: DesktopPaths,
}

#[component]
fn NotifyHarnessRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture = common::take_fixture::<NotifyFixture>();
    let st = Store::with_transport_notifier_and_paths(
        fixture.transport,
        fixture.notifier,
        fixture.paths,
    );
    *fixture.push_tx_slot.lock().unwrap() = Some(st.infra.transport.push_tx.clone());
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

#[test]
fn headless_notifications_dedup_dock_badges_and_gate_pills() {
    let paths = common::TestPathsGuard::new("notify-harness");
    let transport = Arc::new(DynamicGateTransport {
        open_gates: std::sync::atomic::AtomicI64::new(2),
    });
    let notifier = RecordingNotifier::new();
    let push_tx_slot: PushTxSlot = Arc::new(Mutex::new(None));

    let mut config = EngineConfig::new(Root::of::<NotifyHarnessRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(
        config,
        NotifyFixture {
            transport: Arc::clone(&transport),
            notifier: Arc::clone(&notifier),
            push_tx_slot: Arc::clone(&push_tx_slot),
            paths: paths.paths(),
        },
    );

    // Wait for initial overview refresh with open_gates == 2.
    assert!(
        pump_until_banner(&mut app, "◆ 2 待审批"),
        "titlebar pending gate pill should render when open_gates > 0; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.screen()
            .matches("id:badge-pending-gates")
            .expect("query badge-pending-gates"),
        "badge-pending-gates test_id should be present"
    );
    assert!(
        app.screen()
            .matches("id:badge-filter-gates")
            .expect("query badge-filter-gates"),
        "sidebar 待审批 filter pill should show pending gate count"
    );

    let push_tx = push_tx_slot
        .lock()
        .unwrap()
        .clone()
        .expect("harness initialized");

    // Dock badge should have been updated to 2 on overview refresh.
    assert_eq!(notifier.last_badge(), Some(2));

    // Switch to a different task, then click titlebar badge-pending-gates to jump to task_gate_1.
    app.press("id:task-row-task_running_1")
        .expect("select running task");
    advance(&mut app, 200);
    app.press("id:badge-pending-gates")
        .expect("click pending gates pill in titlebar");
    advance(&mut app, 250);
    assert!(
        app.shows("等待门禁审批任务"),
        "clicking badge-pending-gates should jump to first waiting_gate task"
    );

    // Emit push events for all 4 notification reasons + duplicates across hub_push and domain_events.
    notifier.clear();
    let _ = push_tx.send((
        "workstation_hub_push".to_string(),
        json!({"_topic": "overview", "reason": "gate_opened", "gateId": "gate_push_1"}),
    ));
    // Duplicate of same gate via domain_events must be suppressed.
    let _ = push_tx.send((
        "workstation_domain_events".to_string(),
        json!({
            "seq": 10,
            "type": "gate_opened",
            "taskId": "task_gate_1",
            "payload": {"gate": {"id": "gate_push_1", "title": "允许执行 cargo publish？"}}
        }),
    ));
    // Duplicate of same gate via hub_push must also be suppressed.
    let _ = push_tx.send((
        "workstation_hub_push".to_string(),
        json!({"_topic": "overview", "reason": "gate_opened", "gateId": "gate_push_1"}),
    ));
    let _ = push_tx.send((
        "workstation_hub_push".to_string(),
        json!({"_topic": "overview", "reason": "task_done", "taskId": "task_running_1"}),
    ));
    // Duplicate task_done via domain_events must be suppressed.
    let _ = push_tx.send((
        "workstation_domain_events".to_string(),
        json!({"seq": 11, "type": "task_done", "taskId": "task_running_1"}),
    ));
    let _ = push_tx.send((
        "workstation_hub_push".to_string(),
        json!({"_topic": "overview", "reason": "stagnation", "taskId": "task_stalled_1"}),
    ));
    let _ = push_tx.send((
        "workstation_hub_push".to_string(),
        json!({"_topic": "overview", "reason": "budget", "taskId": "task_budget_1"}),
    ));
    // Non-notifying reason must not trigger a notification.
    let _ = push_tx.send((
        "workstation_hub_push".to_string(),
        json!({"_topic": "overview", "reason": "verifying", "taskId": "task_running_1"}),
    ));

    advance(&mut app, 300);

    let sent = notifier.notifications();
    assert_eq!(
        sent.len(),
        4,
        "expected exactly 4 deduplicated notifications, got: {sent:?}"
    );
    assert_eq!(sent[0].title, "Workstation · 待审批门禁");
    assert_eq!(sent[0].body, "允许执行 cargo publish？");
    assert_eq!(sent[1].title, "Workstation · 任务已完成");
    assert_eq!(sent[2].title, "Workstation · 自动修复停滞");
    assert_eq!(sent[3].title, "Workstation · 预算或轮次达上限");

    // Now drop open_gates to 0 and trigger an overview refresh via hub push -> Dock badge clears to 0 and pills hide.
    transport
        .open_gates
        .store(0, std::sync::atomic::Ordering::SeqCst);
    let _ = push_tx.send((
        "workstation_hub_push".to_string(),
        json!({"_topic": "overview", "reason": "gate_resolved"}),
    ));
    for _ in 0..40 {
        advance(&mut app, 150);
        if notifier.last_badge() == Some(0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        notifier.last_badge(),
        Some(0),
        "Dock badge must clear to 0 when open_gates reaches 0"
    );
    assert!(
        !app.screen()
            .matches("id:badge-pending-gates")
            .expect("query hidden badge-pending-gates"),
        "badge-pending-gates should hide when open_gates == 0"
    );
    assert!(
        !app.screen()
            .matches("id:badge-filter-gates")
            .expect("query hidden badge-filter-gates"),
        "badge-filter-gates should hide when open_gates == 0"
    );

    // Restore open_gates to 1, refresh, then simulate disconnect -> Dock badge clears to 0.
    transport
        .open_gates
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let _ = push_tx.send((
        "workstation_hub_push".to_string(),
        json!({"_topic": "overview", "reason": "gate_opened", "gateId": "gate_push_2"}),
    ));
    for _ in 0..40 {
        advance(&mut app, 150);
        if notifier.last_badge() == Some(1) {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(notifier.last_badge(), Some(1));

    let _ = push_tx.send((
        "workstation_nsh_status".to_string(),
        json!({"connected": false}),
    ));
    advance(&mut app, 250);
    assert_eq!(
        notifier.last_badge(),
        Some(0),
        "Dock badge must clear to 0 when client disconnects"
    );
}

#[component]
fn StatusCuesRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture = common::take_fixture::<MockFixture>();
    let mock = Arc::new(MockTransport {
        calls: fixture.calls,
    });
    let st = Store::with_transport_and_paths(mock, fixture.paths);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    let st_ok = st.clone();
    let st_warn = st.clone();
    let st_bad = st.clone();
    let st_unknown = st.clone();
    let st_wss_off = st.clone();
    view()
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .p(px(4.0))
                .child(workstation_desktop::ui_kit::btn_small(
                    "Toast OK",
                    workstation_desktop::ui_kit::BtnKind::Secondary,
                    "test-toast-ok",
                    move || st_ok.set_notice("保存成功", "ok"),
                ))
                .child(workstation_desktop::ui_kit::btn_small(
                    "Toast Warn",
                    workstation_desktop::ui_kit::BtnKind::Secondary,
                    "test-toast-warn",
                    move || st_warn.set_notice("存在未保存改动", "warn"),
                ))
                .child(workstation_desktop::ui_kit::btn_small(
                    "Toast Bad",
                    workstation_desktop::ui_kit::BtnKind::Secondary,
                    "test-toast-bad",
                    move || st_bad.set_notice("连接失败", "bad"),
                ))
                .child(workstation_desktop::ui_kit::btn_small(
                    "Toast Unknown",
                    workstation_desktop::ui_kit::BtnKind::Secondary,
                    "test-toast-unknown",
                    move || st_unknown.set_notice("普通通知", "custom-unknown"),
                ))
                .child(workstation_desktop::ui_kit::btn_small(
                    "Set WSS Offline",
                    workstation_desktop::ui_kit::BtnKind::Secondary,
                    "test-wss-offline",
                    move || {
                        st_wss_off.set_connection_for_test(Some("wss"), Some(false), None);
                    },
                )),
        )
        .child(app_shell(st))
}

#[test]
fn headless_status_cues_and_toast_severity_badges() {
    let (mut app, _calls, _paths) =
        start_mock_root::<StatusCuesRoot>(desktop_config::<StatusCuesRoot>(), "status-cues");
    advance(&mut app, 250);

    assert!(
        app.shows("●") && app.shows("本地 UDS · 已连接"),
        "connected UDS badge shows filled symbol and connected text; texts: {:?}",
        app.screen().texts()
    );

    app.press("id:test-wss-offline")
        .expect("switch to offline WSS");
    advance(&mut app, 150);
    assert!(
        app.shows("○") && app.shows("远程 WSS · 未连接"),
        "offline WSS badge shows hollow symbol and disconnected text; texts: {:?}",
        app.screen().texts()
    );

    app.press("id:test-toast-ok").expect("trigger ok toast");
    advance(&mut app, 150);
    assert!(
        app.shows("✓ 成功") && app.shows("保存成功"),
        "ok toast shows ✓ 成功 prefix; texts: {:?}",
        app.screen().texts()
    );

    app.press("id:test-toast-warn").expect("trigger warn toast");
    advance(&mut app, 150);
    assert!(
        app.shows("! 警告") && app.shows("存在未保存改动"),
        "warn toast shows ! 警告 prefix; texts: {:?}",
        app.screen().texts()
    );

    app.press("id:test-toast-bad").expect("trigger bad toast");
    advance(&mut app, 150);
    assert!(
        app.shows("× 错误") && app.shows("连接失败"),
        "bad toast shows × 错误 prefix; texts: {:?}",
        app.screen().texts()
    );

    app.press("id:test-toast-unknown")
        .expect("trigger unknown tone toast");
    advance(&mut app, 150);
    assert!(
        app.shows("i 提示") && app.shows("普通通知"),
        "unknown toast tone falls back to i 提示 prefix; texts: {:?}",
        app.screen().texts()
    );

    app.press("id:btn-dismiss-toast").expect("dismiss toast");
    advance(&mut app, 150);
    assert!(
        !app.shows("普通通知"),
        "toast dismissed via btn-dismiss-toast"
    );
}

#[component]
fn A11yHelpersRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture = common::take_fixture::<MockFixture>();
    let mock = Arc::new(MockTransport {
        calls: fixture.calls,
    });
    let st = Store::with_transport_and_paths(mock, fixture.paths);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    st.set_notice("可访问性测试通知", "ok");
    app_shell(st)
}

#[test]
fn headless_labeled_inputs_icon_buttons_and_captioned_screenshots() {
    let (mut app, _calls, _paths) =
        start_mock_root::<A11yHelpersRoot>(desktop_config::<A11yHelpersRoot>(), "a11y-helpers");
    assert!(
        pump_until_banner(&mut app, "无头驱动任务：支付幂等重构"),
        "mock task rendered"
    );

    // 1. Sidebar search input renders persistent visible label before and after typing.
    assert!(app.shows("搜索任务"), "task search label visible");
    app.type_text("id:input-task-search", "支付")
        .expect("type into input-task-search");
    advance(&mut app, 100);
    assert!(
        app.shows("搜索任务"),
        "task search label remains visible while typing"
    );

    // 2. Titlebar sidebar toggle and toast dismiss button use icon_button with role + labels.
    assert!(
        app.screen()
            .matches("role:button[切换任务侧栏]")
            .expect("sidebar toggle role+label"),
        "btn-toggle-sidebar exposes button role and accessible label"
    );
    assert!(app.shows("侧栏"), "btn-toggle-sidebar shows visible label");
    assert!(app.shows("可访问性测试通知"), "toast visible");
    assert!(
        app.screen()
            .matches("role:button[关闭提示]")
            .expect("toast dismiss role+label"),
        "btn-dismiss-toast exposes button role and accessible label"
    );
    app.press("id:btn-dismiss-toast")
        .expect("dismiss toast via btn-dismiss-toast");
    advance(&mut app, 200);
    assert!(!app.shows("可访问性测试通知"), "toast dismissed");

    // 3. Settings view renders visible plain-Chinese labels across Connection and GitLab sections.
    app.press("id:nav-util-settings")
        .expect("switch to settings tab");
    advance(&mut app, 200);
    for expected_label in [
        "本地服务路径",
        "远程服务地址",
        "远程访问令牌",
        "自定义根证书路径（可选）",
    ] {
        assert!(
            app.shows(expected_label),
            "settings label `{expected_label}` must be visible"
        );
    }
    app.type_text("id:input-remote-url", "wss://example.internal/ws")
        .expect("type remote url");
    app.press("id:settings-nav-gitlab")
        .expect("switch to GitLab section");
    advance(&mut app, 150);
    for expected_label in ["GitLab 服务地址", "GitLab 个人访问令牌"] {
        assert!(
            app.shows(expected_label),
            "settings label `{expected_label}` must be visible"
        );
    }
    app.type_text("id:input-gl-token", "glpat-secret-value")
        .expect("type gitlab token");
    advance(&mut app, 100);
    assert!(
        app.shows("GitLab 个人访问令牌"),
        "masked GitLab token label remains visible while typing"
    );

    // 4. MR and Code views render inline labels with preserved test_ids.
    app.press("id:nav-util-mr").expect("switch to MR tab");
    advance(&mut app, 200);
    app.press("id:mr-provider-gitlab")
        .expect("switch to GitLab provider");
    advance(&mut app, 150);
    assert!(app.shows("项目"), "MR project inline label visible");
    assert!(app.shows("搜索项目"), "MR search inline label visible");
    app.type_text("id:input-mr-project", "group/repo")
        .expect("type MR project");
    app.type_text("id:input-mr-search", "workstation")
        .expect("type MR search");
    advance(&mut app, 100);

    app.press("id:nav-util-code").expect("switch to Code tab");
    advance(&mut app, 200);
    assert!(app.shows("工程根目录"), "Code root inline label visible");
    app.type_text("id:input-code-root", "/tmp")
        .expect("type code root");
    advance(&mut app, 100);

    // 5. Omni modal (Command Palette + Quick Dispatch) and New Task Composer render visible labels and icon_button close control.
    app.press("id:btn-omni").expect("open omni modal");
    advance(&mut app, 250);
    assert!(
        app.screen()
            .matches("role:button[关闭 ⌘K 命令面板]")
            .expect("palette close button role+label"),
        "modal_header close button exposes accessible label"
    );
    app.press("id:btn-omni-switch-dispatch")
        .expect("switch to quick dispatch mode");
    advance(&mut app, 150);
    assert!(app.shows("任务目标"), "omni goal label visible");
    assert!(app.shows("工程目录（可选）"), "omni cwd label visible");
    assert!(
        app.screen()
            .matches("role:button[关闭 ⌘K 快速派发]")
            .expect("omni close button role+label"),
        "modal_header close button exposes accessible label"
    );
    app.press("id:btn-close-omni")
        .expect("close omni via header icon_button");
    advance(&mut app, 250);
    assert!(!app.shows("⌘K 快速派发"), "omni modal closed");

    app.press("id:btn-new-task")
        .expect("open new task composer");
    advance(&mut app, 250);
    app.press("id:btn-composer-advanced")
        .expect("expand composer advanced options");
    advance(&mut app, 150);
    assert!(
        app.shows("自定义 ACP 命令（可选）"),
        "composer ACP command label visible"
    );
    app.press("id:toggle-launch-mobile")
        .expect("enable mobile verify in composer");
    advance(&mut app, 150);
    assert!(
        app.shows("断言文本"),
        "composer mobile assert inline label visible"
    );
    app.press("id:btn-close-composer")
        .expect("close composer via header icon_button");
    advance(&mut app, 250);

    // 6. Task workspace mobile verification inline screenshot & zoom modal both display captions.
    app.press("id:task-row-task_headless_1")
        .expect("select task row");
    advance(&mut app, 250);
    assert!(
        app.shows("补充指令或纠偏内容"),
        "steer input label visible in task workspace"
    );
    app.press("id:tab-verify").expect("open task verify tab");
    assert!(
        pump_until_banner(&mut app, "IOS · 通过 · 第 1/2 张截图 · 登录页断言通过"),
        "inline mobile screenshot caption must show platform, status, index, and summary; texts={:?}",
        app.screen().texts()
    );
    app.press("role:button[截图 2]")
        .expect("select second screenshot");
    assert!(
        pump_until_banner(&mut app, "IOS · 通过 · 第 2/2 张截图 · 登录页断言通过"),
        "inline caption updates screenshot index when switching screenshots"
    );
    app.press("id:btn-zoom-shot").expect("open shot zoom modal");
    advance(&mut app, 250);
    assert!(
        app.shows("IOS · 通过 · 第 2/2 张截图 · 登录页断言通过"),
        "zoomed mobile screenshot modal must display descriptive caption"
    );
    assert!(
        app.screen()
            .matches("role:button[关闭 验证截图放大]")
            .expect("shot zoom close button role+label"),
        "shot zoom modal close button exposes accessible label"
    );
    app.press("id:btn-close-shot-zoom")
        .expect("close shot zoom modal");
    advance(&mut app, 250);
}

#[test]
fn headless_ux_filter_parity_single_cta_and_board_empty_reset() {
    let (mut app, _calls, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "ux-filter-parity");
    assert!(
        pump_until_banner(&mut app, "无头驱动任务：支付幂等重构"),
        "mock task loaded"
    );

    // 1. Sidebar active filter includes waiting_gate task
    app.press("id:filter-task-active")
        .expect("filter sidebar to active");
    advance(&mut app, 150);
    assert!(
        app.shows("无头驱动任务：支付幂等重构"),
        "sidebar active filter must include waiting_gate task"
    );

    // 2. Switch to Board: single primary CTA (btn-board-new-task removed), board active filter also includes waiting_gate
    app.press("id:nav-util-board").expect("open board view");
    advance(&mut app, 200);
    assert!(
        app.press("id:btn-board-new-task").is_err(),
        "duplicate board primary New Task button must be removed"
    );
    app.press("id:board-filter-active")
        .expect("filter board to active");
    advance(&mut app, 150);
    assert!(
        app.shows("无头驱动任务：支付幂等重构"),
        "board active filter must include waiting_gate task for parity with sidebar"
    );

    // 3. Empty filter bucket shows guided empty state with reset action
    app.press("id:board-filter-failed")
        .expect("filter board to failed (empty)");
    advance(&mut app, 150);
    assert!(
        app.shows("当前筛选条件下没有匹配任务"),
        "empty board filter bucket must render structured empty state"
    );
    app.press("id:btn-board-reset-filter")
        .expect("reset board filter from empty state");
    advance(&mut app, 150);
    assert!(
        app.shows("无头驱动任务：支付幂等重构"),
        "resetting board filter restores visible tasks"
    );
}

#[test]
fn headless_ux_workspace_pause_two_step_cancel_and_single_harness_switch() {
    let (mut app, calls_log, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "ux-workspace-pause");
    assert!(
        pump_until_banner(&mut app, "无头驱动任务：支付幂等重构"),
        "mock task loaded"
    );

    // 1. Single inactive harness switch button (task uses omp-rpc -> only btn-switch-acp visible)
    assert!(
        app.shows("交给 ACP 续跑"),
        "inactive ACP harness switch button must be visible for omp-rpc task"
    );
    assert!(
        app.press("id:btn-switch-omp").is_err(),
        "active harness button btn-switch-omp must not be shown when already on omp-rpc"
    );

    // 2. Pause button invokes task.pause RPC
    calls_log.lock().unwrap().clear();
    app.press("id:btn-pause-task").expect("press pause button");
    let mut pause_called = false;
    for _ in 0..25 {
        advance(&mut app, 60);
        if calls_log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "task.pause")
        {
            pause_called = true;
            break;
        }
    }
    assert!(pause_called, "clicking 暂停 must issue task.pause RPC");

    // 3. Two-step cancel guard: first click opens confirmation modal without calling task.cancel
    calls_log.lock().unwrap().clear();
    app.press("id:btn-cancel-task")
        .expect("click cancel task first step");
    advance(&mut app, 150);
    assert!(
        app.screen()
            .matches("id:modal-cancel-confirm")
            .unwrap_or(false),
        "cancel confirmation modal must appear on first click"
    );
    assert!(
        !calls_log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "task.cancel"),
        "first click on 取消任务 must NOT immediately issue task.cancel"
    );

    // Dismiss closes confirmation modal without RPC
    app.press("id:btn-dismiss-cancel-task")
        .expect("dismiss cancel confirmation");
    advance(&mut app, 150);
    assert!(
        !app.screen()
            .matches("id:modal-cancel-confirm")
            .unwrap_or(false),
        "dismissing cancel must close confirmation modal"
    );

    // Confirm issues task.cancel RPC
    app.press("id:btn-cancel-task")
        .expect("click cancel task again");
    advance(&mut app, 150);
    app.press("id:btn-confirm-cancel-task")
        .expect("confirm cancel task");
    let mut cancel_called = false;
    for _ in 0..25 {
        advance(&mut app, 60);
        if calls_log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "task.cancel")
        {
            cancel_called = true;
            break;
        }
    }
    assert!(
        cancel_called,
        "confirming cancel modal must issue task.cancel RPC"
    );
}

#[test]
fn headless_ux_toast_non_overlapping_and_diff_file_list_toggle() {
    let (mut app, _calls, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "ux-toast-diff");
    assert!(
        pump_until_banner(&mut app, "无头驱动任务：支付幂等重构"),
        "mock task loaded"
    );

    // 1. Trigger toast via gate approval and verify steer send button remains unobstructed
    app.press("role:button[批准一次]")
        .expect("approve gate to show toast");
    assert!(
        pump_until_banner(&mut app, "门禁已裁决（批准一次）"),
        "toast overlay should appear at top-right"
    );
    app.type_text("id:input-steer", "Check toast does not block send")
        .expect("type steer while toast is visible");
    app.press("id:btn-send-steer")
        .expect("btn-send-steer must remain unobstructed while toast-overlay is visible");
    advance(&mut app, 150);

    // 2. Open Changes tab and toggle collapsible diff file list
    app.press("id:tab-changes").expect("open changes tab");
    advance(&mut app, 200);
    assert!(
        app.shows("隐藏文件"),
        "diff toolbar must show collapse file list button initially"
    );
    app.press("id:local-btn-toggle-diff-files")
        .expect("collapse diff file list");
    advance(&mut app, 150);
    assert!(
        app.shows("显示文件"),
        "diff toolbar toggle must switch label to 显示文件 when collapsed"
    );
    app.press("id:local-btn-toggle-diff-files")
        .expect("expand diff file list");
    advance(&mut app, 150);
    assert!(
        app.shows("隐藏文件"),
        "diff toolbar toggle must switch back to 隐藏文件 when expanded"
    );
}

struct FlakyTimelineTransport {
    fail_timeline: std::sync::atomic::AtomicBool,
    fail_overview: std::sync::atomic::AtomicBool,
}

impl RpcTransport for FlakyTimelineTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        match method {
            "workstation.overview" => {
                if self.fail_overview.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err(RpcError::new("E_DISCONNECTED", "connection lost"));
                }
                Ok(json!({
                    "missions": [{
                        "id": "task_flaky_1",
                        "title": "缓存任务：断连保留验证",
                        "objective": "验证断连后保留缓存任务",
                        "status": "running",
                        "mode": "autonomy",
                        "driverKind": "omp-rpc",
                        "autonomyProfile": "A2",
                        "spentUsd": 0.03,
                        "attempt": 1,
                        "maxAttempts": 4,
                        "pendingGates": 0
                    }],
                    "summary": { "running": 1, "waitingGate": 0, "done": 0, "failed": 0 }
                }))
            }
            "context.ledger" => Ok(json!({
                "mode": "autonomy",
                "task": {
                    "id": "task_flaky_1",
                    "title": "缓存任务：断连保留验证",
                    "status": "running",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "effectiveCwd": "/tmp",
                    "attempt": 1,
                    "maxAttempts": 4
                },
                "pendingGates": []
            })),
            "context.events" => {
                if self.fail_timeline.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err(RpcError::new("E_TIMEOUT", "simulated timeline timeout"));
                }
                Ok(json!({
                    "events": [{
                        "seq": 1,
                        "ts": "2026-04-01T00:00:01Z",
                        "type": "agent_message",
                        "payload": { "text": "重试后时间线加载成功" }
                    }],
                    "hasMoreBefore": false,
                    "oldestSeq": 1
                }))
            }
            _ => Ok(json!({})),
        }
    }
    fn is_connected(&self) -> bool {
        !self.fail_overview.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn kind_label(&self) -> String {
        "flaky-mock".to_string()
    }
    fn endpoint_label(&self) -> String {
        "mock://flaky".to_string()
    }
    fn close(&self) {}
}

struct FlakyFixture {
    transport: Arc<FlakyTimelineTransport>,
    paths: DesktopPaths,
}

#[component]
fn FlakyRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture = common::take_fixture::<FlakyFixture>();
    let st = Store::with_transport_and_paths(fixture.transport, fixture.paths);
    let tr2 = st.transport().expect("transport");
    st.start_engine_loops_with(tr2);
    app_shell(st)
}

#[test]
fn headless_ux_load_state_timeline_error_retry_and_cached_disconnect() {
    let paths = common::TestPathsGuard::new("flaky-timeline");
    let transport = Arc::new(FlakyTimelineTransport {
        fail_timeline: std::sync::atomic::AtomicBool::new(true),
        fail_overview: std::sync::atomic::AtomicBool::new(false),
    });
    let mut app = common::start_with_fixture(
        desktop_config::<FlakyRoot>(),
        FlakyFixture {
            transport: Arc::clone(&transport),
            paths: paths.paths(),
        },
    );

    // 1. Initial timeline failure renders inline error state with retry button
    assert!(
        pump_until_banner(&mut app, "加载执行时间线失败"),
        "failed task.timeline must render inline error state; texts={:?}",
        app.screen().texts()
    );
    transport
        .fail_timeline
        .store(false, std::sync::atomic::Ordering::SeqCst);
    app.press("id:btn-timeline-retry")
        .expect("click inline timeline retry button");
    assert!(
        pump_until_banner(&mut app, "重试后时间线加载成功"),
        "clicking btn-timeline-retry must recover and display timeline items"
    );

    // 2. Mid-session disconnect on overview refresh keeps cached mission visible while surfacing error
    transport
        .fail_overview
        .store(true, std::sync::atomic::Ordering::SeqCst);
    app.press("id:nav-util-board").expect("switch to board");
    advance(&mut app, 250);
    assert!(
        app.shows("缓存任务：断连保留验证"),
        "mid-session overview disconnect must preserve cached missions"
    );
    assert!(
        app.shows("本地服务未连接"),
        "mid-session overview disconnect must surface reconnect banner"
    );
    assert!(
        app.shows("错误详情：connection lost"),
        "mid-session overview disconnect must populate last_conn_error detail"
    );
}

#[test]
fn mr_diff_signals_refresh_filter_and_pool_devices_preview_reactivity() {
    struct MrMobileTransport {
        calls: Arc<Mutex<Vec<(String, Value)>>>,
    }

    impl RpcTransport for MrMobileTransport {
        fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_string(), params.clone()));
            match method {
                "workstation.overview" => Ok(json!({
                    "attention": {"total": 0, "items": []},
                    "missions": [],
                    "openGates": [],
                    "stats": {"activeTasks": 0, "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
                })),
                "gitlab.getConfig" => Ok(json!({
                    "baseUrl": "https://gitlab.example.com",
                    "hasToken": true,
                    "tokenSource": "env"
                })),
                "gitlab.listMrs" => {
                    let state = params["state"].as_str().unwrap_or("opened");
                    if state == "merged" {
                        Ok(json!({
                            "mrs": [{
                                "iid": 201,
                                "title": "Merged MR 201",
                                "state": "merged",
                                "draft": false,
                                "sourceBranch": "feat/merged",
                                "targetBranch": "main",
                                "webUrl": "https://gitlab.example.com/p/-/merge_requests/201",
                                "description": "Merged description"
                            }]
                        }))
                    } else {
                        Ok(json!({
                            "mrs": [
                                {
                                    "iid": 101,
                                    "title": "First Open MR 101",
                                    "state": "opened",
                                    "draft": false,
                                    "sourceBranch": "feat/101",
                                    "targetBranch": "main",
                                    "webUrl": "https://gitlab.example.com/p/-/merge_requests/101",
                                    "description": "MR 101 body"
                                },
                                {
                                    "iid": 102,
                                    "title": "Second Open MR 102",
                                    "state": "opened",
                                    "draft": false,
                                    "sourceBranch": "feat/102",
                                    "targetBranch": "main",
                                    "webUrl": "https://gitlab.example.com/p/-/merge_requests/102",
                                    "description": "MR 102 body"
                                }
                            ]
                        }))
                    }
                }
                "gitlab.getMr" => {
                    let iid = params["iid"].as_i64().unwrap_or(101);
                    Ok(json!({
                        "iid": iid,
                        "title": format!("MR Detail !{iid}"),
                        "state": if iid == 201 { "merged" } else { "opened" },
                        "draft": false,
                        "sourceBranch": format!("feat/{iid}"),
                        "targetBranch": "main",
                        "webUrl": format!("https://gitlab.example.com/p/-/merge_requests/{iid}"),
                        "description": format!("Detail for MR {iid}")
                    }))
                }
                "gitlab.getMrDiff" => {
                    let iid = params["iid"].as_i64().unwrap_or(101);
                    Ok(json!({
                        "files": [{
                            "path": format!("src/mr_{iid}.rs"),
                            "status": "M",
                            "oldContent": "fn old() {}\n",
                            "newContent": "fn new_a() {}\nfn new_b() {}\nfn new_c() {}\n",
                            "additions": 3,
                            "deletions": 1,
                            "binary": false,
                            "staged": false,
                            "unstaged": true
                        }],
                        "count": 1,
                        "patch": format!(
                            "diff --git a/src/mr_{iid}.rs b/src/mr_{iid}.rs\n--- a/src/mr_{iid}.rs\n+++ b/src/mr_{iid}.rs\n@@ -1 +1,3 @@\n-fn old() {{}}\n+fn new_a() {{}}\n+fn new_b() {{}}\n+fn new_c() {{}}\n"
                        ),
                        "summary": {"files": 1, "additions": 3, "deletions": 1, "truncated": false}
                    }))
                }
                "mobile.devices" => Ok(json!({"devices": []})),
                "mobile.runs" => {
                    if params.get("taskId").is_some() {
                        Ok(json!({"runs": []}))
                    } else {
                        Ok(json!({
                            "runs": [{
                                "id": "mrun_pool_global_1",
                                "taskId": "",
                                "platform": "android",
                                "deviceId": "emu-5554",
                                "status": "passed",
                                "passed": true,
                                "summary": "全局池设备验证通过",
                                "steps": [],
                                "screenshots": ["/tmp/pool-shot-1.png", "/tmp/pool-shot-2.png"],
                                "durationMs": 850,
                                "createdAt": 2000
                            }]
                        }))
                    }
                }
                "mobile.artifact" => {
                    let path = params["path"].as_str().unwrap_or("/tmp/pool-shot-1.png");
                    // Two distinct valid 1x1 PNG payloads so SHA-256 produces distinct URIs
                    let b64 = if path.ends_with("pool-shot-2.png") {
                        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
                    } else {
                        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                    };
                    Ok(json!({ "path": path, "base64": b64 }))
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
            "mock://mr-mobile".to_string()
        }
        fn close(&self) {}
    }

    struct MrMobileFixture {
        calls: CallLog,
        paths: DesktopPaths,
    }

    #[component]
    fn MrMobileRoot() -> impl IntoElement {
        theme::apply_active_theme();
        let fixture = common::take_fixture::<MrMobileFixture>();
        let tr = Arc::new(MrMobileTransport {
            calls: fixture.calls,
        });
        let st = Store::with_transport_and_paths(tr, fixture.paths);
        let t = st.transport().expect("transport");
        st.start_engine_loops_with(t);
        app_shell(st)
    }

    let paths = common::TestPathsGuard::new("mr-mobile");
    let calls: CallLog = Arc::new(Mutex::new(Vec::new()));

    let cfg = EngineConfig {
        viewport: Size::new(px(1440.0), px(900.0)),
        clock: Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        ..EngineConfig::new(Root::new::<MrMobileRoot>(|| ()))
    };

    let mut app = common::start_with_fixture(
        cfg,
        MrMobileFixture {
            calls: Arc::clone(&calls),
            paths: paths.paths(),
        },
    );
    advance(&mut app, 300);

    app.press("id:nav-util-mr").expect("switch to MR tab");
    advance(&mut app, 250);
    app.press("id:mr-provider-gitlab")
        .expect("switch to GitLab provider");
    advance(&mut app, 150);

    // 1. Clicking state filter with empty project ID updates filter without triggering RPC or warning.
    calls.lock().unwrap().clear();
    app.press("id:mr-state-merged")
        .expect("click merged state pill with empty project");
    advance(&mut app, 200);
    let list_calls_empty = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "gitlab.listMrs")
        .count();
    assert_eq!(
        list_calls_empty, 0,
        "state filter pill must not call gitlab.listMrs when mr_project_id is empty"
    );
    app.press("id:mr-state-opened")
        .expect("switch filter back to opened");
    advance(&mut app, 150);

    // 2. Enter project ID and load MRs.
    app.type_text("id:input-mr-project", "42")
        .expect("type project ID");
    advance(&mut app, 100);
    app.press("id:btn-load-mrs").expect("load MRs");
    assert!(
        pump_until_banner(&mut app, "Second Open MR 102"),
        "MR list should populate; texts={:?}",
        app.screen().texts()
    );

    // 3. Select MR !102, verify summary & full-patch signal populated.
    app.press("text:Second Open MR 102").expect("select MR 102");
    assert!(
        pump_until_banner(&mut app, "MR Detail !102"),
        "MR !102 detail should load"
    );
    assert!(
        pump_until_banner(&mut app, "+3   -1"),
        "MR diff summary should show +3   -1; texts={:?}",
        app.screen().texts()
    );
    app.press("id:mr-diff-all")
        .expect("switch MR diff to full-patch mode");
    advance(&mut app, 250);
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("fn new_a()") || t.contains("mr_102.rs")),
        "full-patch MR diff mode should render unified patch content; texts={:?}",
        app.screen().texts()
    );

    // 4. Refresh diff button refreshes active MR !102 without calling gitlab.listMrs.
    calls.lock().unwrap().clear();
    app.press("id:mr-btn-refresh-diff")
        .expect("click MR diff refresh");
    advance(&mut app, 250);
    {
        let logged = calls.lock().unwrap();
        assert_eq!(
            logged.iter().filter(|(m, _)| m == "gitlab.listMrs").count(),
            0,
            "MR diff refresh should call select_mr, not load_gitlab_mrs"
        );
        assert!(
            logged
                .iter()
                .any(|(m, p)| m == "gitlab.getMrDiff" && p["iid"] == 102),
            "MR diff refresh should re-fetch diff for active MR !102; calls={:?}",
            *logged
        );
    }

    // 5. Reloading MR list preserves active selection (!102) when it remains in the list.
    calls.lock().unwrap().clear();
    app.press("id:btn-load-mrs").expect("reload MRs");
    advance(&mut app, 300);
    {
        let logged = calls.lock().unwrap();
        assert!(
            logged
                .iter()
                .any(|(m, p)| m == "gitlab.getMrDiff" && p["iid"] == 102),
            "load_gitlab_mrs should preserve active MR !102 when still present; calls={:?}",
            *logged
        );
        assert!(
            !logged
                .iter()
                .any(|(m, p)| m == "gitlab.getMrDiff" && p["iid"] == 101),
            "load_gitlab_mrs must not reset selection back to first MR !101; calls={:?}",
            *logged
        );
    }

    // 6. Clicking state filter pill with non-empty project ID reloads MRs with new state.
    calls.lock().unwrap().clear();
    app.press("id:mr-state-merged")
        .expect("click merged state pill with project ID set");
    assert!(
        pump_until_banner(&mut app, "Merged MR 201"),
        "clicking state filter pill should reload merged MRs; texts={:?}",
        app.screen().texts()
    );

    // 7. Pool Devices tab (from_all = true) displays global run screenshot chips and updates preview reactively.
    // Clear calls before switching to Pool because load_recent_mobile_runs eagerly reconciles
    // and caches the first screenshot in shot_path_cache, so re-clicking the already-selected run
    // hits memory cache with zero redundant RPCs.
    calls.lock().unwrap().clear();
    app.press("id:nav-util-pool").expect("switch to Pool tab");
    advance(&mut app, 200);
    app.press("id:pool-sub-devices")
        .expect("switch to Pool Devices subtab");
    assert!(
        pump_until_banner(&mut app, "全局池设备验证通过"),
        "Pool Devices should show global run; texts={:?}",
        app.screen().texts()
    );
    app.press("text:全局池设备验证通过")
        .expect("select global mobile run");
    assert!(
        pump_until_banner(
            &mut app,
            "ANDROID · 通过 · 第 1/2 张截图 · 全局池设备验证通过"
        ),
        "Pool Devices inline caption should render for shot 1; texts={:?}",
        app.screen().texts()
    );
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "mobile.artifact" && p["path"] == "/tmp/pool-shot-1.png"),
        "selecting global run should fetch first screenshot artifact"
    );

    app.press("role:button[截图 2]")
        .expect("click second screenshot chip from global run");
    assert!(
        pump_until_banner(
            &mut app,
            "ANDROID · 通过 · 第 2/2 张截图 · 全局池设备验证通过"
        ),
        "Pool Devices inline caption should update for shot 2; texts={:?}",
        app.screen().texts()
    );
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "mobile.artifact" && p["path"] == "/tmp/pool-shot-2.png"),
        "clicking second screenshot chip in Pool Devices must fetch second screenshot artifact"
    );
}

#[test]
fn terminal_panel_displays_real_cwd_and_spawn_error_recovery_banner() {
    struct TermPanelFixture {
        cwd: String,
        paths: DesktopPaths,
    }

    #[component]
    fn TermPanelRoot() -> impl IntoElement {
        theme::apply_active_theme();
        let fixture = common::take_fixture::<TermPanelFixture>();
        let mock = Arc::new(MockTransport {
            calls: Arc::new(Mutex::new(Vec::new())),
        });
        let st = Store::with_transport_and_paths(mock, fixture.paths);
        workstation_desktop::views::terminal_view::terminal_panel(st, Some(fixture.cwd), false)
    }

    let paths = common::TestPathsGuard::new("term-missing-cwd");
    let missing_cwd = format!("/tmp/workstation-missing-term-cwd-{}", std::process::id());

    let cfg = EngineConfig {
        viewport: Size::new(px(1200.0), px(720.0)),
        clock: Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        ..EngineConfig::new(Root::new::<TermPanelRoot>(|| ()))
    };

    let mut app = common::start_with_fixture(
        cfg,
        TermPanelFixture {
            cwd: missing_cwd.clone(),
            paths: paths.paths(),
        },
    );
    advance(&mut app, 250);

    assert!(
        app.shows(&missing_cwd),
        "terminal header must display real cwd instead of placeholder; texts={:?}",
        app.screen().texts()
    );
    assert!(
        !app.shows("当前任务工作目录 / HOME"),
        "terminal header must not display literal placeholder string"
    );
    assert!(
        app.shows("启动失败"),
        "terminal status badge should show spawn failure state; texts={:?}",
        app.screen().texts()
    );
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("启动 Shell 失败")),
        "terminal should show inline recovery banner on spawn failure; texts={:?}",
        app.screen().texts()
    );
    assert!(
        app.screen()
            .matches("id:btn-term-banner-restart")
            .expect("banner restart button present"),
        "recovery banner should expose Restart Shell button"
    );
}

#[test]
fn identical_polls_skip_downstream_effects_and_fallback_poll_backs_off() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use workstation_desktop::state::{
        FALLBACK_POLL_INTERVAL_MS, HEALTHY_PUSH_POLL_INTERVAL_MS, LoadState, now_ms,
    };

    struct ConfigurablePollTransport {
        calls: Mutex<Vec<String>>,
        overview_status: Mutex<String>,
        mission_status: Mutex<String>,
        turn_in_flight: AtomicBool,
        fail_bridge_sub: AtomicBool,
        fail_hub_sub: AtomicBool,
    }

    impl ConfigurablePollTransport {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                overview_status: Mutex::new("running".to_string()),
                mission_status: Mutex::new("running".to_string()),
                turn_in_flight: AtomicBool::new(false),
                fail_bridge_sub: AtomicBool::new(false),
                fail_hub_sub: AtomicBool::new(false),
            }
        }

        fn call_count(&self, method: &str) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|m| m.as_str() == method)
                .count()
        }

        fn clear_calls(&self) {
            self.calls.lock().unwrap().clear();
        }
    }

    impl RpcTransport for ConfigurablePollTransport {
        fn call(
            &self,
            method: &str,
            _params: Value,
            _timeout: Duration,
        ) -> Result<Value, RpcError> {
            self.calls.lock().unwrap().push(method.to_string());
            match method {
                "workstation.overview" => {
                    let st = self.overview_status.lock().unwrap().clone();
                    Ok(json!({
                        "attention": {"total": 0, "items": []},
                        "missions": [{
                            "id": "task_poll_1",
                            "title": "Poll regression task",
                            "objective": "Verify equality guards and push-aware polling",
                            "status": st,
                            "mode": "autonomy",
                            "driverKind": "omp-rpc",
                            "autonomyProfile": "A2",
                            "spentUsd": 0.1,
                            "attempt": 1,
                            "maxAttempts": 4,
                            "updatedAt": 1000,
                            "cwd": "/tmp",
                            "effectiveCwd": "/tmp",
                            "phaseText": "working"
                        }],
                        "openGates": [],
                        "stats": {"activeTasks": 1, "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
                    }))
                }
                "workstation.mission" => {
                    let st = self.mission_status.lock().unwrap().clone();
                    let in_flight = self.turn_in_flight.load(Ordering::SeqCst);
                    Ok(json!({
                        "task": {
                            "id": "task_poll_1",
                            "title": "Poll regression task",
                            "objective": "Verify equality guards and push-aware polling",
                            "status": st,
                            "mode": "autonomy",
                            "driverKind": "omp-rpc",
                            "autonomyProfile": "A2",
                            "cwd": "/tmp",
                            "effectiveCwd": "/tmp",
                            "isolationMode": "in-place",
                            "workspaceMode": "git",
                            "verifyCommands": [],
                            "protectedPaths": [],
                            "spentUsd": 0.1,
                            "attempt": 1,
                            "maxAttempts": 4,
                            "lastSeq": 0,
                            "createdAt": 900,
                            "updatedAt": 1000,
                            "failureSig": "",
                            "repeatFailCount": 0
                        },
                        "mode": "autonomy",
                        "phaseText": "working",
                        "isGitRepo": true,
                        "steerQueue": {"queuedCount": 0, "turnInFlight": in_flight},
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
                "context.events" => Ok(json!({"events": []})),
                "bridge.subscribe" => {
                    if self.fail_bridge_sub.load(Ordering::SeqCst) {
                        Err(RpcError::new("SUB_FAIL", "bridge.subscribe failed"))
                    } else {
                        Ok(json!({"ok": true}))
                    }
                }
                "live.subscribe" => {
                    if self.fail_hub_sub.load(Ordering::SeqCst) {
                        Err(RpcError::new("SUB_FAIL", "live.subscribe failed"))
                    } else {
                        Ok(json!({"ok": true}))
                    }
                }
                _ => Ok(json!({})),
            }
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn kind_label(&self) -> String {
            "configurable-poll".to_string()
        }
        fn endpoint_label(&self) -> String {
            "mock://configurable-poll".to_string()
        }
        fn close(&self) {}
    }

    #[derive(Default)]
    struct PollCounters {
        ov_fires: AtomicUsize,
        ov_state_fires: AtomicUsize,
        ledger_fires: AtomicUsize,
        ledger_state_fires: AtomicUsize,
        mobile_fires: AtomicUsize,
        mobile_state_fires: AtomicUsize,
    }

    type PollAction = Box<dyn FnOnce(&Store) + Send + 'static>;

    struct PollFixture {
        transport: Arc<ConfigurablePollTransport>,
        counters: Arc<PollCounters>,
        action: Arc<Mutex<Option<PollAction>>>,
        paths: DesktopPaths,
    }

    let paths = common::TestPathsGuard::new("poll-regression");
    let transport = Arc::new(ConfigurablePollTransport::new());
    let counters = Arc::new(PollCounters::default());
    let action_slot: Arc<Mutex<Option<PollAction>>> = Arc::new(Mutex::new(None));

    #[component]
    fn PollRegressionRoot() -> impl IntoElement {
        theme::apply_active_theme();
        let fixture = common::take_fixture::<PollFixture>();
        let st = Store::with_transport_and_paths(fixture.transport, fixture.paths);
        let c1 = Arc::clone(&fixture.counters);
        let c2 = Arc::clone(&fixture.counters);
        let c3 = Arc::clone(&fixture.counters);
        let c4 = Arc::clone(&fixture.counters);
        let c5 = Arc::clone(&fixture.counters);
        let c6 = Arc::clone(&fixture.counters);

        let s1 = st.clone();
        effect(move || {
            let _ = s1.overview().get();
            c1.ov_fires.fetch_add(1, Ordering::SeqCst);
        });
        let s2 = st.clone();
        effect(move || {
            let _ = s2.overview_state().get();
            c2.ov_state_fires.fetch_add(1, Ordering::SeqCst);
        });
        let s3 = st.clone();
        effect(move || {
            let _ = s3.ledger().get();
            c3.ledger_fires.fetch_add(1, Ordering::SeqCst);
        });
        let s4 = st.clone();
        effect(move || {
            let _ = s4.ledger_state().get();
            c4.ledger_state_fires.fetch_add(1, Ordering::SeqCst);
        });
        let s5 = st.clone();
        effect(move || {
            let _ = s5.mobile_runs().get();
            c5.mobile_fires.fetch_add(1, Ordering::SeqCst);
        });
        let s6 = st.clone();
        effect(move || {
            let _ = s6.mobile_runs_state().get();
            c6.mobile_state_fires.fetch_add(1, Ordering::SeqCst);
        });

        let st_act = st.clone();
        let action = fixture.action;
        view()
            .w_full()
            .h_full()
            .flex_col()
            .child(
                nsh_base::button()
                    .test_id("btn-poll-reg-action")
                    .on_press(move || {
                        if let Some(act) = action.lock().unwrap().take() {
                            act(&st_act);
                        }
                    })
                    .child(text("poll-act")),
            )
            .child(app_shell(st))
    }

    let action_for_runner = Arc::clone(&action_slot);
    let run_on_poll = move |app: &mut Headless, f: Box<dyn FnOnce(&Store) + Send + 'static>| {
        *action_for_runner.lock().unwrap() = Some(f);
        app.press("id:btn-poll-reg-action")
            .expect("press poll regression action");
        app.settle();
    };

    let pump_async = |app: &mut Headless| {
        for _ in 0..8 {
            app.run_for(Duration::from_millis(40)).ok();
            app.settle();
            std::thread::sleep(Duration::from_millis(12));
        }
    };

    let mut cfg = EngineConfig::new(Root::of::<PollRegressionRoot>());
    cfg.viewport = Size::new(px(1200.0), px(760.0));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut app = common::start_with_fixture(
        cfg,
        PollFixture {
            transport: Arc::clone(&transport),
            counters: Arc::clone(&counters),
            action: Arc::clone(&action_slot),
            paths: paths.paths(),
        },
    );

    // 1. Initial load & push subscription setup.
    run_on_poll(
        &mut app,
        Box::new(|st| {
            st.set_connection_for_test(None, Some(true), None);
            st.set_tab("task");
            st.set_selected_id_for_test("task_poll_1");
            st.infra
                .features
                .dirty
                .overview
                .store(false, Ordering::SeqCst);
            st.infra
                .features
                .dirty
                .mission
                .store(false, Ordering::SeqCst);
            st.infra
                .features
                .dirty
                .timeline
                .store(false, Ordering::SeqCst);
            st.subscribe_streams_if_needed();
            st.refresh_overview();
            st.refresh_ledger();
        }),
    );
    pump_async(&mut app);

    let ov_arc_slot: Arc<Mutex<Option<Arc<workstation_desktop::types::Overview>>>> =
        Arc::new(Mutex::new(None));
    let ledger_arc_slot: Arc<Mutex<Option<Arc<workstation_desktop::types::Mission>>>> =
        Arc::new(Mutex::new(None));
    let ov_s = ov_arc_slot.clone();
    let l_s = ledger_arc_slot.clone();
    run_on_poll(
        &mut app,
        Box::new(move |st| {
            assert_eq!(st.overview_state().get_untracked(), LoadState::Ready(()));
            assert_eq!(st.ledger_state().get_untracked(), LoadState::Ready(()));
            assert!(
                st.push_streams_healthy(),
                "both domain and hub push streams should be healthy after subscribe"
            );
            assert_eq!(
                st.poll_fallback_interval_ms(),
                HEALTHY_PUSH_POLL_INTERVAL_MS
            );
            *ov_s.lock().unwrap() = Some(st.overview().get_untracked());
            *l_s.lock().unwrap() = Some(st.ledger().get_untracked());
        }),
    );

    // 2. Identical overview and mission responses must not re-trigger downstream effects.
    let base_ov = counters.ov_fires.load(Ordering::SeqCst);
    let base_ovs = counters.ov_state_fires.load(Ordering::SeqCst);
    let base_l = counters.ledger_fires.load(Ordering::SeqCst);
    let base_ls = counters.ledger_state_fires.load(Ordering::SeqCst);
    let base_m = counters.mobile_fires.load(Ordering::SeqCst);
    let base_ms = counters.mobile_state_fires.load(Ordering::SeqCst);

    for _ in 0..3 {
        run_on_poll(
            &mut app,
            Box::new(|st| {
                st.refresh_overview();
                st.refresh_ledger();
            }),
        );
        pump_async(&mut app);
    }

    let ov_arc = ov_arc_slot.lock().unwrap().clone().unwrap();
    let ledger_arc = ledger_arc_slot.lock().unwrap().clone().unwrap();
    run_on_poll(
        &mut app,
        Box::new(move |st| {
            assert!(Arc::ptr_eq(&st.overview().get_untracked(), &ov_arc));
            assert!(Arc::ptr_eq(&st.ledger().get_untracked(), &ledger_arc));
        }),
    );
    assert_eq!(counters.ov_fires.load(Ordering::SeqCst), base_ov);
    assert_eq!(counters.ov_state_fires.load(Ordering::SeqCst), base_ovs);
    assert_eq!(counters.ledger_fires.load(Ordering::SeqCst), base_l);
    assert_eq!(counters.ledger_state_fires.load(Ordering::SeqCst), base_ls);
    assert_eq!(counters.mobile_fires.load(Ordering::SeqCst), base_m);
    assert_eq!(counters.mobile_state_fires.load(Ordering::SeqCst), base_ms);

    // 3. While push streams are healthy, a 4s elapsed window must NOT trigger fallback poll.
    transport.clear_calls();
    run_on_poll(
        &mut app,
        Box::new(|st| {
            st.infra
                .transport
                .push
                .last_poll_ms
                .store(now_ms().saturating_sub(4_000), Ordering::SeqCst);
            st.tick_poll_fallback();
        }),
    );
    pump_async(&mut app);
    assert_eq!(
        transport.call_count("workstation.overview"),
        0,
        "healthy push streams should suppress 3s fallback overview poll"
    );
    assert_eq!(
        transport.call_count("workstation.mission"),
        0,
        "healthy push streams should suppress 3s fallback mission poll"
    );

    // 4. Once the 20s safety-net interval elapses, active task polls both overview and mission.
    run_on_poll(
        &mut app,
        Box::new(|st| {
            st.infra.transport.push.last_poll_ms.store(
                now_ms().saturating_sub(HEALTHY_PUSH_POLL_INTERVAL_MS + 1_000),
                Ordering::SeqCst,
            );
            st.tick_poll_fallback();
        }),
    );
    pump_async(&mut app);
    assert_eq!(transport.call_count("workstation.overview"), 1);
    assert_eq!(transport.call_count("workstation.mission"), 1);

    // 5. Transition task to terminal status ("done", turn_in_flight = false):
    //    changed payload MUST trigger overview + ledger effects once, then fallback poll skips mission.
    *transport.overview_status.lock().unwrap() = "done".to_string();
    *transport.mission_status.lock().unwrap() = "done".to_string();
    transport.turn_in_flight.store(false, Ordering::SeqCst);
    run_on_poll(
        &mut app,
        Box::new(|st| {
            st.refresh_overview();
            st.refresh_ledger();
        }),
    );
    pump_async(&mut app);
    assert_eq!(counters.ov_fires.load(Ordering::SeqCst), base_ov + 1);
    assert_eq!(counters.ledger_fires.load(Ordering::SeqCst), base_l + 1);

    transport.clear_calls();
    run_on_poll(
        &mut app,
        Box::new(|st| {
            st.infra.transport.push.last_poll_ms.store(
                now_ms().saturating_sub(HEALTHY_PUSH_POLL_INTERVAL_MS + 1_000),
                Ordering::SeqCst,
            );
            st.tick_poll_fallback();
        }),
    );
    pump_async(&mut app);
    assert_eq!(
        transport.call_count("workstation.overview"),
        1,
        "safety-net overview poll should still run"
    );
    assert_eq!(
        transport.call_count("workstation.mission"),
        0,
        "terminal task with no in-flight turn must skip fallback ledger poll"
    );

    // 6. If a terminal task still has an in-flight turn, fallback poll must NOT skip ledger.
    transport.turn_in_flight.store(true, Ordering::SeqCst);
    run_on_poll(
        &mut app,
        Box::new(|st| {
            st.refresh_ledger();
        }),
    );
    pump_async(&mut app);
    transport.clear_calls();
    run_on_poll(
        &mut app,
        Box::new(|st| {
            st.infra.transport.push.last_poll_ms.store(
                now_ms().saturating_sub(HEALTHY_PUSH_POLL_INTERVAL_MS + 1_000),
                Ordering::SeqCst,
            );
            st.tick_poll_fallback();
        }),
    );
    pump_async(&mut app);
    assert_eq!(
        transport.call_count("workstation.mission"),
        1,
        "in-flight turn must keep fallback ledger polling active"
    );

    // 7. When push subscription fails on reconnect, fallback cadence reverts to 3,000 ms.
    transport.fail_bridge_sub.store(true, Ordering::SeqCst);
    run_on_poll(
        &mut app,
        Box::new(|st| {
            st.infra
                .transport
                .push_tx
                .send(("workstation_nsh_open".to_string(), json!({})))
                .unwrap();
            st.tick_pushes();
        }),
    );
    pump_async(&mut app);

    transport.clear_calls();
    run_on_poll(
        &mut app,
        Box::new(|st| {
            assert!(
                !st.push_streams_healthy(),
                "failed bridge.subscribe must mark push streams unhealthy"
            );
            assert_eq!(st.poll_fallback_interval_ms(), FALLBACK_POLL_INTERVAL_MS);
            st.infra
                .features
                .dirty
                .overview
                .store(false, Ordering::SeqCst);
            st.infra
                .features
                .dirty
                .mission
                .store(false, Ordering::SeqCst);
            st.infra
                .features
                .dirty
                .timeline
                .store(false, Ordering::SeqCst);
            st.infra.transport.push.last_poll_ms.store(
                now_ms().saturating_sub(FALLBACK_POLL_INTERVAL_MS + 500),
                Ordering::SeqCst,
            );
            st.tick_poll_fallback();
        }),
    );
    pump_async(&mut app);
    assert_eq!(
        transport.call_count("workstation.overview"),
        1,
        "unhealthy push streams must restore 3s fallback polling cadence"
    );
}

#[test]
fn terminal_panel_runs_event_driven_shell_and_restarts_without_blocking() {
    #[component]
    fn LiveTermPanelRoot() -> impl IntoElement {
        theme::apply_active_theme();
        let fixture = common::take_fixture::<MockFixture>();
        let mock = Arc::new(MockTransport {
            calls: fixture.calls,
        });
        let st = Store::with_transport_and_paths(mock, fixture.paths);
        workstation_desktop::views::terminal_view::terminal_panel(
            st,
            Some("/tmp".to_string()),
            false,
        )
    }

    let cfg = EngineConfig {
        viewport: Size::new(px(1200.0), px(720.0)),
        clock: Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        ..EngineConfig::new(Root::new::<LiveTermPanelRoot>(|| ()))
    };

    let (mut app, _calls, _paths) = start_mock_root::<LiveTermPanelRoot>(cfg, "live-term-panel");
    advance(&mut app, 100);

    assert!(
        app.shows("运行中"),
        "live terminal panel should show Running badge; texts={:?}",
        app.screen().texts()
    );

    let restart_start = std::time::Instant::now();
    app.press("id:btn-term-restart")
        .expect("press restart shell button");
    let restart_elapsed = restart_start.elapsed();
    assert!(
        restart_elapsed < Duration::from_millis(250),
        "restart button handler should not stall UI thread; took {restart_elapsed:?}"
    );
    advance(&mut app, 100);
    assert!(
        app.shows("运行中"),
        "terminal panel should remain Running after restart; texts={:?}",
        app.screen().texts()
    );
}

#[test]
fn headless_command_palette_shortcuts_and_cheatsheet() {
    let (mut app, _calls_log, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "command-palette-shortcuts");
    advance(&mut app, 300);

    // 1. Open Command Palette via mod+k, verify grouped sections (Actions, Views, Tasks)
    app.press_key("mod+k").expect("open palette with mod+k");
    advance(&mut app, 250);
    assert!(app.shows("⌘K 命令面板"), "command palette header visible");
    assert!(app.shows("快捷操作"), "Actions section visible");
    assert!(app.shows("视图切换"), "Views section visible");
    assert!(app.shows("任务"), "Tasks section visible");

    // 2. Typing a query prefills quick-dispatch fallback and switching mode preserves it
    app.type_text("id:input-omni-goal", "fix-oauth-timeout")
        .expect("type query into palette");
    advance(&mut app, 100);
    app.press("id:btn-omni-switch-dispatch")
        .expect("enter quick dispatch from palette");
    advance(&mut app, 150);
    assert!(app.shows("⌘K 快速派发"), "quick dispatch header visible");
    assert_eq!(
        app.screen()
            .input_field_text("id:input-omni-goal")
            .expect("read prefilled omni goal"),
        Some("fix-oauth-timeout"),
        "quick dispatch must prefill the palette query"
    );

    // Escape in quick dispatch returns to command palette, second Escape closes palette
    app.press_key("escape")
        .expect("escape back to command palette");
    advance(&mut app, 150);
    assert!(
        app.shows("⌘K 命令面板"),
        "first Escape returns from quick dispatch to command palette"
    );
    app.press_key("escape").expect("escape closes palette");
    advance(&mut app, 250);
    assert!(
        !app.shows("⌘K 命令面板"),
        "second Escape closes command palette"
    );

    // 3. Open Shortcuts Cheatsheet via mod+/ and dismiss with Escape
    app.press_key("mod+/")
        .expect("open shortcuts cheatsheet via mod+/");
    advance(&mut app, 250);
    assert!(
        app.shows("键盘快捷键速查表"),
        "shortcuts cheatsheet modal visible"
    );
    app.press_key("escape")
        .expect("dismiss shortcuts cheatsheet with Escape");
    advance(&mut app, 250);
    assert!(
        !app.shows("键盘快捷键速查表"),
        "shortcuts cheatsheet closed on Escape"
    );

    // 4. Open Settings via mod+, switch to Appearance & Shortcuts section, and verify the shortcuts button opens the cheatsheet
    app.press_key("mod+,").expect("open settings via mod+,");
    advance(&mut app, 250);
    app.press("id:settings-nav-appearance")
        .expect("select appearance settings section");
    advance(&mut app, 200);
    assert!(
        app.shows("查看快捷键速查表 (?)"),
        "settings view exposes shortcuts cheatsheet trigger"
    );
    app.press("id:btn-open-shortcuts")
        .expect("open cheatsheet from settings");
    advance(&mut app, 250);
    assert!(
        app.shows("键盘快捷键速查表"),
        "cheatsheet opens from settings button"
    );
    app.press_key("escape").expect("close cheatsheet");
    advance(&mut app, 200);
}

#[test]
fn headless_multimodal_composer_attachments_and_mentions() {
    let (mut app, calls_log, _paths) =
        start_mock_root::<MockRoot>(desktop_config::<MockRoot>(), "multimodal-attachments");

    assert!(
        pump_until(&mut app, Duration::from_secs(3), |a| {
            a.shows("无头驱动任务：支付幂等重构")
        }),
        "mock mission loaded"
    );

    // 1. Steer composer: @ mention picker, attach diff, remove chip, submit prompt.submit with attachments
    app.press("id:btn-mention-steer")
        .expect("open steer mention picker");
    assert!(
        pump_until(&mut app, Duration::from_secs(3), |a| {
            a.shows("当前全部 Diff") && a.shows("src/pay.rs")
        }),
        "steer mention picker should list repo files / diffs; texts={:?}",
        app.screen().texts()
    );
    app.press("id:mention-item-steer-file-src-pay-rs")
        .expect("select src/pay.rs mention candidate");
    advance(&mut app, 200);
    assert!(
        app.shows("已附加 1/8"),
        "steer composer should show 1 attachment chip; texts={:?}",
        app.screen().texts()
    );

    app.press("id:btn-remove-att-steer")
        .expect("remove first steer attachment chip");
    advance(&mut app, 200);
    assert!(
        !app.shows("已附加 1/8"),
        "removing chip should clear attachment count"
    );

    app.press("id:btn-attach-diff-steer")
        .expect("attach diff in steer composer");
    advance(&mut app, 200);
    app.type_text("id:input-steer", "请结合当前 diff 修复重试问题")
        .expect("type steer text");
    app.press("id:btn-send-steer")
        .expect("submit steer with attachment");

    assert!(
        pump_until(&mut app, Duration::from_secs(3), |_| {
            calls_log.lock().unwrap().iter().any(|(m, p)| {
                m == "prompt.submit"
                    && p.get("attachments")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
            })
        }),
        "prompt.submit RPC must carry attachments array; calls={:?}",
        calls_log.lock().unwrap()
    );

    // 2. New task composer: attach diff + mention picker + launch with attachments
    calls_log.lock().unwrap().clear();
    app.press("id:btn-new-task").expect("open new task modal");
    advance(&mut app, 300);
    assert!(app.shows("新建 Super-agent 任务"), "new task modal visible");
    app.press("id:btn-attach-diff-launch")
        .expect("attach diff in new task composer");
    advance(&mut app, 200);
    assert!(
        app.shows("已附加 1/8"),
        "new task composer should show attached diff chip"
    );
    app.type_text("id:input-goal", "结合 diff 完善支付幂等测试")
        .expect("type launch goal");
    app.press("id:btn-launch-submit")
        .expect("submit new task with attachments");

    assert!(
        pump_until(&mut app, Duration::from_secs(3), |_| {
            calls_log.lock().unwrap().iter().any(|(m, p)| {
                m == "workstation.launch"
                    && p.get("attachments")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
            })
        }),
        "workstation.launch from new_task_composer must carry attachments; calls={:?}",
        calls_log.lock().unwrap()
    );

    // 3. Omni modal (quick dispatch mode): attach diff + launch with attachments
    calls_log.lock().unwrap().clear();
    app.press("id:btn-omni").expect("open omni modal");
    advance(&mut app, 300);
    app.press("id:btn-omni-switch-dispatch")
        .expect("switch to quick dispatch mode");
    advance(&mut app, 150);
    assert!(app.shows("⌘K 快速派发"), "omni quick dispatch visible");
    app.press("id:btn-attach-diff-omni")
        .expect("attach diff in omni modal");
    advance(&mut app, 200);
    assert!(
        app.shows("已附加 1/8"),
        "omni modal should show attached diff chip"
    );
    app.type_text("id:input-omni-goal", "快速修复 diff 中的边界问题")
        .expect("type omni goal");
    app.press("id:btn-launch-omni")
        .expect("submit omni launch with attachments");

    assert!(
        pump_until(&mut app, Duration::from_secs(3), |_| {
            calls_log.lock().unwrap().iter().any(|(m, p)| {
                m == "workstation.launch"
                    && p.get("attachments")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
            })
        }),
        "workstation.launch from omni_modal must carry attachments; calls={:?}",
        calls_log.lock().unwrap()
    );
}

#[test]
fn headless_studio_canvas_accessibility_and_single_pointer_controls() {
    let _theme_guard = THEME_LOCK.read().unwrap_or_else(|e| e.into_inner());
    use std::collections::HashMap;
    use workstation_desktop::state::workflow_studio::StudioViewport;
    use workstation_desktop::studio_model as sm;

    type Hook = Box<dyn FnOnce(&Store) + Send>;
    struct StudioA11yFixture {
        paths: DesktopPaths,
        hook: Arc<Mutex<Option<Hook>>>,
    }
    let paths = common::TestPathsGuard::new("studio-a11y");
    let hook_slot: Arc<Mutex<Option<Hook>>> = Arc::new(Mutex::new(None));

    #[component]
    fn StudioA11yRoot() -> impl IntoElement {
        theme::apply_active_theme();
        let fixture = common::take_fixture::<StudioA11yFixture>();
        let mock = Arc::new(MockTransport {
            calls: Arc::new(Mutex::new(Vec::new())),
        });
        let st = Store::with_transport_and_paths(mock, fixture.paths);
        st.set_tab("workflow_studio");
        st.wf_studio.mode.set("template".into());
        st.wf_studio.current_tpl_id.set("tpl-a11y".into());
        st.wf_studio.current_tpl_builtin.set(false);
        st.wf_studio.viewport_w.set(1280.0);
        st.wf_studio.viewport_h.set(760.0);
        st.wf_studio.minimap_open.set(true);

        let nodes = vec![
            sm::StudioNodeSpec {
                id: "impl".into(),
                title: "实现节点".into(),
                kind: "agent".into(),
                depends_on: vec![],
                ..Default::default()
            },
            sm::StudioNodeSpec {
                id: "verify".into(),
                title: "验收节点".into(),
                kind: "command".into(),
                depends_on: vec!["impl".into()],
                ..Default::default()
            },
            sm::StudioNodeSpec {
                id: "signoff".into(),
                title: "审批节点".into(),
                kind: "gate".into(),
                depends_on: vec!["verify".into()],
                ..Default::default()
            },
        ];
        let mut pos = HashMap::new();
        pos.insert("impl".into(), (48.0, 60.0));
        pos.insert("verify".into(), (336.0, 60.0));
        pos.insert("signoff".into(), (624.0, 60.0));
        st.wf_studio.nodes.set(nodes);
        st.wf_studio.positions.set(pos);
        st.wf_studio.viewport.set(StudioViewport {
            pan_x: 24.0,
            pan_y: 24.0,
            zoom: 1.0,
        });
        st.studio_recompute_local_validation();
        st.studio_reset_core_doc_from_signals(false);

        let st_h = st.clone();
        let hook = fixture.hook;
        view()
            .w_full()
            .h_full()
            .child(app_shell(st))
            .child(
                view()
                    .w(px(2.0))
                    .h(px(2.0))
                    .test_id("studio-a11y-hook")
                    .on_press(move || {
                        if let Some(f) = hook.lock().unwrap().take() {
                            f(&st_h);
                        }
                    }),
            )
            .into_element()
    }

    let on_store = |app: &mut Headless, f: Hook| {
        *hook_slot.lock().unwrap() = Some(f);
        app.press("id:studio-a11y-hook")
            .expect("press studio-a11y-hook");
        app.settle();
    };

    let mut cfg = desktop_config::<StudioA11yRoot>();
    cfg.viewport = Size::new(px(1440.0), px(900.0));
    let mut app = common::start_with_fixture(
        cfg,
        StudioA11yFixture {
            paths: paths.paths(),
            hook: Arc::clone(&hook_slot),
        },
    );
    advance(&mut app, 150);

    // 1. Verify accessible roles and non-empty labels on pan, edge-cycle, edge-list, and minimap controls.
    for selector in [
        "role:button[向左平移画布]",
        "role:button[向上平移画布]",
        "role:button[向下平移画布]",
        "role:button[向右平移画布]",
        "role:button[居中适应画布]",
        "role:button[上一条连线]",
        "role:button[下一条连线]",
        "role:button[缩略图适应画布]",
        "role:button[定位到节点 实现节点]",
        "role:button[定位到节点 验收节点]",
        "role:button[选择连线 impl → verify]",
        "role:button[选择连线 verify → signoff]",
        "role:button[节点 实现节点 (智能体实现)]",
    ] {
        assert!(
            app.screen().matches(selector).expect("query a11y selector"),
            "expected accessible control matching {selector}"
        );
    }

    // 2. Verify keyboard focusability and visible focus rings on minimap, pan, edge-cycle, and edge-list controls.
    assert!(
        tab_until_focused_has_ring(&mut app, "id:studio-minimap-fit", 80),
        "studio-minimap-fit must be keyboard focusable with a visible focus ring"
    );
    assert!(
        tab_until_focused_has_ring(&mut app, "id:studio-minimap-jump-impl", 10),
        "studio-minimap-jump-impl must be keyboard focusable with a visible focus ring"
    );
    assert!(
        tab_until_focused_has_ring(&mut app, "id:btn-studio-pan-left", 20),
        "btn-studio-pan-left must be keyboard focusable with a visible focus ring"
    );
    assert!(
        tab_until_focused_has_ring(&mut app, "id:btn-studio-edge-prev", 20),
        "btn-studio-edge-prev must be keyboard focusable with a visible focus ring"
    );
    assert!(
        tab_until_focused_has_ring(&mut app, "id:studio-edge-item-impl-verify", 40),
        "studio-edge-item-impl-verify must be keyboard focusable with a visible focus ring"
    );

    // 3. Single-pointer viewport panning (zero dragging).
    app.press("id:btn-studio-pan-right")
        .expect("pan right button");
    app.press("id:btn-studio-pan-down")
        .expect("pan down button");
    advance(&mut app, 80);
    let vp_slot = Arc::new(Mutex::new((0.0_f64, 0.0_f64)));
    let vp_s = vp_slot.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            let vp = st.wf_studio.viewport.get();
            *vp_s.lock().unwrap() = (vp.pan_x, vp.pan_y);
        }),
    );
    assert_eq!(*vp_slot.lock().unwrap(), (24.0 - 64.0, 24.0 - 64.0));

    // 4. Single-pointer minimap jump centers and selects target node.
    app.press("id:studio-minimap-jump-verify")
        .expect("press minimap jump verify");
    advance(&mut app, 100);
    for selector in [
        "role:button[向左微调节点]",
        "role:button[向上微调节点]",
        "role:button[向下微调节点]",
        "role:button[向右微调节点]",
    ] {
        assert!(
            app.screen().matches(selector).expect("query nudge button"),
            "expected accessible nudge button matching {selector}"
        );
    }
    assert!(
        tab_until_focused_has_ring(&mut app, "id:btn-studio-nudge-left", 140),
        "btn-studio-nudge-left must be keyboard focusable with a visible focus ring"
    );

    // 5. Single-pointer node nudge updates position, marks dirty, syncs X/Y inputs, and pushes undo.
    app.press("id:btn-studio-nudge-right").expect("nudge right");
    app.press("id:btn-studio-nudge-down").expect("nudge down");
    advance(&mut app, 80);
    let check_slot = Arc::new(Mutex::new((
        (0.0_f64, 0.0_f64),
        String::new(),
        String::new(),
        false,
        false,
        false,
    )));
    let cs = check_slot.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            let pos = st.wf_studio.positions.get()["verify"];
            *cs.lock().unwrap() = (
                pos,
                st.wf_studio.sel_pos_x.get(),
                st.wf_studio.sel_pos_y.get(),
                st.wf_studio.draft_dirty.get(),
                st.wf_studio.layout_dirty.get(),
                st.studio_can_undo(),
            );
        }),
    );
    let (pos_after, sx, sy, draft_dirty, layout_dirty, can_undo) =
        check_slot.lock().unwrap().clone();
    assert_eq!(pos_after, (336.0 + sm::GRID_SNAP, 60.0 + sm::GRID_SNAP));
    assert_eq!(sx, "348");
    assert_eq!(sy, "72");
    assert!(draft_dirty, "template mode nudge must mark draft_dirty");
    assert!(layout_dirty, "nudge must mark layout_dirty");
    assert!(can_undo, "nudge must push undo snapshot");

    // 6. Numeric coordinate edits update position and undo cleanly; instance mode marks layout_dirty.
    on_store(
        &mut app,
        Box::new(|st| {
            st.studio_set_selected_node_pos(420.0, 144.0);
        }),
    );
    let pos_edit = Arc::new(Mutex::new((
        (0.0_f64, 0.0_f64),
        String::new(),
        String::new(),
    )));
    let pe = pos_edit.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *pe.lock().unwrap() = (
                st.wf_studio.positions.get()["verify"],
                st.wf_studio.sel_pos_x.get(),
                st.wf_studio.sel_pos_y.get(),
            );
        }),
    );
    assert_eq!(pos_edit.lock().unwrap().0, (420.0, 144.0));
    assert_eq!(pos_edit.lock().unwrap().1, "420");
    assert_eq!(pos_edit.lock().unwrap().2, "144");

    on_store(
        &mut app,
        Box::new(|st| {
            st.studio_undo();
        }),
    );
    let pe2 = pos_edit.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *pe2.lock().unwrap() = (
                st.wf_studio.positions.get()["verify"],
                st.wf_studio.sel_pos_x.get(),
                st.wf_studio.sel_pos_y.get(),
            );
        }),
    );
    assert_eq!(
        pos_edit.lock().unwrap().0,
        (348.0, 72.0),
        "undo must restore previous node coordinates"
    );
    assert_eq!(pos_edit.lock().unwrap().1, "348");
    assert_eq!(pos_edit.lock().unwrap().2, "72");

    // Instance mode coordinate edit marks layout_dirty cleanly.
    let inst_dirty = Arc::new(Mutex::new(false));
    let id_slot = inst_dirty.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            st.wf_studio.mode.set("instance".into());
            st.wf_studio.layout_dirty.set(false);
            st.studio_nudge_selected_node(sm::GRID_SNAP, 0.0, true);
            *id_slot.lock().unwrap() = st.wf_studio.layout_dirty.get();
            st.wf_studio.mode.set("template".into());
        }),
    );
    assert!(
        *inst_dirty.lock().unwrap(),
        "instance mode nudge must mark layout_dirty"
    );

    // 7. Single-pointer edge picker: select edge via bottom strip / inspector list and delete via button.
    app.press("id:studio-deselect-node")
        .expect("deselect node to show global edge list");
    advance(&mut app, 80);
    app.press("id:studio-edge-item-impl-verify")
        .expect("select edge impl -> verify");
    advance(&mut app, 80);
    assert!(
        app.shows("连线依赖详情"),
        "selecting edge via single-pointer list opens edge_props_view"
    );
    app.press("id:studio-edge-props-next")
        .expect("cycle to next edge");
    advance(&mut app, 80);
    let edge_slot = Arc::new(Mutex::new(None::<(String, String)>));
    let es = edge_slot.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *es.lock().unwrap() = st.wf_studio.selected_edge.get();
        }),
    );
    assert_eq!(
        *edge_slot.lock().unwrap(),
        Some(("verify".to_string(), "signoff".to_string()))
    );
    app.press("id:inspector-delete-edge")
        .expect("delete selected edge");
    advance(&mut app, 80);
    let edges_left = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let el = edges_left.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *el.lock().unwrap() = st.studio_all_edges();
        }),
    );
    assert_eq!(
        *edges_left.lock().unwrap(),
        vec![("impl".to_string(), "verify".to_string())]
    );
}

#[test]
fn headless_studio_canvas_keyboard_shortcuts_main_and_detached() {
    use std::collections::HashMap;
    use workstation_desktop::state::workflow_studio::StudioViewport;
    use workstation_desktop::studio_model as sm;

    type Hook = Box<dyn FnOnce(&Store) + Send>;
    struct StudioKeyFixture {
        paths: DesktopPaths,
        hook: Arc<Mutex<Option<Hook>>>,
    }
    let paths = common::TestPathsGuard::new("studio-key");
    let hook_slot: Arc<Mutex<Option<Hook>>> = Arc::new(Mutex::new(None));

    #[component]
    fn StudioKeyRoot() -> impl IntoElement {
        theme::apply_active_theme();
        let fixture = common::take_fixture::<StudioKeyFixture>();
        let mock = Arc::new(MockTransport {
            calls: Arc::new(Mutex::new(Vec::new())),
        });
        let st = Store::with_transport_and_paths(mock, fixture.paths);
        st.set_tab("workflow_studio");
        st.wf_studio.mode.set("template".into());
        st.wf_studio.current_tpl_id.set("tpl-keys".into());
        st.wf_studio.current_tpl_builtin.set(false);
        st.wf_studio.viewport_w.set(1280.0);
        st.wf_studio.viewport_h.set(760.0);

        let nodes = vec![
            sm::StudioNodeSpec {
                id: "n1".into(),
                title: "节点一".into(),
                kind: "agent".into(),
                depends_on: vec![],
                ..Default::default()
            },
            sm::StudioNodeSpec {
                id: "n2".into(),
                title: "节点二".into(),
                kind: "command".into(),
                depends_on: vec!["n1".into()],
                ..Default::default()
            },
        ];
        let mut pos = HashMap::new();
        pos.insert("n1".into(), (48.0, 48.0));
        pos.insert("n2".into(), (336.0, 48.0));
        st.wf_studio.nodes.set(nodes);
        st.wf_studio.positions.set(pos);
        st.wf_studio.viewport.set(StudioViewport {
            pan_x: 24.0,
            pan_y: 24.0,
            zoom: 1.0,
        });
        st.studio_recompute_local_validation();
        st.studio_reset_core_doc_from_signals(false);

        let st_h = st.clone();
        let hook = fixture.hook;
        view()
            .w_full()
            .h_full()
            .child(app_shell(st))
            .child(
                view()
                    .w(px(2.0))
                    .h(px(2.0))
                    .test_id("studio-key-hook")
                    .on_press(move || {
                        if let Some(f) = hook.lock().unwrap().take() {
                            f(&st_h);
                        }
                    }),
            )
            .into_element()
    }

    let on_store = |app: &mut Headless, f: Hook| {
        *hook_slot.lock().unwrap() = Some(f);
        app.press("id:studio-key-hook")
            .expect("press studio-key-hook");
        app.settle();
    };

    let mut cfg = desktop_config::<StudioKeyRoot>();
    cfg.viewport = Size::new(px(1440.0), px(900.0));
    let mut app = common::start_with_fixture(
        cfg,
        StudioKeyFixture {
            paths: paths.paths(),
            hook: Arc::clone(&hook_slot),
        },
    );
    advance(&mut app, 120);

    // 1. Directional panning with arrows when no node is selected.
    app.press_key("right").expect("pan right via arrow");
    app.press_key("shift+down")
        .expect("fine pan down via shift+arrow");
    advance(&mut app, 80);
    let vp_slot = Arc::new(Mutex::new((0.0_f64, 0.0_f64, 1.0_f64)));
    let vp_s = vp_slot.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            let vp = st.wf_studio.viewport.get();
            *vp_s.lock().unwrap() = (vp.pan_x, vp.pan_y, vp.zoom);
        }),
    );
    assert_eq!(vp_slot.lock().unwrap().0, 24.0 - 64.0);
    assert_eq!(vp_slot.lock().unwrap().1, 24.0 - 16.0);

    // 2. Cycle nodes with ']' and '[', nudge selected node with arrows & Shift+arrows, pan with Alt+arrows.
    app.press_key("]").expect("select first node");
    advance(&mut app, 80);
    app.press_key("right").expect("nudge node right by grid");
    app.press_key("shift+down")
        .expect("fine nudge node down by 2px");
    advance(&mut app, 80);
    let node_slot = Arc::new(Mutex::new((String::new(), (0.0_f64, 0.0_f64))));
    let ns = node_slot.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            let id = st.wf_studio.selected_node.get();
            let pos = st.wf_studio.positions.get()[&id];
            *ns.lock().unwrap() = (id, pos);
        }),
    );
    assert_eq!(node_slot.lock().unwrap().0, "n1");
    assert_eq!(node_slot.lock().unwrap().1, (48.0 + sm::GRID_SNAP, 50.0));

    let vp_before_alt = Arc::new(Mutex::new((0.0_f64, 0.0_f64)));
    let vba = vp_before_alt.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            let vp = st.wf_studio.viewport.get();
            *vba.lock().unwrap() = (vp.pan_x, vp.pan_y);
        }),
    );
    app.press_key("alt+left")
        .expect("alt+left pans viewport even with node selected");
    advance(&mut app, 80);
    let vp_after_alt = Arc::new(Mutex::new((0.0_f64, 0.0_f64)));
    let vaa = vp_after_alt.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            let vp = st.wf_studio.viewport.get();
            *vaa.lock().unwrap() = (vp.pan_x, vp.pan_y);
        }),
    );
    assert_eq!(
        vp_after_alt.lock().unwrap().0,
        vp_before_alt.lock().unwrap().0 + 64.0
    );

    // 3. When::NotEditing guardrail: typing into inspector input must NOT nudge node or open delete modal.
    app.type_text("id:studio-ins-title", "X")
        .expect("focus and type in node title input");
    app.press_key("right")
        .expect("right arrow inside text input");
    app.press_key("backspace")
        .expect("backspace inside text input");
    advance(&mut app, 80);
    let editing_guard = Arc::new(Mutex::new(((0.0_f64, 0.0_f64), false)));
    let eg = editing_guard.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *eg.lock().unwrap() = (
                st.wf_studio.positions.get()["n1"],
                st.wf_studio.remove_node_open.get(),
            );
        }),
    );
    assert_eq!(
        editing_guard.lock().unwrap().0,
        (60.0, 50.0),
        "arrow key while editing text input must not nudge node"
    );
    assert!(
        !editing_guard.lock().unwrap().1,
        "backspace while editing text input must not trigger node delete modal"
    );

    // Blur input by pressing Escape (clears nothing destructive) or pressing a non-input button.
    app.press("id:btn-studio-pan-fit")
        .expect("move focus out of text input");
    advance(&mut app, 80);

    // 4. Blocking modal guardrail: shortcuts ignored while SaveAs modal is open.
    let pos_before_modal = Arc::new(Mutex::new((0.0_f64, 0.0_f64)));
    let pbm = pos_before_modal.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *pbm.lock().unwrap() = st.wf_studio.positions.get()["n1"];
            st.studio_set_window_hint("main");
            st.studio_open_save_as_modal();
        }),
    );
    advance(&mut app, 80);
    app.press_key("right")
        .expect("right arrow while blocking modal open");
    advance(&mut app, 80);
    app.press_key("escape")
        .expect("escape closes blocking modal");
    advance(&mut app, 80);
    let pos_after_modal = Arc::new(Mutex::new((0.0_f64, 0.0_f64)));
    let pam = pos_after_modal.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *pam.lock().unwrap() = st.wf_studio.positions.get()["n1"];
        }),
    );
    assert_eq!(
        *pos_after_modal.lock().unwrap(),
        *pos_before_modal.lock().unwrap(),
        "shortcuts must be ignored while a blocking modal is open"
    );

    // 5. Zoom, reset, fit, and edge cycle + keyboard delete.
    app.press_key("=").expect("zoom in");
    advance(&mut app, 60);
    let z_slot = Arc::new(Mutex::new(1.0_f64));
    let zs = z_slot.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *zs.lock().unwrap() = st.wf_studio.viewport.get().zoom;
        }),
    );
    assert!(*z_slot.lock().unwrap() > 1.0);
    app.press_key("0").expect("zoom reset");
    advance(&mut app, 60);
    let zs2 = z_slot.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *zs2.lock().unwrap() = st.wf_studio.viewport.get().zoom;
        }),
    );
    assert!((*z_slot.lock().unwrap() - 1.0).abs() < 1e-3);

    app.press_key("shift+]").expect("cycle to first edge");
    advance(&mut app, 80);
    app.press_key("delete")
        .expect("delete selected edge via Delete key");
    advance(&mut app, 80);
    let edges_count = Arc::new(Mutex::new(99_usize));
    let ec = edges_count.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *ec.lock().unwrap() = st.studio_all_edges().len();
        }),
    );
    assert_eq!(
        *edges_count.lock().unwrap(),
        0,
        "Delete key must delete the keyboard-selected edge"
    );

    // 6. Detached studio window registers the same keyboard shortcuts without panic.
    on_store(
        &mut app,
        Box::new(|st| {
            st.wf_studio.window_open.set(true);
        }),
    );
    advance(&mut app, 120);
    let detached_open = Arc::new(Mutex::new(false));
    let dopen = detached_open.clone();
    on_store(
        &mut app,
        Box::new(move |st| {
            *dopen.lock().unwrap() = st.wf_studio.window_open.get();
            st.wf_studio.window_open.set(false);
        }),
    );
    assert!(*detached_open.lock().unwrap());
}
