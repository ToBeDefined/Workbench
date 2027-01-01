use super::*;
use crate::views::task_nav::{filter_missions, has_matching_mission};
use crate::views::task_workspace::{current_task_lifecycle_state, pipeline_now};
use nsh_core::element::Size;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use std::sync::OnceLock;
use std::sync::atomic::AtomicUsize;

fn make_large_overview(mission_count: usize) -> Overview {
    let missions = (0..mission_count)
        .map(|i| TaskSummary {
            id: format!("task_{i:03}"),
            title: format!("Autonomous mission #{i}"),
            objective: format!("Refactor subsystem {i} with full verification"),
            status: if i % 5 == 0 {
                "waiting_gate".to_string()
            } else if i % 3 == 0 {
                "running".to_string()
            } else {
                "done".to_string()
            },
            mode: "autonomy".to_string(),
            driver_kind: "omp-rpc".to_string(),
            autonomy_profile: "A2".to_string(),
            spent_usd: 0.05 * (i as f64),
            attempt: 1,
            max_attempts: 4,
            updated_at: 10_000 + i as i64,
            cwd: format!("/workspace/repo_{i}"),
            effective_cwd: format!("/workspace/repo_{i}"),
            phase_text: "running checks".to_string(),
            archived_at: if i >= mission_count.saturating_sub(5) {
                Some(12_000)
            } else {
                None
            },
            ..TaskSummary::default()
        })
        .collect();
    Overview {
        attention: AttentionBlock::default(),
        missions,
        open_gates: Vec::new(),
        stats: OverviewStats {
            active_tasks: 30,
            open_gates: 20,
            done_tasks: 50,
            failed_tasks: 0,
            attention_count: 20,
        },
    }
}

fn make_large_mission(task_id: &str, checkpoint_count: usize) -> Mission {
    let checkpoints = (0..checkpoint_count)
        .map(|i| Checkpoint {
            id: format!("cp_{i:03}"),
            task_id: task_id.to_string(),
            run_id: format!("run_{i:03}"),
            attempt: (i + 1) as i64,
            tree_oid: format!("oid_{i:03}"),
            tree_hash: format!("hash_{i:03}"),
            ref_name: format!("refs/workstation/{i}"),
            created_at: 20_000 + i as i64,
        })
        .collect();
    Mission {
        task: TaskRecord {
            id: task_id.to_string(),
            title: "Large 50-checkpoint mission".to_string(),
            objective: "Benchmark Arc signal sharing".to_string(),
            status: "running".to_string(),
            mode: "autonomy".to_string(),
            driver_kind: "omp-rpc".to_string(),
            cwd: "/workspace/repo_0".to_string(),
            effective_cwd: "/workspace/repo_0".to_string(),
            isolation_mode: "in-place".to_string(),
            autonomy_profile: "A2".to_string(),
            attempt: 2,
            max_attempts: 4,
            ..TaskRecord::default()
        },
        mode: "autonomy".to_string(),
        phase_text: "Executing verification".to_string(),
        is_git_repo: true,
        checkpoints,
        mobile_runs: vec![MobileRun {
            id: "mrun_1".to_string(),
            task_id: task_id.to_string(),
            platform: "ios".to_string(),
            status: "passed".to_string(),
            passed: true,
            summary: "iOS smoke passed".to_string(),
            ..MobileRun::default()
        }],
        ..Mission::default()
    }
}

struct StaticFixtureTransport {
    overview_json: Value,
    mission_json: Value,
}

impl RpcTransport for StaticFixtureTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        match method {
            "workstation.overview" => Ok(self.overview_json.clone()),
            "workstation.mission" => Ok(self.mission_json.clone()),
            "context.events" => Ok(json!({"events": []})),
            "bridge.subscribe" | "live.subscribe" => Ok(json!({"ok": true})),
            _ => Ok(json!({})),
        }
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "static-fixture".to_string()
    }
    fn endpoint_label(&self) -> String {
        "mock://static-fixture".to_string()
    }
    fn close(&self) {}
}

#[derive(Default)]
struct PerfCounters {
    ov_writes: AtomicUsize,
    ov_state_writes: AtomicUsize,
    ledger_writes: AtomicUsize,
    ledger_state_writes: AtomicUsize,
    mobile_writes: AtomicUsize,
    lifecycle_fires: AtomicUsize,
}

type StoreAction = Box<dyn FnOnce(&Store) + Send + 'static>;

fn perf_counters() -> &'static PerfCounters {
    static COUNTERS: OnceLock<PerfCounters> = OnceLock::new();
    COUNTERS.get_or_init(PerfCounters::default)
}

fn perf_action_slot() -> &'static Mutex<Option<StoreAction>> {
    static SLOT: OnceLock<Mutex<Option<StoreAction>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[component]
fn PerfRoot() -> impl IntoElement {
    let ov_fixture = make_large_overview(100);
    let mission_fixture = make_large_mission("task_000", 50);
    let transport = Arc::new(StaticFixtureTransport {
        overview_json: serde_json::to_value(&ov_fixture).unwrap(),
        mission_json: serde_json::to_value(&mission_fixture).unwrap(),
    });
    let st = Store::with_transport(transport);
    let c = perf_counters();

    let st_ov = st.clone();
    effect(move || {
        let _ = st_ov.overview.get();
        c.ov_writes.fetch_add(1, Ordering::SeqCst);
    });
    let st_ovs = st.clone();
    effect(move || {
        let _ = st_ovs.overview_state.get();
        c.ov_state_writes.fetch_add(1, Ordering::SeqCst);
    });
    let st_l = st.clone();
    effect(move || {
        let _ = st_l.ledger.get();
        c.ledger_writes.fetch_add(1, Ordering::SeqCst);
    });
    let st_ls = st.clone();
    effect(move || {
        let _ = st_ls.ledger_state.get();
        c.ledger_state_writes.fetch_add(1, Ordering::SeqCst);
    });
    let st_m = st.clone();
    effect(move || {
        let _ = st_m.mobile_runs.get();
        c.mobile_writes.fetch_add(1, Ordering::SeqCst);
    });
    let st_lc = st.clone();
    effect(move || {
        let _ = current_task_lifecycle_state(&st_lc);
        c.lifecycle_fires.fetch_add(1, Ordering::SeqCst);
    });

    let st_act = st.clone();
    view().w_full().h_full().child(
        nsh_base::button()
            .test_id("btn-perf-action")
            .on_press(move || {
                if let Some(act) = perf_action_slot().lock().unwrap().take() {
                    act(&st_act);
                }
            })
            .child(text("run")),
    )
}

fn run_on_perf(app: &mut Headless, f: impl FnOnce(&Store) + Send + 'static) {
    *perf_action_slot().lock().unwrap() = Some(Box::new(f));
    app.press("id:btn-perf-action")
        .expect("press perf action button");
    app.settle();
}

fn pump_perf(app: &mut Headless) {
    for _ in 0..8 {
        app.run_for(Duration::from_millis(40)).ok();
        app.settle();
        std::thread::sleep(Duration::from_millis(12));
    }
}

fn perf_serial_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[test]
fn arc_signals_eq_guards_and_view_helpers_avoid_clone_churn() {
    let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
    cfg.viewport = Size::new(px(800.0), px(600.0));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut app = Headless::start(cfg).expect("start headless instrumentation harness");
    app.first_render().expect("first render");

    // Initial load transitions Idle -> Loading -> Ready and populates Arc snapshots.
    run_on_perf(&mut app, |st| {
        st.selected_id.set("task_000".to_string());
        st.refresh_overview();
        st.refresh_ledger();
    });
    pump_perf(&mut app);

    let ov_arc_slot: Arc<Mutex<Option<Arc<Overview>>>> = Arc::new(Mutex::new(None));
    let ledger_arc_slot: Arc<Mutex<Option<Arc<Mission>>>> = Arc::new(Mutex::new(None));
    let ov_s = ov_arc_slot.clone();
    let l_s = ledger_arc_slot.clone();
    run_on_perf(&mut app, move |st| {
        assert_eq!(st.overview.get_untracked().missions.len(), 100);
        assert_eq!(st.ledger.get_untracked().checkpoints.len(), 50);
        assert_eq!(st.overview_state.get_untracked(), LoadState::Ready(()));
        assert_eq!(st.ledger_state.get_untracked(), LoadState::Ready(()));
        *ov_s.lock().unwrap() = Some(st.overview.get_untracked());
        *l_s.lock().unwrap() = Some(st.ledger.get_untracked());
    });

    let c = perf_counters();
    let base_ov_writes = c.ov_writes.load(Ordering::SeqCst);
    let base_ov_state_writes = c.ov_state_writes.load(Ordering::SeqCst);
    let base_ledger_writes = c.ledger_writes.load(Ordering::SeqCst);
    let base_ledger_state_writes = c.ledger_state_writes.load(Ordering::SeqCst);
    let base_mobile_writes = c.mobile_writes.load(Ordering::SeqCst);

    // Repeat 5 identical polls: zero signal writes and identical Arc allocations.
    for _ in 0..5 {
        run_on_perf(&mut app, |st| {
            st.refresh_overview();
            st.refresh_ledger();
        });
        pump_perf(&mut app);
    }

    let ov_before = ov_arc_slot.lock().unwrap().clone().unwrap();
    let ledger_before = ledger_arc_slot.lock().unwrap().clone().unwrap();

    let ov_chk = ov_before.clone();
    let l_chk = ledger_before.clone();
    run_on_perf(&mut app, move |st| {
        assert!(Arc::ptr_eq(&st.overview.get_untracked(), &ov_chk));
        assert!(Arc::ptr_eq(&st.ledger.get_untracked(), &l_chk));

        // Verify O(1) Arc handle sharing across repeated reads and helpers.
        for _ in 0..25 {
            let ov_read = st.overview.get_untracked();
            let ledger_read = st.ledger.get_untracked();
            assert!(Arc::ptr_eq(&ov_read, &ov_chk));
            assert!(Arc::ptr_eq(&ledger_read, &l_chk));
            let stages = pipeline_now(st);
            assert_eq!(stages[0], crate::store_logic::StageState::Done);
            assert!(st.checkpoint_by_id("cp_049").is_some());
        }

        // Verify has_matching_mission matches !filter_missions().is_empty() across filters and search queries.
        for filter in ["all", "active", "gates", "archived"] {
            st.task_filter.set(filter.to_string());
            for query in ["", "mission #42", "nonexistent-xyz-query"] {
                st.task_search.set(query.to_string());
                assert_eq!(
                    has_matching_mission(st),
                    !filter_missions(st).is_empty(),
                    "has_matching_mission mismatch for filter={filter} query={query}"
                );
            }
        }
    });

    assert_eq!(c.ov_writes.load(Ordering::SeqCst), base_ov_writes);
    assert_eq!(
        c.ov_state_writes.load(Ordering::SeqCst),
        base_ov_state_writes
    );
    assert_eq!(c.ledger_writes.load(Ordering::SeqCst), base_ledger_writes);
    assert_eq!(
        c.ledger_state_writes.load(Ordering::SeqCst),
        base_ledger_state_writes
    );
    assert_eq!(c.mobile_writes.load(Ordering::SeqCst), base_mobile_writes);

    // Verify current_task_lifecycle_state does NOT subscribe to st.overview when ledger matches selected_id.
    let lc_before_unrelated_ov = c.lifecycle_fires.load(Ordering::SeqCst);
    let ov_clone_base = ov_before.clone();
    run_on_perf(&mut app, move |st| {
        let mut modified_ov = (*ov_clone_base).clone();
        modified_ov.stats.active_tasks += 1;
        st.overview.set(Arc::new(modified_ov));
    });
    app.settle();
    assert_eq!(
        c.lifecycle_fires.load(Ordering::SeqCst),
        lc_before_unrelated_ov,
        "current_task_lifecycle_state should not re-run on unrelated overview updates when ledger has selected task"
    );
}

struct FailingBridgeTransport {
    last_err: Option<String>,
}

impl RpcTransport for FailingBridgeTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        Err(RpcError::new(
            "BRIDGE_UNAVAILABLE",
            format!("{method}: WSS 尚未连接或正在重连"),
        ))
    }

    fn is_connected(&self) -> bool {
        false
    }

    fn kind_label(&self) -> String {
        "远程 WSS".to_string()
    }

    fn endpoint_label(&self) -> String {
        "wss://test.local/ws".to_string()
    }

    fn last_error(&self) -> Option<String> {
        self.last_err.clone()
    }

    fn close(&self) {}
}

#[test]
fn refresh_overview_bridge_unavailable_preserves_exact_transport_error() {
    let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
    cfg.viewport = Size::new(px(800.0), px(600.0));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut app = Headless::start(cfg).expect("start headless harness");
    app.first_render().expect("first render");

    // Case 1: transport.last_error() holds the exact WSS auth.login failure while
    // workstation.overview returns generic BRIDGE_UNAVAILABLE during backoff.
    run_on_perf(&mut app, |st| {
        st.infra
            .transport
            .lock()
            .unwrap()
            .replace(Arc::new(FailingBridgeTransport {
                last_err: Some("WSS auth.login failed: invalid token".to_string()),
            }));
        st.last_conn_error.set(String::new());
        st.refresh_overview();
    });
    pump_perf(&mut app);
    run_on_perf(&mut app, |st| {
        assert_eq!(
            st.last_conn_error.get_untracked(),
            "WSS auth.login failed: invalid token",
            "BRIDGE_UNAVAILABLE must surface transport.last_error() instead of generic reconnecting message"
        );
    });

    // Case 2: transport.last_error() is None, but last_conn_error already holds an exact error.
    run_on_perf(&mut app, |st| {
        st.infra
            .transport
            .lock()
            .unwrap()
            .replace(Arc::new(FailingBridgeTransport { last_err: None }));
        st.last_conn_error
            .set("WSS auth.login failed: existing".to_string());
        st.refresh_overview();
    });
    pump_perf(&mut app);
    run_on_perf(&mut app, |st| {
        assert_eq!(
            st.last_conn_error.get_untracked(),
            "WSS auth.login failed: existing",
            "BRIDGE_UNAVAILABLE must not clobber existing last_conn_error"
        );
    });
}

#[test]
fn lifecycle_busy_guards_duplicates_isolates_tasks_and_clears_on_error() {
    let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
    cfg.viewport = Size::new(px(800.0), px(600.0));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut app = Headless::start(cfg).expect("start headless harness");
    app.first_render().expect("first render");

    // 1. Per-task busy acquisition, duplicate rejection, and multi-task isolation
    run_on_perf(&mut app, |st| {
        assert!(st.try_begin_lifecycle_action("task_a", "verify"));
        assert!(!st.try_begin_lifecycle_action("task_a", "pause"));
        assert_eq!(st.task_lifecycle_busy_action("task_a"), Some("verify"));
        assert!(st.is_task_lifecycle_busy("task_a"));

        // Different task is independent
        assert!(st.try_begin_lifecycle_action("task_b", "pause"));
        assert_eq!(st.task_lifecycle_busy_action("task_b"), Some("pause"));

        st.finish_lifecycle_action("task_a");
        assert!(!st.is_task_lifecycle_busy("task_a"));
        assert_eq!(st.task_lifecycle_busy_action("task_b"), Some("pause"));
        st.finish_lifecycle_action("task_b");
        assert!(!st.is_task_lifecycle_busy("task_b"));
    });

    // 2. Error-path cleanup when transport fails (BRIDGE_UNAVAILABLE / RPC error)
    run_on_perf(&mut app, |st| {
        st.infra
            .transport
            .lock()
            .unwrap()
            .replace(Arc::new(FailingBridgeTransport { last_err: None }));
        st.run_verify("task_err");
    });
    pump_perf(&mut app);
    run_on_perf(&mut app, |st| {
        assert!(
            !st.is_task_lifecycle_busy("task_err"),
            "lifecycle_busy must clear on RPC error"
        );
    });

    // 3. Error-path cleanup when no transport is configured
    run_on_perf(&mut app, |st| {
        st.infra.transport.lock().unwrap().take();
        st.interrupt_turn("task_none");
        st.pause_or_resume_task("task_none", true);
        st.retry_task("task_none");
        st.set_task_archived("task_none", true);
        assert!(
            !st.is_task_lifecycle_busy("task_none"),
            "lifecycle_busy must clear immediately when transport is absent"
        );
    });
}

#[test]
fn mobile_load_state_errors_scoped_selection_and_device_busy_guards() {
    let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
    cfg.viewport = Size::new(px(800.0), px(600.0));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut app = Headless::start(cfg).expect("start headless harness");
    app.first_render().expect("first render");

    // 1. RPC failures record LoadState::Error for both mobile_devices and mobile_all_runs
    run_on_perf(&mut app, |st| {
        st.infra
            .transport
            .lock()
            .unwrap()
            .replace(Arc::new(FailingBridgeTransport { last_err: None }));
        st.mobile_devices.set(Vec::new());
        st.mobile_all_runs.set(Vec::new());
        st.load_mobile_devices();
        st.load_recent_mobile_runs();
    });
    pump_perf(&mut app);
    run_on_perf(&mut app, |st| {
        assert!(
            st.mobile_devices_state.get_untracked().is_error(),
            "mobile_devices_state must record Error on RPC failure"
        );
        assert!(
            st.mobile_all_runs_state.get_untracked().is_error(),
            "mobile_all_runs_state must record Error on RPC failure"
        );
    });

    // 2. Scoped screenshot selection stays isolated between Task Verify and Pool
    run_on_perf(&mut app, |st| {
        st.mobile_shot_uri.set("file:///tmp/task-shot.png".into());
        st.mobile_sel_run.set(1);
        st.mobile_sel_shot.set(2);

        st.mobile_all_shot_uri
            .set("file:///tmp/pool-shot.png".into());
        st.mobile_all_sel_run.set(0);
        st.mobile_all_sel_shot.set(0);

        // Reconciling empty task runs clears only Task Verify state, leaving Pool intact
        st.reconcile_mobile_selection(false, &[]);
        assert!(st.mobile_shot_uri.get_untracked().is_empty());
        assert_eq!(st.mobile_sel_run.get_untracked(), 0);
        assert_eq!(st.mobile_sel_shot.get_untracked(), 0);
        assert_eq!(
            st.mobile_all_shot_uri.get_untracked(),
            "file:///tmp/pool-shot.png"
        );
    });

    // 3. Per-device busy guard rejects duplicates and clears on error
    run_on_perf(&mut app, |st| {
        assert!(st.try_begin_mobile_device_action("ios:UDID-1", "boot"));
        assert!(!st.try_begin_mobile_device_action("ios:UDID-1", "shutdown"));
        assert!(st.try_begin_mobile_device_action("ios:UDID-2", "shutdown"));
        st.finish_mobile_device_action("ios:UDID-1");
        st.finish_mobile_device_action("ios:UDID-2");

        st.infra.transport.lock().unwrap().take();
        st.boot_mobile("ios:UDID-1");
        st.shutdown_mobile("ios:UDID-2");
        assert!(st.mobile_device_busy_action("ios:UDID-1").is_none());
        assert!(st.mobile_device_busy_action("ios:UDID-2").is_none());
    });
}
