use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::{LoadState, Store};
use workstation_desktop::theme;
use workstation_desktop::types::DiffFileEntry;
use workstation_desktop::ui_kit as k;
use workstation_desktop::views::diff_panel::diff_panel;
use workstation_desktop::views::shell::app_shell;
use workstation_desktop::views::workflow_studio::studio_root;

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

fn start_component<C: nsh_core::prelude::Component>() -> Headless
where
    C::Props: Default,
{
    start_component_sized::<C>(1440.0, 900.0)
}

fn start_component_sized<C: nsh_core::prelude::Component>(width: f32, height: f32) -> Headless
where
    C::Props: Default,
{
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<C>());
    config.viewport = Size::new(px(width), px(height));
    config.environment.os = nsh_core::platform::Os::MacOs;
    config.environment.idiom = nsh_core::platform::Idiom::Desktop;
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start Headless");
    app.first_render().expect("first render");
    app.settle();
    app
}

fn assert_min_target_24(app: &Headless, selector: &str) {
    let layout = app
        .screen()
        .layout(selector)
        .unwrap_or_else(|e| panic!("layout error for {selector}: {e}"))
        .unwrap_or_else(|| panic!("expected {selector} to be rendered"));
    let w = layout.bounds.size.width.0;
    let h = layout.bounds.size.height.0;
    assert!(
        w >= k::MIN_POINTER_TARGET_PX && h >= k::MIN_POINTER_TARGET_PX,
        "expected {selector} >= {}x{}px, got {w:.1}x{h:.1}px",
        k::MIN_POINTER_TARGET_PX,
        k::MIN_POINTER_TARGET_PX
    );
    assert!(!layout.clipped, "expected {selector} not to be clipped");
}

struct A11yMockTransport;

impl RpcTransport for A11yMockTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 0, "items": []},
                "missions": [{
                    "id": "task_a11y_1",
                    "title": "A11y verification task",
                    "objective": "Verify desktop accessibility primitives",
                    "status": "running",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.01,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "updatedAt": 1000,
                    "cwd": "/tmp",
                    "effectiveCwd": "/tmp",
                    "phaseText": "执行中"
                }],
                "openGates": [],
                "stats": {"activeTasks": 1, "openGates": 0, "doneTasks": 0, "failedTasks": 0, "attentionCount": 0}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_a11y_1",
                    "title": "A11y verification task",
                    "objective": "Verify desktop accessibility primitives",
                    "status": "running",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.01,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "updatedAt": 1000,
                    "cwd": "/tmp",
                    "effectiveCwd": "/tmp"
                },
                "gates": [],
                "runs": [],
                "subtasks": [],
                "artifacts": [],
                "checkpoints": [],
                "isGitRepo": true,
                "steerQueue": {"turnInFlight": false, "queuedCount": 0},
                "events": []
            })),
            "workstation.health" => Ok(json!({"ok": true, "version": "0.1.0"})),
            "drivers.list" => {
                Ok(json!({"drivers": [{"kind": "omp-rpc", "name": "OMP RPC", "available": true}]}))
            }
            "policy.rules.list" => Ok(json!({"rules": []})),
            "workflow.templates.list" => Ok(json!({"templates": []})),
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
        "mock://a11y".to_string()
    }

    fn close(&self) {}
}

#[component]
fn PrimitivesShowcaseRoot() -> impl IntoElement {
    let selected_chip = signal(false);
    let selected_toggle = signal(false);
    let busy_flag = signal(true);
    let press_count = signal(0_usize);
    let pill_val = signal("a".to_string());
    let dyn_pill_val = signal("x".to_string());
    let field_val = signal("bad".to_string());
    let disclosed = signal(false);

    view()
        .w_full()
        .h_full()
        .flex_row()
        .gap(px(20.0))
        .p(px(16.0))
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(8.0))
                .child(k::heading("Primary Heading", 16.0).test_id("h-size-1"))
                .child(k::heading("Section Heading", 14.0).test_id("h-size-2"))
                .child(k::heading("Sub Heading", 12.0).test_id("h-size-3"))
                .child(k::modal_header(
                    "Dialog Title",
                    "Subtitle",
                    || {},
                    "hdr-close",
                ))
                .child(k::empty_state("", "Empty Panel", "Nothing here"))
                .child(k::loading_state("Loading…", "prim-loading"))
                .child(
                    k::error_state("Failed", "Network timeout", "Retry", "prim-retry", || {})
                        .test_id("prim-error"),
                ),
        )
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(10.0))
                .child(text(move || format!("presses={}", press_count.get())))
                .child(k::chip_button(
                    "Filter",
                    move || selected_chip.get(),
                    "prim-chip",
                    move || selected_chip.set(!selected_chip.get()),
                ))
                .child(k::toggle_chip(
                    "Dep A",
                    move || selected_toggle.get(),
                    "prim-toggle-chip",
                    move || selected_toggle.set(!selected_toggle.get()),
                ))
                .child(k::action_chip("Act", "ok", "prim-action-chip", || {}))
                .child(k::action_chip_async(
                    "AsyncAct",
                    "bad",
                    move || busy_flag.get(),
                    "prim-action-chip-async",
                    move || press_count.set(press_count.get() + 1),
                ))
                .child(k::async_action_button(
                    "Submit",
                    Some("Submitting…"),
                    move || busy_flag.get(),
                    k::BtnKind::Primary,
                    "prim-async-btn",
                    move || press_count.set(press_count.get() + 1),
                ))
                .child(
                    k::select_pills_labeled(
                        "Static Group",
                        &[("a", "A"), ("b", "B")],
                        pill_val.read_only(),
                        move |v| pill_val.set(v),
                        "prim-pill-",
                    )
                    .test_id("prim-pill-group"),
                )
                .child(
                    k::select_pills_dynamic_labeled(
                        "Dynamic Group",
                        || {
                            vec![
                                ("x".to_string(), "X".to_string()),
                                ("y".to_string(), "Y".to_string()),
                            ]
                        },
                        dyn_pill_val.read_only(),
                        move |v| dyn_pill_val.set(v),
                        "prim-dyn-pill-",
                    )
                    .test_id("prim-dyn-pill-group"),
                )
                .child(k::validated_text_field(
                    "Timeout",
                    field_val,
                    "900",
                    "prim-validated-input",
                    32.0,
                    move || field_val.get() == "bad",
                    "Value must be numeric",
                ))
                .child(k::disclosure_btn(
                    "More",
                    move || disclosed.get(),
                    "prim-disclosure",
                    move || disclosed.set(!disclosed.get()),
                )),
        )
}

#[test]
fn ui_kit_primitives_meet_target_size_semantics_and_states() {
    for skin in ["dark", "light"] {
        theme::set_active_by_id(skin);
        let mut app = start_component::<PrimitivesShowcaseRoot>();

        // 1. Target size >= 24x24px on all chip and pill primitives
        assert_min_target_24(&app, "id:prim-chip");
        assert_min_target_24(&app, "id:prim-toggle-chip");
        assert_min_target_24(&app, "id:prim-action-chip");
        assert_min_target_24(&app, "id:prim-action-chip-async");
        assert_min_target_24(&app, "id:prim-pill-a");
        assert_min_target_24(&app, "id:prim-pill-b");
        assert_min_target_24(&app, "id:prim-dyn-pill-x");
        assert_min_target_24(&app, "id:prim-dyn-pill-y");

        // 2. Toggle chip non-color glyph and programmatic selected state
        let toggle_before = app
            .screen()
            .accessibility(Some("id:prim-toggle-chip"))
            .unwrap()
            .expect("toggle chip a11y");
        assert!(!toggle_before.selected);
        assert!(
            toggle_before.name.contains('○'),
            "unselected toggle_chip must show ○ glyph, got: {}",
            toggle_before.name
        );
        app.press("id:prim-toggle-chip").expect("toggle chip press");
        advance(&mut app, 50);
        let toggle_after = app
            .screen()
            .accessibility(Some("id:prim-toggle-chip"))
            .unwrap()
            .expect("toggle chip a11y after");
        assert!(toggle_after.selected);
        assert!(
            toggle_after.name.contains('✓'),
            "selected toggle_chip must show ✓ glyph, got: {}",
            toggle_after.name
        );

        // 3. Async action button & action_chip_async expose disabled + busy state
        let async_btn = app
            .screen()
            .accessibility(Some("id:prim-async-btn"))
            .unwrap()
            .expect("async btn a11y");
        assert!(
            async_btn.disabled,
            "async_action_button must expose disabled"
        );
        assert!(
            async_btn.busy,
            "async_action_button with busy_label must expose busy"
        );
        assert!(async_btn.name.contains("Submitting…"));

        let async_chip = app
            .screen()
            .accessibility(Some("id:prim-action-chip-async"))
            .unwrap()
            .expect("async chip a11y");
        assert!(
            async_chip.disabled,
            "action_chip_async must expose disabled"
        );
        assert!(async_chip.busy, "action_chip_async must expose busy");
        let _ = app.press("id:prim-async-btn");
        let _ = app.press("id:prim-action-chip-async");
        advance(&mut app, 50);
        assert!(
            app.shows("presses=0"),
            "busy async buttons must not invoke on_press"
        );

        // 4. Validated text field exposes label, error description, and non-color ⚠ prefix
        let input_a11y = app
            .screen()
            .accessibility(Some("id:prim-validated-input"))
            .unwrap()
            .expect("validated input a11y");
        assert_eq!(input_a11y.label.as_deref(), Some("Timeout"));
        assert_eq!(
            input_a11y.description.as_deref(),
            Some("Value must be numeric")
        );
        assert!(app.shows("⚠ Value must be numeric"));

        // 5. Semantic headings with size-derived and explicit levels
        let h1 = app
            .screen()
            .accessibility(Some("id:h-size-1"))
            .unwrap()
            .unwrap();
        let h2 = app
            .screen()
            .accessibility(Some("id:h-size-2"))
            .unwrap()
            .unwrap();
        let h3 = app
            .screen()
            .accessibility(Some("id:h-size-3"))
            .unwrap()
            .unwrap();
        assert_eq!(h1.role, Some(AccessibilityRole::Header));
        assert_eq!(h1.level, Some(1));
        assert_eq!(h2.role, Some(AccessibilityRole::Header));
        assert_eq!(h2.level, Some(2));
        assert_eq!(h3.role, Some(AccessibilityRole::Header));
        assert_eq!(h3.level, Some(3));

        // 6. Select pill groups expose Group role and programmatic label
        let g1 = app
            .screen()
            .accessibility(Some("id:prim-pill-group"))
            .unwrap()
            .unwrap();
        let g2 = app
            .screen()
            .accessibility(Some("id:prim-dyn-pill-group"))
            .unwrap()
            .unwrap();
        assert_eq!(g1.role, Some(AccessibilityRole::Group));
        assert_eq!(g1.label.as_deref(), Some("Static Group"));
        assert_eq!(g2.role, Some(AccessibilityRole::Group));
        assert_eq!(g2.label.as_deref(), Some("Dynamic Group"));

        // 7. Disclosure button exposes expanded (not pressed)
        let disc0 = app
            .screen()
            .accessibility(Some("id:prim-disclosure"))
            .unwrap()
            .unwrap();
        assert_eq!(disc0.expanded, Some(false));
        assert_eq!(disc0.pressed, None);
        app.press("id:prim-disclosure").expect("press disclosure");
        advance(&mut app, 50);
        let disc1 = app
            .screen()
            .accessibility(Some("id:prim-disclosure"))
            .unwrap()
            .unwrap();
        assert_eq!(disc1.expanded, Some(true));
        assert_eq!(disc1.pressed, None);

        // 8. Live-region panel helpers expose Status / Alert roles
        let load_a11y = app
            .screen()
            .accessibility(Some("id:prim-loading"))
            .unwrap()
            .unwrap();
        let err_a11y = app
            .screen()
            .accessibility(Some("id:prim-error"))
            .unwrap()
            .unwrap();
        assert_eq!(load_a11y.role, Some(AccessibilityRole::Status));
        assert_eq!(err_a11y.role, Some(AccessibilityRole::Alert));
    }
    theme::set_active_by_id("dark");
}

#[component]
fn StudioA11yRoot() -> impl IntoElement {
    let st = Store::with_transport(Arc::new(A11yMockTransport));
    st.studio_new_template_now();
    st.studio_select_node_silent("verify");
    st.studio_set_sel_timeout("not-a-number");
    studio_root(st)
}

#[test]
fn workflow_studio_ports_chips_and_timeout_validation_meet_a11y_requirements() {
    let app = start_component_sized::<StudioA11yRoot>(1440.0, 1600.0);

    // Ports >= 24x24px
    assert_min_target_24(&app, "id:studio-port-in-impl");
    assert_min_target_24(&app, "id:studio-port-out-impl");
    // Category filter chips >= 24x24px
    assert_min_target_24(&app, "id:studio-cat-filter-all");
    assert_min_target_24(&app, "id:studio-cat-filter-ios");
    // Dependency toggle chip >= 24x24px, selected state + non-color glyph
    assert_min_target_24(&app, "id:studio-dep-chip-impl");
    let dep_a11y = app
        .screen()
        .accessibility(Some("id:studio-dep-chip-impl"))
        .unwrap()
        .expect("studio-dep-chip-impl a11y");
    assert!(dep_a11y.selected, "verify depends on impl by default");
    assert!(
        dep_a11y.name.contains('✓'),
        "selected studio-dep-chip must render ✓ non-color indicator, got: {}",
        dep_a11y.name
    );

    // Timeout input exposes validation error description & non-color error text
    let timeout_a11y = app
        .screen()
        .accessibility(Some("id:studio-ins-timeout"))
        .unwrap()
        .expect("studio-ins-timeout a11y");
    assert!(timeout_a11y.label.is_some());
    assert_eq!(
        timeout_a11y.description.as_deref(),
        Some("超时需为 10..=14400 之间的数字（当前输入尚未生效）")
    );
    assert!(app.shows("⚠ 超时需为 10..=14400 之间的数字（当前输入尚未生效）"));
}

#[component]
fn DiffA11yRoot() -> impl IntoElement {
    let st = Store::with_transport(Arc::new(A11yMockTransport));
    let files = signal(Arc::new(vec![Arc::new(DiffFileEntry {
        path: "src/main.rs".to_string(),
        old_path: None,
        status: "modified".to_string(),
        additions: 3,
        deletions: 1,
        staged: false,
        unstaged: true,
        old_content: "fn main() {}\n".to_string(),
        new_content: "fn main() { println!(\"hi\"); }\n".to_string(),
    })]));
    let patch = signal(Arc::new(String::new()));
    let summary = signal("1 file".to_string());
    let sel = signal(0_usize);
    let all = signal(false);
    let layout = signal("unified".to_string());
    let loading = signal(false);
    let error = signal(String::new());
    st.set_diff_mutating_for_test(true);
    diff_panel(
        files.read_only(),
        patch.read_only(),
        summary.read_only(),
        sel.read_only(),
        all.read_only(),
        layout.read_only(),
        loading.read_only(),
        error.read_only(),
        workstation_desktop::state::DiffTarget::Task,
        "工作区干净 · 暂无文件差异",
        "任务修改文件后会在这里实时展示",
        || {},
        None,
        st,
        "local-",
        true,
    )
}

#[test]
fn diff_panel_row_actions_meet_24px_target_6px_gap_and_disabled_state() {
    let app = start_component::<DiffA11yRoot>();

    assert_min_target_24(&app, "id:local-row-stage-0");
    assert_min_target_24(&app, "id:local-row-discard-0");

    let stage_box = app
        .screen()
        .layout("id:local-row-stage-0")
        .unwrap()
        .unwrap();
    let discard_box = app
        .screen()
        .layout("id:local-row-discard-0")
        .unwrap()
        .unwrap();
    let gap = discard_box.bounds.origin.x.0
        - (stage_box.bounds.origin.x.0 + stage_box.bounds.size.width.0);
    assert!(
        gap >= 6.0 - 0.1,
        "expected >= 6px gap between stage and discard buttons, got {gap:.2}px"
    );

    let stage_row_a11y = app
        .screen()
        .accessibility(Some("id:local-row-stage-0"))
        .unwrap()
        .unwrap();
    let stage_tb_a11y = app
        .screen()
        .accessibility(Some("id:local-btn-stage-file"))
        .unwrap()
        .unwrap();
    assert!(stage_row_a11y.disabled);
    assert!(stage_tb_a11y.disabled);
}

#[component]
fn ShellA11yRoot() -> impl IntoElement {
    let st = Store::with_transport(Arc::new(A11yMockTransport));
    st.set_connection_state(workstation_desktop_core::ConnectionState::Disconnected);
    st.set_notice("Saved policy rule", "ok");
    st.set_ledger_state_for_test(LoadState::Error("boom".to_string()));
    st.set_modal_open_for_test("step_up", true);
    st.set_step_up_error_for_test("验证码无效");
    st.set_policy_rule_status_for_test("已添加 1 条规则");
    app_shell(st)
}

#[test]
fn shell_modals_and_settings_expose_disclosures_labels_and_live_regions() {
    let mut app = start_component::<ShellA11yRoot>();

    // Disconnected banner live wrapper -> Alert
    let disc_live = app
        .screen()
        .accessibility(Some("id:banner-disconnected-live"))
        .unwrap()
        .expect("banner-disconnected-live");
    assert_eq!(disc_live.role, Some(AccessibilityRole::Alert));

    // Toast live wrapper -> Status for "ok" tone
    let toast_live = app
        .screen()
        .accessibility(Some("id:toast-live-region"))
        .unwrap()
        .expect("toast-live-region");
    assert_eq!(toast_live.role, Some(AccessibilityRole::Status));

    // Step-up modal error -> Alert
    let step_up_err = app
        .screen()
        .accessibility(Some("id:step-up-error"))
        .unwrap()
        .expect("step-up-error");
    assert_eq!(step_up_err.role, Some(AccessibilityRole::Alert));

    // Close step-up modal and open Settings to check policy-scope- label & policy-rule-status
    app.press("id:btn-cancel-step-up").expect("close step-up");
    advance(&mut app, 100);
    app.press("id:btn-banner-open-settings")
        .expect("open settings");
    advance(&mut app, 150);
    app.press("id:settings-nav-allowlist")
        .expect("open allowlist settings section");
    advance(&mut app, 100);

    let policy_status = app
        .screen()
        .accessibility(Some("id:policy-rule-status"))
        .unwrap()
        .expect("policy-rule-status");
    assert_eq!(policy_status.role, Some(AccessibilityRole::Status));
    assert!(app.shows("规则范围"));

    // Open new task composer modal to verify disclosures and launch-mplat- label
    app.press("id:btn-new-task").expect("open composer");
    advance(&mut app, 150);

    let adv0 = app
        .screen()
        .accessibility(Some("id:btn-composer-advanced"))
        .unwrap()
        .expect("btn-composer-advanced");
    assert_eq!(adv0.expanded, Some(false));
    assert_eq!(adv0.pressed, None);

    app.press("id:btn-composer-advanced")
        .expect("expand advanced");
    advance(&mut app, 100);

    let adv1 = app
        .screen()
        .accessibility(Some("id:btn-composer-advanced"))
        .unwrap()
        .expect("btn-composer-advanced expanded");
    assert_eq!(adv1.expanded, Some(true));
    assert_eq!(adv1.pressed, None);

    let mob0 = app
        .screen()
        .accessibility(Some("id:toggle-launch-mobile"))
        .unwrap()
        .expect("toggle-launch-mobile");
    assert_eq!(mob0.expanded, Some(false));
    assert_eq!(mob0.pressed, None);

    app.press("id:toggle-launch-mobile").expect("expand mobile");
    advance(&mut app, 100);

    let mob1 = app
        .screen()
        .accessibility(Some("id:toggle-launch-mobile"))
        .unwrap()
        .expect("toggle-launch-mobile expanded");
    assert_eq!(mob1.expanded, Some(true));
    assert_eq!(mob1.pressed, None);
    assert!(app.shows("目标平台"));
}
