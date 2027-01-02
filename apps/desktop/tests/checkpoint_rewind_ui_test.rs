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

type CallsLog = Arc<Mutex<Vec<(String, Value)>>>;

struct GitCheckpointTransport {
    calls: CallsLog,
}

impl RpcTransport for GitCheckpointTransport {
    fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_string(), params));
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 0, "items": []},
                "missions": [{
                    "id": "task_cp_1",
                    "title": "快照回滚无头验证任务",
                    "objective": "验证时间线与验收卡片回滚流程",
                    "status": "done",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.05,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "updatedAt": 2000,
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo",
                    "phaseText": "已完成"
                }],
                "openGates": [],
                "stats": {"activeTasks": 0, "openGates": 0, "doneTasks": 1, "failedTasks": 0, "attentionCount": 0}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_cp_1",
                    "title": "快照回滚无头验证任务",
                    "objective": "验证时间线与验收卡片回滚流程",
                    "status": "done",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/repo",
                    "isolationMode": "in-place",
                    "workspaceMode": "git",
                    "verifyCommands": ["./verify.sh"],
                    "protectedPaths": [],
                    "spentUsd": 0.05,
                    "attempt": 1,
                    "maxAttempts": 4,
                    "lastSeq": 1,
                    "createdAt": 1000,
                    "updatedAt": 2000,
                    "failureSig": "",
                    "repeatFailCount": 0
                },
                "mode": "autonomy",
                "phaseText": "已完成",
                "isGitRepo": true,
                "checkpoints": [{
                    "id": "chk_turn_1",
                    "taskId": "task_cp_1",
                    "runId": "run_turn_1",
                    "attempt": 1,
                    "treeOid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "treeHash": "1111111122222222333333334444444455555555",
                    "refName": "refs/workbench/checkpoints/task_cp_1/run_turn_1",
                    "createdAt": 1500
                }],
                "openGates": [],
                "plan": [],
                "workUnits": [],
                "hypotheses": [],
                "decisions": [],
                "verifications": [{
                    "id": "ver_1",
                    "taskId": "task_cp_1",
                    "runId": "run_turn_1",
                    "attempt": 1,
                    "status": "passed",
                    "commands": ["./verify.sh"],
                    "treeHash": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "baselineTreeHash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "protectedViolations": [],
                    "logDigest": {"summary": "verify ok"},
                    "logArtifactId": null,
                    "createdAt": 1800
                }],
                "workflowNodes": [],
                "mobileRuns": []
            })),
            "context.events" => Ok(json!({"events": [
                {
                    "type": "checkpoint_created",
                    "seq": 1,
                    "ts": 1500,
                    "payload": {
                        "id": "chk_turn_1",
                        "taskId": "task_cp_1",
                        "runId": "run_turn_1",
                        "attempt": 1,
                        "treeHash": "1111111122222222333333334444444455555555"
                    }
                },
                {
                    "type": "agent_message",
                    "seq": 2,
                    "ts": 1600,
                    "payload": {"text": "第 1 轮修改已完成"}
                }
            ]})),
            "repo.diff" => Ok(json!({
                "files": [],
                "patch": "",
                "summary": {"additions": 0, "deletions": 0, "files": 0, "isGitRepo": true, "cwd": "/tmp/repo"}
            })),
            "task.rewind" => Ok(json!({
                "ok": true,
                "taskId": "task_cp_1",
                "treeHash": "1111111122222222333333334444444455555555",
                "removedFiles": []
            })),
            "task.fork" => Ok(json!({
                "ok": true,
                "forkedFromTaskId": "task_cp_1",
                "forkedFromCheckpointId": "chk_turn_1",
                "worktreePath": "/tmp/home/worktrees/task_fork_2",
                "started": true,
                "task": {
                    "id": "task_fork_2",
                    "title": "快照回滚无头验证任务 (Fork #1)",
                    "objective": "验证时间线与验收卡片回滚流程",
                    "status": "ready",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "isolationMode": "worktree",
                    "cwd": "/tmp/repo",
                    "effectiveCwd": "/tmp/home/worktrees/task_fork_2",
                    "forkedFromTaskId": "task_cp_1",
                    "forkedFromCheckpointId": "chk_turn_1"
                }
            })),
            "gate.list" => Ok(json!({"gates": []})),
            _ => Ok(json!({})),
        }
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "mock-git".into()
    }
    fn endpoint_label(&self) -> String {
        "mock://git".into()
    }
    fn close(&self) {}
}

struct NonGitTransport;

impl RpcTransport for NonGitTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        match method {
            "workstation.overview" => Ok(json!({
                "attention": {"total": 0, "items": []},
                "missions": [{
                    "id": "task_nongit_1",
                    "title": "非 Git 目录任务",
                    "objective": "验证非 Git 工作区提示",
                    "status": "done",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "updatedAt": 2000,
                    "cwd": "/tmp/plain",
                    "effectiveCwd": "/tmp/plain",
                    "phaseText": "已完成"
                }],
                "openGates": [],
                "stats": {"activeTasks": 0, "openGates": 0, "doneTasks": 1, "failedTasks": 0, "attentionCount": 0}
            })),
            "workstation.mission" => Ok(json!({
                "task": {
                    "id": "task_nongit_1",
                    "title": "非 Git 目录任务",
                    "objective": "验证非 Git 工作区提示",
                    "status": "done",
                    "mode": "autonomy",
                    "driverKind": "omp-rpc",
                    "autonomyProfile": "A2",
                    "cwd": "/tmp/plain",
                    "effectiveCwd": "/tmp/plain",
                    "isolationMode": "in-place",
                    "workspaceMode": "plain",
                    "verifyCommands": [],
                    "protectedPaths": [],
                    "spentUsd": 0.0,
                    "attempt": 1,
                    "maxAttempts": 2,
                    "lastSeq": 1,
                    "createdAt": 1000,
                    "updatedAt": 2000,
                    "failureSig": "",
                    "repeatFailCount": 0
                },
                "mode": "autonomy",
                "phaseText": "已完成",
                "isGitRepo": false,
                "checkpoints": [],
                "openGates": [],
                "plan": [],
                "workUnits": [],
                "hypotheses": [],
                "decisions": [],
                "verifications": [],
                "workflowNodes": [],
                "mobileRuns": []
            })),
            "context.events" => Ok(json!({"events": [
                {"type": "agent_message", "seq": 1, "ts": 1600, "payload": {"text": "普通目录执行完成"}}
            ]})),
            "repo.diff" => Ok(json!({
                "files": [],
                "patch": "",
                "summary": {"additions": 0, "deletions": 0, "files": 0, "isGitRepo": false, "cwd": "/tmp/plain"}
            })),
            "gate.list" => Ok(json!({"gates": []})),
            _ => Ok(json!({})),
        }
    }

    fn is_connected(&self) -> bool {
        true
    }
    fn kind_label(&self) -> String {
        "mock-nongit".into()
    }
    fn endpoint_label(&self) -> String {
        "mock://nongit".into()
    }
    fn close(&self) {}
}

#[component]
fn GitCheckpointRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let (calls, paths): (CallsLog, DesktopPaths) = common::take_fixture();
    let mock = Arc::new(GitCheckpointTransport { calls });
    let st = Store::with_transport_and_paths(mock, paths);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
    app_shell(st)
}

#[component]
fn NonGitRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let paths: DesktopPaths = common::take_fixture();
    let mock = Arc::new(NonGitTransport);
    let st = Store::with_transport_and_paths(mock, paths);
    let tr = st.transport().expect("transport set");
    st.start_engine_loops_with(tr);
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
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn headless_timeline_and_verification_rewind_modal_triggers_rpc_and_refresh() {
    let guard = common::TestPathsGuard::new("checkpoint-git");
    let calls: CallsLog = Arc::new(Mutex::new(Vec::new()));
    let mut config = EngineConfig::new(Root::of::<GitCheckpointRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(config, (calls.clone(), guard.paths()));

    assert!(
        pump_until(&mut app, "第 1 轮快照检查点"),
        "timeline checkpoint row rendered; texts: {:?}",
        app.screen().texts()
    );

    // 1. Click Rewind button on timeline checkpoint row -> opens confirmation modal
    app.press("id:btn-timeline-rewind-chk_turn_1")
        .expect("press timeline rewind button");
    advance(&mut app, 300);
    assert!(
        app.shows("确认回退工作区快照"),
        "rewind confirmation modal title visible; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.shows("Agent 对话上下文保持不变，回退后可直接发送新指令引导修复。"),
        "modal explains conversation stays intact"
    );

    let pre_rewind_calls = calls.lock().unwrap().len();

    // 2. Confirm rewind -> issues task.rewind RPC and refreshes diff + events
    app.press("id:btn-confirm-rewind")
        .expect("press confirm rewind button");
    let mut saw_rewind = false;
    let mut saw_diff_refresh = false;
    let mut saw_events_refresh = false;
    for _ in 0..50 {
        advance(&mut app, 80);
        let calls_guard = calls.lock().unwrap();
        for (m, p) in calls_guard.iter().skip(pre_rewind_calls) {
            if m == "task.rewind" && p["taskId"] == "task_cp_1" && p["checkpointId"] == "chk_turn_1"
            {
                saw_rewind = true;
            }
            if saw_rewind && m == "repo.diff" {
                saw_diff_refresh = true;
            }
            if saw_rewind && m == "context.events" {
                saw_events_refresh = true;
            }
        }
        if saw_rewind && saw_diff_refresh && saw_events_refresh {
            break;
        }
    }
    assert!(saw_rewind, "task.rewind RPC must be invoked");
    assert!(saw_diff_refresh, "repo.diff must refresh after rewind");
    assert!(
        saw_events_refresh,
        "context.events must refresh after rewind"
    );

    // 3. Switch to Context -> Verify subtab and confirm verification card exposes rewind button
    app.press("id:tab-context").expect("switch to context tab");
    advance(&mut app, 200);
    app.press("id:ctx-sub-verify")
        .expect("switch to verify subtab");
    advance(&mut app, 300);
    assert!(
        app.shows("第 1 次验收 · 通过"),
        "verification card visible; texts: {:?}",
        app.screen().texts()
    );
    app.press("id:btn-verify-rewind-ver_1")
        .expect("press verification card rewind button");
    advance(&mut app, 300);
    assert!(
        app.shows("确认回退工作区快照"),
        "verification rewind button opens confirmation modal"
    );
    app.press("id:btn-cancel-rewind")
        .expect("cancel rewind modal");
    advance(&mut app, 300);
    assert!(
        !app.shows("确认回退工作区快照"),
        "cancel button closes rewind confirmation modal"
    );
}

#[test]
fn headless_non_git_workspace_shows_notice_and_disables_rewind() {
    let guard = common::TestPathsGuard::new("checkpoint-non-git");
    let mut config = EngineConfig::new(Root::of::<NonGitRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(config, guard.paths());

    assert!(
        pump_until(
            &mut app,
            "当前工作区不是 Git 仓库，已禁用每轮快照与工作区回退功能"
        ),
        "non-Git checkpoint notice must be displayed; texts: {:?}",
        app.screen().texts()
    );
    assert!(
        app.screen()
            .matches("id:non-git-checkpoint-notice")
            .unwrap_or(false),
        "non-git-checkpoint-notice element must be present"
    );
    assert!(
        !app.screen()
            .matches("id:btn-timeline-fork-chk_turn_1")
            .unwrap_or(false),
        "non-git workspace must not render fork button"
    );
}

#[test]
fn headless_timeline_and_verification_fork_modal_triggers_rpc_and_switches_task() {
    let guard = common::TestPathsGuard::new("checkpoint-fork");
    let calls: CallsLog = Arc::new(Mutex::new(Vec::new()));
    let mut config = EngineConfig::new(Root::of::<GitCheckpointRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = common::start_with_fixture(config, (calls.clone(), guard.paths()));

    assert!(
        pump_until(&mut app, "第 1 轮快照检查点"),
        "timeline checkpoint row rendered; texts: {:?}",
        app.screen().texts()
    );

    // 1. Click Fork button on timeline checkpoint card -> opens non-destructive fork modal
    app.press("id:btn-timeline-fork-chk_turn_1")
        .expect("press timeline fork button");
    advance(&mut app, 300);
    assert!(
        app.shows("从快照创建分叉任务"),
        "fork confirmation modal title visible; texts: {:?}",
        app.screen().texts()
    );
    app.press("id:btn-cancel-fork")
        .expect("cancel fork modal from timeline");
    advance(&mut app, 300);
    assert!(!app.shows("从快照创建分叉任务"), "cancel closes fork modal");

    // 2. Switch to Context -> Verify subtab and open fork modal from verification card
    app.press("id:tab-context").expect("switch to context tab");
    advance(&mut app, 200);
    app.press("id:ctx-sub-verify")
        .expect("switch to verify subtab");
    advance(&mut app, 300);
    assert!(
        app.shows("第 1 次验收 · 通过"),
        "verification card visible; texts: {:?}",
        app.screen().texts()
    );
    app.press("id:btn-verify-fork-ver_1")
        .expect("press verification card fork button");
    advance(&mut app, 300);
    assert!(
        app.shows("从快照创建分叉任务"),
        "verification fork button opens fork modal"
    );

    let pre_fork_calls = calls.lock().unwrap().len();
    app.press("id:btn-confirm-fork")
        .expect("confirm fork button");

    let mut saw_fork_rpc = false;
    let mut saw_switched_mission = false;
    for _ in 0..50 {
        advance(&mut app, 80);
        let calls_guard = calls.lock().unwrap();
        for (m, p) in calls_guard.iter().skip(pre_fork_calls) {
            if m == "task.fork" && p["taskId"] == "task_cp_1" && p["checkpointId"] == "chk_turn_1" {
                saw_fork_rpc = true;
            }
            if saw_fork_rpc && m == "workstation.mission" && p["taskId"] == "task_fork_2" {
                saw_switched_mission = true;
            }
        }
        if saw_fork_rpc && saw_switched_mission {
            break;
        }
    }
    assert!(saw_fork_rpc, "task.fork RPC must be invoked");
    assert!(
        saw_switched_mission,
        "confirming fork modal must switch selected task to newly created forked task"
    );
}
