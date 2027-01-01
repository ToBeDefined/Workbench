//! End-to-end integration tests for Workflow Studio (templates, drafts, CAS publish/rollback,
//! applySpec atomic graph replacement, snapshots/history/idempotency, engine autoRetry/onFailure,
//! approval gate nodes, steer directive retention, anti-bloat invariants, and workstation CLI).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::{ServerHandle, start_server};
use workstation_server::types::*;

const FAKE_OMP_PY: &str = r##"#!/usr/bin/env python3
import sys, json, os, time

STATE_DIR = __STATE_DIR__
LOG_P = os.path.join(STATE_DIR, "prompts.jsonl")

def send(o):
    sys.stdout.write(json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()

send({"type": "ready"})
awaiting_pid = None

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        m = json.loads(raw)
    except Exception:
        continue
    t = m.get("type"); mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "abort":
        send({"type": "response", "id": mid, "command": t, "success": True})
        p = awaiting_pid or mid
        awaiting_pid = None
        send({"type": "prompt_result", "id": p, "status": "aborted", "sessionSettled": True})
    elif t == "steer":
        send({"type": "response", "id": mid, "command": t, "success": True})
        open(os.path.join(os.getcwd(), ".steered.txt"), "a").write(str(m.get("message", "")) + "\n")
    elif t == "prompt":
        pid = mid
        awaiting_pid = pid
        send({"type": "response", "id": pid, "command": "prompt", "success": True, "data": {"agentInvoked": True}})
        msg = str(m.get("message", ""))
        with open(LOG_P, "a") as f:
            f.write(json.dumps({"kind": "prompt", "pid": os.getpid(), "msg": msg, "cwd": os.getcwd(), "ts": int(time.time() * 1000)}, ensure_ascii=False) + "\n")
        for line in msg.splitlines():
            ls = line.strip()
            if ls.startswith("EXEC ") and len(ls) > 5:
                os.system("cd " + json.dumps(os.getcwd()) + " && " + ls[5:])
        send({"type": "agent_start"})
        send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "子任务节点已完成交付"}]}})
        send({"type": "prompt_result", "id": pid, "agentInvoked": True, "status": "completed", "sessionSettled": True})
        awaiting_pid = None
"##;

fn write_exec(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

struct Env {
    tmp: tempfile::TempDir,
    sock: PathBuf,
    dir: PathBuf,
    state_dir: PathBuf,
    handle: Option<ServerHandle>,
    rpc: Arc<RpcPipe>,
}

impl Env {
    async fn start() -> Self {
        Self::start_with_omp(true).await
    }

    async fn start_with_omp(with_omp: bool) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let state_dir = tmp.path().join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        let dir = tmp.path().join("work");
        std::fs::create_dir_all(&dir).unwrap();
        let sock = PathBuf::from(format!("/tmp/wss-{}.sock", &new_id("s")[..12]));
        let _ = std::fs::remove_file(&sock);
        let omp_script = tmp.path().join("fake_omp.py");
        write_exec(
            &omp_script,
            &FAKE_OMP_PY.replace(
                "__STATE_DIR__",
                &serde_json::to_string(&state_dir.to_string_lossy()).unwrap(),
            ),
        );
        let handle = start_server(ServerConfig {
            home,
            socket_path: sock.clone(),
            omp_bin: if with_omp {
                Some(omp_script.to_string_lossy().into_owned())
            } else {
                None
            },
            ..Default::default()
        })
        .await
        .expect("start workstation-server");
        let rpc = Arc::new(RpcPipe::connect(&sock).await.unwrap());
        Self {
            tmp,
            sock,
            dir,
            state_dir,
            handle: Some(handle),
            rpc,
        }
    }

    fn store(&self) -> workstation_server::store::Store {
        self.handle.as_ref().unwrap().state.store.clone()
    }

    async fn req(&self, method: &str, params: Value) -> Value {
        self.rpc
            .request(method, params, 20_000)
            .await
            .unwrap_or_else(|e| panic!("RPC {} failed: {} {}", method, e.code, e.message))
    }

    async fn mission(&self, tid: &str) -> Value {
        self.req("workstation.mission", json!({ "taskId": tid }))
            .await
    }

    async fn task_status(&self, tid: &str) -> String {
        self.mission(tid).await["task"]["status"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    async fn wait_status(&self, tid: &str, targets: &[&str], secs: u64) -> Value {
        let dl = Instant::now() + Duration::from_secs(secs);
        let mut last = Value::Null;
        while Instant::now() < dl {
            let m = self.mission(tid).await;
            let st = m["task"]["status"].as_str().unwrap_or("");
            if targets.contains(&st) {
                return m;
            }
            last = m;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "task {} did not reach {:?} within {}s; last status={} graph={}",
            tid,
            targets,
            secs,
            last["task"]["status"],
            serde_json::to_string(&self.req("workflow.getGraph", json!({"taskId": tid})).await)
                .unwrap_or_default()
        );
    }

    async fn open_gates(&self, tid: &str) -> Vec<Value> {
        self.req("gate.list", json!({ "status": "open", "taskId": tid }))
            .await["gates"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    async fn wait_open_gate(&self, tid: &str, kind: &str, secs: u64) -> Value {
        let dl = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < dl {
            if let Some(g) = self
                .open_gates(tid)
                .await
                .into_iter()
                .find(|g| g["kind"].as_str() == Some(kind))
            {
                return g;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "no open gate of kind {} on task {} within {}s",
            kind, tid, secs
        );
    }

    async fn events(&self, tid: &str) -> Vec<Value> {
        let v = self
            .req(
                "context.events",
                json!({ "taskId": tid, "limit": 400, "tail": true }),
            )
            .await;
        v["events"].as_array().cloned().unwrap_or_default()
    }

    fn read_prompts(&self) -> Vec<Value> {
        std::fs::read_to_string(self.state_dir.join("prompts.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    async fn stop(mut self) {
        if let Some(h) = self.handle.take() {
            h.shutdown().await;
        }
        for p in self.read_prompts() {
            if let Some(pid) = p.get("pid").and_then(Value::as_i64)
                && let Ok(out) = std::process::Command::new("/bin/ps")
                    .args(["-p", &pid.to_string(), "-o", "command="])
                    .output()
            {
                let cmd = String::from_utf8_lossy(&out.stdout);
                if cmd.contains("fake_omp.py") {
                    unsafe {
                        libc::kill(pid as i32, libc::SIGKILL);
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&self.sock);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn builtin_templates_seeded_readonly_and_duplicable() {
    let env = Env::start().await;
    let list = env.req("workflow.listTemplates", json!({})).await;
    let arr = list["templates"].as_array().unwrap();
    assert!(
        arr.len() >= 6,
        "at least 6 builtin templates seeded, got {}",
        arr.len()
    );
    for t in arr.iter().filter(|t| t["builtin"] == true) {
        assert!(t["headVersion"].as_i64().unwrap() >= 1);
        assert!(t["nodeCount"].as_i64().unwrap() >= 2);
    }

    for tid in [
        "wft-builtin-delivery",
        "wft-builtin-ios-feature",
        "wft-builtin-android-feature",
        "wft-builtin-multi-repo",
        "wft-builtin-diagnose-fix",
        "wft-builtin-security-review",
    ] {
        let d = env.req("workflow.getTemplate", json!({ "id": tid })).await;
        let spec = d["template"]["publishedSpec"].clone();
        let v = env
            .req(
                "workflow.validate",
                json!({ "spec": spec, "mode": "template" }),
            )
            .await;
        assert_eq!(
            v["ok"], true,
            "builtin template {} must pass template preflight: {:?}",
            tid, v["errors"]
        );

        assert!(
            env.rpc
                .request(
                    "workflow.saveDraft",
                    json!({ "id": tid, "spec": spec }),
                    10_000
                )
                .await
                .is_err(),
            "builtin draft write rejected"
        );
        assert!(
            env.rpc
                .request(
                    "workflow.publishTemplate",
                    json!({ "id": tid, "spec": spec }),
                    10_000
                )
                .await
                .is_err(),
            "builtin publish rejected"
        );
        assert!(
            env.rpc
                .request(
                    "workflow.archiveTemplate",
                    json!({ "id": tid, "archived": true }),
                    10_000
                )
                .await
                .is_err(),
            "builtin archive rejected"
        );
    }

    let dup = env
        .req(
            "workflow.duplicateTemplate",
            json!({ "id": "wft-builtin-ios-feature", "name": "我的 iOS 定制流水线" }),
        )
        .await;
    let new_id_s = dup["template"]["id"].as_str().unwrap().to_string();
    assert_eq!(dup["template"]["builtin"], false);
    assert_eq!(dup["template"]["headVersion"], 1);
    assert!(new_id_s.starts_with("wft_"));

    let mut spec = dup["template"]["publishedSpec"].clone();
    spec["name"] = json!("我的 iOS 定制流水线 v2");
    spec["maxParallel"] = json!(4);
    let pub2 = env
        .req(
            "workflow.publishTemplate",
            json!({ "id": new_id_s, "spec": spec, "note": "提升并发到 4" }),
        )
        .await;
    assert_eq!(pub2["version"], 2);
    assert_eq!(pub2["headVersion"], 2);

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn template_draft_autosave_cas_publish_cas_rollback_and_50_version_retention() {
    let env = Env::start().await;
    let base_spec = json!({
        "name": "版本治理模板", "maxParallel": 2,
        "nodes": [{ "id": "v", "title": "验收", "kind": "command", "command": "true" }]
    });
    let created = env.req("workflow.createTemplate", json!({ "name": "版本治理模板", "category": "custom", "tags": ["治理", "测试"], "spec": base_spec })).await;
    let tid = created["template"]["id"].as_str().unwrap().to_string();
    let updated0 = created["template"]["updatedAt"].as_i64().unwrap();
    assert_eq!(created["template"]["headVersion"], 1);

    // Draft autosave updates updatedAt monotonically; stale expectedUpdatedAt rejected unless force=true.
    let d1 = env
        .req(
            "workflow.saveDraft",
            json!({ "id": tid, "spec": base_spec, "expectedUpdatedAt": updated0 }),
        )
        .await;
    let updated1 = d1["updatedAt"].as_i64().unwrap();
    assert!(updated1 > updated0, "draft updatedAt strictly increases");
    let stale = env
        .rpc
        .request(
            "workflow.saveDraft",
            json!({ "id": tid, "spec": base_spec, "expectedUpdatedAt": updated0 }),
            10_000,
        )
        .await;
    assert!(stale.is_err() && stale.unwrap_err().code == "VERSION_CONFLICT");

    let mut s_draft = base_spec.clone();
    s_draft["nodes"].as_array_mut().unwrap().push(json!({ "id": "v2", "title": "二次验收", "kind": "command", "command": "true", "dependsOn": ["v"] }));
    let d2 = env
        .req(
            "workflow.saveDraft",
            json!({ "id": tid, "spec": s_draft, "expectedUpdatedAt": updated1, "force": true }),
        )
        .await;
    assert_eq!(d2["draft"]["spec"]["nodes"].as_array().unwrap().len(), 2);
    // Publishing from draft when spec omitted uses saved draft; published version bumps headVersion and clears draft.
    let pub2 = env
        .req(
            "workflow.publishTemplate",
            json!({ "id": tid, "note": "增加二次验收", "expectedHeadVersion": 1 }),
        )
        .await;
    assert_eq!(pub2["version"], 2);
    assert_eq!(pub2["spec"]["nodes"].as_array().unwrap().len(), 2);
    let after_pub = env.req("workflow.getTemplate", json!({ "id": tid })).await;
    assert_eq!(after_pub["template"]["hasDraft"], false);
    assert_eq!(after_pub["template"]["headVersion"], 2);
    assert_eq!(after_pub["versions"].as_array().unwrap().len(), 2);

    let double_pub = env
        .rpc
        .request(
            "workflow.publishTemplate",
            json!({ "id": tid, "spec": base_spec, "expectedHeadVersion": 1 }),
            10_000,
        )
        .await;
    assert!(
        double_pub.is_err() && double_pub.unwrap_err().code == "VERSION_CONFLICT",
        "stale expectedHeadVersion must conflict"
    );

    // Rollback to v1 creates v3 with v1 topology, history append-only.
    let rb = env
        .req(
            "workflow.rollbackTemplate",
            json!({ "templateId": tid, "version": 1 }),
        )
        .await;
    assert_eq!(rb["version"], 3);
    assert_eq!(rb["spec"]["nodes"].as_array().unwrap().len(), 1);
    assert!(rb["note"].as_str().unwrap().contains("回滚自 v1"));
    let v1_unchanged = env
        .req(
            "workflow.getTemplateVersion",
            json!({ "templateId": tid, "version": 1 }),
        )
        .await;
    assert_eq!(v1_unchanged["version"], 1);
    assert_eq!(v1_unchanged["spec"]["nodes"].as_array().unwrap().len(), 1);

    // Retention: publish up to 55 versions -> only 50 retained.
    for i in 0..53 {
        env.req(
            "workflow.publishTemplate",
            json!({ "id": tid, "spec": base_spec, "note": format!("batch {}", i) }),
        )
        .await;
    }
    let vl = env
        .req(
            "workflow.listTemplateVersions",
            json!({ "templateId": tid, "limit": 50 }),
        )
        .await;
    assert_eq!(
        vl["total"], 50,
        "template versions pruned to 50 per template"
    );
    assert_eq!(vl["versions"].as_array().unwrap().len(), 50);
    let pruned_v1 = env
        .rpc
        .request(
            "workflow.getTemplateVersion",
            json!({ "templateId": tid, "version": 1 }),
            10_000,
        )
        .await;
    assert!(
        pruned_v1.is_err(),
        "oldest version v1 pruned after >50 versions"
    );

    // Archive hides from default list, includeArchived shows it, restore works; search query works.
    env.req(
        "workflow.archiveTemplate",
        json!({ "id": tid, "archived": true }),
    )
    .await;
    let default_list = env
        .req("workflow.listTemplates", json!({ "query": "版本治理模板" }))
        .await;
    assert_eq!(
        default_list["total"], 0,
        "archived template hidden by default"
    );
    let incl = env
        .req(
            "workflow.listTemplates",
            json!({ "query": "版本治理模板", "includeArchived": true }),
        )
        .await;
    assert_eq!(incl["total"], 1);
    env.req(
        "workflow.archiveTemplate",
        json!({ "id": tid, "archived": false }),
    )
    .await;
    let tag_search = env
        .req("workflow.listTemplates", json!({ "query": "治理" }))
        .await;
    assert_eq!(tag_search["total"], 1);

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_from_template_origin_layout_and_runtime_goal_interpolation() {
    let env = Env::start().await;
    let spec = json!({
        "name": "插值验证流水线", "maxParallel": 2,
        "nodes": [
            { "id": "work", "title": "执行工作", "kind": "agent", "goal": "EXEC touch from_agent.txt\n实现目标={{goal}}", "verifyCommands": ["test -f from_agent.txt"], "timeoutSec": 60 },
            { "id": "check", "title": "收尾验收", "kind": "command", "command": "test -f from_agent.txt", "dependsOn": ["work"], "timeoutSec": 60 }
        ]
    });
    let c = env
        .req(
            "workflow.createTemplate",
            json!({ "name": "插值验证流水线", "spec": spec }),
        )
        .await;
    let tpl_id = c["template"]["id"].as_str().unwrap().to_string();

    let l = env.req("workstation.launch", json!({
        "goal": "登录页无障碍改造", "mode": "workflow", "templateId": tpl_id,
        "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true, "verifyCommands": ["test -f from_agent.txt"],
        "idempotencyKey": "launch-from-tpl-once",
    })).await;
    assert_eq!(l["sourceTemplateId"].as_str().unwrap(), tpl_id);
    assert_eq!(l["sourceTemplateVersion"], 1);
    assert_eq!(l["graphVersion"], 1);
    let tid = l["taskId"].as_str().unwrap().to_string();

    let g0 = env.req("workflow.getGraph", json!({ "taskId": tid })).await;
    assert_eq!(g0["sourceTemplateId"].as_str().unwrap(), tpl_id);
    assert_eq!(g0["sourceTemplateVersion"], 1);
    assert!(g0["layout"]["nodes"]["work"]["x"].is_number());
    assert!(
        g0["nodes"].as_array().unwrap()[0]["goal"]
            .as_str()
            .unwrap()
            .contains("{{goal}}"),
        "spec keeps placeholder at rest"
    );

    let m = env.wait_status(&tid, &["done", "failed"], 25).await;
    assert_eq!(
        m["task"]["status"], "done",
        "workflow from template must reach done: {}",
        m["task"]
    );
    let prompts = env.read_prompts();
    let agent_prompts: Vec<&Value> = prompts
        .iter()
        .filter(|p| p["msg"].as_str().unwrap_or("").contains("实现目标="))
        .collect();
    assert_eq!(
        agent_prompts.len(),
        1,
        "agent node executed once: {:?}",
        prompts
    );
    let msg = agent_prompts[0]["msg"].as_str().unwrap();
    assert!(
        msg.contains("实现目标=登录页无障碍改造"),
        "{{goal}} must be interpolated with parent objective at runtime: {}",
        msg
    );
    assert!(!msg.contains("{{goal}}"));
    // 父总目标已内联进 goal，引擎去重不重复追加段落；未内联场景由 steer 测试单独断言。
    assert!(msg.contains("登录页无障碍改造"));

    let used = env
        .req("workflow.getTemplate", json!({ "id": tpl_id }))
        .await;
    assert_eq!(used["template"]["useCount"], 1, "useCount incremented once");
    let l_replay = env.req("workstation.launch", json!({
        "goal": "登录页无障碍改造", "mode": "workflow", "templateId": tpl_id,
        "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true, "verifyCommands": ["test -f from_agent.txt"],
        "idempotencyKey": "launch-from-tpl-once",
    })).await;
    assert_eq!(l_replay["reused"], true);
    assert_eq!(l_replay["graphVersion"], 1);
    let used2 = env
        .req("workflow.getTemplate", json!({ "id": tpl_id }))
        .await;
    assert_eq!(
        used2["template"]["useCount"], 1,
        "idempotent launch replay must not bump useCount"
    );

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn apply_spec_atomic_diff_history_rollback_layout_and_idempotency_no_meta() {
    let env = Env::start().await;
    let l = env.req("workstation.launch", json!({
        "goal": "整图编排", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": false,
        "workflowSpec": { "name": "整图", "nodes": [
            { "id": "a", "title": "A", "kind": "command", "command": "echo a > a.txt" },
            { "id": "b", "title": "B", "kind": "command", "command": "echo b > b.txt", "dependsOn": ["a"] },
            { "id": "c", "title": "C", "kind": "command", "command": "test -f a.txt", "dependsOn": ["b"] }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    let task_updated0 = env.mission(&tid).await["task"]["updatedAt"]
        .as_i64()
        .unwrap();

    // Save layout: graphVersion unchanged, tasks.updatedAt unchanged, positions persisted.
    let lay1 = env.req("workflow.saveLayout", json!({ "taskId": tid, "layout": { "nodes": { "a": {"x": 111, "y": 222} }, "zoom": 1.1 } })).await;
    assert_eq!(lay1["ok"], true);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let g_after_lay = env.req("workflow.getGraph", json!({ "taskId": tid })).await;
    assert_eq!(g_after_lay["graphVersion"], 1);
    assert_eq!(
        env.mission(&tid).await["task"]["updatedAt"]
            .as_i64()
            .unwrap(),
        task_updated0,
        "layout save must not touch tasks.updated_at"
    );
    assert_eq!(g_after_lay["layout"]["nodes"]["a"]["x"], 111.0);

    // Atomic applySpec with mixed retained edge and removed node bypass + new branch, start=false does NOT start task.
    let target = json!({
        "name": "整图-编辑后", "maxParallel": 2,
        "nodes": [
            { "id": "a", "title": "A", "kind": "command", "command": "echo a > a.txt" },
            { "id": "d", "title": "D 新分支", "kind": "command", "command": "echo d > d.txt", "dependsOn": ["a"] },
            { "id": "c", "title": "C", "kind": "command", "command": "test -f a.txt && test -f d.txt", "dependsOn": ["b", "d"] }
        ]
    });
    let r1 = env
        .req(
            "workflow.applySpec",
            json!({
                "taskId": tid, "spec": target, "expectedGraphVersion": 1, "start": false,
                "actor": "studio-test", "reason": "原子应用画布", "idempotencyKey": "apply-1",
            }),
        )
        .await;
    assert_eq!(r1["graphVersion"], 2);
    assert_eq!(r1["shouldStartLoop"], false);
    assert_eq!(r1["diff"]["summary"]["added"], 1);
    assert_eq!(r1["diff"]["summary"]["removed"], 1);
    let c_deps: Vec<&str> = r1["spec"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "c")
        .unwrap()["dependsOn"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        c_deps.contains(&"a") && c_deps.contains(&"d"),
        "b bypassed to a while d retained: {:?}",
        c_deps
    );
    assert_eq!(
        env.task_status(&tid).await,
        "ready",
        "start=false must not auto-start unstarted workflow"
    );

    // Idempotent replay returns original graphVersion even with stale expectedGraphVersion and adds no extra history row.
    let r1_replay = env
        .req(
            "workflow.applySpec",
            json!({
                "taskId": tid, "spec": target, "expectedGraphVersion": 1, "start": true,
                "actor": "studio-test", "reason": "原子应用画布", "idempotencyKey": "apply-1",
            }),
        )
        .await;
    assert_eq!(r1_replay["idempotentReplay"], true);
    assert_eq!(r1_replay["graphVersion"], 2);
    assert_eq!(
        env.task_status(&tid).await,
        "ready",
        "idempotent replay must not spawn loop"
    );

    let hist = env.req("workflow.history", json!({ "taskId": tid })).await;
    assert_eq!(
        hist["versions"].as_array().unwrap().len(),
        2,
        "only v1 and v2 history rows"
    );
    assert_eq!(hist["versions"][0]["graphVersion"], 2);
    assert_eq!(hist["versions"][1]["actor"], "launch");

    // getVersion + diff RPC
    let v1_entry = env
        .req(
            "workflow.getVersion",
            json!({ "taskId": tid, "graphVersion": 1 }),
        )
        .await;
    assert_eq!(v1_entry["diffWithCurrent"]["removedNodes"], json!(["b"]));
    let diff_1_2 = env
        .req(
            "workflow.diff",
            json!({ "taskId": tid, "baseGraphVersion": 1, "targetGraphVersion": 2 }),
        )
        .await;
    assert_eq!(diff_1_2["removedNodes"], json!(["b"]));
    assert_eq!(diff_1_2["addedNodes"], json!(["d"]));
    let diff_direct = env
        .req(
            "workflow.diff",
            json!({ "baseSpec": target, "targetSpec": target }),
        )
        .await;
    assert_eq!(diff_direct["summary"]["text"], "拓扑与节点参数无变化");

    // Rollback to v1 creates graphVersion 3 (append-only).
    let rb = env.req("workflow.rollback", json!({ "taskId": tid, "targetGraphVersion": 1, "expectedGraphVersion": 2, "start": false })).await;
    assert_eq!(rb["graphVersion"], 3);
    assert_eq!(
        rb["spec"]["nodes"].as_array().unwrap().len(),
        3,
        "a, b, c restored"
    );

    // Now apply a clean runnable topology with start=true -> auto-runs to done.
    let run_spec = json!({
        "name": "执行图", "maxParallel": 2,
        "nodes": [
            { "id": "a", "title": "A", "kind": "command", "command": "echo a > a.txt" },
            { "id": "d", "title": "D 新分支", "kind": "command", "command": "echo d > d.txt", "dependsOn": ["a"] },
            { "id": "c", "title": "C", "kind": "command", "command": "test -f a.txt && test -f d.txt", "dependsOn": ["a", "d"] }
        ]
    });
    let r4 = env.req("workflow.applySpec", json!({ "taskId": tid, "spec": run_spec, "expectedGraphVersion": 3, "start": true, "idempotencyKey": "apply-run" })).await;
    assert_eq!(r4["graphVersion"], 4);
    let m = env.wait_status(&tid, &["done", "failed"], 20).await;
    assert_eq!(
        m["task"]["status"], "done",
        "applySpec start=true must execute and reach done: {}",
        m["task"]
    );
    assert!(env.dir.join("d.txt").is_file() && env.dir.join("a.txt").is_file());

    // meta table must contain ZERO wf_mut / wf_budget keys after all these mutations.
    let meta_junk: i64 = env.store().db.run(|conn| {
        Ok(conn.query_row("SELECT COUNT(*) FROM meta WHERE key LIKE 'wf_mut:%' OR key LIKE 'wf_budget_done:%' OR key LIKE 'wf_budget_last:%'", [], |r| r.get(0))?)
    }).await.unwrap();
    assert_eq!(
        meta_junk, 0,
        "meta must not store workflow idempotency/budget keys"
    );

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn apply_spec_cas_running_guards_and_graph_version_retention_and_tombstones() {
    let env = Env::start().await;
    let l = env.req("workstation.launch", json!({
        "goal": "CAS 与运行保护", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": false,
        "workflowSpec": { "nodes": [
            { "id": "slow", "title": "慢节点", "kind": "command", "command": "sleep 6 && touch slow_done.txt", "timeoutSec": 60 },
            { "id": "tail", "title": "收尾", "kind": "command", "command": "touch tail.txt", "dependsOn": ["slow"], "timeoutSec": 60 }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();

    let spec_bad_cas = json!({ "nodes": [{ "id": "only", "title": "唯一", "kind": "command", "command": "true" }] });
    let cas_err = env
        .rpc
        .request(
            "workflow.applySpec",
            json!({ "taskId": tid, "spec": spec_bad_cas, "expectedGraphVersion": 99 }),
            10_000,
        )
        .await;
    assert!(cas_err.is_err() && cas_err.unwrap_err().code == "VERSION_CONFLICT");
    assert_eq!(
        env.req("workflow.getGraph", json!({ "taskId": tid })).await["graphVersion"],
        1
    );

    // Unknown dangling dep that is NOT a removed node must be rejected (never silently dropped).
    let ghost_spec = json!({ "nodes": [{ "id": "only", "title": "唯一", "kind": "command", "command": "true", "dependsOn": ["ghost_xyz"] }] });
    assert!(
        env.rpc
            .request(
                "workflow.applySpec",
                json!({ "taskId": tid, "spec": ghost_spec, "start": false }),
                10_000
            )
            .await
            .is_err()
    );

    // Start workflow via applySpec identical spec with start=true (supervisor starts loop from pending rows; no-op does NOT bump graphVersion).
    let cur_spec = env.req("workflow.getGraph", json!({ "taskId": tid })).await["spec"].clone();
    let noop_apply = env
        .req(
            "workflow.applySpec",
            json!({ "taskId": tid, "spec": cur_spec, "start": true }),
        )
        .await;
    assert_eq!(
        noop_apply["graphVersion"], 1,
        "no-op applySpec must not bump graphVersion"
    );
    assert_eq!(noop_apply["noop"], true);
    let dl = Instant::now() + Duration::from_secs(10);
    loop {
        let ns = env.req("workflow.getGraph", json!({ "taskId": tid })).await["nodes"]
            .as_array()
            .unwrap()
            .clone();
        if ns
            .iter()
            .any(|n| n["nodeId"] == "slow" && n["status"] == "running")
        {
            break;
        }
        assert!(Instant::now() < dl, "slow node must start running");
        tokio::time::sleep(Duration::from_millis(60)).await;
    }

    let remove_slow_spec = json!({ "nodes": [{ "id": "tail", "title": "收尾", "kind": "command", "command": "touch tail.txt", "dependsOn": ["slow"] }] });
    let err_rm = env
        .rpc
        .request(
            "workflow.applySpec",
            json!({ "taskId": tid, "spec": remove_slow_spec, "start": true }),
            10_000,
        )
        .await;
    assert!(
        err_rm.is_err(),
        "removing running node without cancelNodeIds must be rejected"
    );

    let ok_rm = env.req("workflow.applySpec", json!({ "taskId": tid, "spec": remove_slow_spec, "cancelNodeIds": ["slow"], "start": true })).await;
    assert_eq!(
        ok_rm["graphVersion"], 2,
        "expected v2: initial v1 + removal applySpec v2 (no-op apply above did not bump version)"
    );
    let m = env
        .wait_status(&tid, &["done", "failed", "cancelled"], 20)
        .await;
    assert_eq!(
        m["task"]["status"], "done",
        "after removing cancelled running node with bypass, tail completes: {}",
        m["task"]
    );
    assert!(
        env.dir.join("tail.txt").is_file() && !env.dir.join("slow_done.txt").is_file(),
        "tail_exists={} slow_done_exists={} graph={} ok_rm={}",
        env.dir.join("tail.txt").is_file(),
        env.dir.join("slow_done.txt").is_file(),
        serde_json::to_string_pretty(&env.req("workflow.getGraph", json!({ "taskId": tid })).await)
            .unwrap(),
        ok_rm
    );

    // Graph version snapshot retention: >105 cheap mutations keep <=100 snapshot rows in workflow_graph_versions.
    for i in 0..105 {
        let mp = if i % 2 == 0 { 2 } else { 3 };
        env.mutate_raw(&tid, json!([{ "op": "setMaxParallel", "maxParallel": mp }]))
            .await;
    }
    let snap_cnt: i64 = env
        .store()
        .db
        .run({
            let t = tid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM workflow_graph_versions WHERE task_id=?1",
                    rusqlite::params![t],
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .unwrap();
    assert!(
        snap_cnt <= 100,
        "workflow_graph_versions bounded at 100 per task, got {}",
        snap_cnt
    );

    // Tombstone pruning: seed 120 fake removed rows directly, then trigger one mutation -> <=100 removed remain.
    env.store().db.run({
        let t = tid.clone();
        move |conn| -> anyhow::Result<()> {
            let now = now_ms();
            for i in 0..120 {
                conn.execute("INSERT OR REPLACE INTO workflow_nodes(parent_task_id, node_id, title, kind, status, attempt, summary, updated_at) VALUES(?1,?2,'t','command','removed',0,'',?3)", rusqlite::params![t, format!("dead_{}", i), now - 1000 + i])?;
            }
            Ok(())
        }
    }).await.unwrap();
    env.mutate_raw(&tid, json!([{ "op": "setMaxParallel", "maxParallel": 4 }]))
        .await;
    let rem_cnt: i64 = env.store().db.run({
        let t = tid.clone();
        move |conn| Ok(conn.query_row("SELECT COUNT(*) FROM workflow_nodes WHERE parent_task_id=?1 AND status='removed'", rusqlite::params![t], |r| r.get(0))?)
    }).await.unwrap();
    assert!(
        rem_cnt <= 100,
        "removed tombstones pruned to <=100 per task, got {}",
        rem_cnt
    );

    env.stop().await;
}

impl Env {
    async fn mutate_raw(&self, tid: &str, ops: Value) -> Value {
        self.req("workflow.mutate", json!({ "taskId": tid, "ops": ops }))
            .await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn engine_auto_retry_recovers_flaky_command_without_human_gate() {
    let env = Env::start().await;
    let l = env.req("workstation.launch", json!({
        "goal": "自动重试抖动恢复", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true,
        "workflowSpec": { "maxParallel": 2, "nodes": [
            { "id": "flaky", "title": "偶发抖动脚本", "kind": "command",
              "command": "sh -c 'n=$(cat cnt.txt 2>/dev/null || echo 0); n=$((n+1)); echo $n > cnt.txt; test $n -ge 3'",
              "autoRetry": 2, "onFailure": "gate", "timeoutSec": 60 },
            { "id": "after", "title": "下游收尾", "kind": "command", "command": "touch after.txt", "dependsOn": ["flaky"], "timeoutSec": 60 }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    let m = env.wait_status(&tid, &["done", "failed"], 25).await;
    assert_eq!(
        m["task"]["status"], "done",
        "flaky command with autoRetry=2 must self-heal to done: {}",
        m["task"]
    );
    let g = env.req("workflow.getGraph", json!({ "taskId": tid })).await;
    let flaky = g["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["nodeId"] == "flaky")
        .unwrap()
        .clone();
    assert_eq!(flaky["status"], "done");
    assert_eq!(
        flaky["attempt"], 3,
        "1 initial + 2 auto retries = 3 attempts"
    );
    assert!(env.dir.join("after.txt").is_file());
    let gates = env
        .req("gate.list", json!({ "status": "all", "taskId": tid }))
        .await;
    assert_eq!(
        gates["gates"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["kind"] == "workflow_node_failed")
            .count(),
        0,
        "no human failure gate opened during auto-retry recovery"
    );
    let evs = env.events(&tid).await;
    assert_eq!(
        evs.iter()
            .filter(|e| e["kind"] == "workflow_node_auto_retry")
            .count(),
        2,
        "2 auto retry events emitted"
    );
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn engine_on_failure_skip_and_fail_and_fail_workflow_gate_choice() {
    let env = Env::start().await;

    // A. onFailure = skip -> downstream runs and workflow done.
    let la = env.req("workstation.launch", json!({
        "goal": "跳过策略", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true,
        "workflowSpec": { "nodes": [
            { "id": "bad", "title": "可容忍失败", "kind": "command", "command": "exit 1", "onFailure": "skip", "timeoutSec": 30 },
            { "id": "next", "title": "继续下游", "kind": "command", "command": "touch next_a.txt", "dependsOn": ["bad"], "timeoutSec": 30 }
        ]}
    })).await;
    let ta = la["taskId"].as_str().unwrap().to_string();
    let ma = env.wait_status(&ta, &["done", "failed"], 20).await;
    assert_eq!(ma["task"]["status"], "done");
    assert!(env.dir.join("next_a.txt").is_file());

    // B. onFailure = fail -> parent failed (NOT cancelled), downstream skipped, running parallel branch aborted, task_failed emitted.
    let d2 = env.dir.join("caseB");
    std::fs::create_dir_all(&d2).unwrap();
    let lb = env.req("workstation.launch", json!({
        "goal": "硬失败策略", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true,
        "workflowSpec": { "maxParallel": 2, "nodes": [
            { "id": "failfast", "title": "硬卡口", "kind": "command", "command": "exit 7", "cwd": "caseB", "onFailure": "fail", "timeoutSec": 30 },
            { "id": "slowbg", "title": "慢并行", "kind": "command", "command": "sleep 12 && touch slow_bg_finished.txt", "cwd": "caseB", "timeoutSec": 60 },
            { "id": "after", "title": "不应执行的下游", "kind": "command", "command": "touch should_not_exist.txt", "cwd": "caseB", "dependsOn": ["failfast"], "timeoutSec": 30 }
        ]}
    })).await;
    let tb = lb["taskId"].as_str().unwrap().to_string();
    // Wait until slowbg actually running or failfast already failed (both start in first scheduling tick).
    let mb = env
        .wait_status(&tb, &["failed", "done", "cancelled"], 15)
        .await;
    assert_eq!(
        mb["task"]["status"], "failed",
        "onFailure=fail must mark workflow failed: {}",
        mb["task"]
    );
    let gb = env.req("workflow.getGraph", json!({ "taskId": tb })).await;
    let b_nodes = gb["nodes"].as_array().unwrap();
    assert_eq!(
        b_nodes.iter().find(|n| n["nodeId"] == "failfast").unwrap()["status"],
        "failed"
    );
    assert_eq!(
        b_nodes.iter().find(|n| n["nodeId"] == "after").unwrap()["status"],
        "skipped"
    );
    let evs_b = env.events(&tb).await;
    assert!(
        evs_b.iter().any(|e| e["kind"] == "task_failed"),
        "task_failed event emitted on failure termination"
    );
    assert!(
        !evs_b.iter().any(|e| e["kind"] == "task_done"),
        "task_done never emitted on failed workflow"
    );
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(
        !d2.join("slow_bg_finished.txt").exists(),
        "running parallel branch cancelled, not left running to completion"
    );
    assert!(!d2.join("should_not_exist.txt").exists());

    // C. Default gate policy -> resolve with fail_workflow -> parent failed + task_failed (while abort still cancels per legacy contract).
    let lc = env.req("workstation.launch", json!({
        "goal": "门禁失败终止", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true,
        "workflowSpec": { "nodes": [{ "id": "badc", "title": "失败验收", "kind": "command", "command": "exit 1", "timeoutSec": 30 }] }
    })).await;
    let tc = lc["taskId"].as_str().unwrap().to_string();
    let gc = env.wait_open_gate(&tc, "workflow_node_failed", 15).await;
    assert!(
        gc["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "fail_workflow"),
        "fail_workflow choice offered"
    );
    env.req(
        "gate.resolve",
        json!({ "gateId": gc["id"], "choice": "fail_workflow" }),
    )
    .await;
    let mc = env
        .wait_status(&tc, &["failed", "cancelled", "done"], 15)
        .await;
    assert_eq!(
        mc["task"]["status"], "failed",
        "fail_workflow gate choice must yield failed status: {}",
        mc["task"]
    );
    assert!(env.open_gates(&tc).await.is_empty());
    let evs_c = env.events(&tc).await;
    assert!(evs_c.iter().any(|e| e["kind"] == "task_failed"));

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn engine_approval_gate_node_approve_reject_and_parallel_nonblocking() {
    let env = Env::start().await;

    // 1. Approval gate does NOT block unrelated parallel branch; approve -> downstream runs -> done, consumed exactly once.
    let l1 = env.req("workstation.launch", json!({
        "goal": "审批门禁流", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true,
        "workflowSpec": { "maxParallel": 2, "nodes": [
            { "id": "ap", "title": "上线审批", "kind": "gate", "goal": "确认是否批准上线" },
            { "id": "bg", "title": "并行准备", "kind": "command", "command": "touch bg_ready.txt" },
            { "id": "deploy", "title": "执行发布", "kind": "command", "command": "touch deployed.txt", "dependsOn": ["ap"] }
        ]}
    })).await;
    let t1 = l1["taskId"].as_str().unwrap().to_string();
    let g1 = env.wait_open_gate(&t1, "workflow_approval", 15).await;
    let dl = Instant::now() + Duration::from_secs(10);
    loop {
        if env.dir.join("bg_ready.txt").exists() {
            break;
        }
        assert!(
            Instant::now() < dl,
            "unrelated parallel branch must run while approval gate is waiting"
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(
        !env.dir.join("deployed.txt").exists(),
        "dependent downstream blocked by approval gate until approved"
    );
    let gr = env.req("workflow.getGraph", json!({ "taskId": t1 })).await;
    let ap_node = gr["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["nodeId"] == "ap")
        .unwrap();
    assert_eq!(ap_node["status"], "waiting_gate");
    let dl_bg = Instant::now() + Duration::from_secs(5);
    loop {
        let gnow = env.req("workflow.getGraph", json!({ "taskId": t1 })).await;
        if gnow["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["nodeId"] == "bg")
            .map(|n| n["status"].as_str() == Some("done"))
            .unwrap_or(false)
        {
            break;
        }
        assert!(
            Instant::now() < dl_bg,
            "parallel bg node must reach done while approval gate still open"
        );
        tokio::time::sleep(Duration::from_millis(60)).await;
    }

    env.req(
        "gate.resolve",
        json!({ "gateId": g1["id"], "choice": "approve" }),
    )
    .await;
    let m1 = env
        .wait_status(&t1, &["done", "failed", "cancelled"], 15)
        .await;
    assert_eq!(
        m1["task"]["status"], "done",
        "workflow completes after approval: {}",
        m1["task"]
    );
    assert!(env.dir.join("deployed.txt").is_file());
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let evs1 = env.events(&t1).await;
    assert_eq!(evs1.iter().filter(|e| e["kind"] == "workflow_gate_consumed" && e["payload"]["action"] == "approve").count(), 1, "approval gate consumed exactly once");

    // 2. Reject on approval gate -> workflow failed + task_failed, downstream skipped.
    let l2 = env.req("workstation.launch", json!({
        "goal": "审批驳回流", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true,
        "workflowSpec": { "nodes": [
            { "id": "pre", "title": "准备", "kind": "command", "command": "true" },
            { "id": "ap2", "title": "高危操作审批", "kind": "gate", "goal": "确认执行高危操作", "dependsOn": ["pre"] },
            { "id": "risk", "title": "高危操作", "kind": "command", "command": "touch dangerous.txt", "dependsOn": ["ap2"] }
        ]}
    })).await;
    let t2 = l2["taskId"].as_str().unwrap().to_string();
    let g2 = env.wait_open_gate(&t2, "workflow_approval", 15).await;
    env.req(
        "gate.resolve",
        json!({ "gateId": g2["id"], "choice": "reject" }),
    )
    .await;
    let m2 = env
        .wait_status(&t2, &["failed", "cancelled", "done"], 15)
        .await;
    assert_eq!(m2["task"]["status"], "failed");
    assert!(!env.dir.join("dangerous.txt").exists());
    let evs2 = env.events(&t2).await;
    assert!(evs2.iter().any(|e| e["kind"] == "task_failed"));

    // 3. Removing a waiting_gate approval node via mutate cancels its open workflow_approval gate (no orphan gate).
    let l3 = env.req("workstation.launch", json!({
        "goal": "删除审批门禁", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true,
        "workflowSpec": { "nodes": [
            { "id": "ap3", "title": "将被移除的审批", "kind": "gate", "goal": "待确认" },
            { "id": "after3", "title": "后续", "kind": "command", "command": "touch after3.txt", "dependsOn": ["ap3"] }
        ]}
    })).await;
    let t3 = l3["taskId"].as_str().unwrap().to_string();
    env.wait_open_gate(&t3, "workflow_approval", 15).await;
    env.req("workflow.mutate", json!({ "taskId": t3, "ops": [{ "op": "removeNode", "nodeId": "ap3", "rewire": "bypass" }] })).await;
    let m3 = env.wait_status(&t3, &["done", "failed"], 15).await;
    assert_eq!(m3["task"]["status"], "done");
    assert!(
        env.open_gates(&t3).await.is_empty(),
        "removing waiting approval node cancels its approval gate cleanly"
    );
    assert!(env.dir.join("after3.txt").is_file());

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steer_directives_not_dropped_while_command_nodes_running_then_consumed_by_next_agent() {
    let env = Env::start().await;
    let l = env.req("workstation.launch", json!({
        "goal": "插话不丢验证", "mode": "workflow", "cwd": env.dir.to_string_lossy(), "isolationMode": "in-place", "autoStart": true,
        "workflowSpec": { "nodes": [
            { "id": "cmd_phase1", "title": "第一阶段命令", "kind": "command", "command": "sleep 2.2 && touch phase1.txt", "timeoutSec": 60 },
            { "id": "agent_phase2", "title": "第二阶段实现", "kind": "agent", "goal": "EXEC touch agent_done.txt\nREPLY 第二阶段完成", "verifyCommands": ["test -f agent_done.txt"], "dependsOn": ["cmd_phase1"], "timeoutSec": 90 }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();

    let dl = Instant::now() + Duration::from_secs(10);
    loop {
        let g = env.req("workflow.getGraph", json!({ "taskId": tid })).await;
        if g["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["nodeId"] == "cmd_phase1" && n["status"] == "running")
        {
            break;
        }
        assert!(Instant::now() < dl, "phase 1 command must be running");
        tokio::time::sleep(Duration::from_millis(60)).await;
    }

    let r = env.req("prompt.submit", json!({ "taskId": tid, "text": "STEER_KEEP_ME_XYZ 接口契约保持向后兼容", "mode": "auto" })).await;
    assert_eq!(r["status"], "queued_for_next_node");

    // Wait 1s across multiple workflow ticks while only command node is running; directive must remain queued in DB.
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let still_queued: i64 = env
        .store()
        .db
        .run({
            let t = tid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM steer_items WHERE task_id=?1 AND status='queued'",
                    rusqlite::params![t],
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .unwrap();
    assert_eq!(
        still_queued, 1,
        "queued directive must NOT be drained/consumed while no agent node starts"
    );

    let m = env.wait_status(&tid, &["done", "failed"], 25).await;
    assert_eq!(
        m["task"]["status"], "done",
        "workflow completes: {}",
        m["task"]
    );

    let prompts = env.read_prompts();
    let hit = prompts.iter().any(|p| {
        let m = p["msg"].as_str().unwrap_or("");
        m.contains("STEER_KEEP_ME_XYZ")
            && m.contains("接口契约保持向后兼容")
            && m.contains("父工作流总目标")
    });
    assert!(
        hit,
        "next spawned agent prompt must include retained directive and parent objective: {:?}",
        prompts.iter().map(|p| &p["msg"]).collect::<Vec<_>>()
    );

    let queued_after: i64 = env
        .store()
        .db
        .run({
            let t = tid.clone();
            move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM steer_items WHERE task_id=?1 AND status='queued'",
                    rusqlite::params![t],
                    |r| r.get(0),
                )?)
            }
        })
        .await
        .unwrap();
    assert_eq!(
        queued_after, 0,
        "directive marked consumed only after actual agent delivery"
    );

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workstation_cli_template_and_workflow_apply_history_commands() {
    let env = Env::start().await;
    let bin = env!("CARGO_BIN_EXE_workstation");
    let run_cli = |args: Vec<String>| -> Value {
        let out = std::process::Command::new(bin)
            .arg("--socket")
            .arg(&env.sock)
            .arg("--json")
            .args(&args)
            .output()
            .expect("spawn workstation cli");
        assert!(
            out.status.success(),
            "workstation {:?} failed: stdout={} stderr={}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "invalid workstation json output: {} raw={}",
                e,
                String::from_utf8_lossy(&out.stdout)
            )
        })
    };

    let tpls = run_cli(vec![
        "workflow".into(),
        "templates".into(),
        "--category".into(),
        "ios".into(),
    ]);
    assert!(
        tpls["templates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == "wft-builtin-ios-feature")
    );

    let spec_file = env.tmp.path().join("cli_spec.json");
    std::fs::write(&spec_file, serde_json::to_string(&json!({
        "name": "CLI 模板", "nodes": [{ "id": "c1", "title": "命令一", "kind": "command", "command": "true" }]
    })).unwrap()).unwrap();
    let created = run_cli(vec![
        "workflow".into(),
        "template-create".into(),
        "--name".into(),
        "CLI 模板".into(),
        "--file".into(),
        spec_file.to_string_lossy().into_owned(),
    ]);
    let tpl_id = created["template"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["template"]["headVersion"], 1);

    let val = run_cli(vec![
        "workflow".into(),
        "validate".into(),
        "--file".into(),
        spec_file.to_string_lossy().into_owned(),
    ]);
    assert_eq!(val["ok"], true);

    let launched = run_cli(vec![
        "launch".into(),
        "--goal".into(),
        "CLI 从模板启动".into(),
        "--mode".into(),
        "workflow".into(),
        "--cwd".into(),
        env.dir.to_string_lossy().into_owned(),
        "--isolation".into(),
        "in-place".into(),
        "--no-start".into(),
        "--tpl".into(),
        tpl_id.clone(),
    ]);
    let task_id = launched["taskId"].as_str().unwrap().to_string();
    assert_eq!(launched["sourceTemplateId"].as_str().unwrap(), tpl_id);

    let g = run_cli(vec![
        "workflow".into(),
        "history".into(),
        "--task".into(),
        task_id.clone(),
    ]);
    assert!(
        g["versions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["graphVersion"] == 1)
    );

    std::fs::write(&spec_file, serde_json::to_string(&json!({
        "nodes": [
            { "id": "c1", "title": "命令一", "kind": "command", "command": "true" },
            { "id": "c2", "title": "命令二", "kind": "command", "command": "true", "dependsOn": ["c1"] }
        ]
    })).unwrap()).unwrap();
    let applied = run_cli(vec![
        "workflow".into(),
        "apply".into(),
        "--task".into(),
        task_id.clone(),
        "--file".into(),
        spec_file.to_string_lossy().into_owned(),
        "--no-start".into(),
    ]);
    assert_eq!(applied["graphVersion"], 2);
    assert_eq!(applied["spec"]["nodes"].as_array().unwrap().len(), 2);

    env.stop().await;
}
