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
fn dispatch_shell_window_and_modal_intents() {
    let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
    cfg.viewport = Size::new(px(800.0), px(600.0));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut app = Headless::start(cfg).expect("start headless harness");
    app.first_render().expect("first render");

    run_on_perf(&mut app, |st| {
        // Sidebar toggle
        let initial_sidebar = st.sidebar_open().get_untracked();
        st.dispatch(DesktopIntent::ToggleSidebar);
        assert_eq!(st.sidebar_open().get_untracked(), !initial_sidebar);
        st.dispatch(DesktopIntent::ToggleSidebar);
        assert_eq!(st.sidebar_open().get_untracked(), initial_sidebar);

        // OpenOmni clears omni_goal and opens modal; CloseOmni closes it
        st.omni_goal.set("stale goal".to_string());
        st.dispatch(DesktopIntent::OpenOmni);
        assert!(st.omni_open().get_untracked());
        assert!(st.omni_goal.get_untracked().is_empty());
        st.dispatch(DesktopIntent::CloseOmni);
        assert!(!st.omni_open().get_untracked());

        // ToggleOmni closes composer when opening omni
        st.composer_open.set(true);
        st.dispatch(DesktopIntent::ToggleOmni);
        assert!(st.omni_open().get_untracked());
        assert!(!st.composer_open().get_untracked());
        st.dispatch(DesktopIntent::ToggleOmni);
        assert!(!st.omni_open().get_untracked());

        // Theme modal close
        st.theme_modal_open.set(true);
        st.dispatch(DesktopIntent::CloseThemeModal);
        assert!(!st.theme_modal_open().get_untracked());

        // HandleShellEscape respects modal priority
        st.theme_modal_open.set(true);
        st.omni_open.set(true);
        st.step_up_open.set(true);
        st.mr_draft_open.set(true);
        st.shot_zoom_open.set(true);
        st.wf_node_modal_open.set(true);

        st.dispatch(DesktopIntent::HandleShellEscape);
        assert!(!st.theme_modal_open().get_untracked());
        assert!(st.omni_open().get_untracked());

        st.dispatch(DesktopIntent::HandleShellEscape);
        assert!(!st.omni_open().get_untracked());
        assert!(st.step_up_open().get_untracked());

        st.dispatch(DesktopIntent::HandleShellEscape);
        assert!(!st.step_up_open().get_untracked());
        assert!(st.mr_draft_open().get_untracked());

        st.dispatch(DesktopIntent::HandleShellEscape);
        assert!(!st.mr_draft_open().get_untracked());
        assert!(st.shot_zoom_open().get_untracked());

        st.dispatch(DesktopIntent::HandleShellEscape);
        assert!(!st.shot_zoom_open().get_untracked());
        assert!(st.wf_node_modal_open().get_untracked());

        st.dispatch(DesktopIntent::HandleShellEscape);
        assert!(!st.wf_node_modal_open().get_untracked());

        // Detached windows
        st.dispatch(DesktopIntent::SetDiffWindowOpen(true));
        assert!(st.diff_window_open().get_untracked());
        st.dispatch(DesktopIntent::SetDiffWindowOpen(false));
        assert!(!st.diff_window_open().get_untracked());

        st.dispatch(DesktopIntent::SetTermWindowOpen(true));
        assert!(st.term_window_open().get_untracked());
        st.dispatch(DesktopIntent::SetBoardWindowOpen(true));
        assert!(st.board_window_open().get_untracked());
        st.dispatch(DesktopIntent::SetStudioWindowOpen(true));
        assert!(st.wf_studio.window_open.get_untracked());
        st.dispatch(DesktopIntent::SetStudioWindowOpen(false));
        assert!(!st.wf_studio.window_open.get_untracked());

        st.dispatch(DesktopIntent::OpenStudioWindow);
        assert_eq!(st.active_tab().get_untracked(), "workflow_studio");
        assert!(st.wf_studio.window_open.get_untracked());

        // Composer / Omni / Draft MR / WF Node / Shot Zoom modal controls
        st.dispatch(DesktopIntent::SetLaunchMode("workflow".into()));
        assert_eq!(st.launch_mode().get_untracked(), "workflow");
        st.dispatch(DesktopIntent::ToggleComposerAdvanced);
        assert!(st.composer_advanced_open().get_untracked());
        st.dispatch(DesktopIntent::SetLaunchIso("worktree".into()));
        assert_eq!(st.launch_iso().get_untracked(), "worktree");
        st.dispatch(DesktopIntent::SetLaunchAuto("A3".into()));
        assert_eq!(st.launch_auto().get_untracked(), "A3");
        st.dispatch(DesktopIntent::SetLaunchDriver("omp-rpc".into()));
        assert_eq!(st.launch_driver().get_untracked(), "omp-rpc");
        st.dispatch(DesktopIntent::ToggleLaunchMobile);
        assert!(st.launch_mobile_on().get_untracked());
        st.dispatch(DesktopIntent::SetLaunchMobilePlatform("android".into()));
        assert_eq!(st.launch_mobile_plat().get_untracked(), "android");

        st.dispatch(DesktopIntent::SetOmniMode("session".into()));
        assert_eq!(st.omni_mode().get_untracked(), "session");
        st.dispatch(DesktopIntent::ToggleOmniWarroom);
        assert!(st.omni_warroom().get_untracked());

        st.mr_draft_open.set(true);
        st.dispatch(DesktopIntent::SetMrDraftProvider("gitlab".into()));
        assert_eq!(st.mr_draft_provider().get_untracked(), "gitlab");
        let commit_before = st.mr_draft_do_commit().get_untracked();
        st.dispatch(DesktopIntent::ToggleMrDraftDoCommit);
        assert_eq!(st.mr_draft_do_commit().get_untracked(), !commit_before);
        let push_before = st.mr_draft_do_push().get_untracked();
        st.dispatch(DesktopIntent::ToggleMrDraftDoPush);
        assert_eq!(st.mr_draft_do_push().get_untracked(), !push_before);
        st.dispatch(DesktopIntent::CloseMrDraft);
        assert!(!st.mr_draft_open().get_untracked());

        st.wf_node_modal_open.set(true);
        st.dispatch(DesktopIntent::SetWfNodeKind("agent".into()));
        assert_eq!(st.wf_node_kind().get_untracked(), "agent");
        let rerun_before = st.wf_node_reset_rerun().get_untracked();
        st.dispatch(DesktopIntent::ToggleWfNodeResetRerun);
        assert_eq!(st.wf_node_reset_rerun().get_untracked(), !rerun_before);
        st.dispatch(DesktopIntent::CloseWfNodeModal);
        assert!(!st.wf_node_modal_open().get_untracked());

        // OpenShotZoom only opens when a screenshot URI is present
        st.dispatch(DesktopIntent::OpenShotZoom);
        assert!(!st.shot_zoom_open().get_untracked());
        st.mobile_shot_uri
            .set("data:image/png;base64,iVBORw0KGgo=".to_string());
        st.dispatch(DesktopIntent::OpenShotZoom);
        assert!(st.shot_zoom_open().get_untracked());
        st.dispatch(DesktopIntent::CloseShotZoom);
        assert!(!st.shot_zoom_open().get_untracked());
    });
}

#[test]
fn dispatch_diff_filter_and_settings_intents() {
    let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
    cfg.viewport = Size::new(px(800.0), px(600.0));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut app = Headless::start(cfg).expect("start headless harness");
    app.first_render().expect("first render");

    run_on_perf(&mut app, |st| {
        // Diff controls: Task target
        st.dispatch(DesktopIntent::SetDiffShowAll {
            target: DiffTarget::Task,
            show_all: true,
        });
        assert!(st.diff_all_files().get_untracked());
        st.dispatch(DesktopIntent::SetDiffLayout {
            target: DiffTarget::Task,
            layout: "split".into(),
        });
        assert_eq!(st.diff_layout().get_untracked(), "split");
        st.dispatch(DesktopIntent::SelectDiffFile {
            target: DiffTarget::Task,
            index: 3,
        });
        assert!(!st.diff_all_files().get_untracked());
        assert_eq!(st.diff_sel().get_untracked(), 3);

        // Diff controls: MR target
        st.dispatch(DesktopIntent::SetDiffShowAll {
            target: DiffTarget::Mr,
            show_all: true,
        });
        assert!(st.mr_all_files().get_untracked());
        st.dispatch(DesktopIntent::SetDiffLayout {
            target: DiffTarget::Mr,
            layout: "unified".into(),
        });
        assert_eq!(st.mr_diff_layout().get_untracked(), "unified");
        st.dispatch(DesktopIntent::SelectDiffFile {
            target: DiffTarget::Mr,
            index: 2,
        });
        assert!(!st.mr_all_files().get_untracked());
        assert_eq!(st.mr_diff_sel().get_untracked(), 2);

        st.diff_review_open.set(true);
        st.dispatch(DesktopIntent::CloseDiffReview);
        assert!(!st.diff_review_open().get_untracked());

        // Filters & subtabs
        st.dispatch(DesktopIntent::SetBoardFilter("failed".into()));
        assert_eq!(st.board_filter().get_untracked(), "failed");
        st.dispatch(DesktopIntent::SetCtxSubtab("capsule".into()));
        assert_eq!(st.ctx_subtab().get_untracked(), "capsule");
        st.dispatch(DesktopIntent::SetCapsuleDriver("codex".into()));
        assert_eq!(st.capsule_driver().get_untracked(), "codex");
        st.dispatch(DesktopIntent::SetMrStateFilter("merged".into()));
        assert_eq!(st.mr_state_filter().get_untracked(), "merged");
        st.dispatch(DesktopIntent::SetPoolSubtab("devices".into()));
        assert_eq!(st.pool_subtab().get_untracked(), "devices");
        st.dispatch(DesktopIntent::SetMobilePlatformFilter("ios".into()));
        assert_eq!(st.mobile_platform_filter().get_untracked(), "ios");
        st.dispatch(DesktopIntent::SetSteerMode("followup".into()));
        assert_eq!(st.steer_mode().get_untracked(), "followup");

        // Settings & security
        let insecure_before = st.remote_insecure().get_untracked();
        st.dispatch(DesktopIntent::ToggleRemoteInsecure);
        assert_eq!(st.remote_insecure().get_untracked(), !insecure_before);
        st.dispatch(DesktopIntent::SetMintPreset("admin".into()));
        assert_eq!(st.mint_preset().get_untracked(), "admin");
        st.step_up_open.set(true);
        st.dispatch(DesktopIntent::CloseStepUp);
        assert!(!st.step_up_open().get_untracked());
        st.dispatch(DesktopIntent::SetPolicyRuleScope("workspace".into()));
        assert_eq!(st.policy_rule_scope().get_untracked(), "workspace");
    });
}

#[test]
fn draft_status_enums_and_messages() {
    assert_eq!(DraftStepStatus::Idle.message(), "");
    assert_eq!(
        DraftStepStatus::InProgress("正在提交…".into()).message(),
        "正在提交…"
    );
    assert_eq!(
        DraftStepStatus::Succeeded("✓ 已推送".into()).message(),
        "✓ 已推送"
    );
    assert_eq!(
        DraftStepStatus::Failed("推送失败: denied".into()).message(),
        "推送失败: denied"
    );

    assert_eq!(DraftMrResult::Idle.message(), "");
    assert_eq!(
        DraftMrResult::Succeeded("已创建 Draft PR: https://example/pr/1".into()).message(),
        "已创建 Draft PR: https://example/pr/1"
    );
    assert_eq!(
        DraftMrResult::Failed("创建失败: auth".into()).message(),
        "创建失败: auth"
    );
}

#[test]
fn resolve_terminal_cwd_priority_and_home_fallback() {
    let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
    cfg.viewport = Size::new(px(800.0), px(600.0));
    cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    let mut app = Headless::start(cfg).expect("start headless harness");
    app.first_render().expect("first render");

    run_on_perf(&mut app, |st| {
        // 1. Explicit override wins over ledger/overview/HOME.
        assert_eq!(
            st.resolve_terminal_cwd(Some("/tmp/override")),
            "/tmp/override"
        );

        // 2. Empty override falls back to ledger effective_cwd / cwd.
        let mut mission = Mission::default();
        mission.task.effective_cwd = "/workspace/effective".to_string();
        mission.task.cwd = "/workspace/raw".to_string();
        st.ledger.set(Arc::new(mission));
        assert_eq!(st.resolve_terminal_cwd(Some("")), "/workspace/effective");
        assert_eq!(st.resolve_terminal_cwd(None), "/workspace/effective");

        // 3. When ledger has no cwd, falls back to HOME (or "/").
        st.ledger.set(Arc::new(Mission::default()));
        st.selected_id.set(String::new());
        let expected_home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
        assert_eq!(st.resolve_terminal_cwd(None), expected_home);
    });
}
