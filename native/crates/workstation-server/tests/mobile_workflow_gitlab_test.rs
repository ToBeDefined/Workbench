use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::start_server;

const FAKE_BAGUETTE_PY: &str = r##"#!/usr/bin/env python3
import sys, json, os

state_p = "__STATE_P__"
ops_p = state_p + ".ops.jsonl"
args = sys.argv[1:]

def load():
    return json.load(open(state_p)) if os.path.exists(state_p) else {"booted": False, "text": ["欢迎使用"], "names": ["计数按钮"], "click_effects": {}, "buttons": []}
def save(st):
    tmp = state_p + ".tmp.bag"
    json.dump(st, open(tmp, "w"), ensure_ascii=False)
    os.replace(tmp, state_p)
def log_op():
    with open(ops_p, "a") as f:
        f.write(json.dumps(args, ensure_ascii=False) + "\n")

def make_png(p):
    import struct, zlib
    w, h = 32, 32
    raw = b"".join(b"\x00" + b"\x2e\xcc\xb8\xff" * w for _ in range(h))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    open(p, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))

def opt(name, default=""):
    return args[args.index(name) + 1] if name in args else default

log_op()
cmd = args[0]

if cmd == "boot":
    st = load(); st["booted"] = True; save(st)
    print(json.dumps({"ok": True}))
elif cmd == "describe-ui":
    st = load()
    txt = list(st.get("text", []))
    names = list(st.get("names", []))
    if "--short" in args:
        print(json.dumps({"screen": {"width": 390, "height": 844}, "text": txt, "affordances": {"tap": {"names": names}}}, ensure_ascii=False))
    else:
        print(json.dumps({"screen": {"width": 390, "height": 844}, "affordances": {"tap": {"names": names}}}, ensure_ascii=False))
elif cmd == "tap":
    label = opt("--label")
    st = load()
    st.setdefault("tap_log", []).append(label)
    eff = st.get("click_effects", {})
    if label in eff:
        st["text"] = eff.pop(label)
        save(st)
        print(json.dumps({"ok": True}))
        sys.exit(0)
    save(st)
    print(json.dumps({"ok": True}))
elif cmd == "screenshot":
    out = opt("--output")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    make_png(out)
    print(json.dumps({"ok": True}))
elif cmd == "launch":
    st = load(); st["launched"] = opt("--bundle-id"); save(st)
    print(json.dumps({"ok": True}))
elif cmd in ("type", "paste", "fill"):
    st = load()
    st.setdefault("typed", []).append(opt("--text"))
    save(st)
    print(json.dumps({"ok": True}))
else:
    print("{}")
"##;
const FAKE_XCRUN_PY: &str = r##"#!/usr/bin/env python3
import sys, json, os

state_p = "__STATE_P__"
ops_p = state_p + ".ops.jsonl"
args = sys.argv[1:]
with open(ops_p, "a") as f:
    f.write(json.dumps({"xcrun": args}, ensure_ascii=False) + "\n")

st = json.load(open(state_p)) if os.path.exists(state_p) else {}
if args[:4] == ["simctl", "list", "devices", "available"]:
    boot = st.get("booted", False)
    print(json.dumps({"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-26-3": [
        {"name": "Dedicated Test iPhone", "udid": "UDID-SHUT-1", "state": "Booted" if boot else "Shutdown"},
        {"name": "User Active Phone", "udid": "UDID-ACTIVE", "state": "Booted"}
    ]}}))
elif args[:2] == ["simctl", "install"]:
    udid = args[2]
    st.setdefault("installed_udids", []).append(udid)
    json.dump(st, open(state_p + ".tmpx", "w"), ensure_ascii=False)
    os.replace(state_p + ".tmpx", state_p)
    print("")
elif args[:2] == ["simctl", "shutdown"]:
    udid = args[2]
    st.setdefault("shutdown_udids", []).append(udid)
    if udid == "UDID-SHUT-1":
        st["booted"] = False
    json.dump(st, open(state_p + ".tmpx", "w"), ensure_ascii=False)
    os.replace(state_p + ".tmpx", state_p)
    print("")
else:
    print("")
"##;

fn write_exec(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn make_plist_app(dir: &Path, bid: &str) {
    let app = dir.join("Prebuilt.app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("Info.plist"), format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{}</string></dict></plist>"#, bid)).unwrap();
}

async fn poll_task_status(rpc: &RpcPipe, tid: &str, targets: &[&str], secs: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let m = rpc
            .request("workstation.mission", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        let st = m["task"]["status"].as_str().unwrap_or("");
        if targets.contains(&st) {
            return m;
        }
        if Instant::now() >= deadline {
            panic!(
                "timeout waiting {:?} for {}, last status={}, mission={}",
                targets, tid, st, m
            );
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mobile_ios_headless_pipeline_picks_shutdown_sim_and_captures_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let state_p = tmp.path().join("state.json");
    std::fs::write(
        &state_p,
        json!({
            "booted": false,
            "text": ["欢迎使用", "当前 0"],
            "names": ["计数按钮"],
            "click_effects": { "计数按钮": ["已点击：计数 = 42", "计数按钮"] },
            "buttons": ["计数按钮"]
        })
        .to_string(),
    )
    .unwrap();
    let bag = tmp.path().join("baguette");
    let xc = tmp.path().join("xcrun");
    write_exec(
        &bag,
        &FAKE_BAGUETTE_PY.replace("__STATE_P__", state_p.to_str().unwrap()),
    );
    write_exec(
        &xc,
        &FAKE_XCRUN_PY.replace("__STATE_P__", state_p.to_str().unwrap()),
    );

    let sock = std::env::temp_dir().join(format!("wsmob1-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        baguette_bin: Some(bag.to_string_lossy().into_owned()),
        xcrun_bin: Some(xc.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    let cwd = tmp.path().join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    make_plist_app(&cwd, "com.example.wsmobile");

    let res = rpc.request("mobile.verify", json!({
        "background": false, "cwd": cwd.to_string_lossy(),
        "spec": {
            "platform": "ios", "appPath": cwd.join("Prebuilt.app").to_string_lossy(), "bundleId": "com.example.wsmobile",
            "skipBuild": true, "steps": [
                { "action": "assert_text", "text": "欢迎使用", "timeoutMs": 3000 },
                { "action": "screenshot", "label": "before" },
                { "action": "tap_text", "text": "计数按钮" },
                { "action": "type_text", "text": "你好世界" },
                { "action": "assert_text", "text": "计数 = 42", "timeoutMs": 4000 },
                { "action": "screenshot", "label": "after" }
            ]
        }
    }), 90_000).await.unwrap();

    assert_eq!(res["passed"], true, "mobile run must pass: {}", res);
    assert_eq!(res["status"], "passed");
    assert_eq!(
        res["deviceId"], "UDID-SHUT-1",
        "must select the Shutdown simulator rather than user's already-booted UDID-ACTIVE"
    );
    let shots = res["screenshots"].as_array().unwrap();
    assert_eq!(
        shots.len(),
        2,
        "expected 2 screenshots (before & after): {}",
        res
    );
    for s in shots {
        let bytes = std::fs::read(s.as_str().unwrap()).unwrap();
        assert!(
            bytes.starts_with(&[0x89, b'P', b'N', b'G']),
            "screenshot file must be a real PNG"
        );
    }

    // Screenshot retrieval RPC returns valid PNG base64 and blocks traversal
    let art = rpc
        .request("mobile.artifact", json!({ "path": shots[0] }), 5_000)
        .await
        .unwrap();
    assert!(art["base64"].as_str().unwrap().len() > 40);
    assert!(
        rpc.request("mobile.artifact", json!({ "path": "/etc/passwd" }), 5_000)
            .await
            .is_err(),
        "artifact outside artifacts dir must be rejected"
    );

    let st_v: Value = serde_json::from_str(&std::fs::read_to_string(&state_p).unwrap()).unwrap();
    assert_eq!(
        st_v["typed"][0], "你好世界",
        "non-ASCII input must use Unicode paste path"
    );
    assert_eq!(
        st_v["installed_udids"],
        json!(["UDID-SHUT-1"]),
        "only dedicated sim receives install"
    );
    assert_eq!(
        st_v["shutdown_udids"],
        json!(["UDID-SHUT-1"]),
        "only the simulator booted by us gets shut down afterwards"
    );

    let ops_raw = std::fs::read_to_string(format!("{}.ops.jsonl", state_p.display())).unwrap();
    assert!(
        !ops_raw.contains("UDID-ACTIVE"),
        "user's active simulator must never be touched: {}",
        ops_raw
    );
    assert!(
        ops_raw.contains("paste"),
        "Unicode input goes through baguette paste"
    );

    // Device lease released and no lingering lease
    let devs = rpc
        .request("mobile.devices", json!({ "platform": "ios" }), 5_000)
        .await
        .unwrap();
    for d in devs["devices"].as_array().unwrap() {
        assert_ne!(
            d["leaseState"], "leased",
            "device lease must be released after verification"
        );
    }

    // Persisted run listed via mobile.runs
    let runs = rpc
        .request("mobile.runs", json!({ "limit": 10 }), 5_000)
        .await
        .unwrap();
    assert_eq!(runs["runs"].as_array().unwrap().len(), 1);

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mobile_failure_triggers_self_repair_until_mobile_passes_and_android_bounds_tap() {
    let tmp = tempfile::tempdir().unwrap();
    let state_p = tmp.path().join("state.json");
    std::fs::write(
        &state_p,
        json!({ "booted": true, "text": ["状态：未修好"] }).to_string(),
    )
    .unwrap();
    let bag = tmp.path().join("baguette");
    let xc = tmp.path().join("xcrun");
    let adb = tmp.path().join("adb");
    write_exec(
        &bag,
        &FAKE_BAGUETTE_PY.replace("__STATE_P__", state_p.to_str().unwrap()),
    );
    write_exec(
        &xc,
        &FAKE_XCRUN_PY.replace("__STATE_P__", state_p.to_str().unwrap()),
    );

    // Fake omp: round 1 leaves mobile state broken; round 2 writes good screen text (simulating real code fix)
    let omp_py = tmp.path().join("omp-repair.py");
    write_exec(&omp_py, &r#"#!/usr/bin/env python3
import sys, json, os
cwd = "."
args = sys.argv[1:]
if "--cwd" in args: cwd = args[args.index("--cwd") + 1]
st_p = "__STATE_P__"
cnt_p = os.path.join(cwd, "calls.log")
open(os.path.join(cwd, ".last-prompt.txt"), "w").write("")
def send(o):
    sys.stdout.write(json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()
send({"type": "ready"})
for raw in sys.stdin:
    m = json.loads(raw)
    t = m.get("type"); mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "prompt":
        send({"type": "response", "id": mid, "command": "prompt", "success": True, "data": {"agentInvoked": True}})
        with open(cnt_p, "a") as cf:
            cf.write("turn\n")
        n = sum(1 for _ in open(cnt_p))
        open(os.path.join(cwd, "last-prompt.txt"), "w").write(m.get("message", ""))
        st = json.load(open(st_p))
        if n == 1:
            st["text"] = ["状态：未修好"]
        else:
            st["text"] = ["状态：修复后成功"]
        json.dump(st, open(st_p + ".tmpo", "w"), ensure_ascii=False); os.replace(st_p + ".tmpo", st_p)
        send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "第%d轮" % n}]}})
        send({"type": "prompt_result", "id": mid, "agentInvoked": True, "status": "completed", "sessionSettled": True})
"#.trim_start().replace("__STATE_P__", state_p.to_str().unwrap()));

    let sock = std::env::temp_dir().join(format!("wsmob2-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        omp_bin: Some(omp_py.to_string_lossy().into_owned()),
        baguette_bin: Some(bag.to_string_lossy().into_owned()),
        xcrun_bin: Some(xc.to_string_lossy().into_owned()),
        adb_bin: Some(adb.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    let cwd = tmp.path().join("proj2");
    std::fs::create_dir_all(&cwd).unwrap();

    let l = rpc.request("workstation.launch", json!({
        "goal": "修复移动端界面文字", "cwd": cwd.to_string_lossy(), "isolationMode": "in-place",
        "verifyCommands": ["true"],
        "mobile": {
            "platform": "ios", "deviceId": "UDID-ACTIVE", "skipBuild": true, "skipInstall": true, "skipLaunch": true,
            "steps": [{ "action": "assert_text", "text": "修复后成功", "timeoutMs": 2000 }],
            "shutdownAfter": false
        }
    }), 10_000).await.unwrap();
    let tid = l["taskId"].as_str().unwrap().to_string();

    // Wait until first failure & repair loop moves on (watch for >=1 mobile run)
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut done_m = Value::Null;
    while Instant::now() < deadline {
        let m = rpc
            .request("workstation.mission", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        let st = m["task"]["status"].as_str().unwrap_or("");
        if st == "done" {
            done_m = m;
            break;
        }
        if st == "stagnated" || st == "failed" {
            // Acceptable to fail only if repair budget exhausted unexpectedly; report detail
            panic!(
                "task terminated early with status {}: mobileRuns={:?}",
                st,
                m.get("mobileRuns")
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        done_m.is_object(),
        "task should reach done after round-2 mobile fix; hypotheses={:?}",
        rpc.request("context.events", json!({ "taskId": tid }), 5_000)
            .await
    );

    let runs = rpc
        .request("mobile.runs", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap()["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        runs.len() >= 2,
        "expected at least 2 mobile runs (failed round 1 + passed round 2): {:?}",
        runs
    );
    let statuses: Vec<&str> = runs.iter().filter_map(|r| r["status"].as_str()).collect();
    assert!(
        statuses.contains(&"passed") && statuses.contains(&"failed"),
        "both pass and fail runs recorded: {:?}",
        statuses
    );
    let failed_run = runs.iter().find(|r| r["status"] == "failed").unwrap();
    assert!(
        !failed_run["screenshots"].as_array().unwrap().is_empty(),
        "failed mobile run must auto-capture failure screenshot"
    );

    // Now Android adb fake pipeline with bounds center tap
    let png_path = tmp.path().join("shot.png");
    std::process::Command::new("python3").arg("-c").arg("import sys,struct,zlib; w,h=32,32; raw=b''.join(b'\\x00'+b'\\x2e\\xcc\\xb8\\xff'*w for _ in range(h)); c=lambda t,d: struct.pack('>I',len(d))+t+d+struct.pack('>I',zlib.crc32(t+d)&0xffffffff); open(sys.argv[1],'wb').write(b'\\x89PNG\\r\\n\\x1a\\n'+c(b'IHDR',struct.pack('>IIBBBBB',w,h,8,6,0,0,0))+c(b'IDAT',zlib.compress(raw))+c(b'IEND',b''))").arg(&png_path).status().unwrap();
    let adb_py = r#"#!/usr/bin/env python3
import sys, json, os
args = sys.argv[1:]
st_p = "__STATE_P__"
ops_p = st_p + ".adbops"
with open(ops_p, "a") as f:
    f.write(json.dumps(args) + "\n")
st = json.load(open(st_p)) if os.path.exists(st_p) else {"clicked": False}
if args[:1] == ["devices"]:
    print("List of devices attached\nemulator-5588\tdevice product:sdk model:Pixel\n")
elif "getprop" in args:
    print("1")
elif "wm" in args:
    print("Physical size: 1080x2400")
elif "screencap" in args:
    sys.stdout.buffer.write(open("__PNG_P__", "rb").read())
elif "uiautomator" in args:
    print("UI hierchary dumped to: /sdcard/workstation_ui.xml")
elif "cat" in args:
    if st.get("clicked"):
        print('<hierarchy><node text="状态：已登录" bounds="[50,300][400,350]"/><node text="点击登录" bounds="[100,200][300,260]"/></hierarchy>')
    else:
        print('<hierarchy><node text="状态：未登录" bounds="[50,300][400,350]"/><node text="点击登录" bounds="[100,200][300,260]"/></hierarchy>')
elif "input" in args and "tap" in args:
    x = args[args.index("tap")+1]; y = args[args.index("tap")+2]
    assert x == "200" and y == "230", f"expected center 200,230 got {x},{y}"
    st["clicked"] = True
    json.dump(st, open(st_p + ".tmpa", "w"))
    os.replace(st_p + ".tmpa", st_p)
    print("")
else:
    print("")
"#.replace("__STATE_P__", state_p.to_str().unwrap()).replace("__PNG_P__", png_path.to_str().unwrap());
    write_exec(&adb, &adb_py);

    let ares = rpc.request("mobile.verify", json!({
        "background": false, "cwd": cwd.to_string_lossy(),
        "spec": {
            "platform": "android", "deviceId": "emulator-5588", "skipBuild": true, "skipInstall": true, "skipLaunch": true,
            "steps": [
                { "action": "assert_text", "text": "未登录", "timeoutMs": 3000 },
                { "action": "tap_text", "text": "点击登录" },
                { "action": "assert_text", "text": "已登录", "timeoutMs": 4000 },
                { "action": "screenshot", "label": "android_after" }
            ]
        }
    }), 90_000).await.unwrap();
    assert_eq!(
        ares["passed"], true,
        "Android mobile pipeline must pass: {}",
        ares
    );
    assert_eq!(ares["deviceId"], "emulator-5588");

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

const FAKE_OMP_WF_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os, time

args = sys.argv[1:]
cwd = args[args.index("--cwd") + 1] if "--cwd" in args else "."
state_dir = "__STATE_DIR__"
log_p = os.path.join(state_dir, "timeline.jsonl")

def append_ev(ev):
    ev["ts"] = int(time.time() * 1000)
    with open(log_p, "a") as f:
        f.write(json.dumps(ev, ensure_ascii=False) + "\n")

def send(o):
    sys.stdout.write(json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()

send({"type": "ready"})
for raw in sys.stdin:
    m = json.loads(raw)
    t = m.get("type"); mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "prompt":
        msg = m.get("message", "")
        send({"type": "response", "id": mid, "command": "prompt", "success": True, "data": {"agentInvoked": True}})
        append_ev({"kind": "start", "goal_head": msg[:60]})
        text = "节点完成"
        if "NODE_A" in msg:
            time.sleep(1.4)
            open(os.path.join(cwd, "out_a.txt"), "w").write("A\n")
            text = "结果A=1 完成"
        elif "NODE_B" in msg:
            time.sleep(1.4)
            open(os.path.join(cwd, "out_b.txt"), "w").write("B\n")
            text = "结果B=2 完成"
        elif "JOIN" in msg:
            open(os.path.join(state_dir, "join-prompt.txt"), "w").write(msg)
            open(os.path.join(cwd, "joined.txt"), "w").write("merged\n")
            text = "合并完成"
        elif "FAIL_ON_PURPOSE" in msg:
            # Always leave verify failing so child exhausts its attempts and node gate triggers
            text = "FAIL_ON_PURPOSE 未能修复"
        append_ev({"kind": "end", "text": text})
        send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}})
        send({"type": "prompt_result", "id": mid, "agentInvoked": True, "status": "completed", "sessionSettled": True})
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workflow_dag_parallel_context_handoff_and_failure_gate_skip() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("wswf-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let state_dir = tmp.path().join("wfstate");
    std::fs::create_dir_all(&state_dir).unwrap();
    let omp = tmp.path().join("omp-wf.py");
    write_exec(
        &omp,
        &FAKE_OMP_WF_PY.replace("__STATE_DIR__", state_dir.to_str().unwrap()),
    );

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        omp_bin: Some(omp.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    // 1) Invalid cycle rejected before task creation
    let cyc = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "cyclic", "mode": "workflow",
                "workflowSpec": { "nodes": [
                    { "id": "x", "title": "x", "kind": "command", "dependsOn": ["y"] },
                    { "id": "y", "title": "y", "kind": "command", "dependsOn": ["x"] }
                ]}
            }),
            5_000,
        )
        .await;
    assert!(cyc.is_err(), "cyclic DAG must be rejected at launch");

    // 2) Parallel independent nodes in separate subdirectories + JOIN depends on both
    let work = tmp.path().join("work");
    for sub in ["a", "b", "j"] {
        std::fs::create_dir_all(work.join(sub)).unwrap();
    }

    let l = rpc.request("workstation.launch", json!({
        "goal": "并行 DAG 测试", "mode": "workflow", "cwd": work.to_string_lossy(),
        "workflowSpec": {
            "name": "parallel-dag", "maxParallel": 3,
            "nodes": [
                { "id": "a", "title": "节点A", "kind": "agent", "goal": "NODE_A 实现模块A", "cwd": work.join("a").to_string_lossy(), "isolationMode": "in-place", "verifyCommands": ["test -f out_a.txt"] },
                { "id": "b", "title": "节点B", "kind": "agent", "goal": "NODE_B 实现模块B", "cwd": work.join("b").to_string_lossy(), "isolationMode": "in-place", "verifyCommands": ["test -f out_b.txt"] },
                { "id": "j", "title": "合并节点", "kind": "agent", "goal": "JOIN 合并上游成果", "cwd": work.join("j").to_string_lossy(), "isolationMode": "in-place", "verifyCommands": ["test -f joined.txt"], "dependsOn": ["a", "b"] }
            ]
        }
    }), 10_000).await.unwrap();
    let tid = l["taskId"].as_str().unwrap().to_string();

    let m = poll_task_status(&rpc, &tid, &["done", "failed", "stagnated"], 60).await;
    assert_eq!(
        m["task"]["status"], "done",
        "parallel workflow must reach done: {}",
        m
    );
    let nodes = rpc
        .request("workflow.nodes", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap()["nodes"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(nodes.len(), 3);
    assert!(
        nodes.iter().all(|n| n["status"] == "done"),
        "all DAG nodes done: {:?}",
        nodes
    );

    // Verify start/end timeline ordering from real event timestamps
    let tl: Vec<Value> = std::fs::read_to_string(state_dir.join("timeline.jsonl"))
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let starts: Vec<&Value> = tl
        .iter()
        .filter(|e| {
            e["kind"] == "start"
                && (e["goal_head"].as_str().unwrap_or("").contains("NODE_A")
                    || e["goal_head"].as_str().unwrap_or("").contains("NODE_B"))
        })
        .collect();
    assert_eq!(
        starts.len(),
        2,
        "both A and B prompts recorded once: {:?}",
        tl
    );
    let s_a = starts
        .iter()
        .find(|e| e["goal_head"].as_str().unwrap().contains("NODE_A"))
        .unwrap()["ts"]
        .as_i64()
        .unwrap();
    let s_b = starts
        .iter()
        .find(|e| e["goal_head"].as_str().unwrap().contains("NODE_B"))
        .unwrap()["ts"]
        .as_i64()
        .unwrap();
    assert!(
        (s_a - s_b).abs() < 1200,
        "A and B must start in parallel (<1.2s apart while each sleeps 1.4s), diff={}ms",
        (s_a - s_b).abs()
    );

    let join_start = tl
        .iter()
        .find(|e| e["kind"] == "start" && e["goal_head"].as_str().unwrap_or("").contains("JOIN"))
        .expect("JOIN started");
    let ends: Vec<i64> = tl
        .iter()
        .filter(|e| e["kind"] == "end")
        .filter_map(|e| e["ts"].as_i64())
        .collect();
    assert!(
        join_start["ts"].as_i64().unwrap() >= *ends.iter().min().unwrap(),
        "JOIN must start only after dependency prompts ended"
    );
    assert!(
        join_start["ts"].as_i64().unwrap() >= (s_a.max(s_b) + 1300),
        "JOIN must wait for both sleeping tasks to finish"
    );

    let join_prompt = std::fs::read_to_string(state_dir.join("join-prompt.txt")).unwrap();
    assert!(
        join_prompt.contains("结果A=1") && join_prompt.contains("结果B=2"),
        "JOIN prompt must carry upstream summaries from A and B: {}",
        join_prompt
    );

    // 3) Failure node Gate -> human resolves with skip_node -> downstream runs and workflow finishes done
    let work2 = tmp.path().join("work2");
    std::fs::create_dir_all(work2.join("bad")).unwrap();
    std::fs::create_dir_all(work2.join("after")).unwrap();
    let l2 = rpc.request("workstation.launch", json!({
        "goal": "容错 DAG 测试", "mode": "workflow", "cwd": work2.to_string_lossy(),
        "workflowSpec": { "nodes": [
            { "id": "bad", "title": "必失败节点", "kind": "command", "command": "exit 1", "cwd": work2.join("bad").to_string_lossy() },
            { "id": "after", "title": "跳过后下游", "kind": "command", "command": "touch ok.txt", "cwd": work2.join("after").to_string_lossy(), "dependsOn": ["bad"] }
        ]}
    }), 10_000).await.unwrap();
    let tid2 = l2["taskId"].as_str().unwrap().to_string();

    // Wait for gate open on tid2
    let mut gate_id = String::new();
    let dl = Instant::now() + Duration::from_secs(15);
    while Instant::now() < dl {
        let gl = rpc
            .request(
                "gate.list",
                json!({ "status": "open", "taskId": tid2 }),
                5_000,
            )
            .await
            .unwrap();
        if let Some(g) = gl["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["kind"] == "workflow_node_failed")
        {
            gate_id = g["id"].as_str().unwrap().to_string();
            rpc.request(
                "gate.resolve",
                json!({ "gateId": gate_id, "choice": "skip_node" }),
                5_000,
            )
            .await
            .unwrap();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        !gate_id.is_empty(),
        "failed command node must open workflow_node_failed gate"
    );
    let m2 = poll_task_status(&rpc, &tid2, &["done", "failed", "stagnated"], 20).await;
    assert_eq!(
        m2["task"]["status"], "done",
        "workflow finishes done after human skip_node: {}",
        m2
    );
    assert!(
        work2.join("after").join("ok.txt").is_file(),
        "downstream node executed after skipping failed upstream"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repo_tree_file_gitlab_http_and_settings_security() {
    // Start a real local HTTP server speaking GitLab v4 endpoints
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop_http = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_c = stop_http.clone();
    let seen_headers: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let sh = seen_headers.clone();
    let http_handle = std::thread::spawn(move || {
        while !stop_c.load(std::sync::atomic::Ordering::SeqCst) {
            let Ok((mut s, _)) = listener.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(20));
                continue;
            };
            let sh2 = sh.clone();
            std::thread::spawn(move || {
                use std::io::{Read, Write};
                let mut buf = [0u8; 16384];
                let mut total = Vec::new();
                s.set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .ok();
                loop {
                    let n = match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    total.extend_from_slice(&buf[..n]);
                    if String::from_utf8_lossy(&total).contains("\r\n\r\n") {
                        break;
                    }
                    if total.len() > 60000 {
                        break;
                    }
                }
                let req = String::from_utf8_lossy(&total).into_owned();
                for line in req.lines() {
                    if line.to_lowercase().starts_with("private-token:") {
                        sh2.lock().unwrap().push(line.to_string());
                    }
                }
                let line1 = req.lines().next().unwrap_or("");
                let (body, code) = if line1.contains("/diffs?") {
                    (r#"[{"old_path":"src/a.rs","new_path":"src/a.rs","new_file":false,"deleted_file":false,"diff":"@@ -1,3 +1,3 @@\n keep\n-old\n+new\n tail"},{"old_path":"src/new.rs","new_path":"src/new.rs","new_file":true,"deleted_file":false,"diff":"@@ -0,0 +1,2 @@\n+line1\n+line2"}]"#.to_string(), 200)
                } else if line1.contains("/merge_requests/7 ")
                    || line1.contains("/merge_requests/7?")
                {
                    (r#"{"iid":7,"title":"Draft: 特性 X","state":"opened","draft":true,"source_branch":"feat/x","target_branch":"main","web_url":"https://git.local/team/demo-app/-/merge_requests/7","author":{"name":"Alice"},"description":"MR 描述"}"#.to_string(), 200)
                } else if line1.contains("/merge_requests?") {
                    (r#"[{"iid":7,"id":700,"project_id":42,"title":"Draft: 特性 X","state":"opened","source_branch":"feat/x","target_branch":"main","author":{"username":"alice"}}]"#.to_string(), 200)
                } else if line1.contains("GET /api/v4/projects?") {
                    (r#"[{"id":42,"name":"demo-app","path_with_namespace":"team/demo-app","web_url":"https://git.local/team/demo-app"}]"#.to_string(), 200)
                } else {
                    ("[]".to_string(), 200)
                };
                let resp = format!(
                    "HTTP/1.1 {} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    code,
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.flush();
            });
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("wsgl-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    // Configure GitLab base URL + token via local-only RPC
    let cfg = rpc
        .request(
            "gitlab.setConfig",
            json!({
                "baseUrl": format!("http://127.0.0.1:{}", port), "token": "glpat-SUPER-SECRET-123"
            }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(cfg["hasToken"], true);
    assert!(
        !cfg.to_string().contains("glpat-SUPER-SECRET-123"),
        "public config must never echo token"
    );
    let tok_file = tmp.path().join("home/secrets/gitlab-token");
    assert_eq!(
        std::fs::read_to_string(&tok_file).unwrap(),
        "glpat-SUPER-SECRET-123"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&tok_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // Connection & real HTTP roundtrips
    let tc = rpc
        .request("gitlab.testConnection", json!({}), 5_000)
        .await
        .unwrap();
    assert_eq!(tc["ok"], true);
    let projs = rpc
        .request("gitlab.listProjects", json!({ "search": "demo" }), 5_000)
        .await
        .unwrap();
    assert_eq!(projs["projects"][0]["pathWithNamespace"], "team/demo-app");
    let mrs = rpc
        .request(
            "gitlab.listMrs",
            json!({ "projectId": "42", "state": "opened" }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(mrs["mrs"][0]["iid"], 7);
    let mr = rpc
        .request(
            "gitlab.getMr",
            json!({ "projectId": "42", "iid": 7 }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(mr["sourceBranch"], "feat/x");
    let diff = rpc
        .request(
            "gitlab.getMrDiff",
            json!({ "projectId": "42", "iid": 7 }),
            5_000,
        )
        .await
        .unwrap();
    let df = diff["files"].as_array().unwrap();
    assert_eq!(df.len(), 2, "diff files array expected: {}", diff);
    assert!(
        df[0]["oldContent"].as_str().unwrap().contains("old")
            && df[0]["newContent"].as_str().unwrap().contains("new")
    );
    assert_eq!(df[1]["status"], "added");
    let patch = diff["patch"]
        .as_str()
        .expect("gitlab.getMrDiff must include unified patch string");
    assert!(
        patch.contains("diff --git a/src/a.rs b/src/a.rs")
            && patch.contains("-old")
            && patch.contains("+new")
            && patch.contains("diff --git a/src/new.rs b/src/new.rs")
            && patch.contains("new file mode 100644"),
        "expected combined unified patch headers and hunks, got:\n{patch}"
    );
    assert_eq!(diff["summary"]["files"], 2);
    assert_eq!(diff["summary"]["additions"], 3);
    assert_eq!(diff["summary"]["deletions"], 1);

    {
        let hdrs = seen_headers.lock().unwrap();
        assert!(
            hdrs.iter().all(|h| h.contains("glpat-SUPER-SECRET-123")),
            "server must send PRIVATE-TOKEN header: {:?}",
            hdrs
        );
        assert!(!hdrs.is_empty());
    }

    // Code tree & file sandbox
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join("src/nested")).unwrap();
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("node_modules")).unwrap();
    std::fs::write(
        repo.join("src/main.rs"),
        "fn main() { println!(\"hi\"); }\n",
    )
    .unwrap();
    std::fs::write(repo.join("src/nested/mod.rs"), "pub fn f() {}\n").unwrap();
    std::fs::write(repo.join("big.txt"), "a".repeat(600 * 1024)).unwrap();

    let tree = rpc
        .request(
            "repo.tree",
            json!({ "cwd": repo.to_string_lossy(), "subdir": "" }),
            5_000,
        )
        .await
        .unwrap();
    let names: Vec<&str> = tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert!(names.contains(&"src") && names.contains(&"big.txt"));
    assert!(
        !names.contains(&".git") && !names.contains(&"node_modules"),
        "tree excludes .git/node_modules: {:?}",
        names
    );

    let rf = rpc
        .request(
            "repo.file",
            json!({ "cwd": repo.to_string_lossy(), "path": "src/main.rs" }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(rf["content"], "fn main() { println!(\"hi\"); }\n");
    let big = rpc
        .request(
            "repo.file",
            json!({ "cwd": repo.to_string_lossy(), "path": "big.txt" }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(big["truncated"], true);
    assert!(
        rpc.request(
            "repo.tree",
            json!({ "cwd": repo.to_string_lossy(), "subdir": ".." }),
            5_000
        )
        .await
        .is_err(),
        "path traversal rejected"
    );
    assert!(
        rpc.request(
            "repo.file",
            json!({ "cwd": repo.to_string_lossy(), "path": ".git/config" }),
            5_000
        )
        .await
        .is_err(),
        ".git config read blocked"
    );

    // Settings KV allowlist
    rpc.request(
        "settings.set",
        json!({ "key": "gitlab.projectId", "value": "42" }),
        5_000,
    )
    .await
    .unwrap();
    let sv = rpc
        .request("settings.get", json!({ "key": "gitlab.projectId" }), 5_000)
        .await
        .unwrap();
    assert_eq!(sv["value"], "42");
    assert!(
        rpc.request(
            "settings.set",
            json!({ "key": "auth.signingKey", "value": "evil" }),
            5_000
        )
        .await
        .is_err()
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
    stop_http.store(true, std::sync::atomic::Ordering::SeqCst);
    http_handle.join().ok();
}
