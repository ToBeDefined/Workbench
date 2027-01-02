use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use workstation_application::ports::TaskPatch;
use workstation_protocol::ArchiveFilter;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::{ServerHandle, start_server};
use workstation_server::types::CheckpointRecord;
use workstation_server::{ServerConfig, gitops, verify};

const FAKE_FORK_OMP_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os

args = sys.argv[1:]
cwd = "."
if "--cwd" in args:
    cwd = args[args.index("--cwd") + 1]

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

send({"type": "ready", "sessionId": "fake-fork-session"})

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        m = json.loads(raw)
    except Exception:
        continue
    t = m.get("type")
    mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "abort" or t == "steer":
        send({"type": "response", "id": mid, "success": True})
    elif t == "prompt":
        send({"type": "response", "id": mid, "success": True})
        msg = str(m.get("message", ""))
        with open(os.path.join(cwd, ".fork-received-prompt.txt"), "w") as f:
            f.write(msg)
        with open(os.path.join(cwd, "fork_output.txt"), "w") as f:
            f.write("fork-done\n")
        send({"type": "agent_start"})
        send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "forked turn done"}]}})
        send({"type": "prompt_result", "id": mid, "status": "completed", "sessionSettled": True})
"#;

async fn setup_server(tmp: &Path) -> (ServerHandle, PathBuf) {
    let home = tmp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let fake_omp = tmp.join("fake-omp.py");
    std::fs::write(&fake_omp, FAKE_FORK_OMP_PY).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_omp, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let sock = tmp.join("ws.sock");
    let cfg = ServerConfig {
        home: home.clone(),
        socket_path: sock.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let srv = start_server(cfg).await.unwrap();
    (srv, sock)
}

async fn init_git_repo(repo: &Path) {
    std::fs::create_dir_all(repo).unwrap();
    let (c, _, e) = gitops::run_git(repo, &["init"], 10_000).await;
    assert_eq!(c, 0, "git init failed: {e}");
    let _ = gitops::run_git(repo, &["config", "user.email", "test@example.com"], 10_000).await;
    let _ = gitops::run_git(repo, &["config", "user.name", "Test User"], 10_000).await;
    std::fs::write(repo.join("main.txt"), "base\n").unwrap();
    let _ = gitops::run_git(repo, &["add", "."], 10_000).await;
    let _ = gitops::run_git(repo, &["commit", "-m", "initial"], 10_000).await;
}

#[tokio::test]
async fn task_fork_creates_isolated_worktree_preserves_source_and_isolates_workflow_queries() {
    let tmp = tempfile::tempdir().unwrap();
    let (srv, sock) = setup_server(tmp.path()).await;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo).await;

    let rpc = RpcPipe::connect(&sock).await.unwrap();

    // Launch a task (autoStart: false so we control checkpoints deterministically)
    let launch_res = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "Implement feature with safe checkpoints",
                "title": "Source Task",
                "cwd": repo.to_string_lossy(),
                "isolationMode": "in-place",
                "autoStart": false,
                "verifyCommands": ["true"]
            }),
            15_000,
        )
        .await
        .unwrap();
    let src_id = launch_res["taskId"].as_str().unwrap().to_string();

    // Turn 1 state + checkpoint
    std::fs::write(repo.join("main.txt"), "turn-1-state\n").unwrap();
    std::fs::write(repo.join("turn1.txt"), "hello-t1\n").unwrap();
    let (cp1_tree_oid, cp1_ref) =
        gitops::create_checkpoint_snapshot(&repo, &srv.state.config.home, &src_id, "run_t1")
            .await
            .unwrap()
            .unwrap();
    let (cp1_hash, _) = verify::tree_hash_of(&repo).await;
    let cp1 = srv
        .state
        .store
        .repos
        .checkpoints
        .insert_checkpoint(CheckpointRecord {
            id: "cp_t1".into(),
            task_id: src_id.clone(),
            run_id: "run_t1".into(),
            attempt: 1,
            tree_oid: cp1_tree_oid,
            tree_hash: cp1_hash.clone(),
            ref_name: cp1_ref,
            created_at: 1000,
        })
        .await
        .unwrap();

    let r1 = srv
        .state
        .store
        .repos
        .tasks
        .insert_run("run_t1", &src_id, 1, "agent", "done")
        .await
        .unwrap();
    srv.state
        .store
        .repos
        .tasks
        .finish_run(
            &r1.id,
            "done",
            Some(0),
            "turn 1 done",
            &cp1_hash,
            "",
            Some("passed".into()),
            0.0,
            0,
        )
        .await
        .unwrap();

    // Turn 2 mutations in source repo (must stay untouched after fork!)
    std::fs::write(repo.join("main.txt"), "turn-2-risky-state\n").unwrap();
    std::fs::write(repo.join("turn2_only.txt"), "risky\n").unwrap();
    std::fs::remove_file(repo.join("turn1.txt")).unwrap();
    let r2 = srv
        .state
        .store
        .repos
        .tasks
        .insert_run("run_t2", &src_id, 2, "agent", "done")
        .await
        .unwrap();
    srv.state
        .store
        .repos
        .tasks
        .finish_run(
            &r2.id,
            "done",
            Some(0),
            "turn 2 risky summary",
            "th2",
            "",
            Some("failed".into()),
            0.0,
            0,
        )
        .await
        .unwrap();

    // Mark source task as running to ensure task.fork never interrupts or alters source status
    srv.state
        .store
        .transition_task_status_with_patch(
            &src_id,
            workstation_domain::TaskStatus::Running,
            TaskPatch {
                attempt: Some(2),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();

    // Call task.fork without prompt (creates idle forked task in isolated worktree)
    let fork_res = rpc
        .request(
            "task.fork",
            json!({
                "taskId": src_id,
                "checkpointId": cp1.id,
                "title": "Alternative Fix",
                "driverKind": "claude-code-acp"
            }),
            15_000,
        )
        .await
        .unwrap();

    assert_eq!(fork_res["ok"], true);
    assert_eq!(fork_res["forkedFromTaskId"], src_id);
    assert_eq!(fork_res["forkedFromCheckpointId"], cp1.id);
    assert_eq!(fork_res["started"], false);
    let wt_path = PathBuf::from(fork_res["worktreePath"].as_str().unwrap());
    let forked_task = &fork_res["task"];
    let forked_id = forked_task["id"].as_str().unwrap().to_string();
    assert_ne!(forked_id, src_id);
    assert_eq!(forked_task["title"], "Alternative Fix");
    assert_eq!(forked_task["isolationMode"], "worktree");
    assert_eq!(forked_task["driverKind"], "claude-code-acp");
    assert_eq!(
        forked_task["effectiveCwd"],
        wt_path.to_string_lossy().as_ref()
    );
    assert_eq!(forked_task["forkedFromTaskId"], src_id);
    assert_eq!(forked_task["forkedFromCheckpointId"], cp1.id);
    assert!(
        forked_task["parentTaskId"].is_null(),
        "forked task must NOT overload parent_task_id"
    );

    // Verify forked worktree matches cp1 tree_oid exactly
    assert_eq!(
        std::fs::read_to_string(wt_path.join("main.txt")).unwrap(),
        "turn-1-state\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt_path.join("turn1.txt")).unwrap(),
        "hello-t1\n"
    );
    assert!(!wt_path.join("turn2_only.txt").exists());
    let (wt_hash, _) = verify::tree_hash_of(&wt_path).await;
    assert_eq!(
        wt_hash, cp1_hash,
        "forked worktree hash must match checkpoint"
    );

    // Verify source repo & source task status remain completely untouched
    assert_eq!(
        std::fs::read_to_string(repo.join("main.txt")).unwrap(),
        "turn-2-risky-state\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("turn2_only.txt")).unwrap(),
        "risky\n"
    );
    assert!(!repo.join("turn1.txt").exists());
    let src_after = srv
        .state
        .store
        .repos
        .tasks
        .get_task(&src_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(src_after.status, "running");

    // Verify isolation from workflow parent_task_id queries
    let child_gates = srv
        .state
        .store
        .repos
        .workflows
        .list_child_open_gates(&src_id)
        .await
        .unwrap_or_default();
    assert!(child_gates.is_empty());
    let child_spent = srv
        .state
        .store
        .repos
        .workflows
        .sum_child_spent(&src_id)
        .await
        .unwrap_or(0.0);
    assert_eq!(child_spent, 0.0);

    // Verify task_forked event was recorded
    let ev_res = rpc
        .request(
            "context.events",
            json!({ "taskId": forked_id, "limit": 50 }),
            15_000,
        )
        .await
        .unwrap();
    let events = ev_res["events"].as_array().unwrap();
    assert!(
        events.iter().any(|e| e["type"] == "task_forked"
            && e["payload"]["forkedFromTaskId"] == src_id
            && e["payload"]["forkedFromCheckpointId"] == cp1.id),
        "must emit task_forked event; got: {events:?}"
    );

    // Verify forked task with prompt starts immediately and receives checkpoint-bounded capsule
    let fork_with_prompt = rpc
        .request(
            "task.fork",
            json!({
                "taskId": src_id,
                "checkpointId": cp1.id,
                "prompt": "Try alternative approach B"
            }),
            15_000,
        )
        .await
        .unwrap();
    assert_eq!(fork_with_prompt["started"], true);
    let wt2_path = PathBuf::from(fork_with_prompt["worktreePath"].as_str().unwrap());
    let prompt_file = wt2_path.join(".fork-received-prompt.txt");
    for _ in 0..80 {
        if prompt_file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        prompt_file.exists(),
        "forked turn should execute with prompt"
    );
    let sent_prompt = std::fs::read_to_string(&prompt_file).unwrap();
    assert!(sent_prompt.contains("Try alternative approach B"));
    assert!(sent_prompt.contains("turn 1 done"));
    assert!(
        !sent_prompt.contains("turn 2 risky summary"),
        "capsule must be bounded to checkpoint attempt"
    );

    srv.shutdown().await;
}

#[tokio::test]
async fn task_fork_rejects_non_git_repo_and_mismatched_checkpoint_and_rolls_back_on_error() {
    let tmp = tempfile::tempdir().unwrap();
    let (srv, sock) = setup_server(tmp.path()).await;
    let plain_dir = tmp.path().join("plain");
    std::fs::create_dir_all(&plain_dir).unwrap();
    let repo = tmp.path().join("repo");
    init_git_repo(&repo).await;

    let rpc = RpcPipe::connect(&sock).await.unwrap();

    // Non-git task
    let plain_launch = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "Non-git task",
                "cwd": plain_dir.to_string_lossy(),
                "isolationMode": "in-place",
                "autoStart": false
            }),
            15_000,
        )
        .await
        .unwrap();
    let plain_id = plain_launch["taskId"].as_str().unwrap().to_string();
    let plain_cp = srv
        .state
        .store
        .repos
        .checkpoints
        .insert_checkpoint(CheckpointRecord {
            id: "cp_plain".into(),
            task_id: plain_id.clone(),
            run_id: "r1".into(),
            attempt: 1,
            tree_oid: "deadbeef".into(),
            tree_hash: "hash1".into(),
            ref_name: "refs/test/1".into(),
            created_at: 1000,
        })
        .await
        .unwrap();

    let err = rpc
        .request(
            "task.fork",
            json!({ "taskId": plain_id, "checkpointId": plain_cp.id }),
            15_000,
        )
        .await
        .expect_err("non-git workspace must fail");
    assert_eq!(err.reason_code.as_deref(), Some("not_git_repo"));

    // Git task with mismatched checkpoint from plain_id
    let git_launch = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "Git task",
                "cwd": repo.to_string_lossy(),
                "isolationMode": "in-place",
                "autoStart": false
            }),
            15_000,
        )
        .await
        .unwrap();
    let git_id = git_launch["taskId"].as_str().unwrap().to_string();

    let err = rpc
        .request(
            "task.fork",
            json!({ "taskId": git_id, "checkpointId": plain_cp.id }),
            15_000,
        )
        .await
        .expect_err("mismatched checkpoint must fail");
    assert_eq!(err.reason_code.as_deref(), Some("checkpoint_task_mismatch"));

    // Git task with bogus tree_oid -> must roll back both task record and worktree directory
    let bad_cp = srv
        .state
        .store
        .repos
        .checkpoints
        .insert_checkpoint(CheckpointRecord {
            id: "cp_bad".into(),
            task_id: git_id.clone(),
            run_id: "r_bad".into(),
            attempt: 1,
            tree_oid: "0000000000000000000000000000000000000000".into(),
            tree_hash: "badhash".into(),
            ref_name: "refs/test/bad".into(),
            created_at: 1000,
        })
        .await
        .unwrap();
    let tasks_before = srv
        .state
        .store
        .repos
        .tasks
        .list_tasks(None, ArchiveFilter::ActiveOnly, 50, None, None)
        .await
        .unwrap()
        .len();
    let err = rpc
        .request(
            "task.fork",
            json!({ "taskId": git_id, "checkpointId": bad_cp.id }),
            15_000,
        )
        .await
        .expect_err("bad tree_oid must fail and roll back");
    assert_eq!(err.code, "NOT_FOUND");
    let tasks_after = srv
        .state
        .store
        .repos
        .tasks
        .list_tasks(None, ArchiveFilter::ActiveOnly, 50, None, None)
        .await
        .unwrap()
        .len();
    assert_eq!(
        tasks_after, tasks_before,
        "failed fork must roll back newly created task record"
    );
    let wt_root = srv.state.config.home.join("worktrees");
    if wt_root.exists() {
        let entries: Vec<_> = std::fs::read_dir(&wt_root).unwrap().flatten().collect();
        assert!(
            entries.is_empty(),
            "failed fork must clean up temporary worktree directory"
        );
    }

    srv.shutdown().await;
}
