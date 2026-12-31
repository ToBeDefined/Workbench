use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::start_server;

fn git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init"]);
    git(dir, &["config", "user.email", "test@workstation.local"]);
    git(dir, &["config", "user.name", "Workstation Test"]);
    std::fs::write(
        dir.join("tracked.rs"),
        "fn main() {\n    println!(\"v1\");\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("protected.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::create_dir_all(dir.join("guard_dir")).unwrap();
    std::fs::write(dir.join("guard_dir/check.txt"), "baseline\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", "initial"]);
}

#[tokio::test]
async fn repo_diff_untracked_full_patch_and_stage_unstage_discard_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    // Modify tracked file + add untracked normal, empty, and >2000-line files
    std::fs::write(
        repo.join("tracked.rs"),
        "fn main() {\n    println!(\"v2\");\n}\n",
    )
    .unwrap();
    std::fs::write(repo.join("notes.txt"), "line 1\nline 2\nline 3\n").unwrap();
    std::fs::write(repo.join("empty.txt"), "").unwrap();
    let big_content = (1..=2100).map(|i| format!("row {i}\n")).collect::<String>();
    std::fs::write(repo.join("large.txt"), big_content).unwrap();

    let sock =
        std::env::temp_dir().join(format!("workstation-diff-ops-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();
    let cwd_s = repo.to_string_lossy().to_string();

    // 1. repo.diff returns staged/unstaged flags and full-patch hunks for untracked files
    let diff = rpc
        .request("repo.diff", json!({ "cwd": cwd_s }), 10_000)
        .await
        .unwrap();
    let files = diff["files"].as_array().unwrap();
    let tracked = files.iter().find(|f| f["path"] == "tracked.rs").unwrap();
    assert_eq!(tracked["staged"], false);
    assert_eq!(tracked["unstaged"], true);

    let notes = files.iter().find(|f| f["path"] == "notes.txt").unwrap();
    assert_eq!(notes["status"], "added");
    assert_eq!(notes["staged"], false);
    assert_eq!(notes["unstaged"], true);

    let patch = diff["patch"].as_str().unwrap();
    assert!(
        patch.contains("diff --git a/notes.txt b/notes.txt")
            && patch.contains("@@ -0,0 +1,3 @@")
            && patch.contains("+line 1\n+line 2\n+line 3\n"),
        "untracked file must emit valid unified diff hunk and + lines: {patch}"
    );
    assert!(
        !patch.contains("@@ -0,0 +1,0 @@"),
        "empty untracked file must not emit bogus 0-line hunk"
    );
    assert!(
        patch.contains("diff --git a/large.txt b/large.txt")
            && patch.contains("@@ -0,0 +1,2000 @@"),
        "large untracked file must respect 2000-line cap"
    );

    // 2. Stage tracked.rs -> staged=true, unstaged=false
    let st_res = rpc
        .request(
            "repo.stage",
            json!({ "cwd": cwd_s, "path": "tracked.rs" }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(st_res["ok"], true);
    let diff2 = rpc
        .request("repo.diff", json!({ "cwd": cwd_s }), 10_000)
        .await
        .unwrap();
    let tracked2 = diff2["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "tracked.rs")
        .unwrap();
    assert_eq!(tracked2["staged"], true);
    assert_eq!(tracked2["unstaged"], false);

    // 3. Unstage tracked.rs -> staged=false, unstaged=true
    let un_res = rpc
        .request(
            "repo.unstage",
            json!({ "cwd": cwd_s, "path": "tracked.rs" }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(un_res["ok"], true);
    let diff3 = rpc
        .request("repo.diff", json!({ "cwd": cwd_s }), 10_000)
        .await
        .unwrap();
    let tracked3 = diff3["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "tracked.rs")
        .unwrap();
    assert_eq!(tracked3["staged"], false);
    assert_eq!(tracked3["unstaged"], true);

    // 4. Discard tracked.rs -> restores HEAD content
    let disc_tracked = rpc
        .request(
            "repo.discard",
            json!({ "cwd": cwd_s, "path": "tracked.rs" }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(disc_tracked["mode"], "restored_head");
    assert_eq!(
        std::fs::read_to_string(repo.join("tracked.rs")).unwrap(),
        "fn main() {\n    println!(\"v1\");\n}\n"
    );

    // 5. Discard untracked notes.txt -> deletes file
    let disc_untracked = rpc
        .request(
            "repo.discard",
            json!({ "cwd": cwd_s, "path": "notes.txt" }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(disc_untracked["mode"], "deleted_untracked");
    assert!(!repo.join("notes.txt").exists());

    // 6. Stage then discard newly added empty.txt -> unstaged & deleted
    rpc.request(
        "repo.stage",
        json!({ "cwd": cwd_s, "path": "empty.txt" }),
        10_000,
    )
    .await
    .unwrap();
    rpc.request(
        "repo.discard",
        json!({ "cwd": cwd_s, "path": "empty.txt" }),
        10_000,
    )
    .await
    .unwrap();
    assert!(!repo.join("empty.txt").exists());

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test]
async fn repo_write_security_rejects_traversal_git_dir_protected_paths_and_missing_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    std::fs::write(repo.join("protected.sh"), "#!/bin/sh\necho tampered\n").unwrap();
    std::fs::write(repo.join("guard_dir/check.txt"), "tampered\n").unwrap();

    let sock =
        std::env::temp_dir().join(format!("workstation-diff-sec-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();
    let cwd_s = repo.to_string_lossy().to_string();

    // Launch a paused/non-autostart task with protectedPaths
    let launched = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "test protected discard",
                "cwd": cwd_s,
                "isolationMode": "in-place",
                "protectedPaths": ["protected.sh", "guard_dir"],
                "autoStart": false
            }),
            10_000,
        )
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();

    // Protected paths must be blocked on repo.discard
    let err_prot = rpc
        .request(
            "repo.discard",
            json!({ "taskId": tid, "path": "protected.sh" }),
            10_000,
        )
        .await
        .expect_err("discarding protected.sh must be forbidden");
    assert_eq!(
        err_prot.code, "POLICY_DENIED",
        "expected POLICY_DENIED for protected.sh, got: {:?}",
        err_prot
    );
    assert_eq!(err_prot.reason_code.as_deref(), Some("protected_path"));
    assert_eq!(
        std::fs::read_to_string(repo.join("protected.sh")).unwrap(),
        "#!/bin/sh\necho tampered\n"
    );

    let err_dir = rpc
        .request(
            "repo.discard",
            json!({ "taskId": tid, "path": "guard_dir/check.txt" }),
            10_000,
        )
        .await
        .expect_err("discarding file inside protected dir must be forbidden");
    assert_eq!(
        err_dir.code, "POLICY_DENIED",
        "expected POLICY_DENIED for guard_dir/check.txt, got: {:?}",
        err_dir
    );
    assert_eq!(err_dir.reason_code.as_deref(), Some("protected_path"));

    // Path traversal & .git access must be rejected across stage/unstage/discard
    for method in ["repo.stage", "repo.unstage", "repo.discard"] {
        for bad in ["../outside.txt", ".git/config", ".git/HEAD", "/etc/passwd"] {
            let err = rpc
                .request(method, json!({ "taskId": tid, "path": bad }), 10_000)
                .await
                .expect_err(&format!("{method} must reject {bad}"));
            assert_eq!(
                err.code, "POLICY_DENIED",
                "{method}({bad}) expected POLICY_DENIED, got: {:?}",
                err
            );
            assert_eq!(err.reason_code.as_deref(), Some("path_traversal"));
        }
    }

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test]
async fn gitlab_get_mr_diff_returns_concatenated_patch_and_summary() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let _ = s.read(&mut buf).await;
                let body = json!([
                    {
                        "old_path": "src/a.rs",
                        "new_path": "src/a.rs",
                        "new_file": false,
                        "deleted_file": false,
                        "diff": "@@ -1,2 +1,2 @@\n fn a() {}\n-let x = 1;\n+let x = 2;\n"
                    },
                    {
                        "old_path": "src/b.rs",
                        "new_path": "src/b.rs",
                        "new_file": true,
                        "deleted_file": false,
                        "diff": "@@ -0,0 +1,2 @@\n+pub fn b() {}\n+pub fn c() {}\n"
                    }
                ])
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let sock =
        std::env::temp_dir().join(format!("workstation-gl-patch-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();
    rpc.request(
        "gitlab.setConfig",
        json!({ "baseUrl": format!("http://127.0.0.1:{}", port), "token": "tok-123" }),
        5_000,
    )
    .await
    .unwrap();

    let diff: Value = rpc
        .request(
            "gitlab.getMrDiff",
            json!({ "projectId": "99", "iid": 12 }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(diff["count"], 2);
    let patch = diff["patch"].as_str().unwrap();
    assert!(
        patch.contains("diff --git a/src/a.rs b/src/a.rs")
            && patch.contains("-let x = 1;\n+let x = 2;")
            && patch.contains("diff --git a/src/b.rs b/src/b.rs")
            && patch.contains("+pub fn b() {}"),
        "concatenated MR patch missing expected headers/hunks: {patch}"
    );
    assert_eq!(diff["summary"]["files"], 2);
    assert_eq!(diff["summary"]["additions"], 3);
    assert_eq!(diff["summary"]["deletions"], 1);

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}
