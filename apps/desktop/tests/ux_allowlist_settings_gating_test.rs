use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::Store;
use workstation_desktop::theme;
use workstation_desktop::views::shell::app_shell;
use workstation_desktop_core::ConnectionState;

fn serial_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn captured_store() -> &'static Mutex<Option<Store>> {
    static STORE: OnceLock<Mutex<Option<Store>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(None))
}

fn active_transport() -> &'static Mutex<Option<Arc<dyn RpcTransport>>> {
    static TRANSPORT: OnceLock<Mutex<Option<Arc<dyn RpcTransport>>>> = OnceLock::new();
    TRANSPORT.get_or_init(|| Mutex::new(None))
}

type StoreAction = Box<dyn FnOnce(&Store) + Send>;

fn pending_action() -> &'static Mutex<Option<StoreAction>> {
    static ACTION: OnceLock<Mutex<Option<StoreAction>>> = OnceLock::new();
    ACTION.get_or_init(|| Mutex::new(None))
}

#[component]
fn TestShellApp() -> impl IntoElement {
    theme::apply_active_theme();
    let transport = active_transport()
        .lock()
        .unwrap()
        .clone()
        .expect("test transport must be configured");
    let st = Store::with_transport(transport);
    st.settings.dev_diagnostics.set(false);
    let t = st.transport().expect("transport set");
    st.start_engine_loops_with(t);
    *captured_store().lock().unwrap() = Some(st.clone());
    let st_hook = st.clone();
    view().size_full().relative().child(app_shell(st)).child(
        view()
            .test_id("test-hook-action")
            .w(px(1.0))
            .h(px(1.0))
            .on_press(move || {
                if let Some(f) = pending_action().lock().unwrap().take() {
                    f(&st_hook);
                }
            }),
    )
}

fn run_on_store<F: FnOnce(&Store) + Send + 'static>(app: &mut Headless, f: F) {
    *pending_action().lock().unwrap() = Some(Box::new(f));
    app.press("id:test-hook-action")
        .expect("invoke test-hook-action");
    advance(app, 100);
}

fn start_app(transport: Arc<dyn RpcTransport>) -> (Headless, Store) {
    *active_transport().lock().unwrap() = Some(transport);
    *captured_store().lock().unwrap() = None;
    let mut config = EngineConfig::new(Root::of::<TestShellApp>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start headless app");
    app.first_render().expect("first render");
    let st = captured_store()
        .lock()
        .unwrap()
        .clone()
        .expect("store captured");
    (app, st)
}

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

fn pump_until(app: &mut Headless, needle: &str) -> bool {
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(15));
        advance(app, 60);
        if app.shows(needle) {
            return true;
        }
    }
    false
}

fn all_text(app: &Headless) -> String {
    app.screen().texts().join("\n")
}

// ============================================================================
// 1. Allowlist validation, localized risk labels, legacy empty-prefix note,
//    and inline gate allow_workspace prefix preview
// ============================================================================

struct AllowlistAndGateTransport {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl RpcTransport for AllowlistAndGateTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {
                    "total": 1,
                    "items": [{
                        "id": "att_prev_1",
                        "kind": "gate",
                        "severity": "medium",
                        "title": "允许执行 cargo test",
                        "summary": "代理请求执行命令：cargo test --workspace",
                        "gateId": "gate_preview_1",
                        "taskId": "task_preview_1",
                        "actionDigest": "sha256:prev1",
                        "revision": 1,
                        "riskClass": "medium",
                        "choices": [
                            { "id": "allow_once", "label": "仅本次允许" },
                            {
                                "id": "allow_workspace",
                                "label": "同类放行（本工作区）",
                                "rulePrefixes": ["cargo test"]
                            },
                            { "id": "deny", "label": "拒绝" }
                        ]
                    }]
                },
                "missions": [{
                    "id": "task_preview_1",
                    "title": "验证命令放行预览",
                    "objective": "运行测试命令",
                    "status": "waiting_gate",
                    "mode": "interactive",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "updatedAt": 1000,
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo",
                    "pendingGates": 1
                }],
                "openGates": [],
                "budget": { "spentUsd": 0.0, "capUsd": 10.0, "activeTasks": 1, "queuedTasks": 0 },
                "serverVersion": "1.0.0"
            })),
            "system.capabilities" => Ok(json!({
                "schemaVersion": 1,
                "engine": "rust-workstation-server",
                "serverVersion": "1.0.0",
                "protocolVersion": 1,
                "capabilities": [
                    { "id": "system" },
                    { "id": "task" },
                    { "id": "workflow" },
                    { "id": "gitops" },
                    { "id": "mobile" }
                ],
                "drivers": [
                    { "id": "omp-rpc", "label": "OMP", "available": true, "capabilities": ["streaming"] }
                ]
            })),
            "policy.listRules" => Ok(json!({
                "rules": [
                    {
                        "id": "rule_med_1",
                        "scope": "workspace",
                        "workspaceRoot": "/tmp/repo",
                        "program": "cargo",
                        "prefixTokens": ["test"],
                        "maxRiskClass": "medium",
                        "createdAt": 1000,
                        "createdBy": "user"
                    },
                    {
                        "id": "rule_legacy_1",
                        "scope": "workspace",
                        "workspaceRoot": "/tmp/repo",
                        "program": "git",
                        "prefixTokens": [],
                        "maxRiskClass": "low",
                        "createdAt": 900,
                        "createdBy": "user"
                    }
                ]
            })),
            "policy.addRule" => {
                let prefix = params
                    .get("commandPrefix")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if prefix.trim() == "git" {
                    return Err(RpcError::from_wire(&json!({
                        "code": "invalid_params",
                        "message": "command prefix must include a subcommand",
                        "reasonCode": "policy_prefix_bare_program"
                    })));
                }
                Ok(json!({
                    "id": "rule_new_1",
                    "workspaceCwd": "/tmp/repo",
                    "toolName": "bash",
                    "commandPrefix": prefix,
                    "maxRiskClass": "low",
                    "createdAt": 2000
                }))
            }
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_preview_1",
                    "title": "验证命令放行预览",
                    "objective": "运行测试命令",
                    "status": "waiting_gate",
                    "mode": "interactive",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "workspaceMode": "git",
                    "isolationMode": "in-place",
                    "verifyCommands": [],
                    "protectedPaths": [],
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "lastSeq": 0,
                    "createdAt": 900,
                    "updatedAt": 1000,
                    "failureSig": "",
                    "repeatFailCount": 0,
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo"
                },
                "mode": "interactive",
                "phaseText": "待审批",
                "openGates": [{
                    "id": "gate_preview_1",
                    "taskId": "task_preview_1",
                    "kind": "permission",
                    "title": "允许执行 cargo test",
                    "summary": "代理请求执行命令：cargo test --workspace",
                    "actionDigest": "sha256:prev1",
                    "revision": 1,
                    "riskClass": "medium",
                    "status": "open",
                    "createdAt": 1000,
                    "choices": [
                        { "id": "allow_once", "label": "仅本次允许" },
                        {
                            "id": "allow_workspace",
                            "label": "同类放行（本工作区）",
                            "rulePrefixes": ["cargo test"]
                        },
                        { "id": "deny", "label": "拒绝" }
                    ]
                }],
                "plan": [],
                "workUnits": [],
                "hypotheses": []
            })),
            "task.timeline" => Ok(json!({ "items": [], "hasMore": false })),
            "task.checkpoints" => Ok(json!({ "checkpoints": [] })),
            "task.diff" => Ok(json!({ "diff": "", "files": [] })),
            "git.status" => Ok(json!({ "branch": "main", "dirty": false, "files": [] })),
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
        "/tmp/mock.sock".to_string()
    }
    fn close(&self) {}
}

#[test]
fn allowlist_validation_legacy_note_and_gate_prefix_preview() {
    let _guard = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (mut app, _st) = start_app(Arc::new(AllowlistAndGateTransport {
        calls: calls.clone(),
    }));

    assert!(
        pump_until(&mut app, "验证命令放行预览"),
        "seeded task must render; screen={}",
        all_text(&app)
    );

    // 1. Expand "更多授权选项 ▾" on the gate and verify inline allow_workspace prefix preview.
    assert!(
        pump_until(&mut app, "更多授权选项 ▾"),
        "expected gate disclosure toggle; screen={}",
        all_text(&app)
    );
    app.press("更多授权选项 ▾")
        .expect("expand gate disclosure options");
    advance(&mut app, 150);
    assert!(
        all_text(&app).contains("将放行前缀：cargo test"),
        "expanded allow_workspace choice must preview exact command prefix; screen={}",
        all_text(&app)
    );

    // 2. Navigate to Settings -> 命令白名单 section.
    app.press("id:nav-util-settings")
        .expect("open settings tab");
    advance(&mut app, 150);
    app.press("id:settings-nav-allowlist")
        .expect("open allowlist section");
    assert!(
        pump_until(&mut app, "命令自动放行白名单"),
        "expected allowlist card; screen={}",
        all_text(&app)
    );

    // 3. Verify localized max_risk_class label and legacy empty-prefix warning note.
    let screen = all_text(&app);
    assert!(
        screen.contains("最高放行风险：中风险操作"),
        "risk class must be localized instead of raw 'medium'; screen={screen}"
    );
    assert!(
        !screen.contains("最高放行风险：medium"),
        "raw 'medium' risk class must not leak; screen={screen}"
    );
    assert!(
        screen.contains("旧版宽泛规则（匹配该程序全部子命令），建议删除后重建为精确前缀"),
        "legacy empty-prefix rule must display warning note; screen={screen}"
    );

    // 4. Submit bare program name 'git' -> localized Chinese error guidance from reasonCode.
    app.type_text("id:input-policy-command", "git")
        .expect("type bare command prefix");
    app.press("id:btn-add-policy-rule")
        .expect("submit bare command prefix");
    assert!(
        pump_until(
            &mut app,
            "命令前缀需包含子命令，例如 cargo test 或 pnpm lint"
        ),
        "bare program rejection must render localized Chinese guidance; screen={}",
        all_text(&app)
    );
}

// ============================================================================
// 2. Empty workspace onboarding, sectioned Settings, collapsible protocol
//    details, localized GitLab status, and mode-aware remote disconnect banner
// ============================================================================

struct OnboardingAndSettingsTransport {
    fail_overview: Arc<AtomicBool>,
}

impl RpcTransport for OnboardingAndSettingsTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        match method {
            "workstation.overview" => {
                if self.fail_overview.load(Ordering::SeqCst) {
                    return Err(RpcError::new("transport", "remote wss closed"));
                }
                Ok(json!({
                    "attention": { "total": 0, "items": [] },
                    "missions": [],
                    "openGates": [],
                    "budget": { "spentUsd": 0.0, "capUsd": 10.0, "activeTasks": 0, "queuedTasks": 0 },
                    "serverVersion": "1.0.0"
                }))
            }
            "workstation.capabilities" => Ok(json!({
                "serverVersion": "1.0.0",
                "modules": {
                    "tasks": true,
                    "workflow": true,
                    "gitops": true,
                    "mobile": true,
                    "policy": true
                },
                "drivers": {
                    "omp": { "installed": true, "version": "1.0.0" },
                    "acp": { "agents": [] }
                }
            })),
            "gitlab.getConfig" => Ok(json!({
                "baseUrl": "https://gitlab.example.com",
                "hasToken": true,
                "tokenSource": "keychain"
            })),
            "policy.listRules" => Ok(json!({ "rules": [] })),
            _ => Ok(json!({})),
        }
    }

    fn is_connected(&self) -> bool {
        !self.fail_overview.load(Ordering::SeqCst)
    }
    fn kind_label(&self) -> String {
        "uds".to_string()
    }
    fn endpoint_label(&self) -> String {
        "/tmp/mock.sock".to_string()
    }
    fn close(&self) {}
}

#[test]
fn connection_states_empty_onboarding_and_sectioned_settings() {
    let _guard = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let fail_overview = Arc::new(AtomicBool::new(false));
    let (mut app, _st) = start_app(Arc::new(OnboardingAndSettingsTransport {
        fail_overview: fail_overview.clone(),
    }));

    // 1. Open Settings -> defaults to '服务连接', hides other sections and protocol jargon.
    app.press("id:nav-util-settings")
        .expect("open settings tab");
    advance(&mut app, 200);
    let conn_screen = all_text(&app);
    assert!(
        conn_screen.contains("服务连接")
            && conn_screen.contains("外观与快捷键")
            && conn_screen.contains("命令白名单")
            && conn_screen.contains("GitLab 集成")
            && conn_screen.contains("高级与诊断"),
        "settings navigation rail must list all 5 sections; screen={conn_screen}"
    );
    assert!(
        !conn_screen.contains("命令自动放行白名单"),
        "allowlist section must be hidden while connection section is active"
    );
    assert!(
        !conn_screen.contains("DPoP") && !conn_screen.contains("JWK"),
        "protocol jargon DPoP/JWK must be collapsed by default; screen={conn_screen}"
    );

    // 3. Expand collapsible protocol details -> DPoP / JWK become visible.
    app.press("id:btn-toggle-protocol-details")
        .expect("expand protocol details");
    advance(&mut app, 150);
    let expanded_screen = all_text(&app);
    assert!(
        expanded_screen.contains("DPoP") || expanded_screen.contains("JWK"),
        "expanding protocol details must reveal DPoP/JWK info; screen={expanded_screen}"
    );

    // 4. Switch to GitLab section -> localized token status & source.
    app.press("id:settings-nav-gitlab")
        .expect("open gitlab section");
    advance(&mut app, 200);
    let gl_screen = all_text(&app);
    assert!(
        gl_screen.contains("系统钥匙串"),
        "GitLab token source must be localized; screen={gl_screen}"
    );
    assert!(
        gl_screen.contains("已配置"),
        "GitLab token status must be localized; screen={gl_screen}"
    );
    assert!(
        !gl_screen.contains("keychain") && !gl_screen.contains("configured"),
        "raw GitLab source/status strings must not leak; screen={gl_screen}"
    );

    // 5. Simulate Connecting state -> no disconnected banner, shows connecting label.
    run_on_store(&mut app, |st| {
        st.set_connection_state(ConnectionState::Connecting);
    });
    let connecting_screen = all_text(&app);
    assert!(
        connecting_screen.contains("正在连接本地服务…"),
        "Connecting state must display connecting label; screen={connecting_screen}"
    );
    assert!(
        !connecting_screen.contains("本地服务未连接")
            && !connecting_screen.contains("远程服务连接已断开"),
        "disconnected banner must stay hidden during Connecting state; screen={connecting_screen}"
    );

    // 6. Simulate remote WSS Disconnected state -> mode-aware banner without local socket command.
    run_on_store(&mut app, |st| {
        st.conn.conn_mode.set("wss".to_string());
        st.conn
            .conn_endpoint
            .set("wss://remote.example.com/ws".to_string());
        st.conn.last_conn_error.set("remote wss closed".to_string());
        st.set_connection_state(ConnectionState::Disconnected);
    });
    let remote_disc_screen = all_text(&app);
    assert!(
        remote_disc_screen.contains("远程服务连接已断开"),
        "remote disconnect banner must show remote copy; screen={remote_disc_screen}"
    );
    assert!(
        remote_disc_screen.contains("切换到本地服务"),
        "remote disconnect banner must offer Switch to Local action; screen={remote_disc_screen}"
    );
    assert!(
        !remote_disc_screen.contains("workstation-server serve --socket")
            && !remote_disc_screen.contains("复制启动命令"),
        "remote disconnect banner must omit local socket start command; screen={remote_disc_screen}"
    );
}

// ============================================================================
// 3. Centralized Capability Gating, Typed Driver Pills, Auto-Fallback &
//    Capability Unavailable Cards
// ============================================================================

struct RestrictedCapabilityTransport {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl RpcTransport for RestrictedCapabilityTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": { "total": 0, "items": [] },
                "missions": [{
                    "id": "task_cap_1",
                    "title": "能力门控测试任务",
                    "objective": "验证模块门控与不可用驱动",
                    "status": "running",
                    "mode": "interactive",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "updatedAt": 1000,
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo",
                    "pendingGates": 0
                }],
                "openGates": [],
                "budget": { "spentUsd": 0.0, "capUsd": 10.0, "activeTasks": 1, "queuedTasks": 0 },
                "serverVersion": "1.0.0"
            })),
            "system.capabilities" => Ok(json!({
                "schemaVersion": 1,
                "engine": "rust-workstation-server",
                "serverVersion": "1.0.0",
                "protocolVersion": 1,
                "capabilities": [
                    { "id": "system" },
                    { "id": "task" }
                ],
                "drivers": [
                    {
                        "id": "omp-rpc",
                        "label": "OMP",
                        "available": true,
                        "capabilities": ["streaming"]
                    },
                    {
                        "id": "acp",
                        "label": "ACP",
                        "available": false,
                        "capabilities": ["streaming"],
                        "supportsCustomCommand": true
                    }
                ]
            })),
            "task.timeline" => Ok(json!({ "items": [], "hasMore": false })),
            "task.checkpoints" => Ok(json!({ "checkpoints": [] })),
            "task.diff" => Ok(json!({ "diff": "", "files": [] })),
            "git.status" => Ok(json!({ "branch": "main", "dirty": false, "files": [] })),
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
        "/tmp/mock.sock".to_string()
    }
    fn close(&self) {}
}

#[test]
fn capability_gating_typed_driver_pills_and_gated_views() {
    let _guard = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (mut app, _st) = start_app(Arc::new(RestrictedCapabilityTransport {
        calls: calls.clone(),
    }));

    assert!(
        pump_until(&mut app, "能力门控测试任务"),
        "seeded task must render; screen={}",
        all_text(&app)
    );
    // Allow capabilities fetch to settle.
    advance(&mut app, 250);

    // 1. Gated buttons must be hidden when workflow/gitops/mobile modules are disabled.
    assert!(
        app.press("id:btn-open-studio-window").is_err(),
        "btn-open-studio-window must be hidden when workflow module is disabled"
    );
    assert!(
        app.press("id:btn-task-run-mobile").is_err(),
        "btn-task-run-mobile must be hidden when mobile module is disabled"
    );
    assert!(
        app.press("id:btn-open-deliver-modal").is_err(),
        "btn-open-deliver-modal must be hidden when gitops module is disabled"
    );

    // 2. Open New Task Composer -> expand advanced options -> unavailable acp:claude pill is non-interactive and shows hint.
    app.press("id:btn-new-task").expect("open composer modal");
    advance(&mut app, 200);
    app.press("id:btn-composer-advanced")
        .expect("expand composer advanced options");
    advance(&mut app, 150);
    let composer_screen = all_text(&app);
    assert!(
        composer_screen.contains("部分驱动不可用"),
        "unavailable driver must show inline setup hint; screen={composer_screen}"
    );
    assert!(
        app.press("id:pill-driver-composer-acp").is_err(),
        "unavailable driver pill must not be pressable"
    );
    // Close composer modal before invoking engine-thread hook.
    app.press("取消").expect("close composer modal");
    advance(&mut app, 150);
    let driver_after = Arc::new(Mutex::new(String::new()));
    let driver_after_c = driver_after.clone();
    run_on_store(&mut app, move |st| {
        *driver_after_c.lock().unwrap() = st.launch.launch_driver.get();
    });
    assert_eq!(
        *driver_after.lock().unwrap(),
        "omp-rpc",
        "launch_driver must remain on available driver"
    );

    // 3. Programmatic set_tab to unsupported modules skips RPCs and renders capability_unavailable_card.
    calls.lock().unwrap().clear();
    for (tab, forbidden_rpc, expected_title) in [
        ("mr", "mr.list", "GitLab MR 评审"),
        ("code", "code.tree", "代码仓库浏览"),
        (
            "workflow_studio",
            "workflow.list",
            "工作流编排（Workflow Studio）",
        ),
    ] {
        run_on_store(&mut app, move |st| st.set_tab(tab));
        advance(&mut app, 100);
        let screen = all_text(&app);
        assert!(
            screen.contains(expected_title) && screen.contains("前往连接与设置"),
            "tab `{tab}` must render capability unavailable card `{expected_title}`; screen={screen}"
        );
        let called_forbidden = calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == forbidden_rpc);
        assert!(
            !called_forbidden,
            "set_tab(`{tab}`) must skip `{forbidden_rpc}` RPC when capability is unavailable"
        );
    }

    // 4. Clicking '前往连接与设置' on the capability_unavailable_card navigates to settings.
    app.press("id:btn-capability-open-settings")
        .expect("press open settings from capability unavailable card");
    advance(&mut app, 200);
    let tab_after = Arc::new(Mutex::new(String::new()));
    let tab_after_c = tab_after.clone();
    run_on_store(&mut app, move |st| {
        *tab_after_c.lock().unwrap() = st.nav.active_tab.get();
    });
    assert_eq!(
        *tab_after.lock().unwrap(),
        "settings",
        "clicking btn-capability-open-settings must navigate to settings tab"
    );
}

#[component]
fn EmptyWorkspaceRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let transport = active_transport()
        .lock()
        .unwrap()
        .clone()
        .expect("test transport must be configured");
    let st = Store::with_transport(transport);
    st.nav.selected_id.set(String::new());
    workstation_desktop::views::task_workspace::task_workspace(st)
}

#[test]
fn empty_workspace_onboarding_renders_without_task_chrome() {
    let _guard = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let fail_overview = Arc::new(AtomicBool::new(false));
    *active_transport().lock().unwrap() =
        Some(Arc::new(OnboardingAndSettingsTransport { fail_overview }));
    let mut config = EngineConfig::new(Root::of::<EmptyWorkspaceRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start empty workspace");
    app.first_render().expect("first render");
    advance(&mut app, 100);

    let screen = all_text(&app);
    assert!(
        screen.contains("开始你的第一个自主任务"),
        "empty workspace must show onboarding card; screen={screen}"
    );
    assert!(
        screen.contains("新建任务 (⌘N)")
            && screen.contains("快速派发 (⌘K)")
            && screen.contains("导入本地工程"),
        "onboarding card must expose all 3 quick actions; screen={screen}"
    );
    assert!(
        !screen.contains("运行移动端") && !screen.contains("停止本轮"),
        "empty workspace must not render task-specific workspace chrome; screen={screen}"
    );
}
