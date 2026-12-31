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
                    "verifyCommands": [],
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "createdAt": 900,
                    "updatedAt": 1000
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

    // Switch to settings tab -> loads policy rules and renders the allowlist card.
    app.press("role:button[连接与设置]")
        .expect("open settings tab");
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
