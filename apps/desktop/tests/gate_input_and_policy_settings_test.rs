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

fn serial_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn recorded_calls() -> &'static Mutex<Vec<(String, Value)>> {
    static CALLS: OnceLock<Mutex<Vec<(String, Value)>>> = OnceLock::new();
    CALLS.get_or_init(|| Mutex::new(Vec::new()))
}

fn mock_rules() -> &'static Mutex<Vec<Value>> {
    static RULES: OnceLock<Mutex<Vec<Value>>> = OnceLock::new();
    RULES.get_or_init(|| Mutex::new(Vec::new()))
}

fn captured_store() -> &'static Mutex<Option<Store>> {
    static STORE: OnceLock<Mutex<Option<Store>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(None))
}

struct MockInputAndPolicyTransport;

impl RpcTransport for MockInputAndPolicyTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        recorded_calls()
            .lock()
            .unwrap()
            .push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {
                    "total": 1,
                    "items": [{
                        "id": "att_inp_1",
                        "kind": "gate",
                        "severity": "medium",
                        "title": "输入 API Token",
                        "summary": "请输入一次性访问密钥",
                        "gateId": "gate_secret_1",
                        "taskId": "task_inp_1",
                        "actionDigest": "sha256:inp123",
                        "revision": 1,
                        "riskClass": "medium",
                        "choices": [
                            {"id": "submit", "label": "提交"},
                            {"id": "cancel", "label": "取消"}
                        ]
                    }]
                },
                "missions": [{
                    "id": "task_inp_1",
                    "title": "配置构建密钥",
                    "objective": "等待用户输入",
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
                    "phaseText": "待输入"
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 1, "doneTasks": 0, "failedTasks": 0, "attentionCount": 1}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_inp_1",
                    "title": "配置构建密钥",
                    "objective": "等待用户输入",
                    "status": "waiting_gate",
                    "mode": "interactive",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo",
                    "isolationMode": "in-place",
                    "workspaceMode": "git",
                    "verifyCommands": [],
                    "protectedPaths": [],
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "lastSeq": 0,
                    "createdAt": 900,
                    "updatedAt": 1000,
                    "failureSig": "",
                    "repeatFailCount": 0
                },
                "mode": "interactive",
                "phaseText": "待输入",
                "openGates": [
                    {
                        "id": "gate_secret_1",
                        "taskId": "task_inp_1",
                        "kind": "input_request",
                        "status": "open",
                        "title": "输入 API Token",
                        "summary": "请输入一次性访问密钥",
                        "riskClass": "medium",
                        "actionDigest": "sha256:inp123",
                        "isSecret": true,
                        "multiline": false,
                        "choices": [
                            {"id": "submit", "label": "提交"},
                            {"id": "cancel", "label": "取消"}
                        ],
                        "recommended": "submit",
                        "revision": 1,
                        "createdAt": 1000
                    },
                    {
                        "id": "gate_prefill_2",
                        "taskId": "task_inp_1",
                        "kind": "input_request",
                        "status": "open",
                        "title": "编辑发布说明",
                        "summary": "可修改预填内容",
                        "riskClass": "low",
                        "actionDigest": "sha256:inp456",
                        "isSecret": false,
                        "prefill": "v2.0.0 release notes",
                        "multiline": true,
                        "choices": [
                            {"id": "submit", "label": "提交"},
                            {"id": "cancel", "label": "取消"}
                        ],
                        "recommended": "submit",
                        "revision": 1,
                        "createdAt": 1001
                    }
                ],
                "plan": [],
                "workUnits": [],
                "hypotheses": [],
                "decisions": [],
                "verifications": [],
                "workflowNodes": [],
                "mobileRuns": []
            })),
            "context.events" => Ok(json!({"events": []})),
            "gate.resolve" => Ok(json!({"ok": true, "status": "resolved"})),
            "policy.listRules" => {
                let rules = mock_rules().lock().unwrap().clone();
                Ok(json!({"rules": rules}))
            }
            "policy.addRule" => {
                let mut rules = mock_rules().lock().unwrap();
                let new_rule = json!({
                    "id": "rule_added_2",
                    "scope": params.get("scope").and_then(Value::as_str).unwrap_or("workspace"),
                    "workspaceRoot": params.get("workspaceRoot").and_then(Value::as_str).unwrap_or(""),
                    "program": "pnpm",
                    "prefixTokens": ["lint"],
                    "maxRiskClass": "medium",
                    "createdAt": 2000,
                    "createdBy": "local"
                });
                rules.push(new_rule.clone());
                Ok(json!({"rule": new_rule}))
            }
            "policy.deleteRule" => {
                let id = params.get("id").and_then(Value::as_str).unwrap_or("");
                let mut rules = mock_rules().lock().unwrap();
                rules.retain(|r| r.get("id").and_then(Value::as_str) != Some(id));
                Ok(json!({"deleted": true}))
            }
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

#[component]
fn MockInputPolicyRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let st = Store::with_transport(Arc::new(MockInputAndPolicyTransport));
    st.dev_diagnostics.set(false);
    let t = st.transport().expect("transport set");
    st.start_engine_loops_with(t);
    *captured_store().lock().unwrap() = Some(st.clone());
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

#[test]
fn gate_input_request_prefill_note_submission_and_settings_policy_rules_management() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    recorded_calls().lock().unwrap().clear();
    *mock_rules().lock().unwrap() = vec![json!({
        "id": "rule_seed_1",
        "scope": "workspace",
        "workspaceRoot": "/tmp/repo",
        "program": "cargo",
        "prefixTokens": ["test"],
        "maxRiskClass": "medium",
        "createdAt": 1000,
        "createdBy": "local"
    })];

    let mut config = EngineConfig::new(Root::of::<MockInputPolicyRoot>());
    config.viewport = Size::new(px(1440.0), px(960.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start headless app");
    app.first_render().expect("first render");

    assert!(
        pump_until(&mut app, "输入 API Token"),
        "expected secret input_request gate to render"
    );
    assert!(
        app.shows("编辑发布说明"),
        "expected prefilled multiline input_request gate to render"
    );

    // Type secret input into masked gate input field and click submit.
    app.type_text("id:input-gate-note-gate_secret_1", "my-secret-value")
        .expect("type secret input");
    app.press("id:gate-gate_secret_1-submit")
        .expect("press submit on secret gate");
    advance(&mut app, 250);

    let resolved_call = recorded_calls()
        .lock()
        .unwrap()
        .iter()
        .find(|(m, p)| m == "gate.resolve" && p["gateId"] == "gate_secret_1")
        .cloned()
        .expect("gate.resolve must be called for secret gate");
    assert_eq!(resolved_call.1["choice"], "submit");
    assert_eq!(resolved_call.1["note"], "my-secret-value");

    // Submit prefilled multiline gate without modifying -> prefill value is sent as note.
    app.press("id:gate-gate_prefill_2-submit")
        .expect("press submit on prefilled gate");
    advance(&mut app, 250);

    let prefill_call = recorded_calls()
        .lock()
        .unwrap()
        .iter()
        .find(|(m, p)| m == "gate.resolve" && p["gateId"] == "gate_prefill_2")
        .cloned()
        .expect("gate.resolve must be called for prefilled gate");
    assert_eq!(prefill_call.1["choice"], "submit");
    assert_eq!(prefill_call.1["note"], "v2.0.0 release notes");

    // Switch to settings tab -> open allowlist section -> loads policy rules and renders the allowlist card.
    app.press("role:button[连接与设置]")
        .expect("open settings tab");
    advance(&mut app, 100);
    app.press("id:settings-nav-allowlist")
        .expect("open allowlist section");
    assert!(
        pump_until(&mut app, "命令自动放行白名单"),
        "expected allowlist rules card in settings view"
    );
    assert!(
        pump_until(&mut app, "cargo test"),
        "expected seeded policy rule to render in settings"
    );

    // Add a new policy rule via the Settings form.
    app.type_text("id:input-policy-command", "pnpm lint")
        .expect("type command prefix");
    app.press("id:btn-add-policy-rule")
        .expect("press add policy rule");
    assert!(
        pump_until(&mut app, "pnpm lint"),
        "expected newly added policy rule to appear in list"
    );

    // Delete the seeded policy rule via its delete button.
    app.press("id:btn-delete-policy-rule-rule_seed_1")
        .expect("press delete seeded policy rule");
    advance(&mut app, 250);
    let has_delete_call = recorded_calls()
        .lock()
        .unwrap()
        .iter()
        .any(|(m, p)| m == "policy.deleteRule" && p["id"] == "rule_seed_1");
    assert!(has_delete_call, "expected policy.deleteRule RPC call");
}

struct MockAttentionRoutingTransport;

impl RpcTransport for MockAttentionRoutingTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        recorded_calls()
            .lock()
            .unwrap()
            .push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {
                    "total": 3,
                    "items": [
                        {
                            "id": "att_inp_1",
                            "kind": "input_request",
                            "severity": "medium",
                            "title": "需要输入生产环境 API Key",
                            "summary": "敏感输入需在任务工作区填写",
                            "gateId": "gate_secret_1",
                            "taskId": "task_inp_1",
                            "actionDigest": "sha256:inp123",
                            "revision": 1,
                            "riskClass": "medium",
                            "choices": [
                                {"id": "submit", "label": "提交输入"},
                                {"id": "cancel", "label": "取消"}
                            ]
                        },
                        {
                            "id": "att_vr_2",
                            "kind": "verify_required",
                            "severity": "high",
                            "title": "缺少独立验收命令",
                            "summary": "请前往任务工作区补充验收命令后重试",
                            "gateId": "gate_vr_2",
                            "taskId": "task_inp_1",
                            "actionDigest": "sha256:vr456",
                            "revision": 2,
                            "riskClass": "high",
                            "choices": [
                                {"id": "provide_and_retry", "label": "补充命令后重验"},
                                {"id": "accept_unverified", "label": "接受未验证交付"},
                                {"id": "abort", "label": "终止任务"}
                            ]
                        },
                        {
                            "id": "att_perm_3",
                            "kind": "gate",
                            "severity": "medium",
                            "title": "允许执行数据库迁移脚本",
                            "summary": "低风险命令审批",
                            "gateId": "gate_perm_3",
                            "taskId": "task_inp_1",
                            "actionDigest": "sha256:perm789",
                            "revision": 3,
                            "riskClass": "low",
                            "choices": [
                                {"id": "allow_once", "label": "允许一次"},
                                {"id": "deny", "label": "拒绝"}
                            ]
                        }
                    ]
                },
                "missions": [{
                    "id": "task_inp_1",
                    "title": "配置构建密钥",
                    "objective": "等待用户输入",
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
                    "phaseText": "待输入"
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 3, "doneTasks": 0, "failedTasks": 0, "attentionCount": 3}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_inp_1",
                    "title": "配置构建密钥",
                    "objective": "等待用户输入",
                    "status": "waiting_gate",
                    "mode": "interactive",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo",
                    "isolationMode": "in-place",
                    "workspaceMode": "git",
                    "verifyCommands": [],
                    "protectedPaths": [],
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "lastSeq": 0,
                    "createdAt": 900,
                    "updatedAt": 1000,
                    "failureSig": "",
                    "repeatFailCount": 0
                },
                "mode": "interactive",
                "phaseText": "待输入",
                "openGates": [
                    {
                        "id": "gate_secret_1",
                        "taskId": "task_inp_1",
                        "kind": "input_request",
                        "status": "open",
                        "title": "需要输入生产环境 API Key",
                        "summary": "敏感输入需在任务工作区填写",
                        "riskClass": "medium",
                        "actionDigest": "sha256:inp123",
                        "isSecret": true,
                        "multiline": false,
                        "choices": [
                            {"id": "submit", "label": "提交输入"},
                            {"id": "cancel", "label": "取消"}
                        ],
                        "recommended": "submit",
                        "revision": 1,
                        "createdAt": 1000
                    }
                ],
                "plan": [],
                "workUnits": [],
                "hypotheses": [],
                "decisions": [],
                "verifications": [],
                "workflowNodes": [],
                "mobileRuns": []
            })),
            "context.events" => Ok(json!({"events": []})),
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
        "/tmp/mock-board.sock".to_string()
    }
    fn close(&self) {}
}

#[component]
fn MockAttentionRoutingRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let st = Store::with_transport(Arc::new(MockAttentionRoutingTransport));
    st.dev_diagnostics.set(false);
    st.active_tab.set("board".to_string());
    let t = st.transport().expect("transport set");
    st.start_engine_loops_with(t);
    *captured_store().lock().unwrap() = Some(st.clone());
    app_shell(st)
}

#[test]
fn attention_inbox_routes_input_gates_to_workspace_and_guards_empty_submit() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    recorded_calls().lock().unwrap().clear();

    let mut config = EngineConfig::new(Root::of::<MockAttentionRoutingRoot>());
    config.viewport = Size::new(px(1440.0), px(960.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start headless app");
    app.first_render().expect("first render");

    assert!(
        pump_until(&mut app, "需要输入生产环境 API Key"),
        "expected Attention Inbox rows to render"
    );
    assert!(app.shows("前往工作区输入 →"));
    assert!(app.shows("前往工作区填写 →"));
    assert!(app.shows("允许一次"));
    assert!(
        app.press("id:gate-gate_secret_1-submit").is_err(),
        "input_request submit button must be suppressed in Attention Inbox"
    );
    assert!(
        app.press("id:gate-gate_vr_2-provide_and_retry").is_err(),
        "verify_required provide_and_retry button must be suppressed in Attention Inbox"
    );

    // Standard permission gate still resolves in one click from Attention Inbox.
    app.press("id:gate-gate_perm_3-allow_once")
        .expect("standard permission gate must retain immediate resolve");
    advance(&mut app, 200);
    assert!(
        recorded_calls()
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "gate.resolve"
                && p["gateId"] == "gate_perm_3"
                && p["choice"] == "allow_once"),
        "standard permission gate must call gate.resolve immediately"
    );

    // Clicking primary navigation CTA on input_request routes to Task Workspace without resolving.
    app.press("id:gate-gate_secret_1-goto-workspace")
        .expect("press goto workspace CTA");
    assert!(
        pump_until(&mut app, "敏感输入（已掩码，不落盘）"),
        "expected Task Workspace secret input control to render"
    );
    assert!(
        !recorded_calls()
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "gate.resolve" && p["gateId"] == "gate_secret_1"),
        "routing to Task Workspace must NOT call gate.resolve"
    );

    // Clicking submit with empty input in Task Workspace shows inline validation feedback and blocks RPC.
    app.press("id:gate-gate_secret_1-submit")
        .expect("press submit with empty secret");
    assert!(
        pump_until(&mut app, "敏感输入不能为空，请填写后再提交"),
        "expected inline validation error when submitting empty secret"
    );
    assert!(
        !recorded_calls()
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "gate.resolve" && p["gateId"] == "gate_secret_1"),
        "empty submit must NOT call gate.resolve"
    );

    // Typing a non-empty secret and submitting succeeds.
    app.type_text("id:input-gate-note-gate_secret_1", "prod-api-key-999")
        .expect("type secret");
    app.press("id:gate-gate_secret_1-submit")
        .expect("press submit with non-empty secret");
    advance(&mut app, 250);
    let resolved = recorded_calls()
        .lock()
        .unwrap()
        .iter()
        .find(|(m, p)| m == "gate.resolve" && p["gateId"] == "gate_secret_1")
        .cloned()
        .expect("non-empty submit must call gate.resolve");
    assert_eq!(resolved.1["choice"], "submit");
    assert_eq!(resolved.1["note"], "prod-api-key-999");
}
