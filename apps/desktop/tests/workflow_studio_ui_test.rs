use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::Store;
use workstation_desktop::studio_model as sm;
use workstation_desktop::theme;
use workstation_desktop::views::shell::app_shell;

struct MockStudioServer {
    ts: i64,
    templates: Vec<Value>,
    tpl_versions: HashMap<String, Vec<Value>>,
    instance_gv: i64,
    instance_spec: Value,
    instance_layout: Value,
    instance_merged_nodes: Vec<Value>,
    history: Vec<Value>,
    apply_calls: Vec<Value>,
    layout_calls: Vec<Value>,
    save_draft_calls: Vec<Value>,
    publish_calls: Vec<Value>,
    mutate_calls: Vec<Value>,
    fail_next_apply_conflict: bool,
    next_tpl_num: i64,
}

const INST_TID: &str = "task_wf_studio_inst";

impl MockStudioServer {
    fn new() -> Self {
        let mk_spec = |name: &str, nodes: Vec<Value>| json!({ "name": name, "maxParallel": 3, "graphVersion": 1, "nodes": nodes });
        let builtin1_nodes = vec![
            json!({ "id": "impl", "title": "理解与代码实现", "kind": "agent", "goal": "实现 {{goal}}", "dependsOn": [], "timeoutSec": 2700, "autoRetry": 0, "locked": false }),
            json!({ "id": "verify", "title": "独立命令复验", "kind": "command", "command": null, "dependsOn": ["impl"], "timeoutSec": 900, "autoRetry": 1, "locked": true }),
        ];
        let builtin2_nodes = vec![
            json!({ "id": "impl", "title": "iOS 特性代码实现", "kind": "agent", "goal": "iOS {{goal}}", "dependsOn": [], "timeoutSec": 2700 }),
            json!({ "id": "unit_test", "title": "单元测试独立复验", "kind": "command", "command": null, "dependsOn": ["impl"], "timeoutSec": 1800 }),
            json!({ "id": "ios_ui_verify", "title": "iOS 构建安装与 UI 自动化验收", "kind": "mobile", "mobile": {"platform":"ios","steps":[]}, "dependsOn": ["unit_test"], "timeoutSec": 2400 }),
        ];
        let mut s = Self {
            ts: 10_000,
            templates: Vec::new(),
            tpl_versions: HashMap::new(),
            instance_gv: 1,
            instance_spec: mk_spec(
                "实例图",
                vec![
                    json!({ "id": "a", "title": "基础节点A", "kind": "command", "command": "echo a > a.txt", "dependsOn": [], "timeoutSec": 60, "locked": false }),
                    json!({ "id": "b", "title": "下游节点B", "kind": "command", "command": "touch b.txt", "dependsOn": ["a"], "timeoutSec": 60, "locked": false }),
                ],
            ),
            instance_layout: json!({ "nodes": { "a": {"x": 40.0, "y": 60.0}, "b": {"x": 320.0, "y": 60.0} }, "panX": 20.0, "panY": 20.0, "zoom": 1.0 }),
            instance_merged_nodes: Vec::new(),
            history: vec![
                json!({ "graphVersion": 1, "previousVersion": 1, "actor": "launch", "reason": "初始拓扑", "opsCount": 0, "nodeCount": 2, "createdAt": 9000, "hasSnapshot": true }),
            ],
            apply_calls: Vec::new(),
            layout_calls: Vec::new(),
            save_draft_calls: Vec::new(),
            publish_calls: Vec::new(),
            mutate_calls: Vec::new(),
            fail_next_apply_conflict: false,
            next_tpl_num: 1,
        };
        let b1 = mk_spec("标准双阶段交付", builtin1_nodes);
        let b2 = mk_spec("iOS 特性全链路交付", builtin2_nodes);
        s.insert_builtin("wft-builtin-delivery", "标准双阶段交付", b1);
        s.insert_builtin("wft-builtin-ios-feature", "iOS 特性全链路交付", b2);
        s.rebuild_instance_nodes(None);
        s
    }

    fn next_ts(&mut self) -> i64 {
        self.ts += 17;
        self.ts
    }

    fn insert_builtin(&mut self, id: &str, name: &str, spec: Value) {
        let t = json!({
            "id": id, "name": name, "description": format!("内置模板 {}", name), "category": if id.contains("ios") { "ios" } else { "delivery" },
            "tags": ["内置"], "builtin": true, "headVersion": 1, "publishedSpec": spec, "layout": json!({}),
            "draft": Value::Null, "hasDraft": false, "archived": false, "useCount": 0, "lastUsedAt": 0,
            "createdAt": 1000, "updatedAt": 1000,
        });
        self.templates.push(t);
        let spec_clone = spec.clone();
        self.tpl_versions.insert(id.to_string(), vec![json!({ "version": 1, "spec": spec_clone, "layout": {}, "note": "初始版本", "createdAt": 1000 })]);
    }

    fn rebuild_instance_nodes(
        &mut self,
        prev_statuses: Option<&HashMap<String, (String, i64, String)>>,
    ) {
        let old: HashMap<String, (String, i64, String)> = match prev_statuses {
            Some(m) => m.clone(),
            None => self
                .instance_merged_nodes
                .iter()
                .map(|n| {
                    let id = n["nodeId"].as_str().unwrap_or("").to_string();
                    (
                        id,
                        (
                            n["status"].as_str().unwrap_or("pending").to_string(),
                            n["attempt"].as_i64().unwrap_or(0),
                            n["summary"].as_str().unwrap_or("").to_string(),
                        ),
                    )
                })
                .collect(),
        };
        self.instance_merged_nodes = self.instance_spec["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|n| {
                let id = n["id"].as_str().unwrap_or("").to_string();
                let (st, att, sum) =
                    old.get(&id)
                        .cloned()
                        .unwrap_or(("pending".into(), 0, String::new()));
                let mut v = n.clone();
                v["nodeId"] = json!(id);
                v["kindLabel"] = json!(sm::node_kind_label_zh(
                    v["kind"].as_str().unwrap_or("command")
                ));
                v["status"] = json!(st);
                v["attempt"] = json!(att);
                v["summary"] = json!(sum);
                v["childTaskId"] = Value::Null;
                v["childStatus"] = Value::Null;
                v["childOpenGates"] = json!(0);
                v["blockedByChildGate"] = json!(false);
                v["updatedAt"] = json!(1000);
                if v.get("dependsOn").is_none() {
                    v["dependsOn"] = json!([]);
                }
                if v.get("verifyCommands").is_none() {
                    v["verifyCommands"] = json!([]);
                }
                if v.get("optional").is_none() {
                    v["optional"] = json!(false);
                }
                if v.get("locked").is_none() {
                    v["locked"] = json!(false);
                }
                if v.get("protectedPaths").is_none() {
                    v["protectedPaths"] = json!([]);
                }
                v
            })
            .collect();
    }

    fn summary_of(t: &Value) -> Value {
        let spec_nodes = t["publishedSpec"]["nodes"]
            .as_array()
            .map(|a| a.len() as i64)
            .or_else(|| {
                t["draft"]["spec"]["nodes"]
                    .as_array()
                    .map(|a| a.len() as i64)
            })
            .unwrap_or(0);
        json!({
            "id": t["id"], "name": t["name"], "description": t["description"], "category": t["category"], "tags": t["tags"],
            "builtin": t["builtin"], "headVersion": t["headVersion"], "nodeCount": spec_nodes,
            "hasDraft": t["draft"].is_object(), "archived": t["archived"], "useCount": t["useCount"],
            "lastUsedAt": t["lastUsedAt"], "createdAt": t["createdAt"], "updatedAt": t["updatedAt"],
        })
    }

    fn versions_meta(&self, id: &str) -> Vec<Value> {
        let mut list: Vec<Value> = self
            .tpl_versions
            .get(id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|v| {
                json!({
                    "version": v["version"], "note": v["note"], "createdAt": v["createdAt"],
                    "nodeCount": v["spec"]["nodes"].as_array().map(|a| a.len()).unwrap_or(0),
                })
            })
            .collect();
        list.sort_by_key(|v| -(v["version"].as_i64().unwrap_or(0)));
        list
    }

    fn detail(&self, id: &str) -> Result<Value, RpcError> {
        let t = self
            .templates
            .iter()
            .find(|t| t["id"] == id)
            .ok_or_else(|| RpcError::new("NOT_FOUND", "tpl not found"))?;
        Ok(json!({ "template": t, "versions": self.versions_meta(id) }))
    }

    fn call_inner(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 0, "items": []},
                "missions": [{
                    "id": INST_TID, "title": "实例工作流任务标题", "objective": "实例编排", "status": "running", "mode": "workflow",
                    "driverKind": "omp-rpc", "autonomyProfile": "A2", "spentUsd": 0.0, "attempt": 1, "maxAttempts": 4,
                    "updatedAt": 1000, "cwd": "/tmp", "effectiveCwd": "/tmp", "phaseText": "执行中"
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": INST_TID, "title": "实例工作流任务标题", "objective": "实例编排", "status": "running", "mode": "workflow",
                    "driverKind": "omp-rpc", "autonomyProfile": "A2", "cwd": "/tmp", "effectiveCwd": "/tmp", "workspaceMode": "git", "isolationMode": "in-place",
                    "verifyCommands": ["true"], "protectedPaths": [], "spentUsd": 0.0, "attempt": 1, "maxAttempts": 4,
                    "lastSeq": 0, "createdAt": 900, "updatedAt": 1000, "failureSig": "", "repeatFailCount": 0
                },
                "mode": "workflow", "phaseText": "执行中", "openGates": [], "childOpenGates": [],
                "plan": [], "workUnits": [], "hypotheses": [], "decisions": [], "verifications": [],
                "workflowNodes": self.instance_merged_nodes, "mobileRuns": []
            })),
            "context.events" => Ok(json!({ "events": [] })),
            "repo.diff" => Ok(json!({ "files": [], "patch": "", "summary": {} })),
            "gate.list" => Ok(json!({ "gates": [] })),
            "workflow.listTemplates" => {
                let cat = params["category"].as_str().unwrap_or("all");
                let q = params["query"].as_str().unwrap_or("");
                let inc_arch = params["includeArchived"].as_bool().unwrap_or(false);
                let mut list: Vec<Value> = self
                    .templates
                    .iter()
                    .filter(|t| {
                        (inc_arch || !t["archived"].as_bool().unwrap_or(false))
                            && (cat.is_empty()
                                || cat == "all"
                                || t["category"].as_str() == Some(cat))
                            && (q.is_empty()
                                || t["name"].as_str().unwrap_or("").contains(q)
                                || t["description"].as_str().unwrap_or("").contains(q))
                    })
                    .map(Self::summary_of)
                    .collect();
                list.sort_by_key(|t| -(t["updatedAt"].as_i64().unwrap_or(0)));
                Ok(json!({ "templates": list, "total": list.len() }))
            }
            "workflow.getTemplate" => {
                let id = params["id"].as_str().unwrap_or("");
                self.detail(id)
            }
            "workflow.createTemplate" => {
                let id = format!("wft_user_{}", self.next_tpl_num);
                self.next_tpl_num += 1;
                let now = self.next_ts();
                let publish = params["publish"].as_bool().unwrap_or(true);
                let spec = params["spec"].clone();
                let name = params["name"].as_str().unwrap_or("模板").to_string();
                let t = json!({
                    "id": id, "name": name, "description": params["description"].as_str().unwrap_or(""),
                    "category": params["category"].as_str().unwrap_or("custom"), "tags": params["tags"].clone(),
                    "builtin": false, "headVersion": if publish { 1 } else { 0 },
                    "publishedSpec": if publish { spec.clone() } else { Value::Null },
                    "layout": params["layout"].clone(),
                    "draft": if publish { Value::Null } else { json!({"spec": spec, "layout": params["layout"], "name": name}) },
                    "hasDraft": !publish, "archived": false, "useCount": 0, "lastUsedAt": 0,
                    "createdAt": now, "updatedAt": now,
                });
                self.templates.push(t);
                if publish {
                    self.tpl_versions.insert(id.clone(), vec![json!({
                        "version": 1, "spec": spec, "layout": params["layout"], "note": "初始版本 v1", "createdAt": now,
                    })]);
                }
                self.detail(&id)
            }
            "workflow.saveDraft" => {
                let id = params["id"].as_str().unwrap_or("");
                let idx = self
                    .templates
                    .iter()
                    .position(|t| t["id"] == id)
                    .ok_or_else(|| RpcError::new("NOT_FOUND", "tpl missing"))?;
                if self.templates[idx]["builtin"].as_bool().unwrap_or(false) {
                    return Err(RpcError::new("INVALID_INPUT", "builtin readonly"));
                }
                let cur_updated = self.templates[idx]["updatedAt"].as_i64().unwrap_or(0);
                if params["force"].as_bool() != Some(true)
                    && let Some(exp) = params["expectedUpdatedAt"].as_i64()
                    && exp != cur_updated
                {
                    return Err(RpcError::new("VERSION_CONFLICT", "draft updated elsewhere"));
                }
                self.save_draft_calls.push(params.clone());
                let now = self.next_ts();
                let spec = params["spec"].clone();
                self.templates[idx]["draft"] = json!({ "spec": spec, "layout": params["layout"], "baseVersion": self.templates[idx]["headVersion"], "savedAt": now });
                self.templates[idx]["updatedAt"] = json!(now);
                if let Some(n) = params["name"].as_str() {
                    self.templates[idx]["name"] = json!(n);
                }
                let row = self.templates[idx].clone();
                Ok(
                    json!({ "id": id, "savedAt": now, "updatedAt": now, "headVersion": row["headVersion"], "hasDraft": true, "draft": row["draft"] }),
                )
            }
            "workflow.publishTemplate" => self.publish_with_params(&params),
            "workflow.rollbackTemplate" => {
                let id = params["templateId"].as_str().unwrap_or("");
                let ver = params["version"].as_i64().unwrap_or(1);
                let hist = self
                    .tpl_versions
                    .get(id)
                    .and_then(|l| l.iter().find(|v| v["version"] == ver))
                    .cloned()
                    .ok_or_else(|| RpcError::new("NOT_FOUND", "version missing"))?;
                let p = json!({ "id": id, "spec": hist["spec"], "layout": hist["layout"], "note": format!("回滚自 v{}", ver), "expectedHeadVersion": params.get("expectedHeadVersion").cloned().unwrap_or(Value::Null) });
                self.publish_with_params(&p)
            }
            "workflow.listTemplateVersions" => {
                let id = params["templateId"].as_str().unwrap_or("");
                let list = self.versions_meta(id);
                Ok(json!({ "templateId": id, "total": list.len(), "versions": list }))
            }
            "workflow.getTemplateVersion" => {
                let id = params["templateId"].as_str().unwrap_or("");
                let ver = params["version"].as_i64().unwrap_or(0);
                let v = self
                    .tpl_versions
                    .get(id)
                    .and_then(|l| l.iter().find(|v| v["version"] == ver))
                    .ok_or_else(|| RpcError::new("NOT_FOUND", "ver missing"))?;
                Ok(
                    json!({ "templateId": id, "version": ver, "spec": v["spec"], "layout": v["layout"], "note": v["note"], "createdAt": v["createdAt"] }),
                )
            }
            "workflow.duplicateTemplate" => {
                let src_id = params["id"].as_str().unwrap_or("");
                let detail = self.detail(src_id)?;
                let mut spec = detail["template"]["publishedSpec"].clone();
                let name = params["name"].as_str().unwrap_or("副本").to_string();
                if spec.is_null() {
                    spec = detail["template"]["draft"]["spec"].clone();
                }
                self.call_inner("workflow.createTemplate", json!({ "name": name, "spec": spec, "layout": detail["template"]["layout"], "publish": true }))
            }
            "workflow.archiveTemplate" => {
                let id = params["id"].as_str().unwrap_or("");
                if let Some(t) = self.templates.iter_mut().find(|t| t["id"] == id) {
                    t["archived"] = params["archived"].clone();
                }
                Ok(json!({ "id": id, "archived": params["archived"] }))
            }
            "workflow.validate" => {
                let mode = params["mode"].as_str().unwrap_or("instance");
                let nodes: Vec<sm::StudioNodeSpec> = params["spec"]["nodes"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|v| serde_json::from_value(v).ok())
                    .collect();
                let mp = params["spec"]["maxParallel"].as_u64().unwrap_or(3) as usize;
                let v = sm::local_validate(&nodes, mp, "/tmp", &["true".into()], &[], false, mode);
                let mut vv = serde_json::to_value(v).unwrap_or(Value::Null);
                vv["detectedCommands"] = json!(["true"]);
                Ok(vv)
            }
            "workflow.getGraph" => {
                let spec_nodes = self.instance_spec["nodes"].clone();
                Ok(json!({
                    "taskId": INST_TID, "mode": "workflow", "supported": true,
                    "graphVersion": self.instance_gv, "maxParallel": self.instance_spec["maxParallel"].as_i64().unwrap_or(3),
                    "name": self.instance_spec["name"].as_str().unwrap_or("实例图"), "spec": self.instance_spec,
                    "layout": self.instance_layout, "sourceTemplateId": Value::Null, "sourceTemplateVersion": Value::Null,
                    "nodes": self.instance_merged_nodes, "layers": [], "verifyCommands": ["true"], "cwd": "/tmp", "hasParentMobile": false,
                    "specNodesUnused": spec_nodes,
                }))
            }
            "workflow.applySpec" => {
                self.apply_calls.push(params.clone());
                if self.fail_next_apply_conflict {
                    self.fail_next_apply_conflict = false;
                    self.instance_gv += 1;
                    return Err(RpcError::new("VERSION_CONFLICT", "线上图已被外部修改到 v2"));
                }
                let exp = params["expectedGraphVersion"].as_i64();
                if let Some(e) = exp
                    && e != self.instance_gv
                {
                    return Err(RpcError::new("VERSION_CONFLICT", "version mismatch"));
                }
                let prev_gv = self.instance_gv;
                self.instance_gv += 1;
                self.instance_spec = params["spec"].clone();
                self.instance_spec["graphVersion"] = json!(self.instance_gv);
                if params.get("layout").is_some() {
                    self.instance_layout = params["layout"].clone();
                }
                self.rebuild_instance_nodes(None);
                self.history.insert(0, json!({
                    "graphVersion": self.instance_gv, "previousVersion": prev_gv, "actor": "desktop-nsh-studio",
                    "reason": params["reason"].as_str().unwrap_or("应用图"), "opsCount": 1,
                    "nodeCount": self.instance_merged_nodes.len(), "createdAt": self.ts, "hasSnapshot": true,
                }));
                Ok(json!({
                    "taskId": INST_TID, "graphVersion": self.instance_gv, "previousVersion": prev_gv,
                    "spec": self.instance_spec, "nodes": self.instance_merged_nodes, "layout": self.instance_layout,
                    "warnings": [], "noop": false, "idempotentReplay": false,
                    "diff": { "summary": { "text": "已应用" } },
                    "preflight": { "ok": true, "errors": [], "warnings": [], "hints": [], "stats": {} },
                }))
            }
            "workflow.saveLayout" => {
                self.layout_calls.push(params.clone());
                self.instance_layout = params["layout"].clone();
                Ok(json!({ "ok": true, "graphVersion": self.instance_gv }))
            }
            "workflow.history" => {
                Ok(json!({ "currentGraphVersion": self.instance_gv, "versions": self.history }))
            }
            "workflow.mutate" => {
                self.mutate_calls.push(params.clone());
                self.history.insert(
                    0,
                    json!({ "graphVersion": self.instance_gv + 1, "actor": "mutate" }),
                );
                Ok(json!({ "graphVersion": self.instance_gv + 1 }))
            }
            _ => Ok(json!({})),
        }
    }
}

// Clean standalone helper for publish with explicit params (kept outside impl to avoid closure noise).
struct StudioTransport {
    server: Arc<Mutex<MockStudioServer>>,
}

impl RpcTransport for StudioTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        let mut srv = self.server.lock().unwrap();
        if method == "workflow.publishTemplate" {
            return srv.publish_with_params(&params);
        }
        srv.call_inner(method, params)
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "mock-studio".into()
    }
    fn endpoint_label(&self) -> String {
        "mock://studio".into()
    }
    fn close(&self) {}
}

impl MockStudioServer {
    fn publish_with_params(&mut self, params: &Value) -> Result<Value, RpcError> {
        let id = params["id"].as_str().unwrap_or("").to_string();
        let idx = self
            .templates
            .iter()
            .position(|t| t["id"] == id)
            .ok_or_else(|| RpcError::new("NOT_FOUND", "tpl missing"))?;
        if self.templates[idx]["builtin"].as_bool().unwrap_or(false) {
            return Err(RpcError::new("INVALID_INPUT", "builtin readonly"));
        }
        let cur_hv = self.templates[idx]["headVersion"].as_i64().unwrap_or(0);
        if let Some(e) = params.get("expectedHeadVersion").and_then(Value::as_i64)
            && e != cur_hv
        {
            return Err(RpcError::new("VERSION_CONFLICT", "headVersion changed"));
        }
        let spec = if params.get("spec").map(|s| s.is_object()).unwrap_or(false) {
            params["spec"].clone()
        } else {
            self.templates[idx]["draft"]["spec"].clone()
        };
        if !spec.is_object() {
            return Err(RpcError::new("INVALID_INPUT", "no spec to publish"));
        }
        let note = params["note"].as_str().unwrap_or("").to_string();
        self.publish_calls.push(params.clone());
        let new_hv = cur_hv + 1;
        let now = self.next_ts();
        let layout = params
            .get("layout")
            .cloned()
            .filter(|l| l.is_object())
            .unwrap_or_else(|| self.templates[idx]["layout"].clone());
        self.templates[idx]["headVersion"] = json!(new_hv);
        self.templates[idx]["publishedSpec"] = spec.clone();
        self.templates[idx]["layout"] = layout.clone();
        self.templates[idx]["draft"] = Value::Null;
        self.templates[idx]["updatedAt"] = json!(now);
        let list = self.tpl_versions.entry(id.clone()).or_default();
        list.push(json!({ "version": new_hv, "spec": spec, "layout": layout, "note": note, "createdAt": now }));
        Ok(json!({
            "id": id, "version": new_hv, "headVersion": new_hv, "spec": spec, "layout": layout,
            "savedAt": now, "updatedAt": now, "note": note,
            "validation": { "ok": true, "errors": [], "warnings": [], "hints": [], "stats": {} },
        }))
    }
}

fn serial_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

static SHARED_MOCK: OnceLock<Arc<Mutex<MockStudioServer>>> = OnceLock::new();
static SHARED_STORE: OnceLock<Store> = OnceLock::new();
type EngineHook = Box<dyn FnOnce(&Store) + Send>;
static ENGINE_HOOK: OnceLock<Mutex<Option<EngineHook>>> = OnceLock::new();

fn on_engine<R: Send + 'static>(
    app: &mut Headless,
    f: impl FnOnce(&Store) -> R + Send + 'static,
) -> R {
    let out: Arc<Mutex<Option<R>>> = Arc::new(Mutex::new(None));
    let out_c = out.clone();
    *ENGINE_HOOK.get_or_init(|| Mutex::new(None)).lock().unwrap() =
        Some(Box::new(move |st: &Store| {
            *out_c.lock().unwrap() = Some(f(st));
        }));
    app.press("id:studio-test-engine-hook")
        .expect("press engine hook button");
    app.run_for(Duration::from_millis(30)).ok();
    app.settle();
    let v = out.lock().unwrap().take();
    v.expect("engine hook executed and produced result")
}
fn shared_mock() -> Arc<Mutex<MockStudioServer>> {
    SHARED_MOCK
        .get_or_init(|| Arc::new(Mutex::new(MockStudioServer::new())))
        .clone()
}
fn lock_shared() -> std::sync::MutexGuard<'static, MockStudioServer> {
    SHARED_MOCK
        .get_or_init(|| Arc::new(Mutex::new(MockStudioServer::new())))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

#[component]
fn StudioTestRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let tr = Arc::new(StudioTransport {
        server: shared_mock(),
    });
    let st = Store::with_transport(tr);
    let _ = SHARED_STORE.set(st.clone());
    let st_hook = st.clone();
    let t = st.transport().expect("transport");
    st.start_engine_loops_with(t);
    view()
        .w_full()
        .h_full()
        .child(app_shell(st))
        .child(
            view()
                .w(px(2.0))
                .h(px(2.0))
                .test_id("studio-test-engine-hook")
                .on_press(move || {
                    let f = ENGINE_HOOK.get().and_then(|m| m.lock().unwrap().take());
                    if let Some(f) = f {
                        f(&st_hook);
                    }
                }),
        )
        .into_element()
}

fn advance(app: &mut Headless, ms: u64) {
    std::thread::sleep(Duration::from_millis(ms.min(120)));
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

fn pump_steps(app: &mut Headless, steps: usize, step_ms: u64) {
    for _ in 0..steps {
        advance(app, step_ms);
    }
}

fn has_text(app: &Headless, needle: &str) -> bool {
    app.screen().texts().iter().any(|t| t.contains(needle))
}

fn wait_text(app: &mut Headless, needle: &str, steps: usize) -> bool {
    for _ in 0..steps {
        advance(app, 100);
        if has_text(app, needle) {
            return true;
        }
    }
    false
}

fn start_app() -> Headless {
    unsafe {
        std::env::set_var(
            "WORKSTATION_CORE_SOCKET",
            format!(
                "/tmp/workstation-studio-nonexistent-{}.sock",
                std::process::id()
            ),
        );
    }
    let mut config = EngineConfig::new(Root::of::<StudioTestRoot>());
    config.viewport = Size::new(px(1560.0), px(980.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start Headless");
    app.first_render().expect("first render");
    pump_steps(&mut app, 8, 80);
    app
}

#[test]
fn studio_template_canvas_connect_undo_autosave_publish_history_rollback_flow() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    *lock_shared() = MockStudioServer::new();
    let mut app = start_app();

    // 1. Enter Studio from sidebar utility item; template library renders builtins from server RPC.
    app.press("id:nav-util-workflow_studio")
        .expect("press sidebar 工作流编排");
    assert!(
        wait_text(&mut app, "标准双阶段交付", 40),
        "builtin template list loaded"
    );
    assert!(has_text(&app, "iOS 特性全链路交付"));

    // 2. Load builtin template onto canvas.
    app.press("id:studio-tpl-card-wft-builtin-delivery")
        .expect("click builtin delivery template");
    assert!(
        wait_text(&mut app, "理解与代码实现", 40),
        "impl node card rendered on canvas"
    );
    assert!(has_text(&app, "内置模板基准"));
    assert!(
        app.press("id:studio-node-verify").is_ok(),
        "click verify node card to select in Inspector"
    );

    // 3. Add a command node via quick-add button after selecting impl.
    app.press("id:studio-node-impl").expect("select impl node");
    advance(&mut app, 120);
    app.press("id:studio-add-command")
        .expect("quick add command node");
    assert!(wait_text(&mut app, "命令验证", 30));
    // New node gets id 'cmd'; select it and edit title in Inspector via real typing.
    app.press("id:studio-node-cmd")
        .expect("select new cmd node");
    advance(&mut app, 150);
    app.type_text("id:studio-ins-title", "扩展")
        .expect("type suffix into title input");
    assert!(
        wait_text(&mut app, "命令验证扩展", 30),
        "Inspector input edits canvas node title reactively"
    );

    // 4. Cycle connection attempt via port click must be rejected and reported.
    app.press("id:studio-port-out-cmd")
        .expect("start connect from cmd output port");
    assert!(
        wait_text(&mut app, "连线模式", 20),
        "connect mode indicator visible in bottom strip"
    );
    app.press("id:studio-node-impl")
        .expect("click upstream impl to try cycle edge cmd -> impl");
    assert!(
        wait_text(&mut app, "循环依赖", 30),
        "cycle rejection toast/notice shown"
    );
    // impl card still shows 起点 (0 deps), cmd added once.
    if app.press("id:studio-cancel-connect").is_ok() {
        advance(&mut app, 150);
    }

    // 5. Undo twice (undo title edit + undo add cmd), then redo twice restores both.
    app.press("id:btn-studio-undo").expect("undo 1");
    advance(&mut app, 120);
    app.press("id:btn-studio-undo").expect("undo 2");
    advance(&mut app, 200);
    assert!(
        !has_text(&app, "命令验证扩展"),
        "undo removes added node edit, has_text=false expected"
    );
    app.press("id:btn-studio-redo").expect("redo 1");
    advance(&mut app, 100);
    app.press("id:btn-studio-redo").expect("redo 2");
    assert!(
        wait_text(&mut app, "命令验证扩展", 30),
        "redo restores node and title edit"
    );

    // 6. Save-as user template from builtin (publish v1 via modal).
    app.press("id:btn-studio-save-draft")
        .expect("builtin save draft opens save-as modal");
    assert!(
        wait_text(&mut app, "保存为工作流模板", 30),
        "save-as modal opened"
    );
    app.press("id:studio-confirm-save-as")
        .expect("confirm save-as template");
    assert!(
        wait_text(&mut app, "已发布 v1", 40),
        "new user template published at v1"
    );

    // 7. Edit node param on user template -> draft autosave fires to server without bumping headVersion.
    app.press("id:studio-node-verify")
        .expect("select verify node");
    advance(&mut app, 150);
    app.type_text("id:studio-ins-command", "echo studio_ok")
        .expect("type verify command");
    let draft_before = lock_shared().save_draft_calls.len();
    pump_steps(&mut app, 35, 100); // 3.5s of manual clock for debounce + RPC
    let draft_after = lock_shared().save_draft_calls.len();
    assert!(
        draft_after > draft_before,
        "autosave must call workflow.saveDraft after debounce (before={}, after={})",
        draft_before,
        draft_after
    );
    assert_eq!(
        lock_shared()
            .templates
            .iter()
            .find(|t| t["builtin"] == false)
            .unwrap()["headVersion"],
        1,
        "draft autosave never changes published headVersion"
    );

    // 8. Publish v2 with explicit note.
    app.press("id:btn-studio-publish")
        .expect("open publish modal");
    assert!(
        wait_text(&mut app, "发布模板新版本", 30),
        "publish modal opened"
    );
    app.type_text("id:studio-input-publish-note", "第二次迭代")
        .expect("type publish note");
    app.press("id:studio-confirm-publish")
        .expect("confirm publish v2");
    assert!(
        wait_text(&mut app, "已发布 v2", 40),
        "toolbar shows published v2"
    );

    // 9. History tab shows v2/v1, compare v1 and rollback to v1 -> publishes v3.
    app.press("id:btn-studio-history-tab")
        .expect("open history tab");
    assert!(wait_text(&mut app, "模板版本历史", 30));
    assert!(
        wait_text(&mut app, "回滚发布", 30),
        "version action buttons rendered"
    );
    app.press("id:studio-tpl-ver-diff-1")
        .expect("diff v1 against current canvas");
    assert!(
        wait_text(&mut app, "当前画布差异", 30),
        "version diff preview shown"
    );
    app.press("id:studio-tpl-ver-rb-1")
        .expect("rollback publish v1");
    assert!(
        wait_text(&mut app, "已发布 v3", 40),
        "rollback created new immutable version v3"
    );
    assert_eq!(
        lock_shared()
            .templates
            .iter()
            .find(|t| t["builtin"] == false)
            .unwrap()["headVersion"],
        3
    );
}

#[test]
fn studio_instance_apply_conflict_rebase_and_layout_save_preserves_graph_version() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    *lock_shared() = MockStudioServer::new();
    let mut app = start_app();

    // Open workflow task from sidebar then context -> DAG -> 打开编排画布.
    app.press("id:task-row-task_wf_studio_inst")
        .expect("select instance task in sidebar");
    assert!(wait_text(&mut app, "实例工作流任务标题", 30));
    app.press("id:tab-context").expect("open context tab");
    advance(&mut app, 150);
    app.press("id:ctx-sub-dag").expect("open DAG subtab");
    assert!(
        wait_text(&mut app, "工作流 DAG · 动态编排", 40),
        "DAG subtab rendered"
    );
    assert!(
        wait_text(&mut app, "打开编排画布", 30),
        "studio entry button present on DAG page"
    );
    app.press("id:btn-dag-open-studio")
        .expect("open instance graph in Studio");
    assert!(wait_text(&mut app, "实例编排", 30));
    assert!(
        wait_text(&mut app, "基础节点A", 40),
        "instance nodes loaded on Studio canvas"
    );
    assert!(has_text(&app, "下游节点B"));

    // Select pending node b and edit its command in Inspector.
    app.press("id:studio-node-b").expect("select node b");
    advance(&mut app, 150);
    app.type_text("id:studio-ins-command", " && echo extra >> b.log")
        .expect("append to b command");
    assert!(
        wait_text(&mut app, "touch b.txt && echo extra >> b.log", 30),
        "edited command visible on canvas card"
    );
    assert!(
        has_text(&app, "未应用更改"),
        "dirty indicator shown for unapplied local changes"
    );

    // Simulate concurrent external graph update causing VERSION_CONFLICT on apply.
    lock_shared().fail_next_apply_conflict = true;
    app.press("id:btn-studio-apply-save")
        .expect("apply save triggering conflict");
    assert!(
        wait_text(&mut app, "本地未应用更改已保留", 40)
            || wait_text(&mut app, "本地编辑已保留", 5)
            || wait_text(&mut app, "对齐线上新版本后重试", 20),
        "conflict banner with rebase action shown"
    );
    assert!(
        has_text(&app, "touch b.txt && echo extra >> b.log"),
        "local canvas edit NOT clobbered on conflict"
    );

    // Rebase onto latest server graph version (keeps local canvas) then apply & run.
    app.press("id:btn-studio-rebase-server")
        .expect("rebase to latest server version");
    assert!(
        wait_text(&mut app, "本地画布编辑完整保留", 40),
        "rebase confirmation notice shown"
    );
    advance(&mut app, 200);
    app.press("id:btn-studio-apply-run")
        .expect("apply and run after rebase");
    assert!(
        wait_text(&mut app, "图 v3", 40),
        "after external bump v2 and successful apply graph version reaches v3"
    );
    {
        let arc = shared_mock();
        let m = arc.lock().unwrap();
        let last = m.apply_calls.last().expect("applySpec called");
        assert_eq!(
            last["expectedGraphVersion"], 2,
            "rebase updated base_graph_version to latest v2"
        );
        assert_eq!(last["start"], true, "保存并运行 sends start=true");
        assert_eq!(
            last["spec"]["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["id"] == "b")
                .unwrap()["command"],
            "touch b.txt && echo extra >> b.log"
        );
    }

    // Auto-fit / layout save must not bump graph version and must not call applySpec again.
    let apply_cnt = lock_shared().apply_calls.len();
    app.press("id:btn-studio-fit").expect("click fit canvas");
    pump_steps(&mut app, 25, 100);
    let arc2 = shared_mock();
    let m = arc2.lock().unwrap();
    assert!(
        !m.layout_calls.is_empty(),
        "layout save persisted via workflow.saveLayout"
    );
    assert_eq!(m.instance_gv, 3, "saveLayout must NOT bump graph version");
    assert_eq!(
        m.apply_calls.len(),
        apply_cnt,
        "layout-only save must not send applySpec"
    );
}

#[test]
fn studio_window_modal_owner_escape_and_timeout_and_poll_guards() {
    use workstation_desktop_core::ModalKind;
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    *lock_shared() = MockStudioServer::new();
    let mut app = start_app();

    app.press("id:task-row-task_wf_studio_inst")
        .expect("select workflow instance in sidebar");
    assert!(wait_text(&mut app, "实例工作流任务标题", 30));
    app.press("id:tab-context").expect("open context tab");
    advance(&mut app, 150);
    app.press("id:ctx-sub-dag").expect("open DAG subtab");
    assert!(wait_text(&mut app, "打开编排画布", 30));
    app.press("id:btn-dag-open-studio")
        .expect("open instance in studio");
    assert!(wait_text(&mut app, "基础节点A", 40));

    // 1. timeoutSec clear via Inspector empty input -> None on both Signal and pure core session.
    app.press("id:studio-node-b").expect("select node b");
    advance(&mut app, 120);
    let (set_ok, clear_ok, core_ok) = on_engine(&mut app, |st| {
        st.studio_set_sel_timeout("180");
        let set_ok = st
            .wf_studio
            .nodes
            .get()
            .iter()
            .any(|n| n.id == "b" && n.timeout_sec == Some(180));
        st.studio_set_sel_timeout("");
        let clear_ok = st
            .wf_studio
            .nodes
            .get()
            .iter()
            .any(|n| n.id == "b" && n.timeout_sec.is_none());
        let core = st.wf_studio.studio_core.lock().unwrap();
        let core_ok = core
            .local
            .nodes
            .iter()
            .any(|n| n.id == "b" && n.timeout_sec.is_none());
        (set_ok, clear_ok, core_ok)
    });
    assert!(set_ok, "timeout set to 180 reflected on canvas node");
    assert!(clear_ok, "empty timeout input clears timeoutSec to None");
    assert!(
        core_ok,
        "core session local snapshot synced with cleared timeout"
    );

    // 2. Modal opened from detached window belongs ONLY to that window's ModalHost.
    let (sig_open, own_det, own_main, leaked_text) = on_engine(&mut app, |st| {
        st.studio_open_save_as_in_window("studio-detached");
        (
            st.wf_studio.save_as_open.get(),
            st.studio_is_modal_open_for(ModalKind::SaveAs, "studio-detached"),
            st.studio_is_modal_open_for(ModalKind::SaveAs, "main"),
            st.wf_studio.banner_kind.get(),
        )
    });
    advance(&mut app, 120);
    assert!(sig_open, "save_as_open signal true");
    assert!(own_det && !own_main, "modal owned by detached window only");
    assert!(
        !has_text(&app, "保存为工作流模板"),
        "main window ModalHost must NOT render detached-owned modal"
    );
    let _ = leaked_text;

    // Escape in main window does NOT close detached-owned modal; Escape in detached closes it.
    let (main_esc_closed, still_open, det_esc_closed, now_closed) = on_engine(&mut app, |st| {
        let a = st.studio_escape_action_in_window("main");
        let b = st.wf_studio.save_as_open.get();
        let c = st.studio_escape_action_in_window("studio-detached");
        let d = st.wf_studio.save_as_open.get();
        (a, b, c, d)
    });
    assert!(
        !main_esc_closed && still_open,
        "Escape in main window must not close detached modal"
    );
    assert!(
        det_esc_closed && !now_closed,
        "Escape in detached window closes its modal"
    );

    // 3. Local edit survives subsequent runtime poll from server (2.5s poll must never wipe dirty canvas).
    on_engine(&mut app, |st| {
        st.studio_set_sel_command("touch b.txt && echo local_only_marker");
    });
    advance(&mut app, 120);
    {
        let mut m = lock_shared();
        m.instance_gv += 1;
        if let Some(arr) = m
            .instance_spec
            .get_mut("nodes")
            .and_then(Value::as_array_mut)
            && let Some(bn) = arr.iter_mut().find(|n| n["id"] == "b")
        {
            bn["title"] = json!("服务端外部改名B");
        }
        m.rebuild_instance_nodes(None);
    }
    on_engine(&mut app, |st| st.studio_refresh_instance_runtime());
    pump_steps(&mut app, 20, 80);
    let (cmd_survived, still_dirty) = on_engine(&mut app, |st| {
        let ok = st.wf_studio.nodes.get().iter().any(|n| {
            n.id == "b" && n.command.as_deref() == Some("touch b.txt && echo local_only_marker")
        });
        (ok, st.wf_studio.graph_dirty.get())
    });
    assert!(
        cmd_survived,
        "local unapplied edit survives external server graph bump during runtime poll"
    );
    assert!(
        still_dirty,
        "graph_dirty stays true after poll while local differs from base"
    );
}

#[test]
fn studio_instance_node_status_remains_visible_when_zoomed_out() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    use workstation_desktop::state::workflow_studio::StudioViewport;

    {
        let mut m = MockStudioServer::new();
        m.instance_spec = json!({
            "name": "四节点实例图",
            "maxParallel": 3,
            "graphVersion": 2,
            "nodes": [
                { "id": "impl", "title": "生成基础文件", "kind": "command", "command": "echo hello", "dependsOn": [], "timeoutSec": 60, "locked": false },
                { "id": "cmd", "title": "并行生成模块", "kind": "command", "command": "echo cmd", "dependsOn": ["impl"], "timeoutSec": 60, "locked": false },
                { "id": "verify", "title": "独立产物验收", "kind": "command", "command": "true", "dependsOn": ["cmd"], "timeoutSec": 60, "locked": false },
                { "id": "cmd_2", "title": "追加验收节点", "kind": "command", "command": "echo appended", "dependsOn": ["verify"], "timeoutSec": 60, "locked": false },
            ]
        });
        m.instance_layout = json!({
            "nodes": {
                "impl": {"x": 40.0, "y": 60.0},
                "cmd": {"x": 324.0, "y": 60.0},
                "verify": {"x": 608.0, "y": 60.0},
                "cmd_2": {"x": 892.0, "y": 60.0}
            },
            "panX": 20.0,
            "panY": 40.0,
            "zoom": 0.37
        });
        let done_statuses: HashMap<String, (String, i64, String)> =
            ["impl", "cmd", "verify", "cmd_2"]
                .into_iter()
                .map(|id| {
                    (
                        id.to_string(),
                        (
                            "done".to_string(),
                            1,
                            "1 条独立验收命令全部通过".to_string(),
                        ),
                    )
                })
                .collect();
        m.rebuild_instance_nodes(Some(&done_statuses));
        *lock_shared() = m;
    }

    let mut app = start_app();

    app.press("id:task-row-task_wf_studio_inst")
        .expect("select workflow instance in sidebar");
    assert!(wait_text(&mut app, "实例工作流任务标题", 30));
    app.press("id:tab-context").expect("open context tab");
    advance(&mut app, 150);
    app.press("id:ctx-sub-dag").expect("open DAG subtab");
    assert!(wait_text(&mut app, "打开编排画布", 30));
    app.press("id:btn-dag-open-studio")
        .expect("open instance in studio");
    assert!(wait_text(&mut app, "追加验收节点", 40));

    for zoom in [0.50_f64, 0.37_f64, 0.30_f64] {
        on_engine(&mut app, move |st| {
            st.wf_studio.viewport.set(StudioViewport {
                pan_x: 20.0,
                pan_y: 40.0,
                zoom,
            });
        });
        advance(&mut app, 120);
        let done_count = app
            .screen()
            .texts()
            .iter()
            .filter(|t| **t == "已完成")
            .count();
        assert!(
            done_count >= 4,
            "expected all 4 done node statuses to remain visible at zoom={zoom}, got {done_count}; texts={:?}",
            app.screen().texts()
        );
    }
}

#[test]
fn studio_a11y_ux_polish_undo_inspector_cancel_guard_and_zoom() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    use workstation_desktop::state::workflow_studio::StudioViewport;

    {
        let mut m = MockStudioServer::new();
        let statuses: HashMap<String, (String, i64, String)> = [
            (
                "a".to_string(),
                ("running".to_string(), 1, "执行基础任务中".to_string()),
            ),
            ("b".to_string(), ("pending".to_string(), 0, String::new())),
        ]
        .into_iter()
        .collect();
        m.rebuild_instance_nodes(Some(&statuses));
        *lock_shared() = m;
    }

    let mut app = start_app();

    // Open instance workflow in Studio.
    app.press("id:task-row-task_wf_studio_inst")
        .expect("select workflow instance in sidebar");
    assert!(wait_text(&mut app, "实例工作流任务标题", 30));
    app.press("id:tab-context").expect("open context tab");
    advance(&mut app, 150);
    app.press("id:ctx-sub-dag").expect("open DAG subtab");
    assert!(wait_text(&mut app, "打开编排画布", 30));
    app.press("id:btn-dag-open-studio")
        .expect("open instance in studio");
    assert!(wait_text(&mut app, "基础节点A", 40));

    // 1. Undo/Redo reactive state: initially both cannot undo/redo; after edit undo is enabled; after undo redo is enabled.
    let (can_u0, can_r0) = on_engine(&mut app, |st| (st.studio_can_undo(), st.studio_can_redo()));
    assert!(!can_u0 && !can_r0, "undo/redo start disabled");

    app.press("id:studio-node-b")
        .expect("select pending node b");
    advance(&mut app, 150);

    // 2. Inspector hierarchy & plain-Chinese copy:
    //    - 节点标题 is immediately visible
    //    - Internal node ID rename input is hidden inside collapsed Advanced section until expanded
    //    - Zero raw schema keys leak into rendered text
    assert!(
        has_text(&app, "节点标题"),
        "节点标题 must be visible in inspector"
    );
    assert!(
        !has_text(&app, "改名时会自动同步更新"),
        "internal node ID rename controls must be collapsed by default"
    );
    for forbidden in [
        "maxParallel",
        "nodeId",
        "timeoutSec",
        "protectedPaths",
        "verifyCommands",
        "autoRetry",
        "onFailure",
    ] {
        assert!(
            !has_text(&app, forbidden),
            "raw schema key {forbidden} leaked into inspector UI"
        );
    }

    app.press("id:studio-advanced-toggle")
        .expect("expand advanced node ID section");
    assert!(
        wait_text(&mut app, "改名时会自动同步更新", 20),
        "expanding Advanced reveals internal node ID rename input and hint"
    );

    // Edit title via shared UI-kit input -> Undo becomes enabled; pressing Undo disables Undo and enables Redo.
    app.type_text("id:studio-ins-title", "（已改）")
        .expect("edit node b title");
    advance(&mut app, 150);
    let (can_u1, can_r1) = on_engine(&mut app, |st| (st.studio_can_undo(), st.studio_can_redo()));
    assert!(
        can_u1 && !can_r1,
        "after edit, undo enabled and redo disabled"
    );

    app.press("id:btn-studio-undo").expect("press undo");
    advance(&mut app, 150);
    let (can_u2, can_r2) = on_engine(&mut app, |st| (st.studio_can_undo(), st.studio_can_redo()));
    assert!(
        !can_u2 && can_r2,
        "after undo, undo disabled and redo enabled"
    );

    // 3. Runtime node cancel confirmation guard:
    //    Select running node `a`, click cancel -> opens confirmation modal WITHOUT calling workflow.mutate yet;
    //    confirming dispatches workflow.mutate with op="cancelNode".
    app.press("id:studio-node-a")
        .expect("select running node a");
    advance(&mut app, 150);
    assert!(
        lock_shared().mutate_calls.is_empty(),
        "no mutate calls before cancel"
    );
    app.press("id:studio-cancel-live-node")
        .expect("click cancel live node");
    assert!(
        wait_text(&mut app, "确认取消运行中的节点", 20),
        "cancel live node opens confirmation modal"
    );
    assert!(
        lock_shared().mutate_calls.is_empty(),
        "workflow.mutate must NOT fire before confirmation"
    );
    app.press("id:studio-confirm-cancel-node")
        .expect("confirm cancel live node");
    pump_steps(&mut app, 20, 80);
    let calls = lock_shared().mutate_calls.clone();
    assert_eq!(
        calls.len(),
        1,
        "confirming cancel dispatches exactly one workflow.mutate call"
    );
    assert_eq!(calls[0]["ops"][0]["op"], "cancelNode");
    assert_eq!(calls[0]["ops"][0]["nodeId"], "a");

    // 4. Zoom-safe canvas cards: at zoom=0.60 (< 0.80), secondary command subline is hidden while node titles remain visible.
    assert!(
        has_text(&app, "touch b.txt"),
        "at zoom=1.0 secondary command subline is visible on canvas"
    );
    on_engine(&mut app, |st| {
        st.wf_studio.viewport.set(StudioViewport {
            pan_x: 20.0,
            pan_y: 20.0,
            zoom: 0.60,
        });
    });
    advance(&mut app, 150);
    assert!(
        has_text(&app, "基础节点A") && has_text(&app, "下游节点B"),
        "node titles remain visible at zoom=0.60"
    );
    assert!(
        !has_text(&app, "touch b.txt"),
        "secondary command subline is hidden below 0.8x zoom for legibility"
    );
}

#[test]
fn studio_narrow_ci_viewport_preserves_dependency_badge_and_toolbar_reachability() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    *lock_shared() = MockStudioServer::new();

    unsafe {
        std::env::set_var(
            "WORKSTATION_CORE_SOCKET",
            format!("/tmp/workstation-studio-narrow-{}.sock", std::process::id()),
        );
    }
    let mut config = EngineConfig::new(Root::of::<StudioTestRoot>());
    // Match macOS CI headless display dimensions (1024x768) where canvas width is ~454px.
    config.viewport = Size::new(px(1024.0), px(768.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start Headless at 1024x768");
    app.first_render().expect("first render");
    pump_steps(&mut app, 8, 80);

    app.press("id:nav-util-workflow_studio")
        .expect("open workflow studio");
    assert!(wait_text(&mut app, "标准双阶段交付", 40));

    // Simulate narrow CI canvas viewport (454x520) and create a new blueprint (impl -> verify).
    on_engine(&mut app, |st| {
        st.wf_studio.viewport_w.set(454.0);
        st.wf_studio.viewport_h.set(520.0);
    });
    app.press("id:studio-new-template-btn")
        .expect("create new template");
    advance(&mut app, 150);
    if has_text(&app, "存在未保存的画布更改") {
        app.press("id:studio-discard-confirm")
            .expect("discard unsaved changes");
        advance(&mut app, 150);
    }

    // Confirm fit_viewport zoomed below 0.8x on narrow CI viewport (512px graph in 454px viewport -> ~0.69x).
    let zoom_after_new = on_engine(&mut app, |st| st.wf_studio.viewport.get().zoom);
    assert!(
        zoom_after_new < 0.8,
        "expected narrow CI viewport to auto-fit below 0.8x zoom, got {zoom_after_new}"
    );

    // Reproduce workflow_studio_e2e.test.tsx step 4: add cmd after impl, wire cmd -> verify, expect "依赖 2".
    app.press("id:studio-node-impl").expect("select impl");
    advance(&mut app, 100);
    app.press("id:studio-add-command")
        .expect("add command node");
    advance(&mut app, 150);
    app.press("id:studio-port-out-cmd")
        .expect("start connect from cmd");
    assert!(
        wait_text(&mut app, "连线模式", 20),
        "connect mode pill visible"
    );
    app.press("id:studio-port-in-verify")
        .expect("connect cmd -> verify");
    assert!(
        wait_text(&mut app, "依赖 2", 20),
        "dependency badge '依赖 2' must remain visible at narrow CI zoom={zoom_after_new}; texts={:?}",
        app.screen().texts()
    );

    // Also verify auto-layout + toolbar buttons remain reachable at 1024px width.
    app.press("id:btn-studio-auto-layout")
        .expect("auto layout at 1024px");
    advance(&mut app, 150);
    assert!(
        has_text(&app, "命令验证"),
        "node kind label remains visible after auto-layout"
    );
    app.press("id:btn-studio-history-tab")
        .expect("history tab button reachable at 1024px");
    advance(&mut app, 100);
    app.press("id:btn-studio-open-launch")
        .expect("open launch modal reachable at 1024px");
    assert!(
        wait_text(&mut app, "以此图新建工作流任务", 20),
        "launch modal opens at 1024px"
    );
}

#[test]
fn studio_narrow_ci_viewport_port_and_connect_strip_unobstructed() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    *lock_shared() = MockStudioServer::new();

    // Match the macOS CI runner's 1024x768 virtual display where Studio's canvas is ~454x520.
    let mut config = EngineConfig::new(Root::of::<StudioTestRoot>());
    config.viewport = Size::new(px(1024.0), px(768.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start Headless at 1024x768");
    app.first_render().expect("first render");
    pump_steps(&mut app, 8, 80);

    app.press("id:nav-util-workflow_studio")
        .expect("open workflow studio");
    assert!(wait_text(&mut app, "标准双阶段交付", 40));

    // Mirror workflow_studio_e2e.test.tsx step 4: new template -> select impl -> add cmd -> port-out.
    app.press("id:studio-new-template-btn")
        .expect("create fresh template");
    advance(&mut app, 150);
    app.press("id:studio-node-impl").expect("select impl");
    advance(&mut app, 120);
    app.press("id:studio-add-command")
        .expect("add command node after impl");
    assert!(wait_text(&mut app, "命令验证", 30));
    advance(&mut app, 150);

    let port_layout = app
        .screen()
        .layout("id:studio-port-out-cmd")
        .expect("query studio-port-out-cmd layout")
        .expect("studio-port-out-cmd must have layout");
    let minimap_layout = app
        .screen()
        .layout("id:studio-minimap-overlay")
        .expect("query studio-minimap-overlay layout")
        .expect("studio-minimap-overlay must have layout");

    assert!(
        !port_layout.clipped && !port_layout.hidden,
        "studio-port-out-cmd must not be clipped or hidden on 1024x768: {port_layout:?}"
    );
    let pb = port_layout.bounds;
    let mb = minimap_layout.bounds;
    let overlaps_x = pb.origin.x.0 < mb.origin.x.0 + mb.size.width.0
        && pb.origin.x.0 + pb.size.width.0 > mb.origin.x.0;
    let overlaps_y = pb.origin.y.0 < mb.origin.y.0 + mb.size.height.0
        && pb.origin.y.0 + pb.size.height.0 > mb.origin.y.0;
    assert!(
        !(overlaps_x && overlaps_y),
        "studio-minimap-overlay ({mb:?}) must not overlap studio-port-out-cmd ({pb:?}) on 1024x768"
    );

    // Inspector: "从此连线 →" must remain above the node position card.
    let connect_btn_layout = app
        .screen()
        .layout("id:studio-node-connect-btn")
        .expect("query studio-node-connect-btn layout")
        .expect("studio-node-connect-btn must have layout");
    let nudge_layout = app
        .screen()
        .layout("id:btn-studio-nudge-left")
        .expect("query btn-studio-nudge-left layout")
        .expect("btn-studio-nudge-left must have layout");
    assert!(
        connect_btn_layout.bounds.origin.y.0 < nudge_layout.bounds.origin.y.0,
        "studio-node-connect-btn ({:?}) should appear above node_position_card ({:?})",
        connect_btn_layout.bounds,
        nudge_layout.bounds
    );

    // Pressing studio-port-out-cmd activates connect mode and keeps cancel button visible & unclipped.
    app.press("id:studio-port-out-cmd")
        .expect("press studio-port-out-cmd");
    assert!(
        wait_text(&mut app, "连线模式", 20),
        "connect mode pill must appear after pressing studio-port-out-cmd on 1024x768"
    );
    let cancel_layout = app
        .screen()
        .layout("id:studio-cancel-connect")
        .expect("query studio-cancel-connect layout")
        .expect("studio-cancel-connect must have layout");
    assert!(
        !cancel_layout.clipped && cancel_layout.bounds.size.width.0 > 20.0,
        "studio-cancel-connect must remain unclipped in bottom strip on 1024x768: {cancel_layout:?}"
    );
}
