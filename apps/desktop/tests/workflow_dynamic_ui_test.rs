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

struct WfMock {
    version: i64,
    nodes: Vec<Value>,
    mutations: Vec<Value>,
    gate_resolves: Vec<Value>,
    fail_next_version_conflict: bool,
    verify_gate_open: bool,
    child_gate_open: bool,
    trace: Vec<String>,
}

impl Default for WfMock {
    fn default() -> Self {
        Self {
            version: 1,
            nodes: vec![
                json!({
                    "nodeId": "impl", "id": "impl", "title": "实现模块", "kind": "command", "kindLabel": "命令验证",
                    "status": "done", "childTaskId": null, "childStatus": null, "childOpenGates": 0, "blockedByChildGate": false,
                    "attempt": 1, "summary": "实现文件已生成", "updatedAt": 1000,
                    "dependsOn": [], "command": "echo impl > impl.txt", "goal": null, "verifyCommands": [], "optional": false, "locked": false, "protectedPaths": [], "origin": "builtin"
                }),
                json!({
                    "nodeId": "verify", "id": "verify", "title": "独立复验", "kind": "command", "kindLabel": "命令验证",
                    "status": "pending", "childTaskId": null, "childStatus": null, "childOpenGates": 0, "blockedByChildGate": false,
                    "attempt": 0, "summary": "", "updatedAt": 1000,
                    "dependsOn": ["impl"], "command": "test -f impl.txt", "goal": null, "verifyCommands": [], "optional": false, "locked": false, "protectedPaths": [], "origin": "builtin"
                }),
            ],
            mutations: Vec::new(),
            gate_resolves: Vec::new(),
            fail_next_version_conflict: false,
            verify_gate_open: true,
            child_gate_open: true,
            trace: Vec::new(),
        }
    }
}

fn shared_state() -> &'static Arc<Mutex<WfMock>> {
    static S: OnceLock<Arc<Mutex<WfMock>>> = OnceLock::new();
    S.get_or_init(|| Arc::new(Mutex::new(WfMock::default())))
}

struct WfMockTransport {
    state: Arc<Mutex<WfMock>>,
}

impl RpcTransport for WfMockTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        let mut st = self.state.lock().unwrap();
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 0, "items": []},
                "missions": [{
                    "id": "task_wf_ui", "title": "动态工作流演示任务", "objective": "演示动态 DAG",
                    "status": "running", "mode": "workflow", "driverKind": "omp-rpc",
                    "autonomyProfile": "A2", "spentUsd": 0.0, "attempt": 0, "maxAttempts": 4,
                    "updatedAt": 1000, "cwd": "/tmp", "effectiveCwd": "/tmp", "phaseText": "实现中"
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
            })),
            "workstation.mission" => {
                let mut open_gates = Vec::new();
                if st.verify_gate_open {
                    open_gates.push(json!({
                        "id": "gate_verify_req", "taskId": "task_wf_ui", "kind": "verify_required", "status": "open",
                        "title": "缺少独立验收命令，暂不标记完成", "summary": "未检测到可运行的验收命令",
                        "riskClass": "high", "actionDigest": "sha256:ver1",
                        "choices": [
                            {"id": "provide_and_retry", "label": "补充命令后重验"},
                            {"id": "accept_unverified", "label": "接受未验证交付"},
                            {"id": "abort", "label": "终止任务"}
                        ],
                        "recommended": "provide_and_retry", "revision": 1, "createdAt": 1000
                    }));
                }
                let child_open_gates = if st.child_gate_open {
                    vec![json!({
                        "id": "gate_child_budget", "taskId": "task_child_9", "kind": "budget", "status": "open",
                        "title": "子任务预算上限门禁标题", "summary": "子任务已达最大自修复轮次",
                        "riskClass": "medium", "actionDigest": "sha256:ch1",
                        "choices": [
                            {"id": "continue_more", "label": "追加轮次继续自修复"},
                            {"id": "abort", "label": "终止任务"}
                        ],
                        "recommended": "continue_more", "revision": 1, "createdAt": 1001
                    })]
                } else {
                    Vec::new()
                };
                let wf_nodes: Vec<Value> = st.nodes.iter().map(|n| json!({
                    "nodeId": n["nodeId"], "id": n["id"], "title": n["title"], "kind": n["kind"],
                    "kindLabel": n["kindLabel"], "status": n["status"], "childTaskId": n["childTaskId"],
                    "childStatus": null, "childOpenGates": 0, "blockedByChildGate": false,
                    "attempt": n["attempt"], "summary": n["summary"], "updatedAt": 1000,
                    "dependsOn": n["dependsOn"], "verifyCommands": [], "optional": false, "locked": false, "protectedPaths": []
                })).collect();
                Ok(json!({
                    "task": {
                        "id": "task_wf_ui", "title": "动态工作流演示任务", "objective": "演示动态 DAG",
                        "status": "running", "mode": "workflow", "driverKind": "omp-rpc",
                        "autonomyProfile": "A2", "cwd": "/tmp", "effectiveCwd": "/tmp", "workspaceMode": "git", "isolationMode": "in-place",
                        "verifyCommands": [], "protectedPaths": [], "spentUsd": 0.0, "attempt": 0, "maxAttempts": 4,
                        "lastSeq": 0, "createdAt": 900, "updatedAt": 1000, "failureSig": "", "repeatFailCount": 0
                    },
                    "mode": "workflow", "phaseText": "实现中",
                    "openGates": open_gates, "childOpenGates": child_open_gates,
                    "plan": [], "workUnits": [], "hypotheses": [], "decisions": [], "verifications": [],
                    "workflowNodes": wf_nodes, "mobileRuns": []
                }))
            }
            "workflow.getGraph" => {
                let (gv0, n0) = (st.version, st.nodes.len());
                st.trace.push(format!("getGraph gv={} n={}", gv0, n0));
                let mp: i64 = 3;
                let layers: Vec<Vec<String>> = vec![
                    st.nodes
                        .iter()
                        .map(|n| n["nodeId"].as_str().unwrap_or("").to_string())
                        .collect(),
                ];
                Ok(json!({
                    "taskId": "task_wf_ui", "mode": "workflow", "supported": true,
                    "graphVersion": st.version, "maxParallel": mp,
                    "name": "mock-wf", "verifyCommands": [], "cwd": "/tmp", "hasParentMobile": false,
                    "spec": { "name": "mock-wf", "maxParallel": mp, "graphVersion": st.version, "nodes": st.nodes },
                    "layout": {}, "sourceTemplateId": null, "sourceTemplateVersion": null,
                    "nodes": st.nodes, "layers": layers
                }))
            }
            "workflow.mutate" => {
                let gv0 = st.version;
                st.trace.push(format!("mutate start gv={}", gv0));
                if st.fail_next_version_conflict {
                    st.fail_next_version_conflict = false;
                    return Err(RpcError::new(
                        "VERSION_CONFLICT",
                        "工作流图版本已变化（期望 v1，当前 v2）",
                    ));
                }
                st.mutations.push(params.clone());
                let ops = params["ops"].as_array().cloned().unwrap_or_default();
                let mut rewired: Vec<String> = Vec::new();
                for op in &ops {
                    match op["op"].as_str().unwrap_or("") {
                        "addNode" => {
                            let n = &op["node"];
                            let id = if n["id"].as_str().unwrap_or("").is_empty() {
                                format!("node_{}", st.nodes.len() + 1)
                            } else {
                                n["id"].as_str().unwrap_or("").to_string()
                            };
                            let deps = if n["dependsOn"]
                                .as_array()
                                .map(|a| !a.is_empty())
                                .unwrap_or(false)
                            {
                                n["dependsOn"].clone()
                            } else {
                                op["insertAfter"].clone()
                            };
                            st.nodes.push(json!({
                                "nodeId": id, "id": id, "title": n["title"], "kind": n["kind"],
                                "kindLabel": "命令验证", "status": "pending", "childTaskId": Value::Null,
                                "childStatus": Value::Null, "childOpenGates": 0, "blockedByChildGate": false,
                                "attempt": 0, "summary": "", "updatedAt": 1000, "dependsOn": deps, "command": n["command"],
                                "goal": n["goal"], "verifyCommands": [], "optional": false, "locked": false, "protectedPaths": [], "origin": "human"
                            }));
                        }
                        "removeNode" => {
                            let nid = op["nodeId"].as_str().unwrap_or("");
                            st.nodes.retain(|n| n["nodeId"].as_str() != Some(nid));
                            rewired.push(format!("bypass rewired {}", nid));
                        }
                        _ => {}
                    }
                }
                st.version += 1;
                Ok(json!({
                    "taskId": "task_wf_ui", "graphVersion": st.version, "spec": {},
                    "nodes": st.nodes, "rewiredEdges": rewired, "warnings": [],
                    "parentShouldRun": true, "idempotentReplay": false
                }))
            }
            "gate.resolve" => {
                st.gate_resolves.push(params.clone());
                let gid = params["gateId"].as_str().unwrap_or("");
                if gid == "gate_verify_req" {
                    st.verify_gate_open = false;
                }
                if gid == "gate_child_budget" {
                    st.child_gate_open = false;
                }
                Ok(json!({ "ok": true, "status": "resolved" }))
            }
            "context.events" => Ok(json!({ "events": [] })),
            "repo.diff" => Ok(json!({ "files": [], "patch": "", "summary": {} })),
            "gate.list" => Ok(json!({ "gates": [] })),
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
        "mock://wf".to_string()
    }
    fn close(&self) {}
}

#[component]
fn WfMockRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let tr = Arc::new(WfMockTransport {
        state: shared_state().clone(),
    });
    let st = Store::with_transport(tr);
    let t = st.transport().expect("transport set");
    st.start_engine_loops_with(t);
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
    }
    false
}

fn screen_has(app: &Headless, needle: &str) -> bool {
    app.screen().texts().iter().any(|t| t.contains(needle))
}

fn pump_until_screen(app: &mut Headless, needle: &str) -> bool {
    for _ in 0..60 {
        advance(app, 100);
        if screen_has(app, needle) {
            return true;
        }
    }
    false
}

#[test]
fn headless_dynamic_workflow_child_gates_add_conflict_remove_flow() {
    unsafe {
        std::env::set_var(
            "WORKSTATION_CORE_SOCKET",
            format!(
                "/tmp/workstation-wf-headless-nonexistent-{}.sock",
                std::process::id()
            ),
        );
    }
    *shared_state().lock().unwrap() = WfMock::default();

    let mut config = EngineConfig::new(Root::of::<WfMockRoot>());
    config.viewport = Size::new(px(1440.0), px(980.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start Headless");
    app.first_render().expect("first render");

    // 1. Session tab: parent verify_required gate + childOpenGates both rendered and directly actionable.
    assert!(
        pump_until_screen(&mut app, "子任务门禁 · 可直接在此裁决，无需进入子任务"),
        "child gates banner rendered on parent workspace"
    );
    assert!(screen_has(&app, "子任务预算上限门禁标题"));

    app.type_text("id:input-gate-note-gate_verify_req", "cargo test --lib")
        .expect("type verify command note into gate field");
    app.press("id:gate-gate_verify_req-provide_and_retry")
        .expect("press provide_and_retry button");
    for _ in 0..50 {
        advance(&mut app, 80);
        if shared_state()
            .lock()
            .unwrap()
            .gate_resolves
            .iter()
            .any(|g| g["gateId"] == "gate_verify_req")
        {
            break;
        }
    }
    {
        let st = shared_state().lock().unwrap();
        let g = st
            .gate_resolves
            .iter()
            .find(|g| g["gateId"] == "gate_verify_req")
            .expect("verify gate resolve issued");
        assert_eq!(g["choice"], "provide_and_retry");
        assert_eq!(
            g["note"], "cargo test --lib",
            "typed note must be sent to gate.resolve"
        );
    }

    // Child budget gate resolved directly from parent dashboard (no need to enter child task).
    for _ in 0..50 {
        advance(&mut app, 80);
        if !screen_has(&app, "子任务预算上限门禁标题") {
            break;
        }
    }
    assert!(app.shows("追加轮次继续自修复") || screen_has(&app, "追加轮次继续自修复"));
    let pressed_child = app.press("id:gate-gate_child_budget-continue_more").is_ok();
    assert!(pressed_child, "child gate button clickable by test id");
    for _ in 0..50 {
        advance(&mut app, 80);
        if shared_state()
            .lock()
            .unwrap()
            .gate_resolves
            .iter()
            .any(|g| g["gateId"] == "gate_child_budget")
        {
            break;
        }
    }
    assert!(
        shared_state()
            .lock()
            .unwrap()
            .gate_resolves
            .iter()
            .any(|g| g["gateId"] == "gate_child_budget" && g["choice"] == "continue_more")
    );

    // 2. Switch to context -> DAG subtab.
    app.press("id:tab-context").expect("switch to context tab");
    advance(&mut app, 200);
    app.press("id:ctx-sub-dag").expect("switch to DAG subtab");
    assert!(
        pump_until(&mut app, "工作流 DAG · 动态编排"),
        "DAG heading visible"
    );
    assert!(
        pump_until(&mut app, "图 v1"),
        "graph version badge v1 visible"
    );
    assert!(screen_has(&app, "实现模块") && screen_has(&app, "独立复验"));

    // 3. Add node via modal.
    app.press("id:btn-wf-add-node")
        .expect("open add node modal");
    assert!(
        pump_until(&mut app, "动态工作流节点编辑"),
        "wf node modal opened"
    );
    app.type_text("id:input-wf-node-id", "dyn_test").unwrap();
    app.type_text("id:input-wf-node-title", "动态补充测试")
        .unwrap();
    app.type_text("id:input-wf-node-command", "touch dynamic_ui.txt")
        .unwrap();
    advance(&mut app, 150);
    app.press("id:btn-wf-save-node").expect("press save node");

    let mut saved = false;
    for _ in 0..60 {
        advance(&mut app, 100);
        if !screen_has(&app, "动态工作流节点编辑")
            && screen_has(&app, "动态补充测试")
            && app.shows("图 v2")
        {
            saved = true;
            break;
        }
    }
    assert!(
        saved,
        "added node appears in DAG with bumped version v2; trace={:?}",
        shared_state().lock().unwrap().trace
    );
    {
        let st = shared_state().lock().unwrap();
        assert_eq!(st.mutations.len(), 1);
        assert_eq!(st.mutations[0]["expectedGraphVersion"], 1);
        assert_eq!(st.mutations[0]["ops"][0]["op"], "addNode");
        assert_eq!(st.mutations[0]["ops"][0]["node"]["title"], "动态补充测试");
        assert_eq!(
            st.mutations[0]["ops"][0]["node"]["command"],
            "touch dynamic_ui.txt"
        );
    }

    // 4. Version conflict on save -> modal stays open with draft; second save succeeds.
    shared_state().lock().unwrap().fail_next_version_conflict = true;
    app.press("id:btn-wf-add-node")
        .expect("open add node modal for conflict test");
    assert!(pump_until(&mut app, "动态工作流节点编辑"));
    app.type_text("id:input-wf-node-title", "冲突测试节点")
        .unwrap();
    advance(&mut app, 100);
    app.press("id:btn-wf-save-node")
        .expect("save causing conflict");
    assert!(
        pump_until_screen(&mut app, "草稿已保留"),
        "version conflict notice shown and draft preserved"
    );
    assert!(
        screen_has(&app, "动态工作流节点编辑"),
        "modal must stay open on VERSION_CONFLICT so user doesn't lose draft"
    );

    app.press("id:btn-wf-save-node")
        .expect("save again after conflict refresh");
    let mut retry_ok = false;
    for _ in 0..60 {
        advance(&mut app, 100);
        if !screen_has(&app, "动态工作流节点编辑") && screen_has(&app, "冲突测试节点")
        {
            retry_ok = true;
            break;
        }
    }
    assert!(retry_ok, "second save after refresh succeeds");
    {
        let st = shared_state().lock().unwrap();
        let last_save = st.mutations.last().unwrap();
        assert_eq!(last_save["ops"][0]["op"], "addNode");
        assert_eq!(
            last_save["ops"][0]["node"]["title"], "冲突测试节点",
            "draft title typed before conflict must be preserved and submitted on retry"
        );
    }

    // 5. Remove node with bypass preview modal.
    app.press("id:wf-remove-dyn_test")
        .expect("press remove on dyn_test");
    assert!(
        pump_until(&mut app, "确认移除工作流节点"),
        "remove confirm modal opened"
    );
    assert!(screen_has(&app, "bypass 自动接线"));
    app.press("id:btn-wf-confirm-remove")
        .expect("confirm remove");
    let mut removed = false;
    for _ in 0..60 {
        advance(&mut app, 100);
        if !screen_has(&app, "确认移除工作流节点") && !screen_has(&app, "动态补充测试")
        {
            removed = true;
            break;
        }
    }
    assert!(removed, "removed node disappears from DAG after confirm");
    let st = shared_state().lock().unwrap();
    let last_mut = st.mutations.last().unwrap();
    assert_eq!(last_mut["ops"][0]["op"], "removeNode");
    assert_eq!(last_mut["ops"][0]["nodeId"], "dyn_test");
    assert_eq!(last_mut["ops"][0]["rewire"], "bypass");
}
