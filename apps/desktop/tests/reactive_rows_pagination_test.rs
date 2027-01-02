mod common;

use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use workstation_desktop::rpc::{RpcError, RpcTransport};
use workstation_desktop::state::{DesktopPaths, Store};
use workstation_desktop::theme;
use workstation_desktop::views::shell::app_shell;

#[derive(Default)]
struct ReactiveMockState {
    overview: Value,
    mission: Value,
    tail_events: Value,
    older_pages: Vec<(i64, Value)>,
    calls: Vec<(String, Value)>,
}

struct ReactiveMockTransport {
    state: Arc<Mutex<ReactiveMockState>>,
}

impl RpcTransport for ReactiveMockTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        let mut st = self.state.lock().unwrap();
        st.calls.push((method.to_string(), params.clone()));
        match method {
            "workstation.overview" => Ok(st.overview.clone()),
            "workstation.mission" => Ok(st.mission.clone()),
            "context.events" => {
                if let Some(before_seq) = params.get("beforeSeq").and_then(Value::as_i64) {
                    if let Some((_, page)) = st.older_pages.iter().find(|(b, _)| *b == before_seq) {
                        return Ok(page.clone());
                    }
                    return Ok(json!({ "events": [], "hasMore": false }));
                }
                Ok(st.tail_events.clone())
            }
            "repo.diff" => Ok(json!({
                "files": [],
                "patch": "",
                "summary": {"additions": 0, "deletions": 0, "files": 0, "isGitRepo": true, "cwd": "/tmp"}
            })),
            "gate.resolve" => Ok(json!({ "ok": true, "status": "resolved" })),
            _ => Ok(json!({})),
        }
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "reactive-mock".to_string()
    }
    fn endpoint_label(&self) -> String {
        "mock://reactive".to_string()
    }
    fn close(&self) {}
}

struct ReactiveFixture {
    state: Arc<Mutex<ReactiveMockState>>,
    store_out: Arc<Mutex<Option<Store>>>,
    paths: DesktopPaths,
}

#[component]
fn ReactiveRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let fixture = common::take_fixture::<ReactiveFixture>();
    let st = Store::with_transport_and_paths(
        Arc::new(ReactiveMockTransport {
            state: fixture.state,
        }),
        fixture.paths,
    );
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    *fixture.store_out.lock().unwrap() = Some(st.clone());
    app_shell(st)
}

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

fn pump_until(app: &mut Headless, pred: impl Fn(&mut Headless) -> bool) -> bool {
    for _ in 0..60 {
        advance(app, 80);
        if pred(app) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn init_base_state() -> Arc<Mutex<ReactiveMockState>> {
    let state = Arc::new(Mutex::new(ReactiveMockState::default()));
    let mut s = state.lock().unwrap();
    s.calls.clear();
    s.older_pages.clear();
    s.overview = json!({
        "attention": {
            "total": 1,
            "items": [{
                "id": "att_1",
                "kind": "gate",
                "severity": "warn",
                "title": "待审批：初始标题",
                "summary": "初始摘要 v1",
                "gateId": "gate_reactive_1",
                "taskId": "task_r1",
                "actionDigest": "sha256:rev111111111",
                "revision": 1,
                "choices": [
                    {"id": "allow_once", "label": "批准执行"},
                    {"id": "deny", "label": "拒绝"}
                ],
                "riskClass": "medium"
            }]
        },
        "missions": [{
            "id": "task_r1",
            "title": "响应式看板任务",
            "objective": "测试行级响应式更新",
            "status": "running",
            "mode": "autonomy",
            "driverKind": "omp-rpc",
            "autonomyProfile": "A2",
            "spentUsd": 0.050,
            "attempt": 1,
            "maxAttempts": 4,
            "updatedAt": 1000,
            "cwd": "/tmp",
            "effectiveCwd": "/tmp",
            "phaseText": "正在执行第一轮工具调用"
        }],
        "openGates": [],
        "stats": {"activeTasks": 1, "openGates": 1, "doneTasks": 0, "failedTasks": 0, "attentionCount": 1}
    });
    s.mission = json!({
        "task": {
            "id": "task_r1",
            "title": "响应式看板任务",
            "objective": "测试行级响应式更新",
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
            "spentUsd": 0.050,
            "attempt": 1,
            "maxAttempts": 4,
            "lastSeq": 10,
            "createdAt": 900,
            "updatedAt": 1000,
            "failureSig": "",
            "repeatFailCount": 0
        },
        "mode": "autonomy",
        "phaseText": "正在执行第一轮工具调用",
        "steerQueue": { "queuedCount": 0, "turnInFlight": true },
        "openGates": [{
            "id": "gate_reactive_1",
            "taskId": "task_r1",
            "kind": "permission",
            "status": "open",
            "title": "门禁审批 v1",
            "summary": "cargo test --v1",
            "riskClass": "medium",
            "actionDigest": "sha256:rev111111111",
            "choices": [
                {"id": "allow_once", "label": "批准执行"},
                {"id": "deny", "label": "拒绝"}
            ],
            "recommended": "allow_once",
            "revision": 1,
            "createdAt": 1000
        }],
        "plan": [], "workUnits": [], "hypotheses": [], "decisions": [], "verifications": [], "workflowNodes": [], "mobileRuns": []
    });
    s.tail_events = json!({
        "events": [
            {
                "type": "tool_started",
                "seq": 10,
                "ts": 2000,
                "payload": {"id": "call_1", "toolName": "bash", "args": {"command": "cargo test --lib"}}
            }
        ],
        "hasMore": false
    });
    drop(s);
    state
}

fn start_reactive_app(
    state: Arc<Mutex<ReactiveMockState>>,
    paths: DesktopPaths,
) -> (Headless, Store) {
    let store_out: Arc<Mutex<Option<Store>>> = Arc::new(Mutex::new(None));
    let mut config = EngineConfig::new(Root::of::<ReactiveRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(
        config,
        ReactiveFixture {
            state,
            store_out: store_out.clone(),
            paths,
        },
    );
    assert!(
        pump_until(&mut app, |a| a.shows("cargo test --lib")),
        "initial tool card rendered; texts={:?}",
        app.screen().texts()
    );
    let st = store_out.lock().unwrap().clone().expect("store captured");
    (app, st)
}

#[test]
fn tool_card_updates_in_place_preserving_expanded_state_and_gate_updates_revision() {
    let guard = common::TestPathsGuard::new("reactive-tool-gate");
    let state = init_base_state();
    let (mut app, st) = start_reactive_app(state.clone(), guard.paths());

    // Mounted tool_started card starts running and expanded.
    assert!(app.shows("运行中"), "tool card initially shows 运行中");

    // Expand technical details on the gate card to verify rev/digest update reactively in place.
    app.press("id:gate-gate_reactive_1-tech-toggle")
        .expect("expand gate tech details");
    advance(&mut app, 100);
    assert!(
        app.shows("修订版本：rev 1") && app.shows("操作摘要：sha256:rev11"),
        "gate initially shows rev 1 in tech panel; texts={:?}",
        app.screen().texts()
    );

    // Collapse the tool card manually so we can prove local expanded state is preserved on mutation.
    app.press("id:tool-card-toggle-10")
        .expect("collapse tool card");
    advance(&mut app, 100);
    assert!(app.shows("▸"), "tool card collapsed to ▸");

    // Now tool_finished arrives with error preview (same seq=10 / ts=2000 key in build_timeline)
    // AND gate_reactive_1 updates to revision 4 with new summary/title/riskClass.
    {
        let mut s = state.lock().unwrap();
        s.tail_events = json!({
            "events": [
                {
                    "type": "tool_started",
                    "seq": 10,
                    "ts": 2000,
                    "payload": {"id": "call_1", "toolName": "bash", "args": {"command": "cargo test --lib"}}
                },
                {
                    "type": "tool_finished",
                    "seq": 11,
                    "ts": 2100,
                    "payload": {"id": "call_1", "toolName": "bash", "isError": true, "preview": "EXIT_CODE_101_ERR"}
                }
            ],
            "hasMore": false
        });
        s.mission["openGates"][0]["revision"] = json!(4);
        s.mission["openGates"][0]["title"] = json!("门禁审批 v4");
        s.mission["openGates"][0]["summary"] = json!("cargo test --v4");
        s.mission["openGates"][0]["riskClass"] = json!("high");
        s.mission["openGates"][0]["actionDigest"] = json!("sha256:rev444444444");
    }

    // Trigger refresh without switching tasks.
    st.infra
        .transport
        .push_tx
        .send((
            "workstation_domain_events".to_string(),
            json!({"seq": 11, "taskId": "task_r1", "type": "tool_finished"}),
        ))
        .unwrap();

    assert!(
        pump_until(&mut app, |a| a.shows("失败")
            && a.shows("修订版本：rev 4")
            && a.shows("操作摘要：sha256:rev44")),
        "mounted tool card and gate card must update in place; texts={:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("门禁审批 v4") && app.shows("cargo test --v4") && app.shows("高风险操作"),
        "gate card title, summary, and risk pill updated reactively"
    );
    // Collapsed toggle state must NOT have been reset by the in-place update!
    assert!(
        app.shows("▸")
            && !app
                .screen()
                .texts()
                .iter()
                .any(|t| t.contains("EXIT_CODE_101_ERR")),
        "collapsed state preserved across in-place tool_finished update"
    );

    // Expanding now reveals the updated error preview text.
    app.press("id:tool-card-toggle-10")
        .expect("re-expand tool card");
    advance(&mut app, 100);
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("EXIT_CODE_101_ERR")),
        "expanded tool card shows updated error preview; texts={:?}",
        app.screen().texts()
    );

    // Clicking the gate button must submit the UPDATED revision 4 (not stale revision 1).
    app.press("id:gate-gate_reactive_1-allow_once")
        .expect("press updated gate approve button");
    assert!(
        pump_until(&mut app, |_| {
            state.lock().unwrap().calls.iter().any(|(m, p)| {
                m == "gate.resolve"
                    && p["expectedRevision"] == 4
                    && p["actionDigest"] == "sha256:rev444444444"
            })
        }),
        "gate.resolve must use updated revision 4; calls={:?}",
        state.lock().unwrap().calls
    );
}

#[test]
fn live_stream_bubble_clears_on_stream_end_and_non_streaming_ledger() {
    let guard = common::TestPathsGuard::new("reactive-stream-clear");
    let state = init_base_state();
    let (mut app, st) = start_reactive_app(state.clone(), guard.paths());

    // 1. Stream delta appears -> stream_end clears bubble automatically.
    st.infra
        .transport
        .push_tx
        .send((
            "workstation_stream:task_r1".to_string(),
            json!({"kind": "text_delta", "text": "实时流式输出中"}),
        ))
        .unwrap();
    assert!(
        pump_until(&mut app, |a| a.shows("Agent 正在输出…")),
        "live stream bubble appears on text_delta"
    );

    st.infra
        .transport
        .push_tx
        .send((
            "workstation_stream:task_r1".to_string(),
            json!({"kind": "stream_end", "reason": "turn_settled"}),
        ))
        .unwrap();
    assert!(
        pump_until(&mut app, |a| !a.shows("Agent 正在输出…")),
        "live stream bubble clears automatically on stream_end"
    );

    // 2. Stream delta appears -> refresh_ledger reports non-streaming terminal status ("done") -> clears bubble.
    st.infra
        .transport
        .push_tx
        .send((
            "workstation_stream:task_r1".to_string(),
            json!({"kind": "text_delta", "text": "第二轮输出"}),
        ))
        .unwrap();
    assert!(
        pump_until(&mut app, |a| a.shows("Agent 正在输出…")),
        "live stream bubble appears for second turn"
    );
    {
        let mut s = state.lock().unwrap();
        s.mission["task"]["status"] = json!("done");
        s.mission["steerQueue"]["turnInFlight"] = json!(false);
    }
    st.infra
        .transport
        .push_tx
        .send((
            "workstation_domain_events".to_string(),
            json!({"seq": 15, "taskId": "task_r1", "type": "status_changed"}),
        ))
        .unwrap();
    assert!(
        pump_until(&mut app, |a| !a.shows("Agent 正在输出…")),
        "live stream bubble clears when refresh_ledger reports non-streaming status"
    );
}

#[test]
fn board_task_row_and_attention_row_update_live_without_remount() {
    let guard = common::TestPathsGuard::new("reactive-board-rows");
    let state = init_base_state();
    let (mut app, st) = start_reactive_app(state.clone(), guard.paths());

    // Switch to board view.
    app.press("text:任务看板").expect("switch to board view");
    assert!(
        pump_until(&mut app, |a| {
            a.shows("正在执行第一轮工具调用") && a.shows("#1/4 · $0.050") && a.shows("初始摘要 v1")
        }),
        "board task row and attention row mounted; texts={:?}",
        app.screen().texts()
    );

    // Mutate overview in place (same task id "task_r1" and attention id "att_1").
    {
        let mut s = state.lock().unwrap();
        s.overview["missions"][0]["status"] = json!("done");
        s.overview["missions"][0]["phaseText"] = json!("已完成全部独立验收检查");
        s.overview["missions"][0]["attempt"] = json!(3);
        s.overview["missions"][0]["spentUsd"] = json!(0.425);
        s.overview["attention"]["items"][0]["title"] = json!("待审批：更新后标题 v2");
        s.overview["attention"]["items"][0]["summary"] = json!("更新后摘要 v2");
        s.overview["attention"]["items"][0]["revision"] = json!(7);
    }
    st.infra
        .transport
        .push_tx
        .send((
            "workstation_hub_push".to_string(),
            json!({"_topic": "overview", "reason": "task_updated"}),
        ))
        .unwrap();

    assert!(
        pump_until(&mut app, |a| {
            a.shows("已完成全部独立验收检查")
                && a.shows("#3/4 · $0.425")
                && a.shows("已完成")
                && a.shows("待审批：更新后标题 v2")
                && a.shows("更新后摘要 v2")
        }),
        "mounted board and attention rows must reflect live updates; texts={:?}",
        app.screen().texts()
    );
}

#[test]
fn timeline_truncation_banner_loads_older_pages_via_before_seq_until_done() {
    let guard = common::TestPathsGuard::new("reactive-timeline-pages");
    let state = init_base_state();
    {
        let mut s = state.lock().unwrap();
        s.tail_events = json!({
            "events": [
                {"type": "agent_message", "seq": 201, "ts": 5001, "payload": {"text": "最近事件-201"}},
                {"type": "agent_message", "seq": 202, "ts": 5002, "payload": {"text": "最近事件-202"}}
            ],
            "hasMore": true
        });
        s.older_pages = vec![
            (
                201,
                json!({
                    "events": [
                        {"type": "agent_message", "seq": 101, "ts": 4001, "payload": {"text": "中段历史-101"}}
                    ],
                    "hasMore": true
                }),
            ),
            (
                101,
                json!({
                    "events": [
                        {"type": "agent_message", "seq": 1, "ts": 3001, "payload": {"text": "最早历史-1"}}
                    ],
                    "hasMore": false
                }),
            ),
        ];
    }

    let store_out: Arc<Mutex<Option<Store>>> = Arc::new(Mutex::new(None));
    let mut config = EngineConfig::new(Root::of::<ReactiveRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(
        config,
        ReactiveFixture {
            state,
            store_out,
            paths: guard.paths(),
        },
    );

    assert!(
        pump_until(&mut app, |a| {
            a.shows("最近事件-202") && a.shows("加载更早事件")
        }),
        "initial truncated timeline shows banner and button; texts={:?}",
        app.screen().texts()
    );

    // Click load older -> fetches beforeSeq=201, prepends 中段历史-101, banner stays visible (hasMore=true).
    app.press("id:btn-load-older-timeline")
        .expect("press load older page 1");
    assert!(
        pump_until(&mut app, |a| {
            a.shows("中段历史-101") && a.shows("最近事件-202") && a.shows("加载更早事件")
        }),
        "first older page prepended while retaining newer items and banner; texts={:?}",
        app.screen().texts()
    );

    // Click load older again -> fetches beforeSeq=101, prepends 最早历史-1, banner disappears (hasMore=false).
    app.press("id:btn-load-older-timeline")
        .expect("press load older page 2");
    assert!(
        pump_until(&mut app, |a| {
            a.shows("最早历史-1") && a.shows("中段历史-101") && !a.shows("加载更早事件")
        }),
        "final older page prepended and truncation banner hidden; texts={:?}",
        app.screen().texts()
    );
}

#[test]
fn completed_tool_output_thinking_drawer_and_copy_controls_work_end_to_end() {
    let guard = common::TestPathsGuard::new("reactive-tool-thinking-copy");
    let state = init_base_state();
    {
        let mut s = state.lock().unwrap();
        s.tail_events = json!({
            "events": [
                {
                    "type": "tool_started",
                    "seq": 30,
                    "ts": 3000,
                    "payload": {"id": "call_ok", "toolName": "read_file", "args": {"path": "src/lib.rs"}}
                },
                {
                    "type": "tool_finished",
                    "seq": 31,
                    "ts": 3100,
                    "payload": {"id": "call_ok", "toolName": "read_file", "isError": false, "preview": "pub fn answer() -> i32 { 42 }"}
                },
                {
                    "type": "agent_message",
                    "seq": 32,
                    "ts": 3200,
                    "payload": {"text": "Everything looks good."}
                }
            ],
            "hasMore": false
        });
    }

    let store_out: Arc<Mutex<Option<Store>>> = Arc::new(Mutex::new(None));
    let mut config = EngineConfig::new(Root::of::<ReactiveRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(
        config,
        ReactiveFixture {
            state,
            store_out: store_out.clone(),
            paths: guard.paths(),
        },
    );

    // Completed non-error tool card starts collapsed.
    assert!(
        pump_until(&mut app, |a| a.shows("read_file") && a.shows("完成")),
        "completed non-error tool card should render; texts={:?}",
        app.screen().texts()
    );
    let st = store_out.lock().unwrap().clone().expect("store captured");
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("pub fn answer() -> i32 { 42 }")),
        "completed tool card starts collapsed"
    );

    // Expanding reveals both input arguments and tool output with copy button.
    app.press("id:tool-card-toggle-30")
        .expect("expand completed non-error tool card");
    assert!(
        pump_until(&mut app, |a| {
            a.shows("输入参数")
                && a.shows("输出结果")
                && a.screen()
                    .texts()
                    .iter()
                    .any(|t| t.contains("pub fn answer() -> i32 { 42 }"))
        }),
        "expanded completed tool card must display args and output; texts={:?}",
        app.screen().texts()
    );

    // Copy tool output button shows toast notice.
    app.press("id:btn-tool-copy-output-30")
        .expect("press copy tool output button");
    assert!(
        pump_until(&mut app, |a| a.shows("已复制工具输出到剪贴板")),
        "copy tool output must show confirmation notice; texts={:?}",
        app.screen().texts()
    );

    // Copy agent message button shows toast notice.
    app.press("id:btn-agent-copy-32")
        .expect("press copy agent message button");
    assert!(
        pump_until(&mut app, |a| a.shows("已复制 Agent 回复到剪贴板")),
        "copy agent message must show confirmation notice; texts={:?}",
        app.screen().texts()
    );

    // Live thought_delta renders collapsed thinking drawer; toggling reveals reasoning; turn_settled clears it.
    st.infra
        .transport
        .push_tx
        .send((
            "workstation_hub_push".to_string(),
            json!({"_topic": "task_stream:task_r1", "kind": "thought_delta", "text": "Checking edge cases in timeline."}),
        ))
        .unwrap();
    assert!(
        pump_until(&mut app, |a| a.shows("思考过程") && a.shows("点击展开")),
        "thinking drawer should appear collapsed by default; texts={:?}",
        app.screen().texts()
    );
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|t| t.contains("Checking edge cases in timeline.")),
        "thinking text should stay hidden while collapsed"
    );

    app.press("id:live-thought-drawer-toggle")
        .expect("expand thinking drawer");
    assert!(
        pump_until(&mut app, |a| {
            a.shows("点击收起")
                && a.screen()
                    .texts()
                    .iter()
                    .any(|t| t.contains("Checking edge cases in timeline."))
        }),
        "expanded thinking drawer should display streamed thought text; texts={:?}",
        app.screen().texts()
    );

    st.infra
        .transport
        .push_tx
        .send((
            "workstation_hub_push".to_string(),
            json!({"_topic": "task_stream:task_r1", "kind": "turn_settled"}),
        ))
        .unwrap();
    assert!(
        pump_until(&mut app, |a| !a.shows("思考过程")),
        "thinking drawer must clear when turn settles; texts={:?}",
        app.screen().texts()
    );
}
