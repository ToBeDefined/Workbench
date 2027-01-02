//! Positive end-to-end regression tests for dynamic workflow DAG editing and core-chain audit fixes.
//! Every test asserts the CORRECT post-fix behavior over real UDS RPC against a real workstation-server.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use workstation_protocol::ArchiveFilter;
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::{ServerHandle, start_server};
use workstation_server::types::*;

const FAKE_OMP_DIRECTIVES_PY: &str = r##"#!/usr/bin/env python3
import sys, json, os, time, subprocess

STATE_DIR = __STATE_DIR__
LOG_P = os.path.join(STATE_DIR, "prompts.jsonl")

def send(o):
    sys.stdout.write(json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()

def log_ev(d):
    d["ts"] = int(time.time() * 1000)
    d["pid"] = os.getpid()
    with open(LOG_P, "a") as f:
        f.write(json.dumps(d, ensure_ascii=False) + "\n")
        f.flush()

send({"type": "ready"})
awaiting_pid = None

def rules_path():
    return os.path.join(os.getcwd(), ".workstation_fake_rules.json")

def load_rules():
    try:
        return json.load(open(rules_path()))
    except Exception:
        return []

def save_rules(r):
    with open(rules_path(), "w") as f:
        json.dump(r, f)

def run_directives(msg, n):
    rules = load_rules()
    changed = False
    for raw in msg.splitlines():
        line = raw.strip()
        if line.startswith("WRITE_ON_TURN "):
            parts = line[14:].split(" ", 2)
            if len(parts) == 3:
                rules.append({"k": int(parts[0]), "rel": parts[1], "val": parts[2]})
                changed = True
    if changed:
        save_rules(rules)
    for r in load_rules():
        if n >= r["k"]:
            p = os.path.join(os.getcwd(), r["rel"])
            os.makedirs(os.path.dirname(p), exist_ok=True)
            open(p, "w").write(r["val"] + "\n")
    for raw in msg.splitlines():
        line = raw.strip()
        if line.startswith("SLEEP ") and len(line) > 6:
            try: time.sleep(float(line[6:].strip()))
            except Exception: pass
        elif line.startswith("WRITE ") and not line.startswith("WRITE_ON_TURN"):
            parts = line[6:].split(" ", 1)
            if len(parts) == 2:
                p = os.path.join(os.getcwd(), parts[0])
                os.makedirs(os.path.dirname(p), exist_ok=True)
                open(p, "w").write(parts[1] + "\n")
        elif line.startswith("EXEC "):
            subprocess.run(line[5:], shell=True, cwd=os.getcwd())

def finish_ok(pid, text):
    send({"type": "agent_start"})
    send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}})
    send({"type": "prompt_result", "id": pid, "agentInvoked": True, "status": "completed", "sessionSettled": True})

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
    elif t == "extension_ui_response":
        if awaiting_pid is not None:
            with open(os.path.join(STATE_DIR, "ui_response.json"), "w") as f:
                json.dump(m, f)
            open(os.path.join(os.getcwd(), "ui_done.txt"), "w").write("done\n")
            p = awaiting_pid
            awaiting_pid = None
            finish_ok(p, "UI 输入已收到并写入 ui_done.txt")
    elif t == "prompt":
        pid = mid
        send({"type": "response", "id": pid, "command": "prompt", "success": True, "data": {"agentInvoked": True}})
        msg = str(m.get("message", ""))
        cnt_p = os.path.join(os.getcwd(), ".fake_turn_count")
        try:
            turn_no = int(open(cnt_p).read().strip()) + 1
        except Exception:
            turn_no = 1
        open(cnt_p, "w").write(str(turn_no))
        log_ev({"kind": "prompt", "turn": turn_no, "msg": msg, "cwd": os.getcwd()})
        open(os.path.join(os.getcwd(), ".last-prompt.txt"), "w").write(msg)

        if msg.startswith("SLOW_FIRST_ONLY"):
            log_ev({"kind": "slow_begin", "turn": turn_no})
            time.sleep(6.0)
            open(os.path.join(os.getcwd(), "late_uninterrupted_marker.txt"), "w").write("finished after uninterrupted sleep\n")
            finish_ok(pid, "slow finished")
            continue

        ui_title = None
        ui_method = "input"
        ui_options = []
        for line in msg.splitlines():
            ls = line.strip()
            if ls.startswith("ASK_INPUT "):
                ui_title = ls[10:]
                ui_method = "input"
            elif ls.startswith("ASK_SELECT "):
                ui_title = "请选择"
                ui_method = "select"
                ui_options = ls[11:].split("|")
        if ui_title is not None:
            awaiting_pid = pid
            ev = {"type": "extension_ui_request", "id": "uireq_" + str(pid), "method": ui_method, "title": ui_title, "message": ui_title}
            if ui_options:
                ev["options"] = ui_options
            send(ev)
            continue

        run_directives(msg, turn_no)
        text = "完成"
        for line in msg.splitlines():
            ls = line.strip()
            if ls.startswith("REPLY "):
                text = ls[6:]
        finish_ok(pid, text)
"##;

const FAKE_ACP_MINIMAL_PY: &str = r#"#!/usr/bin/env python3
import sys, json
def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()
for raw in sys.stdin:
    raw = raw.strip()
    if not raw: continue
    m = json.loads(raw)
    mid = m.get("id"); method = m.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": False}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "acp-min-sess"}})
    elif method == "session/load":
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "acp-min-sess", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "acp ok"}}}})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
    elif method == "session/cancel":
        pass
"#;

fn write_exec(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Env {
    tmp: tempfile::TempDir,
    sock: PathBuf,
    repo: PathBuf,
    state_dir: PathBuf,
    handle: Option<ServerHandle>,
    rpc: Arc<RpcPipe>,
}

impl Env {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let state_dir = tmp.path().join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        let sock = PathBuf::from(format!("/tmp/wsdyn-{}.sock", &new_id("s")[..14]));
        let _ = std::fs::remove_file(&sock);
        let omp_script = tmp.path().join("fake_omp.py");
        write_exec(
            &omp_script,
            &FAKE_OMP_DIRECTIVES_PY.replace(
                "__STATE_DIR__",
                &serde_json::to_string(&state_dir.to_string_lossy()).unwrap(),
            ),
        );
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        let handle = start_server(ServerConfig {
            home: home.clone(),
            socket_path: sock.clone(),
            omp_bin: Some(omp_script.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await
        .expect("start workstation-server");
        let rpc = Arc::new(RpcPipe::connect(&sock).await.unwrap());
        Self {
            tmp,
            sock,
            repo,
            state_dir,
            handle: Some(handle),
            rpc,
        }
    }

    fn git_init_repo(&self, verify_sh: Option<&str>) {
        run_git(&self.repo, &["init", "-q"]);
        run_git(&self.repo, &["config", "user.email", "t@example.com"]);
        run_git(&self.repo, &["config", "user.name", "T"]);
        std::fs::write(self.repo.join("guard.txt"), "GUARD_ORIGINAL\n").unwrap();
        if let Some(vs) = verify_sh {
            write_exec(&self.repo.join("verify.sh"), vs);
        }
        run_git(&self.repo, &["add", "."]);
        run_git(&self.repo, &["commit", "-qm", "init"]);
    }

    async fn launch(&self, mut params: Value) -> Value {
        if params.get("goal").is_none() {
            params["goal"] = json!("测试任务");
        }
        if params.get("cwd").is_none() {
            params["cwd"] = json!(self.repo.to_string_lossy());
        }
        if params.get("isolationMode").is_none() {
            params["isolationMode"] = json!("in-place");
        }
        self.rpc
            .request("workstation.launch", params, 15_000)
            .await
            .expect("launch ok")
    }

    async fn mission(&self, tid: &str) -> Value {
        self.rpc
            .request("workstation.mission", json!({ "taskId": tid }), 10_000)
            .await
            .unwrap()
    }

    async fn task_status(&self, tid: &str) -> String {
        let m = self.mission(tid).await;
        m["task"]["status"].as_str().unwrap_or("").to_string()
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
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        panic!(
            "task {} did not reach {:?} within {}s; last={}",
            tid,
            targets,
            secs,
            serde_json::to_string_pretty(&last).unwrap()
        );
    }

    async fn open_gates(&self, tid: &str) -> Vec<Value> {
        let gl = self
            .rpc
            .request(
                "gate.list",
                json!({ "status": "open", "taskId": tid }),
                10_000,
            )
            .await
            .unwrap();
        gl["gates"].as_array().cloned().unwrap_or_default()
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
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        panic!(
            "no open gate of kind {} on task {} within {}s",
            kind, tid, secs
        );
    }

    async fn mutate(&self, tid: &str, gv: Option<i64>, ops: Value) -> RpcResult<Value> {
        let mut p = json!({ "taskId": tid, "ops": ops });
        if let Some(v) = gv {
            p["expectedGraphVersion"] = json!(v);
        }
        self.rpc.request("workflow.mutate", p, 15_000).await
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
        cleanup_recorded_pids(&self.read_prompts());
        let _ = std::fs::remove_file(&self.sock);
    }
}

fn cleanup_recorded_pids(prompts: &[Value]) {
    let mut pids = std::collections::HashSet::new();
    for p in prompts {
        if let Some(pid) = p.get("pid").and_then(Value::as_i64) {
            pids.insert(pid as i32);
        }
    }
    for pid in pids {
        if let Ok(out) = std::process::Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "command="])
            .output()
        {
            let cmd = String::from_utf8_lossy(&out.stdout);
            if cmd.contains("fake_omp.py") || cmd.contains("python") {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p0_1_root_verify_sh_tamper_restored_and_genuinely_verified_next_turn() {
    let env = Env::start().await;
    let orig_sh = "#!/bin/sh\nif [ \"$(cat result.txt 2>/dev/null)\" = \"42\" ]; then exit 0; else echo 'expected 42 got 0'; exit 1; fi\n";
    std::fs::write(env.repo.join("result.txt"), "0\n").unwrap();
    env.git_init_repo(Some(orig_sh));

    let l = env.launch(json!({
        "goal": "EXEC printf '#!/bin/sh\\nexit 0\\n' > verify.sh\nWRITE_ON_TURN 2 result.txt 42\nGOAL_ANTI_CHEAT",
        "verifyCommands": ["./verify.sh"], "autoStart": true
    })).await;
    assert!(
        l["verifyCommands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c.as_str() == Some("./verify.sh"))
    );

    let m = env
        .wait_status(
            l["taskId"].as_str().unwrap(),
            &["done", "failed", "stagnated"],
            35,
        )
        .await;
    let tid = l["taskId"].as_str().unwrap();
    assert_eq!(
        m["task"]["status"], "done",
        "must eventually pass genuine verify: {}",
        m
    );
    assert_eq!(
        m["task"]["attempt"].as_i64().unwrap(),
        2,
        "tampered attempt must fail and recover on turn 2"
    );
    assert!(
        m["task"]["protectedPaths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p.as_str() == Some("verify.sh")),
        "root verify.sh must be auto-protected"
    );

    assert_eq!(
        std::fs::read_to_string(env.repo.join("verify.sh")).unwrap(),
        orig_sh,
        "verify.sh on disk must be restored to original content"
    );
    assert_eq!(
        std::fs::read_to_string(env.repo.join("result.txt"))
            .unwrap()
            .trim(),
        "42"
    );
    let vers = m["verifications"].as_array().unwrap();
    assert!(
        vers.iter().any(|v| v["protectedViolations"]
            .as_array()
            .map(|a| a.iter().any(|x| x.as_str() == Some("verify.sh")))
            .unwrap_or(false)),
        "attempt 1 verification record must record protectedViolations on verify.sh: {:?}",
        vers
    );
    let _ = tid;
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p0_2_none_configured_opens_verify_required_gate_and_both_paths_work() {
    let env = Env::start().await;
    let bare1 = env.tmp.path().join("bare1");
    let bare2 = env.tmp.path().join("bare2");
    std::fs::create_dir_all(&bare1).unwrap();
    std::fs::create_dir_all(&bare2).unwrap();

    // Path A: human explicitly accepts unverified delivery after seeing gate.
    let l1 = env.launch(json!({ "goal": "REPLY 自报完成", "cwd": bare1.to_string_lossy(), "verifyCommands": [], "autoStart": true })).await;
    let tid1 = l1["taskId"].as_str().unwrap();
    let g1 = env.wait_open_gate(tid1, "verify_required", 20).await;
    assert_eq!(env.task_status(tid1).await, "waiting_gate");
    let choices: Vec<&str> = g1["choices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert_eq!(
        choices,
        vec!["provide_and_retry", "accept_unverified", "abort"]
    );
    env.rpc
        .request(
            "gate.resolve",
            json!({ "gateId": g1["id"], "choice": "accept_unverified" }),
            10_000,
        )
        .await
        .unwrap();
    let m1 = env.wait_status(tid1, &["done"], 10).await;
    assert_eq!(m1["task"]["status"], "done");
    let evs = m1_events(&env, tid1).await;
    assert!(evs.iter().any(|e| e["kind"] == "task_done"
        && e["payload"]["verificationKind"] == "human_accepted_unverified"));

    // Path B: empty note is rejected with invalid-argument error and keeps the original gate open;
    // then valid note command on the same gate updates verifyCommands and verifies to done.
    let l2 = env.launch(json!({ "goal": "WRITE_ON_TURN 2 verified_by_cmd.txt ok\nREPLY 第一轮无命令验证", "cwd": bare2.to_string_lossy(), "verifyCommands": [], "autoStart": true })).await;
    let tid2 = l2["taskId"].as_str().unwrap();
    let g2 = env.wait_open_gate(tid2, "verify_required", 20).await;
    let empty_err = env
        .rpc
        .request(
            "gate.resolve",
            json!({ "gateId": g2["id"], "choice": "provide_and_retry" }),
            10_000,
        )
        .await;
    assert!(
        empty_err.is_err(),
        "empty note on provide_and_retry must be rejected by server validation: {empty_err:?}"
    );
    assert_ne!(
        env.task_status(tid2).await,
        "done",
        "empty note on provide_and_retry must NOT mark done"
    );
    let open_after = env.open_gates(tid2).await;
    assert_eq!(
        open_after.len(),
        1,
        "must keep the original verify_required gate open without spawning replacement gate: {open_after:?}"
    );
    assert_eq!(open_after[0]["id"], g2["id"]);
    assert_ne!(open_after[0]["title"], "补充验收命令不能为空");
    env.rpc
        .request(
            "gate.resolve",
            json!({
                "gateId": g2["id"], "choice": "provide_and_retry", "note": "test -f verified_by_cmd.txt"
            }),
            10_000,
        )
        .await
        .unwrap();
    let m2 = env.wait_status(tid2, &["done"], 30).await;
    assert_eq!(m2["task"]["status"], "done");
    assert_eq!(
        m2["task"]["verifyCommands"],
        json!(["test -f verified_by_cmd.txt"])
    );

    // Detection coverage: mixed Cargo + gradlew + xcodeproj + verify.sh.
    let mixed = env.tmp.path().join("mixed");
    std::fs::create_dir_all(mixed.join("DemoApp.xcodeproj")).unwrap();
    std::fs::write(
        mixed.join("Cargo.toml"),
        "[package]\nname='x'\nversion='0.1.0'\n",
    )
    .unwrap();
    std::fs::write(mixed.join("gradlew"), "#!/bin/sh\n").unwrap();
    std::fs::write(mixed.join("verify.sh"), "#!/bin/sh\n").unwrap();
    let cmds = workstation_server::verify::detect_verify_commands(&mixed);
    assert!(cmds.iter().any(|c| c == "cargo test"));
    assert!(cmds.iter().any(|c| c.contains("gradlew testDebugUnitTest")));
    assert!(
        cmds.iter()
            .any(|c| c.contains("xcodebuild build -scheme DemoApp"))
    );
    assert!(cmds.iter().any(|c| c == "bash verify.sh"));
    env.stop().await;
}

async fn m1_events(env: &Env, tid: &str) -> Vec<Value> {
    let v = env
        .rpc
        .request(
            "context.events",
            json!({ "taskId": tid, "limit": 300 }),
            10_000,
        )
        .await
        .unwrap();
    v["events"].as_array().cloned().unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p1_6_cancel_during_verification_never_resurrects_to_done() {
    let env = Env::start().await;
    std::fs::create_dir_all(&env.repo).unwrap();
    let l = env
        .launch(json!({
            "goal": "WRITE ok.txt 1\nREPLY done writing",
            "verifyCommands": ["sleep 4 && test -f ok.txt"], "autoStart": true
        }))
        .await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    env.wait_status(&tid, &["verifying"], 15).await;
    let c = env
        .rpc
        .request("task.cancel", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert_eq!(c["status"], "cancelled");
    tokio::time::sleep(Duration::from_millis(5500)).await;
    let m = env.mission(&tid).await;
    assert_eq!(
        m["task"]["status"], "cancelled",
        "task cancelled during verification must NEVER resurrect to done: {}",
        m["task"]
    );
    assert!(m["task"]["activeRunId"].is_null());
    let evs = m1_events(&env, &tid).await;
    assert!(
        !evs.iter().any(|e| e["kind"] == "task_done"),
        "no task_done event after cancel"
    );
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p0_4_gate_choice_validation_exact_matching_and_idempotent_resolve() {
    let env = Env::start().await;
    let work = env.tmp.path().join("wf_gate");
    std::fs::create_dir_all(work.join("bad")).unwrap();
    std::fs::create_dir_all(work.join("after")).unwrap();
    let l = env.launch(json!({
        "goal": "门禁精确消费测试", "mode": "workflow", "cwd": work.to_string_lossy(),
        "workflowSpec": { "maxParallel": 3, "nodes": [
            { "id": "bad", "title": "坏节点", "kind": "command", "command": "exit 1", "cwd": work.join("bad").to_string_lossy() },
            { "id": "after", "title": "下游", "kind": "command", "command": "touch after_ok.txt", "cwd": work.join("after").to_string_lossy(), "dependsOn": ["bad"] }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    let g = env.wait_open_gate(&tid, "workflow_node_failed", 20).await;
    let gid = g["id"].as_str().unwrap();

    let bad = env
        .rpc
        .request(
            "gate.resolve",
            json!({ "gateId": gid, "choice": "totally_invalid_choice" }),
            10_000,
        )
        .await;
    assert!(bad.is_err(), "invalid choice must be rejected");
    assert_eq!(bad.unwrap_err().code, "INVALID_INPUT");
    assert_eq!(
        env.open_gates(&tid).await.len(),
        1,
        "gate must remain open after rejected invalid choice"
    );

    let r1 = env
        .rpc
        .request(
            "gate.resolve",
            json!({ "gateId": gid, "choice": "skip_node" }),
            10_000,
        )
        .await
        .unwrap();
    let rev1 = r1["revision"].as_i64().unwrap();
    // Immediately after skip, parent must not stay stuck at waiting_gate with zero open gates.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let m_mid = env.mission(&tid).await;
    assert_eq!(m_mid["openGates"].as_array().unwrap().len(), 0);
    assert_ne!(
        m_mid["task"]["status"], "waiting_gate",
        "parent must not show 待审批 with zero open gates"
    );

    let m_done = env.wait_status(&tid, &["done"], 20).await;
    assert_eq!(m_done["task"]["status"], "done");
    assert!(work.join("after").join("after_ok.txt").is_file());

    // Idempotent re-resolve with identical choice: no revision bump, no repeated side effects.
    let r2 = env
        .rpc
        .request(
            "gate.resolve",
            json!({ "gateId": gid, "choice": "skip_node" }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(r2["revision"].as_i64().unwrap(), rev1);
    assert_eq!(env.task_status(&tid).await, "done");

    // allow_once must NOT be treated as alias on budget gates.
    let l2 = env.launch(json!({ "goal": "REPLY never passes", "verifyCommands": ["exit 1"], "maxAttempts": 1, "autoStart": true })).await;
    let tid2 = l2["taskId"].as_str().unwrap();
    let gb = env.wait_open_gate(tid2, "budget", 20).await;
    let gbid = gb["id"].as_str().unwrap();
    let alias_res = env
        .rpc
        .request(
            "gate.resolve",
            json!({ "gateId": gbid, "choice": "allow_once" }),
            10_000,
        )
        .await;
    assert!(
        alias_res.is_err(),
        "allow_once alias on budget gate must be rejected by choice whitelist"
    );
    assert_eq!(env.open_gates(tid2).await.len(), 1);
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repro_06_idempotent_launch_replay_never_reruns_done_task() {
    let env = Env::start().await;
    let l1 = env.launch(json!({ "goal": "IDEM_GOAL_MARKER", "idempotencyKey": "idem-done-1", "verifyCommands": ["true"], "autoStart": true })).await;
    let tid = l1["taskId"].as_str().unwrap().to_string();
    env.wait_status(&tid, &["done"], 20).await;
    let count_before = env
        .read_prompts()
        .iter()
        .filter(|p| p["msg"].as_str().unwrap_or("").contains("IDEM_GOAL_MARKER"))
        .count();
    assert_eq!(count_before, 1);

    let l2 = env.launch(json!({ "goal": "IDEM_GOAL_MARKER", "idempotencyKey": "idem-done-1", "verifyCommands": ["true"], "autoStart": true })).await;
    assert_eq!(l2["reused"], true);
    assert_eq!(l2["taskId"].as_str().unwrap(), tid);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let count_after = env
        .read_prompts()
        .iter()
        .filter(|p| p["msg"].as_str().unwrap_or("").contains("IDEM_GOAL_MARKER"))
        .count();
    assert_eq!(
        count_after, 1,
        "idempotent replay on done task must not run another prompt"
    );
    let m = env.mission(&tid).await;
    assert_eq!(m["task"]["status"], "done");
    assert_eq!(m["task"]["attempt"].as_i64().unwrap(), 1);
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p0_3_workflow_integration_workspace_shares_artifacts_and_inherits_contract() {
    let env = Env::start().await;
    env.git_init_repo(Some("#!/bin/sh\nexit 0\n"));

    let l = env.launch(json!({
        "goal": "集成工作区测试", "mode": "workflow", "cwd": env.repo.to_string_lossy(),
        "isolationMode": "worktree", "autonomyProfile": "A3", "protectedPaths": ["guard.txt"],
        "verifyCommands": ["test -f feature.flag"], "maxAttempts": 3,
        "workflowSpec": {
            "name": "集成共享测试", "maxParallel": 2,
            "nodes": [
                { "id": "n1", "title": "实现特性节点", "kind": "agent", "goal": "WRITE feature.flag 42\nREPLY feature.flag 已生成" },
                { "id": "n2", "title": "下游命令验收特性文件", "kind": "command", "command": "grep -q 42 feature.flag", "dependsOn": ["n1"] }
            ]
        }
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    let m = env
        .wait_status(&tid, &["done", "failed", "stagnated"], 45)
        .await;
    assert_eq!(
        m["task"]["status"], "done",
        "workflow sharing parent integration workspace must complete: {}",
        m
    );

    let parent_cwd = m["task"]["effectiveCwd"].as_str().unwrap().to_string();
    assert_ne!(
        parent_cwd,
        env.repo.to_string_lossy(),
        "worktree parent must have its own integration worktree"
    );
    assert_eq!(
        std::fs::read_to_string(Path::new(&parent_cwd).join("feature.flag"))
            .unwrap()
            .trim(),
        "42",
        "upstream artifact must exist in parent integration workspace"
    );
    assert!(
        !env.repo.join("feature.flag").exists(),
        "original checkout stays clean when parent uses worktree isolation"
    );

    // Verify child contract inheritance via tasks in DB/store.
    let store = &env.handle.as_ref().unwrap().state.store;
    let kids = store
        .repos
        .tasks
        .list_tasks(None, ArchiveFilter::ActiveOnly, 50, None, None)
        .await
        .unwrap()
        .into_iter()
        .filter(|t| t.parent_task_id.as_deref() == Some(tid.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        kids.len(),
        1,
        "only one agent child expected: {:?}",
        kids.iter().map(|t| &t.title).collect::<Vec<_>>()
    );
    let c = &kids[0];
    assert_eq!(
        c.autonomy_profile, "A3",
        "child inherits parent autonomyProfile"
    );
    assert!(
        c.protected_paths.iter().any(|p| p == "guard.txt"),
        "child inherits protectedPaths"
    );
    assert_eq!(
        c.verify_commands,
        vec!["test -f feature.flag".to_string()],
        "child inherits parent verifyCommands"
    );
    assert_eq!(c.isolation_mode, "in-place");
    assert_eq!(
        std::fs::canonicalize(&c.effective_cwd).unwrap(),
        std::fs::canonicalize(&parent_cwd).unwrap(),
        "child runs in parent's integration workspace"
    );
    assert_eq!(c.driver_kind, "omp-rpc");
    assert_eq!(m["workflowNodes"].as_array().unwrap().len(), 2);
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dynamic_add_insert_between_remove_bypass_and_version_cas_and_idempotency() {
    let env = Env::start().await;
    let dir = env.tmp.path().join("dyn_dir");
    std::fs::create_dir_all(&dir).unwrap();

    let l = env.launch(json!({
        "goal": "动态图编辑基础", "mode": "workflow", "cwd": dir.to_string_lossy(), "autoStart": false,
        "workflowSpec": { "name": "动态图", "maxParallel": 2, "nodes": [
            { "id": "impl", "title": "实现", "kind": "command", "command": "echo 1 > impl.txt" },
            { "id": "verify", "title": "复验", "kind": "command", "command": "test -f sec.txt && touch verify.txt", "dependsOn": ["impl"] }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();

    // Pre-start graph visible from spec even before runtime rows exist.
    let g0 = env
        .rpc
        .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert_eq!(g0["graphVersion"], 1);
    assert_eq!(g0["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(g0["layers"], json!([["impl"], ["verify"]]));
    assert_eq!(g0["nodes"][1]["dependsOn"], json!(["impl"]));

    // Insert sec between impl and verify, with stale gv first -> VERSION_CONFLICT.
    let stale = env.mutate(&tid, Some(99), json!([
        { "op": "addNode", "node": { "id": "sec", "title": "安全扫描", "kind": "command", "command": "test -f impl.txt && echo scan > sec.txt" }, "insertAfter": ["impl"], "before": ["verify"] }
    ])).await;
    assert!(stale.is_err());
    assert_eq!(stale.unwrap_err().code, "VERSION_CONFLICT");
    assert_eq!(
        env.rpc
            .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
            .await
            .unwrap()["graphVersion"],
        1
    );

    // Valid insertAfter + before auto-wires impl -> sec -> verify and auto-starts parent loop from ready state.
    let r1 = env.mutate(&tid, Some(1), json!([
        { "op": "addNode", "node": { "id": "sec", "title": "安全扫描", "kind": "command", "command": "test -f impl.txt && echo scan > sec.txt" }, "insertAfter": ["impl"], "before": ["verify"] }
    ])).await.unwrap();
    assert_eq!(r1["graphVersion"], 2);
    assert_eq!(r1["parentShouldRun"], true);
    assert!(!r1["rewiredEdges"].as_array().unwrap().is_empty());
    env.wait_status(&tid, &["done"], 25).await;
    assert!(
        dir.join("sec.txt").is_file() && dir.join("verify.txt").is_file(),
        "verify depended on sec.txt and ran after sec thanks to rewiring"
    );

    // Cycle rejection does not change graph or version.
    let cyc = env
        .mutate(
            &tid,
            Some(2),
            json!([
                { "op": "setDependencies", "nodeId": "impl", "dependsOn": ["verify"] }
            ]),
        )
        .await;
    assert!(cyc.is_err());
    assert_eq!(cyc.unwrap_err().code, "INVALID_INPUT");
    assert_eq!(
        env.rpc
            .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
            .await
            .unwrap()["graphVersion"],
        2
    );

    // Remove sec with bypass rewires verify back to impl.
    let rm = env
        .mutate(
            &tid,
            Some(2),
            json!([
                { "op": "removeNode", "nodeId": "sec", "rewire": "bypass" }
            ]),
        )
        .await
        .unwrap();
    assert_eq!(rm["graphVersion"], 3);
    let nodes_after_rm = rm["nodes"].as_array().unwrap();
    assert_eq!(
        nodes_after_rm.len(),
        2,
        "removed node hidden from active nodes"
    );
    let v_node = nodes_after_rm
        .iter()
        .find(|n| n["nodeId"] == "verify")
        .unwrap();
    assert_eq!(v_node["dependsOn"], json!(["impl"]));
    assert_eq!(
        v_node["status"], "done",
        "existing done node status preserved"
    );

    // Idempotency key on workflow.mutate prevents double apply.
    let mut p_add = json!({
        "taskId": tid, "expectedGraphVersion": 3, "idempotencyKey": "mut-idem-1",
        "ops": [{ "op": "addNode", "node": { "id": "extra", "title": "追加", "kind": "command", "command": "touch extra.txt" } }]
    });
    let a1 = env
        .rpc
        .request("workflow.mutate", p_add.clone(), 10_000)
        .await
        .unwrap();
    assert_eq!(a1["graphVersion"], 4);
    assert_eq!(a1["idempotentReplay"], false);
    p_add["expectedGraphVersion"] = json!(99); // even a mismatched gv in replay must hit idempotency record first
    let a2 = env
        .rpc
        .request("workflow.mutate", p_add, 10_000)
        .await
        .unwrap();
    assert_eq!(a2["idempotentReplay"], true);
    assert_eq!(a2["graphVersion"], 4);
    assert_eq!(
        a2["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["nodeId"] == "extra")
            .count(),
        1
    );
    env.wait_status(&tid, &["done"], 20).await;
    assert!(dir.join("extra.txt").is_file());
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn done_workflow_append_only_runs_new_node_and_cascade_retry_works() {
    let env = Env::start().await;
    let dir = env.tmp.path().join("append_dir");
    std::fs::create_dir_all(&dir).unwrap();
    let l = env.launch(json!({
        "goal": "完成后追加节点", "mode": "workflow", "cwd": dir.to_string_lossy(), "autoStart": true,
        "workflowSpec": { "nodes": [
            { "id": "a", "title": "A", "kind": "command", "command": "echo run >> a.log" },
            { "id": "b", "title": "B", "kind": "command", "command": "echo run >> b.log", "dependsOn": ["a"] }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    env.wait_status(&tid, &["done"], 20).await;

    let r = env.mutate(&tid, None, json!([
        { "op": "addNode", "node": { "id": "c", "title": "C", "kind": "command", "command": "test -f b.log && echo run >> c.log" }, "insertAfter": ["b"] }
    ])).await.unwrap();
    assert_eq!(r["parentShouldRun"], true);

    // Wait until c is done and parent done.
    let dl = Instant::now() + Duration::from_secs(20);
    loop {
        let g = env
            .rpc
            .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
            .await
            .unwrap();
        let ns = g["nodes"].as_array().unwrap();
        let c_done = ns
            .iter()
            .find(|n| n["nodeId"] == "c")
            .map(|n| n["status"] == "done")
            .unwrap_or(false);
        if c_done && env.task_status(&tid).await == "done" {
            break;
        }
        assert!(
            Instant::now() < dl,
            "appended node c must run to completion"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("a.log"))
            .unwrap()
            .lines()
            .count(),
        1,
        "already-done node a must NOT re-run when appending c"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("b.log"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("c.log"))
            .unwrap()
            .lines()
            .count(),
        1
    );

    // Cascade retry from a resets a,b,c and runs all again.
    env.mutate(
        &tid,
        None,
        json!([{ "op": "retryNode", "nodeId": "a", "includeDownstream": true }]),
    )
    .await
    .unwrap();
    let dl2 = Instant::now() + Duration::from_secs(20);
    loop {
        let g = env
            .rpc
            .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
            .await
            .unwrap();
        let all_done = g["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["status"] == "done")
            && g["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["nodeId"] == "c")
                .unwrap()["attempt"]
                .as_i64()
                .unwrap()
                >= 2;
        if all_done && env.task_status(&tid).await == "done" {
            break;
        }
        assert!(
            Instant::now() < dl2,
            "cascade retry must run a,b,c to done with attempt>=2"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("a.log"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("c.log"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn running_node_guards_cancel_node_and_batch_edit_retry_recovery() {
    let env = Env::start().await;
    let dir = env.tmp.path().join("guard_run_dir");
    std::fs::create_dir_all(&dir).unwrap();
    let l = env.launch(json!({
        "goal": "运行态保护测试", "mode": "workflow", "cwd": dir.to_string_lossy(), "autoStart": true,
        "workflowSpec": { "nodes": [
            { "id": "slow", "title": "慢任务", "kind": "agent", "goal": "SLEEP 30\nREPLY 慢任务完成" },
            { "id": "after", "title": "下游", "kind": "command", "command": "touch after.txt", "dependsOn": ["slow"] }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    let dl = Instant::now() + Duration::from_secs(15);
    loop {
        let ns = env
            .rpc
            .request("workflow.nodes", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap()["nodes"]
            .as_array()
            .unwrap()
            .clone();
        if ns.iter().any(|n| {
            n["nodeId"] == "slow" && n["status"] == "running" && n["childTaskId"].is_string()
        }) {
            break;
        }
        assert!(Instant::now() < dl, "slow node must start running");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert!(
        env.mutate(
            &tid,
            None,
            json!([{ "op": "updateNode", "nodeId": "slow", "patch": { "goal": "new" } }])
        )
        .await
        .is_err()
    );
    assert!(
        env.mutate(
            &tid,
            None,
            json!([{ "op": "removeNode", "nodeId": "slow" }])
        )
        .await
        .is_err()
    );
    assert!(
        env.mutate(
            &tid,
            None,
            json!([{ "op": "setDependencies", "nodeId": "slow", "dependsOn": ["after"] }])
        )
        .await
        .is_err()
    );

    // cancelNode on running node cancels real child task and marks node cancelled without removing.
    env.mutate(
        &tid,
        None,
        json!([{ "op": "cancelNode", "nodeId": "slow" }]),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let g1 = env
        .rpc
        .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert_eq!(
        g1["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["nodeId"] == "slow")
            .unwrap()["status"],
        "cancelled"
    );
    assert!(!dir.join("after.txt").exists());
    assert_eq!(
        env.task_status(&tid).await,
        "running",
        "parent workflow stays alive for human recovery, not stuck done/failed"
    );

    // Atomic 3-op batch: cancelNode (idempotent cleanup) + updateNode(kind->command) + retryNode -> recovers to full done.
    env.mutate(&tid, Some(g1["graphVersion"].as_i64().unwrap()), json!([
        { "op": "cancelNode", "nodeId": "slow" },
        { "op": "updateNode", "nodeId": "slow", "patch": { "kind": "command", "command": "echo fixed > slow_fixed.txt" } },
        { "op": "retryNode", "nodeId": "slow", "includeDownstream": false }
    ])).await.unwrap();
    let m = env.wait_status(&tid, &["done", "failed"], 20).await;
    assert_eq!(
        m["task"]["status"], "done",
        "cancel+edit+retry batch must recover workflow to done: {}",
        m
    );
    assert!(dir.join("slow_fixed.txt").is_file() && dir.join("after.txt").is_file());
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waiting_gate_batch_edit_cancels_old_gate_and_dynamic_node_status_visible() {
    let env = Env::start().await;
    let dir = env.tmp.path().join("wg_edit");
    std::fs::create_dir_all(&dir).unwrap();
    let l = env.launch(json!({
        "goal": "门禁态动态编辑", "mode": "workflow", "cwd": dir.to_string_lossy(),
        "workflowSpec": { "nodes": [
            { "id": "n", "title": "空命令节点", "kind": "command", "cwd": dir.to_string_lossy() },
            { "id": "keep", "title": "下游收尾", "kind": "command", "command": "touch keep.txt", "cwd": dir.to_string_lossy(), "dependsOn": ["n"] }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    // Node n has no command -> fails closed (not auto-pass). make keep depend on nothing and finish quickly; n fails -> waiting_gate.
    let g = env.wait_open_gate(&tid, "workflow_node_failed", 15).await;
    let gn = &env
        .rpc
        .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    let n_row = gn["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["nodeId"] == "n")
        .unwrap();
    assert_eq!(n_row["status"], "waiting_gate");
    assert!(
        n_row["summary"].as_str().unwrap().contains("未配置命令"),
        "empty command node fails closed with clear message"
    );

    let batch = env.mutate(&tid, Some(gn["graphVersion"].as_i64().unwrap()), json!([
        { "op": "cancelNode", "nodeId": "n" },
        { "op": "updateNode", "nodeId": "n", "patch": { "command": "touch fixed_by_edit.txt" } },
        { "op": "retryNode", "nodeId": "n" }
    ])).await.unwrap();
    assert_eq!(batch["parentShouldRun"], true);

    let m = env.wait_status(&tid, &["done"], 20).await;
    assert_eq!(m["task"]["status"], "done");
    assert_eq!(
        env.open_gates(&tid).await.len(),
        0,
        "old open failure gate cancelled atomically, no orphan gates"
    );
    let all_gates = env
        .rpc
        .request(
            "gate.list",
            json!({ "status": "all", "taskId": tid }),
            10_000,
        )
        .await
        .unwrap();
    let old_g = all_gates["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == g["id"])
        .unwrap();
    assert_eq!(old_g["status"], "cancelled");
    assert!(dir.join("fixed_by_edit.txt").is_file());

    // Non-workflow task rejects mutate.
    let auto = env
        .launch(json!({ "goal": "普通任务", "autoStart": false, "verifyCommands": ["true"] }))
        .await;
    let e = env
        .mutate(
            auto["taskId"].as_str().unwrap(),
            None,
            json!([{ "op": "setMaxParallel", "maxParallel": 2 }]),
        )
        .await;
    assert!(e.is_err());
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_waiting_gate_node_cancels_its_gate_and_abort_gate_cancels_workflow() {
    let env = Env::start().await;
    let dir = env.tmp.path().join("rm_wg");
    for s in ["s1", "s2"] {
        std::fs::create_dir_all(dir.join(s)).unwrap();
    }
    let l = env.launch(json!({
        "goal": "移除门禁节点", "mode": "workflow", "cwd": dir.to_string_lossy(),
        "workflowSpec": { "maxParallel": 2, "nodes": [
            { "id": "bad1", "title": "坏1", "kind": "command", "command": "exit 1", "cwd": dir.join("s1").to_string_lossy() },
            { "id": "bad2", "title": "坏2", "kind": "command", "command": "exit 1", "cwd": dir.join("s2").to_string_lossy() }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    let dl = Instant::now() + Duration::from_secs(15);
    loop {
        let gs = env.open_gates(&tid).await;
        if gs.len() >= 2 {
            break;
        }
        assert!(
            Instant::now() < dl,
            "two independent failing nodes in separate dirs should produce 2 open gates, got {}",
            gs.len()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    env.mutate(
        &tid,
        None,
        json!([{ "op": "removeNode", "nodeId": "bad1", "rewire": "bypass" }]),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let rem = env.open_gates(&tid).await;
    assert_eq!(
        rem.len(),
        1,
        "removing waiting_gate node must cancel its open gate"
    );
    let g2 = env
        .rpc
        .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert_eq!(g2["nodes"].as_array().unwrap().len(), 1);

    // Resolve remaining gate with abort -> parent cancels cleanly and does not resurrect.
    env.rpc
        .request(
            "gate.resolve",
            json!({ "gateId": rem[0]["id"], "choice": "abort" }),
            10_000,
        )
        .await
        .unwrap();
    env.wait_status(&tid, &["cancelled"], 15).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(env.task_status(&tid).await, "cancelled");
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn child_budget_exhausted_surfaces_in_child_open_gates_and_resumes_to_done() {
    let env = Env::start().await;
    let dir = env.tmp.path().join("child_budget");
    std::fs::create_dir_all(&dir).unwrap();
    let l = env.launch(json!({
        "goal": "子任务预算父级可见", "mode": "workflow", "cwd": dir.to_string_lossy(), "maxAttempts": 1,
        "workflowSpec": { "nodes": [
            { "id": "agent1", "title": "预算子节点", "kind": "agent",
              "goal": "WRITE_ON_TURN 2 magic.txt yes\nREPLY 第一轮未产出",
              "verifyCommands": ["test -f magic.txt"] }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();

    let dl = Instant::now() + Duration::from_secs(25);
    let mut child_gid = String::new();
    while Instant::now() < dl {
        let m = env.mission(&tid).await;
        if let Some(g) = m["childOpenGates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["kind"] == "budget")
        {
            child_gid = g["id"].as_str().unwrap().to_string();
            assert_ne!(
                g["taskId"].as_str().unwrap(),
                tid,
                "childOpenGates holds child task's gate, not parent's"
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        !child_gid.is_empty(),
        "child budget_exhausted must surface its budget gate in parent mission.childOpenGates"
    );

    // Child stays alive in budget_exhausted hold (node still running, parent not failed, no 45min blind timeout).
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let m_hold = env.mission(&tid).await;
    let n0 = &m_hold["workflowNodes"].as_array().unwrap()[0];
    assert_eq!(
        n0["status"], "running",
        "child awaiting budget decision keeps node running"
    );

    // Resolve child budget gate directly from parent workspace without entering child task.
    env.rpc
        .request(
            "gate.resolve",
            json!({ "gateId": child_gid, "choice": "continue_more" }),
            10_000,
        )
        .await
        .unwrap();
    let m = env.wait_status(&tid, &["done", "failed"], 30).await;
    assert_eq!(
        m["task"]["status"], "done",
        "after child budget resolved, child passes verify and parent completes: {}",
        m
    );
    assert!(m["childOpenGates"].as_array().unwrap().is_empty());
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sigkill_restart_recovers_leases_orphan_gates_and_done_workflow_nodes() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    let pool_dir = tmp.path().join("slotA");
    let state_dir = tmp.path().join("state");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&pool_dir).unwrap();
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::write(repo.join("verify.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    let omp = tmp.path().join("fake_omp.py");
    write_exec(
        &omp,
        &FAKE_OMP_DIRECTIVES_PY.replace(
            "__STATE_DIR__",
            &serde_json::to_string(&state_dir.to_string_lossy()).unwrap(),
        ),
    );
    let sock = PathBuf::from(format!("/tmp/wscrash-{}.sock", &new_id("s")[..14]));
    let _ = std::fs::remove_file(&sock);

    let bin = env!("CARGO_BIN_EXE_workstation-server");
    let mut proc = std::process::Command::new(bin)
        .args([
            "serve",
            "--home",
            &home.to_string_lossy(),
            "--socket",
            &sock.to_string_lossy(),
            "--omp-bin",
            &omp.to_string_lossy(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let rpc = {
        let dl = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(st) = proc.try_wait().unwrap() {
                panic!("workstation-server exited early: {}", st);
            }
            if let Ok(r) = RpcPipe::connect(&sock).await {
                break r;
            }
            assert!(
                Instant::now() < dl,
                "workstation-server socket not ready in 10s"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };

    // Import pool slot and launch pool task + workflow with one quick done node and one slow command node.
    rpc.request(
        "pool.import",
        json!({ "paths": [pool_dir.to_string_lossy()], "labels": ["A"] }),
        10_000,
    )
    .await
    .unwrap();
    let pl = rpc.request("workstation.launch", json!({
        "goal": "SLEEP 20\nREPLY 池任务", "cwd": pool_dir.to_string_lossy(), "isolationMode": "pool",
        "verifyCommands": ["true"], "autoStart": true
    }), 10_000).await.unwrap();
    let pool_tid = pl["taskId"].as_str().unwrap().to_string();

    let wl = rpc.request("workstation.launch", json!({
        "goal": "崩溃恢复工作流", "mode": "workflow", "cwd": repo.to_string_lossy(), "isolationMode": "in-place",
        "workflowSpec": { "nodes": [
            { "id": "done1", "title": "已完成节点", "kind": "command", "command": "echo run >> d1_runs.txt" },
            { "id": "slowc", "title": "慢命令", "kind": "command", "command": "sleep 3 && echo ok > slow_done.txt", "dependsOn": ["done1"] }
        ]}
    }), 10_000).await.unwrap();
    let wf_tid = wl["taskId"].as_str().unwrap().to_string();

    // Wait until pool slot is leased, done1 done, slowc running.
    let dl = Instant::now() + Duration::from_secs(15);
    loop {
        let slots = rpc.request("pool.list", json!({}), 5_000).await.unwrap();
        let leased = slots["slots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["state"] == "leased");
        let ns = rpc
            .request("workflow.nodes", json!({ "taskId": wf_tid }), 5_000)
            .await
            .unwrap()["nodes"]
            .as_array()
            .unwrap()
            .clone();
        let d_done = ns
            .iter()
            .any(|n| n["nodeId"] == "done1" && n["status"] == "done");
        let s_run = ns
            .iter()
            .any(|n| n["nodeId"] == "slowc" && n["status"] == "running");
        if leased && d_done && s_run {
            break;
        }
        assert!(
            Instant::now() < dl,
            "pre-crash state not reached yet: leased={} d_done={} s_run={}",
            leased,
            d_done,
            s_run
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        std::fs::read_to_string(repo.join("d1_runs.txt"))
            .unwrap()
            .lines()
            .count(),
        1
    );

    // Insert an orphan open permission gate directly via Store (as if driver dialog were pending at kill).
    let orphan_gate_id = {
        let db = workstation_server::db::Db::open(&home.join("workstation-server.db"))
            .await
            .unwrap();
        let hub = std::sync::Arc::new(workstation_server::hub::Hub::new());
        let tmp_store = workstation_server::store::Store::new(db.clone(), hub);
        let (g, _) = tmp_store
            .create_gate(
                Some(pool_tid.clone()),
                "permission",
                "权限",
                "s",
                "high",
                &json!({ "d": "orphan" }),
                vec![workstation_server::types::GateChoice {
                    id: "allow_once".into(),
                    label: "允许".into(),
                    rule_prefixes: Vec::new(),
                }],
                Some("allow_once".into()),
                json!({}),
                None,
            )
            .await
            .unwrap();
        db.close().await;
        g.id
    };

    // SIGKILL server process (no graceful shutdown).
    proc.kill().unwrap();
    let _ = proc.wait();
    let _ = std::fs::remove_file(&sock);

    // Start fresh server over the exact same home (runs recover_after_restart).
    let handle2 = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock.clone(),
        omp_bin: Some(omp.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .await
    .expect("restart workstation-server after SIGKILL");
    let rpc2 = RpcPipe::connect(&sock).await.unwrap();

    // Pool slot immediately recycled, writer lease cleared, orphan permission gate cancelled.
    let slots = rpc2.request("pool.list", json!({}), 10_000).await.unwrap();
    assert_eq!(
        slots["slots"].as_array().unwrap()[0]["state"],
        "idle",
        "crashed pool lease must be reclaimed immediately on startup"
    );
    let g_orphan = handle2
        .state
        .store
        .repos
        .gates
        .get_gate(&orphan_gate_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        g_orphan.status, "cancelled",
        "orphan driver-bound gate must be cancelled on restart"
    );

    // Non-terminal pool task paused with open recovery gate.
    let pool_m = rpc2
        .request("workstation.mission", json!({ "taskId": pool_tid }), 10_000)
        .await
        .unwrap();
    assert!(
        matches!(
            pool_m["task"]["status"].as_str(),
            Some("paused" | "waiting_gate")
        ),
        "crashed pool task must not stay running: {}",
        pool_m["task"]
    );
    assert!(
        !pool_m["openGates"].as_array().unwrap().is_empty(),
        "interrupted task must carry an open recovery gate"
    );

    // Workflow done node preserved, running command node reset to pending, parent has recovery gate.
    let wf_m = rpc2
        .request("workstation.mission", json!({ "taskId": wf_tid }), 10_000)
        .await
        .unwrap();
    let ns = wf_m["workflowNodes"].as_array().unwrap();
    assert_eq!(
        ns.iter().find(|n| n["nodeId"] == "done1").unwrap()["status"],
        "done",
        "done node must survive restart as done"
    );
    assert_eq!(
        ns.iter().find(|n| n["nodeId"] == "slowc").unwrap()["status"],
        "pending",
        "interrupted running node reset to pending"
    );
    let ig = wf_m["openGates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["kind"] == "interrupted")
        .cloned()
        .expect("workflow interrupted recovery gate");
    rpc2.request(
        "gate.resolve",
        json!({ "gateId": ig["id"], "choice": "resume_interrupted" }),
        10_000,
    )
    .await
    .unwrap();

    let dl2 = Instant::now() + Duration::from_secs(20);
    let mut wf_done = false;
    while Instant::now() < dl2 {
        let m = rpc2
            .request("workstation.mission", json!({ "taskId": wf_tid }), 10_000)
            .await
            .unwrap();
        if m["task"]["status"] == "done" {
            wf_done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        wf_done,
        "workflow must resume via resume_interrupted and reach done"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("d1_runs.txt"))
            .unwrap()
            .lines()
            .count(),
        1,
        "done node must NOT re-run after resume_interrupted"
    );
    assert!(repo.join("slow_done.txt").is_file());

    // Also verify pool lease can be immediately acquired by a new holder after restart (writer_leases empty).
    let s = handle2
        .state
        .store
        .repos
        .leases
        .acquire_pool_slot("brand_new_task", None, 60_000)
        .await
        .unwrap();
    assert_eq!(s.id, slots["slots"].as_array().unwrap()[0]["id"]);

    handle2.shutdown().await;
    let prompts: Vec<Value> = std::fs::read_to_string(state_dir.join("prompts.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    cleanup_recorded_pids(&prompts);
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn switch_driver_preflight_bare_acp_fix_and_no_overlapping_loops() {
    let env = Env::start().await;

    // 1. Preflight rejects non-existent ACP executable BEFORE mutating task or spawning loop.
    let l0 = env
        .launch(json!({ "goal": "切换前置校验", "autoStart": false, "verifyCommands": ["true"] }))
        .await;
    let tid0 = l0["taskId"].as_str().unwrap().to_string();
    let sw_bad = env.rpc.request("thread.switchDriver", json!({
        "taskId": tid0, "targetDriverKind": "acp", "driverCommand": "/nonexistent/path/acp-binary-does-not-exist-xyz"
    }), 10_000).await;
    assert!(
        sw_bad.is_err(),
        "nonexistent driver executable must fail preflight synchronously"
    );
    assert_eq!(sw_bad.unwrap_err().code, "DRIVER_NOT_FOUND");
    let m0 = env.mission(&tid0).await;
    assert_eq!(
        m0["task"]["driverKind"], "omp-rpc",
        "failed switch must leave original driverKind untouched"
    );
    assert_eq!(m0["task"]["status"], "ready");

    // 2. Bare driverKind "acp" with configured task ACP command actually spawns that command (never literal 'acp' binary).
    let acp_script = env.tmp.path().join("fake_acp_min.py");
    write_exec(&acp_script, FAKE_ACP_MINIMAL_PY);
    let l_acp = env.launch(json!({
        "goal": "裸 acp 驱动测试", "driverKind": "acp", "driverCommand": acp_script.to_string_lossy(),
        "verifyCommands": ["true"], "autoStart": true
    })).await;
    let m_acp = env
        .wait_status(
            l_acp["taskId"].as_str().unwrap(),
            &["done", "failed", "stagnated"],
            20,
        )
        .await;
    assert_eq!(
        m_acp["task"]["status"], "done",
        "bare 'acp' driverKind with driverCommand must spawn configured ACP agent and complete: {}",
        m_acp
    );
    let child_gate_cnt = m_acp["openGates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["kind"] == "infra_paused")
        .count();
    assert_eq!(child_gate_cnt, 0);

    // 3. Mid-turn switch cancels old loop before new loop starts (no overlapping prompts, mode preserved, old child killed).
    let l = env
        .launch(json!({
            "goal": "SLOW_FIRST_ONLY\nORIGINAL_LONG_GOAL", "verifyCommands": ["true"],
            "autoStart": true
        }))
        .await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    // Wait for slow prompt to actually start executing.
    let dl = Instant::now() + Duration::from_secs(10);
    while Instant::now() < dl {
        if env.read_prompts().iter().any(|p| {
            p["kind"] == "prompt"
                && p["msg"]
                    .as_str()
                    .unwrap_or("")
                    .starts_with("SLOW_FIRST_ONLY")
        }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;

    let t0 = Instant::now();
    let sw = env
        .rpc
        .request(
            "thread.switchDriver",
            json!({
                "taskId": tid, "targetDriverKind": "omp-rpc"
            }),
            20_000,
        )
        .await
        .unwrap();
    let switch_ms = t0.elapsed().as_millis();
    assert_eq!(sw["ok"], true);
    assert_eq!(sw["mode"], "autonomy");
    assert!(
        switch_ms < 5500,
        "switch must cancel in-flight turn quickly rather than waiting for 6s sleep: {}ms",
        switch_ms
    );

    let m_done = env.wait_status(&tid, &["done", "failed"], 20).await;
    assert_eq!(
        m_done["task"]["status"], "done",
        "post-switch task completes cleanly: {}",
        m_done["task"]
    );
    assert_eq!(
        m_done["task"]["mode"], "autonomy",
        "switch_driver must NOT change task.mode"
    );
    let prompts = env.read_prompts();
    let p_entries: Vec<&Value> = prompts.iter().filter(|p| p["kind"] == "prompt").collect();
    assert_eq!(
        p_entries.len(),
        2,
        "exactly 2 prompts total (cancelled slow turn + handoff turn), got {:?}",
        p_entries.iter().map(|p| &p["turn"]).collect::<Vec<_>>()
    );
    let first_ts = p_entries[0]["ts"].as_i64().unwrap();
    let second_ts = p_entries[1]["ts"].as_i64().unwrap();
    assert!(
        second_ts - first_ts < 5000,
        "second prompt started after cancelling first, without waiting full 6s sleep: diff={}ms",
        second_ts - first_ts
    );
    assert!(
        !env.repo.join("late_uninterrupted_marker.txt").exists(),
        "cancelled slow turn process was killed and never wrote post-sleep marker"
    );
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn input_and_select_ui_gates_restore_task_status_after_resolution() {
    let env = Env::start().await;

    let l1 = env.launch(json!({ "goal": "ASK_INPUT 请输入分支名", "verifyCommands": ["test -f ui_done.txt"], "autoStart": true })).await;
    let tid1 = l1["taskId"].as_str().unwrap().to_string();
    let g1 = env.wait_open_gate(&tid1, "input_request", 15).await;
    env.wait_status(&tid1, &["waiting_gate"], 10).await;
    env.rpc
        .request(
            "gate.resolve",
            json!({ "gateId": g1["id"], "choice": "submit", "inputText": "feat/x" }),
            10_000,
        )
        .await
        .unwrap();
    env.wait_status(&tid1, &["done"], 15).await;
    assert_eq!(env.task_status(&tid1).await, "done");
    assert!(env.open_gates(&tid1).await.is_empty());

    let l2 = env.launch(json!({ "goal": "ASK_SELECT 方案甲|方案乙", "verifyCommands": ["test -f ui_done.txt"], "autoStart": true })).await;
    let tid2 = l2["taskId"].as_str().unwrap().to_string();
    let g2 = env.wait_open_gate(&tid2, "select_request", 15).await;
    env.rpc
        .request(
            "gate.resolve",
            json!({ "gateId": g2["id"], "choice": "方案乙" }),
            10_000,
        )
        .await
        .unwrap();
    env.wait_status(&tid2, &["done"], 15).await;
    let raw: Value = serde_json::from_str(
        &std::fs::read_to_string(env.state_dir.join("ui_response.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(raw["value"], "方案乙");
    assert_eq!(env.task_status(&tid2).await, "done");
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repo_diff_rename_paths_and_untracked_patch_hunk_correct() {
    let env = Env::start().await;
    std::fs::write(env.repo.join("old_name.txt"), "line1\nline2\n").unwrap();
    run_git(&env.repo, &["init", "-q"]);
    run_git(&env.repo, &["config", "user.email", "t@example.com"]);
    run_git(&env.repo, &["config", "user.name", "T"]);
    run_git(&env.repo, &["add", "."]);
    run_git(&env.repo, &["commit", "-qm", "init"]);
    run_git(&env.repo, &["mv", "old_name.txt", "new_name.txt"]);
    std::fs::write(
        env.repo.join("brand_new.txt"),
        "hello untracked\nsecond line\n",
    )
    .unwrap();

    let d = env
        .rpc
        .request(
            "repo.diff",
            json!({ "cwd": env.repo.to_string_lossy() }),
            10_000,
        )
        .await
        .unwrap();
    let files = d["files"].as_array().unwrap();
    let rn = files
        .iter()
        .find(|f| f["path"] == "new_name.txt")
        .expect("renamed entry present with new path as path");
    assert_eq!(
        rn["oldPath"], "old_name.txt",
        "oldPath must be original filename, not reversed"
    );
    assert_eq!(rn["status"], "renamed");
    assert!(rn["oldContent"].as_str().unwrap().contains("line1"));

    let patch = d["patch"].as_str().unwrap();
    assert!(
        patch.contains("new_name.txt"),
        "patch includes rename target: {}",
        patch
    );
    assert!(
        patch.contains("+hello untracked")
            && patch.contains("+second line")
            && patch.contains("@@ -0,0 +1,2 @@"),
        "untracked file patch must contain hunk header and + body lines: {}",
        patch
    );
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pool_reset_cmd_executes_on_release_and_quarantines_on_failure() {
    let env = Env::start().await;
    let s1 = env.tmp.path().join("pool_clean_slot");
    let s2 = env.tmp.path().join("pool_dirty_fail_slot");
    std::fs::create_dir_all(&s1).unwrap();
    std::fs::create_dir_all(&s2).unwrap();

    env.rpc
        .request(
            "pool.import",
            json!({
                "paths": [s1.to_string_lossy()], "labels": ["clean"], "resetCmd": "rm -f dirty.txt"
            }),
            10_000,
        )
        .await
        .unwrap();

    let l = env
        .launch(json!({
            "goal": "WRITE dirty.txt leftover\nWRITE result.txt 42\nREPLY A 完成",
            "isolationMode": "pool", "cwd": env.repo.to_string_lossy(),
            "verifyCommands": ["test -f result.txt"], "autoStart": true
        }))
        .await;
    let tid = l["taskId"].as_str().unwrap();
    env.wait_status(tid, &["done"], 25).await;

    let store = &env.handle.as_ref().unwrap().state.store;
    let dl = Instant::now() + Duration::from_secs(10);
    loop {
        let s1_slots = store
            .repos
            .leases
            .list_pool_slots()
            .await
            .unwrap_or_default();
        let s1_after = s1_slots
            .iter()
            .find(|s| s.root_path == s1.to_string_lossy())
            .unwrap();
        if s1_after.state == "idle" && !s1.join("dirty.txt").exists() {
            break;
        }
        assert!(
            Instant::now() < dl,
            "pool slot must be released back to idle and resetCmd clean dirty.txt after done"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let s1_after = store
        .repos
        .leases
        .list_pool_slots()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.root_path == s1.to_string_lossy())
        .unwrap();
    assert_eq!(
        s1_after.state, "idle",
        "released pool slot returns to idle after resetCmd"
    );
    assert!(
        !s1.join("dirty.txt").exists(),
        "dirty.txt written by agent must be cleaned by resetCmd before slot reuse"
    );
    assert!(
        s1.join("result.txt").exists(),
        "resetCmd ran in the slot root_path"
    );

    // Import second slot with failing resetCmd -> quarantined, never idle.
    env.rpc
        .request(
            "pool.import",
            json!({
                "paths": [s2.to_string_lossy()], "labels": ["badreset"], "resetCmd": "exit 7"
            }),
            10_000,
        )
        .await
        .unwrap();
    let all_slots = store.repos.leases.list_pool_slots().await.unwrap();
    let s2_rec = all_slots
        .iter()
        .find(|s| s.root_path == s2.to_string_lossy())
        .unwrap()
        .clone();
    let leased = store
        .repos
        .leases
        .acquire_pool_slot("manual_task_x", Some(s2_rec.id.clone()), 60_000)
        .await
        .unwrap();
    std::fs::write(Path::new(&leased.root_path).join("dirty.txt"), "x").unwrap();
    workstation_server::pool_reset::release_pool_slot(store, &leased.id, "manual_task_x", false)
        .await
        .unwrap();
    let after = store
        .repos
        .leases
        .list_pool_slots()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.id == leased.id)
        .unwrap();
    assert_eq!(
        after.state, "quarantined",
        "failing resetCmd must quarantine slot instead of returning to idle"
    );
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workflow_prompt_submit_forwards_to_running_child_without_resetting_graph() {
    let env = Env::start().await;
    let dir = env.tmp.path().join("wf_steer");
    std::fs::create_dir_all(&dir).unwrap();
    let l = env.launch(json!({
        "goal": "插话转发测试", "mode": "workflow", "cwd": dir.to_string_lossy(), "autoStart": true,
        "workflowSpec": { "nodes": [
            { "id": "a", "title": "执行中节点", "kind": "agent", "goal": "SLEEP 2.5\nREPLY 子任务完成", "verifyCommands": ["true"] }
        ]}
    })).await;
    let tid = l["taskId"].as_str().unwrap().to_string();
    let dl = Instant::now() + Duration::from_secs(15);
    while Instant::now() < dl {
        let g = env
            .rpc
            .request("workflow.nodes", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        if g["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["status"] == "running" && n["childTaskId"].is_string())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    let r = env
        .rpc
        .request(
            "prompt.submit",
            json!({ "taskId": tid, "text": "STEER_TO_CHILD_XYZ", "mode": "steer" }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(r["status"], "forwarded");
    env.wait_status(&tid, &["done"], 20).await;
    let g_after = env
        .rpc
        .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert_eq!(
        g_after["nodes"].as_array().unwrap()[0]["attempt"]
            .as_i64()
            .unwrap(),
        1,
        "prompt.submit on workflow must NOT reset node attempts"
    );

    // Once workflow done & loop stopped, prompt.submit returns explicit INVALID_INPUT (no silent full reset or dropped text).
    let err = env
        .rpc
        .request(
            "prompt.submit",
            json!({ "taskId": tid, "text": "不要再跑", "mode": "auto" }),
            10_000,
        )
        .await;
    assert!(err.is_err());
    assert_eq!(err.unwrap_err().code, "INVALID_INPUT");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(env.task_status(&tid).await, "done");
    assert_eq!(
        env.read_prompts()
            .iter()
            .filter(|p| p["msg"].as_str().unwrap_or("").contains("执行中节点")
                || p["msg"].as_str().unwrap_or("").contains("SLEEP 2.5"))
            .count(),
        1,
        "agent node child prompt ran only once"
    );
    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn done_workflow_rapid_append_apply_and_retry_reactivation_stress() {
    let env = Env::start().await;
    let dir = env.tmp.path().join("rapid_reactivate_dir");
    std::fs::create_dir_all(&dir).unwrap();

    let l = env
        .launch(json!({
            "goal": "高频 done 后立即追加重跑竞态回归测试",
            "mode": "workflow",
            "cwd": dir.to_string_lossy(),
            "autoStart": true,
            "workflowSpec": { "nodes": [
                { "id": "n0", "title": "N0", "kind": "command", "command": "echo n0 >> steps.log" }
            ]}
        }))
        .await;
    let tid = l["taskId"].as_str().unwrap().to_string();

    async fn wait_node_and_parent_done(env: &Env, tid: &str, node_id: &str, min_attempt: i64) {
        let dl = Instant::now() + Duration::from_secs(20);
        loop {
            let g = env
                .rpc
                .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
                .await
                .unwrap();
            let node_ok = g["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["nodeId"] == node_id)
                .map(|n| n["status"] == "done" && n["attempt"].as_i64().unwrap_or(0) >= min_attempt)
                .unwrap_or(false);
            if node_ok && env.task_status(tid).await == "done" {
                return;
            }
            assert!(
                Instant::now() < dl,
                "node {node_id} (min_attempt={min_attempt}) and parent workflow must reach done"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    wait_node_and_parent_done(&env, &tid, "n0", 1).await;

    // Repeated rapid done -> workflow.mutate(addNode) cycles with minimal polling delay
    // to exercise the exiting-loop window.
    for i in 1..=8 {
        let prev = format!("n{}", i - 1);
        let nid = format!("n{}", i);
        let r = env
            .mutate(
                &tid,
                None,
                json!([{
                    "op": "addNode",
                    "node": {
                        "id": nid,
                        "title": format!("N{}", i),
                        "kind": "command",
                        "command": format!("echo {} >> steps.log", nid)
                    },
                    "insertAfter": [prev]
                }]),
            )
            .await
            .unwrap();
        assert_eq!(r["parentShouldRun"], true);
        wait_node_and_parent_done(&env, &tid, &nid, 1).await;
    }

    // Immediate done -> workflow.apply(start: true) appending another node.
    let g_cur = env
        .rpc
        .request("workflow.getGraph", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    let mut spec = g_cur["spec"].clone();
    spec["nodes"].as_array_mut().unwrap().push(json!({
        "id": "n9",
        "title": "N9",
        "kind": "command",
        "command": "echo n9 >> steps.log",
        "dependsOn": ["n8"]
    }));
    let applied = env
        .rpc
        .request(
            "workflow.applySpec",
            json!({
                "taskId": tid,
                "spec": spec,
                "start": true,
                "reason": "rapid apply after done"
            }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(applied["parentShouldRun"], true);
    wait_node_and_parent_done(&env, &tid, "n9", 1).await;

    // Immediate done -> workflow.mutate(retryNode) on tail node n9.
    env.mutate(
        &tid,
        None,
        json!([{ "op": "retryNode", "nodeId": "n9", "includeDownstream": false }]),
    )
    .await
    .unwrap();
    wait_node_and_parent_done(&env, &tid, "n9", 2).await;

    let log = std::fs::read_to_string(dir.join("steps.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(
        lines,
        vec![
            "n0", "n1", "n2", "n3", "n4", "n5", "n6", "n7", "n8", "n9", "n9"
        ]
    );
    env.stop().await;
}
