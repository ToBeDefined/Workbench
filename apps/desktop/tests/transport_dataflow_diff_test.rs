use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::Store;
use workstation_desktop::timeline::build_timeline;

type StoreAction = Box<dyn FnOnce(&Store) + Send + 'static>;

#[derive(Default)]
struct HarnessState {
    calls: Vec<(String, Value)>,
    tail_events: Vec<Value>,
    after_events: Vec<Value>,
}

fn harness_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn harness_state() -> &'static Mutex<HarnessState> {
    static STATE: OnceLock<Mutex<HarnessState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(HarnessState::default()))
}

fn pending_action() -> &'static Mutex<Option<StoreAction>> {
    static ACTION: OnceLock<Mutex<Option<StoreAction>>> = OnceLock::new();
    ACTION.get_or_init(|| Mutex::new(None))
}

struct RecordingTransport;

impl RpcTransport for RecordingTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        let mut s = harness_state().lock().unwrap();
        s.calls.push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 0, "items": []},
                "missions": [
                    {
                        "id": "task_1",
                        "title": "Task One",
                        "objective": "Primary task",
                        "status": "running",
                        "mode": "autonomy",
                        "driverKind": "omp-rpc",
                        "autonomyProfile": "A2",
                        "spentUsd": 0.1,
                        "attempt": 1,
                        "maxAttempts": 3,
                        "updatedAt": 1000,
                        "cwd": "/tmp",
                        "effectiveCwd": "/tmp",
                        "phaseText": "执行中"
                    },
                    {
                        "id": "task_2",
                        "title": "Task Two",
                        "objective": "Background task",
                        "status": "running",
                        "mode": "autonomy",
                        "driverKind": "omp-rpc",
                        "autonomyProfile": "A2",
                        "spentUsd": 0.05,
                        "attempt": 1,
                        "maxAttempts": 3,
                        "updatedAt": 1000,
                        "cwd": "/tmp",
                        "effectiveCwd": "/tmp",
                        "phaseText": "执行中"
                    }
                ],
                "openGates": [],
                "stats": {"activeTasks": 2, "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
            })),
            "workstation.mission" => {
                let tid = params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .unwrap_or("task_1");
                Ok(json!({
                    "task": {
                        "id": tid,
                        "title": format!("Title {tid}"),
                        "objective": "obj",
                        "status": "running",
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
                        "maxAttempts": 3,
                        "lastSeq": 0,
                        "createdAt": 900,
                        "updatedAt": 1000,
                        "failureSig": "",
                        "repeatFailCount": 0
                    },
                    "mode": "autonomy",
                    "phaseText": "执行中",
                    "openGates": [],
                    "plan": [],
                    "workUnits": [],
                    "hypotheses": [],
                    "decisions": [],
                    "verifications": [],
                    "workflowNodes": [],
                    "mobileRuns": [{
                        "id": format!("mrun_{tid}"),
                        "taskId": tid,
                        "platform": "ios",
                        "deviceId": "sim-1",
                        "status": "passed",
                        "stepCount": 1,
                        "passedSteps": 1,
                        "createdAt": 1000,
                        "steps": []
                    }]
                }))
            }
            "context.events" => {
                if let Some(after) = params.get("afterSeq").and_then(Value::as_i64) {
                    let evs: Vec<Value> = s
                        .after_events
                        .iter()
                        .filter(|e| e.get("seq").and_then(Value::as_i64).unwrap_or(0) > after)
                        .cloned()
                        .collect();
                    return Ok(json!({ "events": evs, "hasMore": false }));
                }
                Ok(json!({ "events": s.tail_events.clone(), "hasMore": false }))
            }
            "repo.diff" => {
                let tid = params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .unwrap_or("task_1");
                Ok(json!({
                    "files": [{
                        "path": format!("src/{tid}.rs"),
                        "oldContent": format!("// old {tid}\n"),
                        "newContent": format!("// new {tid}\n"),
                        "additions": 1,
                        "deletions": 1,
                        "status": "modified",
                        "staged": false,
                        "unstaged": true
                    }],
                    "patch": format!("--- a/src/{tid}.rs\n+++ b/src/{tid}.rs\n"),
                    "summary": {"additions": 1, "deletions": 1, "files": 1, "isGitRepo": true, "cwd": "/tmp"}
                }))
            }
            "gate.resolve" => Ok(json!({"ok": true, "status": "resolved"})),
            _ => Ok(json!({})),
        }
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "recording-mock".to_string()
    }
    fn endpoint_label(&self) -> String {
        "mock://recording".to_string()
    }
    fn close(&self) {}
}

#[component]
fn MinimalStoreRoot() -> impl IntoElement {
    let st = Store::with_transport(Arc::new(RecordingTransport));
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    let st_act = st.clone();
    view().w_full().h_full().child(
        nsh_base::button()
            .test_id("btn-run-action")
            .on_press(move || {
                if let Some(act) = pending_action().lock().unwrap().take() {
                    act(&st_act);
                }
            })
            .child(text("run")),
    )
}

fn start_store_harness() -> Headless {
    {
        let mut s = harness_state().lock().unwrap();
        s.calls.clear();
        s.tail_events = vec![json!({
            "type": "tool_started",
            "seq": 10,
            "ts": 1000,
            "payload": {"id": "call_1", "toolName": "bash", "args": {"command": "cargo test"}}
        })];
        s.after_events.clear();
    }
    *pending_action().lock().unwrap() = None;

    let mut config = EngineConfig::new(Root::of::<MinimalStoreRoot>());
    config.viewport = Size::new(px(800.0), px(600.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start Headless");
    app.first_render().expect("first render");
    pump(&mut app, 4, 80);
    app
}

fn run_on_store(app: &mut Headless, f: impl FnOnce(&Store) + Send + 'static) {
    *pending_action().lock().unwrap() = Some(Box::new(f));
    app.press("id:btn-run-action").expect("press action button");
    app.settle();
}

fn pump(app: &mut Headless, steps: usize, step_ms: u64) {
    for _ in 0..steps {
        app.run_for(Duration::from_millis(step_ms)).ok();
        app.settle();
        std::thread::sleep(Duration::from_millis(12));
    }
}

fn count_calls(method: &str) -> usize {
    harness_state()
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|(m, _)| m == method)
        .count()
}

#[test]
fn stale_generation_push_and_lifecycle_events_are_ignored_by_store() {
    let _g = harness_lock().lock().unwrap();
    let mut app = start_store_harness();
    run_on_store(&mut app, |st| {
        st.select_task("task_1");
    });
    pump(&mut app, 4, 80);

    run_on_store(&mut app, |st| {
        let current_gen = st.infra.transport_gen.load(Ordering::SeqCst);
        let stale_gen = current_gen.saturating_sub(1);
        assert!(st.connected.get());
        assert!(st.last_conn_error.get().is_empty());

        st.infra
            .tagged_push_tx
            .send((
                stale_gen,
                "workstation_nsh_lifecycle".to_string(),
                json!({"kind": "failed", "error": "stale transport boom"}),
            ))
            .unwrap();
        st.infra
            .tagged_push_tx
            .send((
                stale_gen,
                "workstation_nsh_lifecycle".to_string(),
                json!({"kind": "disconnected", "reason": "stale disconnect"}),
            ))
            .unwrap();
        st.infra
            .tagged_push_tx
            .send((
                stale_gen,
                "workstation_stream:task_1".to_string(),
                json!({"kind": "text_delta", "text": "STALE_TOKEN"}),
            ))
            .unwrap();
        st.infra
            .tagged_push_tx
            .send((
                stale_gen,
                "workstation_domain_events".to_string(),
                json!({"seq": 999, "taskId": "task_1", "type": "task_status_changed"}),
            ))
            .unwrap();

        st.tick_pushes();
        assert!(
            st.connected.get(),
            "stale disconnect must not flip connected"
        );
        assert!(
            st.last_conn_error.get().is_empty(),
            "stale error must not overwrite last_conn_error"
        );
        assert!(
            st.stream_text.get().is_empty(),
            "stale stream delta must not leak into stream_text"
        );
        assert!(
            !st.infra.dirty_overview.load(Ordering::SeqCst)
                && !st.infra.dirty_mission.load(Ordering::SeqCst)
                && !st.infra.dirty_timeline.load(Ordering::SeqCst),
            "stale domain events must not dirty any flags"
        );
    });
}

#[test]
fn local_uds_switch_to_missing_socket_shows_connecting_then_failure_never_ok() {
    let _g = harness_lock().lock().unwrap();
    let tmp_home = std::env::temp_dir().join(format!(
        "workstation-missing-uds-home-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_home);
    std::fs::create_dir_all(&tmp_home).unwrap();
    let orig_home = std::env::var("HOME").ok();
    unsafe {
        std::env::set_var("HOME", &tmp_home);
    }

    let mut app = start_store_harness();
    let missing_sock = format!("/tmp/workstation-missing-uds-{}.sock", std::process::id());
    let _ = std::fs::remove_file(&missing_sock);

    let sock_c = missing_sock.clone();
    run_on_store(&mut app, move |st| {
        st.connect_local(&sock_c);
        assert_eq!(
            st.notice_tone.get(),
            "info",
            "connect_local must show connecting info notice instead of premature ok toast"
        );
        assert!(
            !st.connected.get(),
            "connected must stay false until socket actually opens"
        );
    });

    let saw_error = Arc::new(std::sync::atomic::AtomicBool::new(false));
    for _ in 0..40 {
        let flag = Arc::clone(&saw_error);
        run_on_store(&mut app, move |st| {
            st.tick_pushes();
            if !st.last_conn_error.get().is_empty() {
                assert_ne!(
                    st.notice_tone.get(),
                    "ok",
                    "failed local UDS switch must never show ok toast"
                );
                flag.store(true, Ordering::SeqCst);
            }
        });
        if saw_error.load(Ordering::SeqCst) {
            break;
        }
        pump(&mut app, 1, 50);
    }
    assert!(
        saw_error.load(Ordering::SeqCst),
        "missing UDS socket must forward exact failure error via structured lifecycle event"
    );
    run_on_store(&mut app, |st| {
        if let Some(tr) = st.transport() {
            tr.close();
        }
    });

    unsafe {
        if let Some(h) = orig_home {
            std::env::set_var("HOME", h);
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_home);
}

#[test]
fn hundred_stream_deltas_trigger_zero_snapshot_rpcs() {
    let _g = harness_lock().lock().unwrap();
    let mut app = start_store_harness();
    run_on_store(&mut app, |st| st.select_task("task_1"));
    pump(&mut app, 5, 80);

    harness_state().lock().unwrap().calls.clear();
    run_on_store(&mut app, |st| {
        let tgen = st.infra.transport_gen.load(Ordering::SeqCst);
        for i in 0..100 {
            let kind = if i % 2 == 0 {
                "text_delta"
            } else {
                "thought_delta"
            };
            st.infra
                .tagged_push_tx
                .send((
                    tgen,
                    "workstation_stream:task_1".to_string(),
                    json!({"kind": kind, "text": format!("t{i} ")}),
                ))
                .unwrap();
        }
    });

    for _ in 0..12 {
        run_on_store(&mut app, |st| {
            st.tick_pushes();
            st.tick_refresh_coalescer();
        });
        pump(&mut app, 1, 80);
    }

    run_on_store(&mut app, |st| {
        let txt = st.stream_text.get();
        assert!(
            txt.contains("t0 ") && txt.contains("t98 "),
            "text_delta chunks should accumulate in stream_text"
        );
    });
    assert_eq!(count_calls("workstation.overview"), 0);
    assert_eq!(count_calls("gate.list"), 0);
    assert_eq!(count_calls("workstation.mission"), 0);
    assert_eq!(count_calls("context.events"), 0);
}

#[test]
fn unselected_task_domain_events_trigger_zero_selected_task_rpcs() {
    let _g = harness_lock().lock().unwrap();
    let mut app = start_store_harness();
    run_on_store(&mut app, |st| st.select_task("task_1"));
    pump(&mut app, 5, 80);

    harness_state().lock().unwrap().calls.clear();
    run_on_store(&mut app, |st| {
        let tgen = st.infra.transport_gen.load(Ordering::SeqCst);
        for (seq, ev_type) in [
            (20, "task_status_changed"),
            (21, "agent_message"),
            (22, "tool_finished"),
        ] {
            st.infra
                .tagged_push_tx
                .send((
                    tgen,
                    "workstation_domain_events".to_string(),
                    json!({"seq": seq, "taskId": "task_2", "type": ev_type}),
                ))
                .unwrap();
        }
        st.tick_pushes();
    });

    std::thread::sleep(Duration::from_millis(210));
    run_on_store(&mut app, |st| st.tick_refresh_coalescer());
    pump(&mut app, 5, 80);

    assert_eq!(
        count_calls("workstation.mission"),
        0,
        "unselected task events must never trigger workstation.mission"
    );
    assert_eq!(
        count_calls("context.events"),
        0,
        "unselected task events must never trigger context.events"
    );
    assert!(
        count_calls("workstation.overview") >= 1,
        "status change on background task should still refresh overview"
    );
}

#[test]
fn incremental_timeline_uses_after_seq_and_pairs_tools() {
    let _g = harness_lock().lock().unwrap();
    let mut app = start_store_harness();
    run_on_store(&mut app, |st| st.select_task("task_1"));
    pump(&mut app, 5, 80);

    {
        let calls = &harness_state().lock().unwrap().calls;
        let first_ev_call = calls
            .iter()
            .find(|(m, _)| m == "context.events")
            .expect("initial context.events call");
        assert_eq!(first_ev_call.1["tail"], json!(true));
    }
    run_on_store(&mut app, |st| {
        assert_eq!(st.timeline.get().len(), 1);
        assert_eq!(st.timeline.get()[0].state, "running");
    });

    let finished_ev = json!({
        "type": "tool_finished",
        "seq": 11,
        "ts": 1100,
        "payload": {"id": "call_1", "toolName": "bash", "isError": false, "preview": "ok: 42 passed"}
    });
    harness_state().lock().unwrap().after_events = vec![finished_ev.clone()];
    harness_state().lock().unwrap().calls.clear();

    run_on_store(&mut app, |st| st.load_timeline());
    pump(&mut app, 5, 80);

    {
        let calls = &harness_state().lock().unwrap().calls;
        let second_ev_call = calls
            .iter()
            .find(|(m, _)| m == "context.events")
            .expect("incremental context.events call");
        assert_eq!(second_ev_call.1["afterSeq"], json!(10));
        assert!(
            second_ev_call.1.get("tail").is_none(),
            "incremental query must not request tail snapshot"
        );
    }

    let expected_events: Vec<Value> = vec![
        json!({
            "type": "tool_started",
            "seq": 10,
            "ts": 1000,
            "payload": {"id": "call_1", "toolName": "bash", "args": {"command": "cargo test"}}
        }),
        finished_ev,
    ];
    let expected = build_timeline(&expected_events);
    run_on_store(&mut app, move |st| {
        let actual = st.timeline.get();
        assert_eq!(actual.len(), expected.len());
        assert_eq!(actual[0].state, expected[0].state);
        assert_eq!(actual[0].text, expected[0].text);
        assert_eq!(actual[0].seq, expected[0].seq);
    });
}

#[test]
fn select_task_and_resolve_gate_omit_gate_list_mobile_runs_and_duplicate_flush() {
    let _g = harness_lock().lock().unwrap();
    let mut app = start_store_harness();
    harness_state().lock().unwrap().calls.clear();

    run_on_store(&mut app, |st| st.select_task("task_1"));
    pump(&mut app, 6, 80);
    std::thread::sleep(Duration::from_millis(250));
    run_on_store(&mut app, |st| st.tick_refresh_coalescer());
    pump(&mut app, 4, 80);

    assert_eq!(
        count_calls("gate.list"),
        0,
        "select_task must not call gate.list"
    );
    assert_eq!(
        count_calls("mobile.runs"),
        0,
        "select_task must hydrate mobile_runs from Mission instead of calling mobile.runs"
    );
    assert_eq!(
        count_calls("workstation.overview"),
        0,
        "select_task must not schedule a trailing overview flush"
    );
    run_on_store(&mut app, |st| {
        assert_eq!(
            st.mobile_runs.get().len(),
            1,
            "mobile_runs should be hydrated from Mission.mobile_runs"
        );
        assert_eq!(st.mobile_runs.get()[0].id, "mrun_task_1");
    });

    harness_state().lock().unwrap().calls.clear();
    run_on_store(&mut app, |st| {
        st.resolve_gate("gate_1", "allow_once", "sha256:abc", 1);
    });
    pump(&mut app, 4, 80);
    std::thread::sleep(Duration::from_millis(220));
    run_on_store(&mut app, |st| st.tick_refresh_coalescer());
    pump(&mut app, 4, 80);

    assert_eq!(
        count_calls("gate.list"),
        0,
        "resolve_gate must not call gate.list"
    );
    assert_eq!(count_calls("gate.resolve"), 1);
    assert_eq!(
        count_calls("workstation.overview"),
        1,
        "resolve_gate should trigger a single coalesced overview refresh"
    );
}

#[test]
fn lazy_diff_loads_only_when_diff_surface_is_visible_and_clears_stale_on_switch() {
    let _g = harness_lock().lock().unwrap();
    let mut app = start_store_harness();
    harness_state().lock().unwrap().calls.clear();

    run_on_store(&mut app, |st| st.select_task("task_1"));
    pump(&mut app, 5, 80);
    run_on_store(&mut app, |st| {
        assert_eq!(st.detail_tab.get(), "session");
        assert!(!st.diff_window_open.get());
    });
    assert_eq!(count_calls("repo.diff"), 0);

    run_on_store(&mut app, |st| {
        st.set_tab("task");
        st.refresh_all();
    });
    pump(&mut app, 5, 80);
    assert_eq!(count_calls("repo.diff"), 0);

    run_on_store(&mut app, |st| st.set_detail_tab("changes"));
    pump(&mut app, 5, 80);
    assert_eq!(count_calls("repo.diff"), 1);
    run_on_store(&mut app, |st| {
        assert_eq!(st.diff_files.get().len(), 1);
        assert_eq!(st.diff_files.get()[0].path, "src/task_1.rs");
    });

    run_on_store(&mut app, |st| {
        st.select_task("task_2");
        assert!(
            st.diff_files.get().is_empty(),
            "stale diff_files must clear immediately on task switch"
        );
    });
    pump(&mut app, 5, 80);
    assert_eq!(
        count_calls("repo.diff"),
        1,
        "select_task(task_2) must not eagerly fetch repo.diff"
    );

    run_on_store(&mut app, |st| st.open_diff_window());
    pump(&mut app, 5, 80);
    assert_eq!(count_calls("repo.diff"), 2);
    run_on_store(&mut app, |st| {
        assert!(st.diff_window_open.get());
        assert_eq!(st.diff_files.get().len(), 1);
        assert_eq!(st.diff_files.get()[0].path, "src/task_2.rs");
    });

    run_on_store(&mut app, |st| st.refresh_all());
    pump(&mut app, 5, 80);
    assert_eq!(count_calls("repo.diff"), 3);
}
