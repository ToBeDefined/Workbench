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

#[tokio::test]
async fn repo_branch_info_commit_and_push_detached_worktree_and_guardrails() {
    let tmp = tempfile::tempdir().unwrap();
    let bare_remote = tmp.path().join("remote.git");
    std::fs::create_dir_all(&bare_remote).unwrap();
    git(&bare_remote, &["init", "--bare", "-b", "main"]);

    let repo = tmp.path().join("repo");
    init_repo(&repo);
    git(&repo, &["branch", "-M", "main"]);
    git(
        &repo,
        &["remote", "add", "origin", bare_remote.to_str().unwrap()],
    );
    git(&repo, &["push", "-u", "origin", "main"]);

    // Create a detached worktree simulating an isolated agent workspace
    let wt = tmp.path().join("wt_detached");
    git(
        &repo,
        &["worktree", "add", "--detach", wt.to_str().unwrap(), "HEAD"],
    );
    std::fs::write(
        wt.join("tracked.rs"),
        "fn main() {\n    println!(\"v2-from-worktree\");\n}\n",
    )
    .unwrap();
    std::fs::write(wt.join("new_feature.rs"), "pub fn feat() -> i32 { 42 }\n").unwrap();

    let sock = std::env::temp_dir().join(format!(
        "workstation-git-deliver-{}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();
    let wt_s = wt.to_string_lossy().to_string();

    // 1. repo.branchInfo detects detached HEAD, default target branch, dirty count, suggested branch
    let info = rpc
        .request("repo.branchInfo", json!({ "cwd": wt_s }), 10_000)
        .await
        .unwrap();
    assert_eq!(info["isGitRepo"], true);
    assert_eq!(info["detached"], true);
    assert!(info["branch"].is_null());
    assert_eq!(info["defaultTargetBranch"], "main");
    assert_eq!(info["dirtyCount"], 2);
    assert!(
        info["suggestedBranch"]
            .as_str()
            .unwrap_or("")
            .starts_with("workstation/")
    );

    // 2. Guardrails on repo.commit: reject empty message, detached without branch, invalid ref, path escape
    let err_empty = rpc
        .request(
            "repo.commit",
            json!({ "cwd": wt_s, "message": "   ", "branch": "feat/wt-deliver" }),
            10_000,
        )
        .await
        .expect_err("empty commit message must fail");
    assert_eq!(
        err_empty.reason_code.as_deref(),
        Some("empty_commit_message")
    );

    let err_no_branch = rpc
        .request(
            "repo.commit",
            json!({ "cwd": wt_s, "message": "feat: detached" }),
            10_000,
        )
        .await
        .expect_err("detached commit without branch must fail");
    assert_eq!(
        err_no_branch.reason_code.as_deref(),
        Some("detached_head_branch_required")
    );

    let err_flag_branch = rpc
        .request(
            "repo.commit",
            json!({ "cwd": wt_s, "message": "feat: bad ref", "branch": "--orphan" }),
            10_000,
        )
        .await
        .expect_err("flag-like branch must be rejected");
    assert_eq!(
        err_flag_branch.reason_code.as_deref(),
        Some("invalid_branch_name")
    );

    let err_escape = rpc
        .request(
            "repo.commit",
            json!({
                "cwd": wt_s,
                "message": "feat: escape",
                "branch": "feat/wt-deliver",
                "paths": ["../outside.txt"]
            }),
            10_000,
        )
        .await
        .expect_err("path escape in commit paths must fail");
    assert_eq!(err_escape.code, "POLICY_DENIED");
    assert_eq!(err_escape.reason_code.as_deref(), Some("path_traversal"));

    // 3. Valid repo.commit on detached worktree creates named branch and commits cleanly
    let commit_res = rpc
        .request(
            "repo.commit",
            json!({
                "cwd": wt_s,
                "message": "feat: deliver worktree changes",
                "branch": "feat/wt-deliver"
            }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(commit_res["ok"], true);
    assert_eq!(commit_res["branch"], "feat/wt-deliver");
    assert_eq!(commit_res["createdBranch"], true);
    assert_eq!(commit_res["committedFiles"], 2);
    assert!(!commit_res["commitSha"].as_str().unwrap().is_empty());
    // Ensure no Workstation internal metadata files were written into the worktree
    assert!(!wt.join(".workstation").exists());
    assert!(!wt.join(".workbench").exists());

    // 4. Guardrails on repo.push: reject force, forceWithLease, protected branch main
    let err_force = rpc
        .request("repo.push", json!({ "cwd": wt_s, "force": true }), 10_000)
        .await
        .expect_err("force push must be denied");
    assert_eq!(err_force.code, "POLICY_DENIED");
    assert_eq!(
        err_force.reason_code.as_deref(),
        Some("force_push_forbidden")
    );

    let err_fwl = rpc
        .request(
            "repo.push",
            json!({ "cwd": wt_s, "forceWithLease": true }),
            10_000,
        )
        .await
        .expect_err("force-with-lease must be denied");
    assert_eq!(err_fwl.code, "POLICY_DENIED");
    assert_eq!(err_fwl.reason_code.as_deref(), Some("force_push_forbidden"));

    let err_prot = rpc
        .request(
            "repo.push",
            json!({ "cwd": wt_s, "branch": "main" }),
            10_000,
        )
        .await
        .expect_err("direct push to protected main branch must be denied");
    assert_eq!(err_prot.code, "POLICY_DENIED");
    assert_eq!(err_prot.reason_code.as_deref(), Some("protected_branch"));

    // 5. Normal repo.push succeeds with -u origin feat/wt-deliver
    let push_res = rpc
        .request("repo.push", json!({ "cwd": wt_s }), 15_000)
        .await
        .unwrap();
    assert_eq!(push_res["ok"], true);
    assert_eq!(push_res["branch"], "feat/wt-deliver");
    assert_eq!(push_res["upstream"], "origin/feat/wt-deliver");

    // 6. Simulate non-fast-forward rejection by advancing remote branch from another clone
    let other = tmp.path().join("other_clone");
    git(
        tmp.path(),
        &[
            "clone",
            "-b",
            "feat/wt-deliver",
            bare_remote.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["config", "user.email", "other@workstation.local"]);
    git(&other, &["config", "user.name", "Other User"]);
    std::fs::write(other.join("other.txt"), "remote advance\n").unwrap();
    git(&other, &["add", "other.txt"]);
    git(&other, &["commit", "-m", "remote commit"]);
    git(&other, &["push", "origin", "feat/wt-deliver"]);

    // Make a divergent local commit in wt and try repo.push -> must return structured non_fast_forward
    std::fs::write(wt.join("local_diverge.txt"), "local advance\n").unwrap();
    rpc.request(
        "repo.commit",
        json!({ "cwd": wt_s, "message": "local divergent commit" }),
        10_000,
    )
    .await
    .unwrap();
    let err_nff = rpc
        .request("repo.push", json!({ "cwd": wt_s }), 15_000)
        .await
        .expect_err("non-fast-forward push must fail safely");
    assert_eq!(err_nff.code, "PUSH_REJECTED");
    assert_eq!(err_nff.reason_code.as_deref(), Some("non_fast_forward"));

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test]
async fn github_create_draft_pr_enforces_draft_only_and_handles_gh_cli_responses() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("gh_repo");
    init_repo(&repo);
    git(&repo, &["branch", "-M", "main"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/ToBeDefined/Workstation.git",
        ],
    );
    git(&repo, &["checkout", "-b", "feat/unified-pr"]);

    let args_log = tmp.path().join("gh_args.log");
    let mock_gh = tmp.path().join("mock-gh");
    let script = format!(
        "#!/bin/sh\n\
printf '%s\\n' \"$@\" > \"{}\"\n\
if [ \"$WORKSTATION_MOCK_GH_MODE\" = \"unauth\" ]; then\n\
  echo \"You are not logged into any GitHub hosts. Run gh auth login to authenticate.\" >&2\n\
  exit 4\n\
fi\n\
echo \"https://github.com/ToBeDefined/Workstation/pull/88\"\n",
        args_log.display()
    );
    std::fs::write(&mock_gh, script).unwrap();
    std::fs::set_permissions(&mock_gh, std::fs::Permissions::from_mode(0o755)).unwrap();

    let sock = std::env::temp_dir().join(format!("workstation-gh-pr-{}.sock", std::process::id()));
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

    // 1. Verify repo.branchInfo detects GitHub provider and slug
    let info = rpc
        .request("repo.branchInfo", json!({ "cwd": cwd_s }), 10_000)
        .await
        .unwrap();
    assert_eq!(info["provider"], "github");
    assert_eq!(info["repoSlug"], "ToBeDefined/Workstation");
    assert_eq!(info["branch"], "feat/unified-pr");
    assert_eq!(info["detached"], false);

    // 2. Draft-only and no-auto-merge policy guardrails
    let err_non_draft = rpc
        .request(
            "github.createDraftPr",
            json!({
                "cwd": cwd_s,
                "sourceBranch": "feat/unified-pr",
                "targetBranch": "main",
                "title": "Ready PR",
                "draft": false
            }),
            10_000,
        )
        .await
        .expect_err("draft=false must be rejected");
    assert_eq!(err_non_draft.code, "POLICY_DENIED");
    assert_eq!(
        err_non_draft.reason_code.as_deref(),
        Some("draft_only_policy")
    );

    let err_auto_merge = rpc
        .request(
            "github.createDraftPr",
            json!({
                "cwd": cwd_s,
                "sourceBranch": "feat/unified-pr",
                "targetBranch": "main",
                "title": "Auto merge PR",
                "autoMerge": true
            }),
            10_000,
        )
        .await
        .expect_err("autoMerge=true must be rejected");
    assert_eq!(err_auto_merge.code, "POLICY_DENIED");
    assert_eq!(
        err_auto_merge.reason_code.as_deref(),
        Some("auto_merge_forbidden")
    );

    // 3. Successful Draft PR creation with mock gh CLI
    unsafe {
        std::env::set_var("WORKSTATION_GH_BIN", &mock_gh);
        std::env::remove_var("WORKSTATION_MOCK_GH_MODE");
    }
    let pr = rpc
        .request(
            "github.createDraftPr",
            json!({
                "cwd": cwd_s,
                "sourceBranch": "feat/unified-pr",
                "targetBranch": "main",
                "title": "Draft: Unified delivery flow",
                "body": "Automated verification passed."
            }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(pr["draft"], true);
    assert_eq!(pr["number"], 88);
    assert_eq!(
        pr["url"],
        "https://github.com/ToBeDefined/Workstation/pull/88"
    );
    let recorded_args = std::fs::read_to_string(&args_log).unwrap();
    assert!(
        recorded_args.contains("--draft")
            && recorded_args.contains("--base\nmain")
            && recorded_args.contains("--head\nfeat/unified-pr")
            && recorded_args.contains("--title\nDraft: Unified delivery flow"),
        "unexpected gh args: {recorded_args}"
    );

    // 4. Unauthenticated gh CLI returns clear error naming `gh auth login`
    unsafe {
        std::env::set_var("WORKSTATION_MOCK_GH_MODE", "unauth");
    }
    let err_auth = rpc
        .request(
            "github.createDraftPr",
            json!({
                "cwd": cwd_s,
                "sourceBranch": "feat/unified-pr",
                "targetBranch": "main",
                "title": "Draft: Unauth test"
            }),
            10_000,
        )
        .await
        .expect_err("unauthenticated gh must fail");
    assert_eq!(err_auth.code, "GH_AUTH_REQUIRED");
    assert!(
        err_auth.message.contains("gh auth login"),
        "error must mention gh auth login: {}",
        err_auth.message
    );

    // 5. Missing gh binary returns clear error naming `gh auth login`
    unsafe {
        std::env::set_var("WORKSTATION_GH_BIN", "/nonexistent/workstation-missing-gh");
        std::env::remove_var("WORKSTATION_MOCK_GH_MODE");
    }
    let err_missing = rpc
        .request(
            "github.createDraftPr",
            json!({
                "cwd": cwd_s,
                "sourceBranch": "feat/unified-pr",
                "targetBranch": "main",
                "title": "Draft: Missing gh test"
            }),
            10_000,
        )
        .await
        .expect_err("missing gh binary must fail");
    assert_eq!(err_missing.code, "GH_CLI_UNAVAILABLE");
    assert!(
        err_missing.message.contains("gh auth login"),
        "error must mention gh auth login: {}",
        err_missing.message
    );

    unsafe {
        std::env::remove_var("WORKSTATION_GH_BIN");
    }

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test]
async fn repo_hunk_stage_unstage_discard_and_security_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    // Create a multi-hunk file with 20 lines so two edits produce two distinct hunks.
    let mut base_lines: Vec<String> = (1..=20).map(|i| format!("line {i}")).collect();
    std::fs::write(
        repo.join("multi.rs"),
        format!("{}\n", base_lines.join("\n")),
    )
    .unwrap();
    git(&repo, &["add", "multi.rs"]);
    git(&repo, &["commit", "-m", "add multi.rs"]);

    // Edit line 2 (hunk 1) and line 19 (hunk 2) in working tree.
    base_lines[1] = "line 2 modified".to_string();
    base_lines[18] = "line 19 modified".to_string();
    std::fs::write(
        repo.join("multi.rs"),
        format!("{}\n", base_lines.join("\n")),
    )
    .unwrap();

    // Also modify protected.sh for protected-path hunk discard test.
    std::fs::write(repo.join("protected.sh"), "#!/bin/sh\necho changed\n").unwrap();

    let sock =
        std::env::temp_dir().join(format!("workstation-hunk-ops-{}.sock", std::process::id()));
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

    let hunk1_patch = "\
diff --git a/multi.rs b/multi.rs
--- a/multi.rs
+++ b/multi.rs
@@ -1,3 +1,3 @@
 line 1
-line 2
+line 2 modified
 line 3
";

    let hunk2_patch = "\
diff --git a/multi.rs b/multi.rs
--- a/multi.rs
+++ b/multi.rs
@@ -18,3 +18,3 @@
 line 18
-line 19
+line 19 modified
 line 20
";

    // 1. Stage only hunk 1 -> staged=true, unstaged=true; index has hunk 1 only.
    let stage_res = rpc
        .request(
            "repo.stageHunk",
            json!({ "cwd": cwd_s, "path": "multi.rs", "patch": hunk1_patch }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(stage_res["ok"], true);
    assert_eq!(stage_res["action"], "stageHunk");

    let diff_after_stage = rpc
        .request("repo.diff", json!({ "cwd": cwd_s }), 10_000)
        .await
        .unwrap();
    let multi_entry = diff_after_stage["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "multi.rs")
        .unwrap();
    assert_eq!(multi_entry["staged"], true);
    assert_eq!(multi_entry["unstaged"], true);

    let staged_diff = Command::new("git")
        .args(["-C", &cwd_s, "diff", "--cached", "--", "multi.rs"])
        .output()
        .unwrap();
    let staged_txt = String::from_utf8_lossy(&staged_diff.stdout);
    assert!(staged_txt.contains("+line 2 modified"));
    assert!(!staged_txt.contains("+line 19 modified"));

    // 2. Unstage hunk 1 -> staged=false, unstaged=true; working tree keeps both edits.
    let unstage_res = rpc
        .request(
            "repo.unstageHunk",
            json!({ "cwd": cwd_s, "path": "multi.rs", "patch": hunk1_patch }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(unstage_res["ok"], true);
    assert_eq!(unstage_res["action"], "unstageHunk");

    let diff_after_unstage = rpc
        .request("repo.diff", json!({ "cwd": cwd_s }), 10_000)
        .await
        .unwrap();
    let multi_entry2 = diff_after_unstage["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "multi.rs")
        .unwrap();
    assert_eq!(multi_entry2["staged"], false);
    assert_eq!(multi_entry2["unstaged"], true);
    let wt_after_unstage = std::fs::read_to_string(repo.join("multi.rs")).unwrap();
    assert!(wt_after_unstage.contains("line 2 modified"));
    assert!(wt_after_unstage.contains("line 19 modified"));

    // 3. Stage hunk 1 again, then discard hunk 2 -> working tree keeps hunk 1 and reverts hunk 2.
    rpc.request(
        "repo.stageHunk",
        json!({ "cwd": cwd_s, "path": "multi.rs", "patch": hunk1_patch }),
        10_000,
    )
    .await
    .unwrap();
    let discard_res = rpc
        .request(
            "repo.discardHunk",
            json!({ "cwd": cwd_s, "path": "multi.rs", "patch": hunk2_patch }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(discard_res["ok"], true);
    assert_eq!(discard_res["action"], "discardHunk");

    let wt_after_discard = std::fs::read_to_string(repo.join("multi.rs")).unwrap();
    assert!(wt_after_discard.contains("line 2 modified"));
    assert!(wt_after_discard.contains("line 19\n"));
    assert!(!wt_after_discard.contains("line 19 modified"));

    // 4. Stale patch rejection -> WORKSPACE_ERROR from git apply --check.
    let stale_err = rpc
        .request(
            "repo.discardHunk",
            json!({ "cwd": cwd_s, "path": "multi.rs", "patch": hunk2_patch }),
            10_000,
        )
        .await
        .expect_err("applying already-reverted hunk must fail as stale");
    assert_eq!(stale_err.code, "WORKSPACE_ERROR");

    // 5. Protected-path denial on repo.discardHunk -> POLICY_DENIED / protected_path.
    let launched = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "test protected hunk discard",
                "cwd": cwd_s,
                "isolationMode": "in-place",
                "protectedPaths": ["protected.sh"],
                "autoStart": false
            }),
            10_000,
        )
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();
    let protected_patch = "\
diff --git a/protected.sh b/protected.sh
--- a/protected.sh
+++ b/protected.sh
@@ -1,2 +1,2 @@
 #!/bin/sh
-exit 0
+echo changed
";
    let err_prot = rpc
        .request(
            "repo.discardHunk",
            json!({ "taskId": tid, "path": "protected.sh", "patch": protected_patch }),
            10_000,
        )
        .await
        .expect_err("discarding hunk in protected.sh must be forbidden");
    assert_eq!(err_prot.code, "POLICY_DENIED");
    assert_eq!(err_prot.reason_code.as_deref(), Some("protected_path"));
    assert_eq!(
        std::fs::read_to_string(repo.join("protected.sh")).unwrap(),
        "#!/bin/sh\necho changed\n"
    );

    // 6. Reject multi-file patch, path traversal header, and binary patch.
    let multi_file_patch = format!("{hunk1_patch}{protected_patch}");
    let err_multi = rpc
        .request(
            "repo.stageHunk",
            json!({ "cwd": cwd_s, "path": "multi.rs", "patch": multi_file_patch }),
            10_000,
        )
        .await
        .expect_err("multi-file patch must be rejected");
    assert_eq!(err_multi.code, "INVALID_INPUT");

    let traversal_patch = "\
diff --git a/../escape.rs b/../escape.rs
--- a/../escape.rs
+++ b/../escape.rs
@@ -1 +1 @@
-a
+b
";
    let err_trav = rpc
        .request(
            "repo.stageHunk",
            json!({ "cwd": cwd_s, "path": "multi.rs", "patch": traversal_patch }),
            10_000,
        )
        .await
        .expect_err("path traversal patch header must be rejected");
    assert_eq!(err_trav.code, "POLICY_DENIED");
    assert_eq!(err_trav.reason_code.as_deref(), Some("path_traversal"));

    let binary_patch = "\
diff --git a/multi.rs b/multi.rs
GIT binary patch
literal 4
LcmZQzU|<0R00031
";
    let err_bin = rpc
        .request(
            "repo.stageHunk",
            json!({ "cwd": cwd_s, "path": "multi.rs", "patch": binary_patch }),
            10_000,
        )
        .await
        .expect_err("binary patch must be rejected");
    assert_eq!(err_bin.code, "INVALID_INPUT");

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test]
async fn repo_diff_summary_and_patch_modes_and_diff_file_rpc() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_repo(&repo);

    // 1) Modified tracked file (+2 -1)
    std::fs::write(
        repo.join("tracked.rs"),
        "fn main() {\n    println!(\"v2\");\n    println!(\"extra\");\n}\n",
    )
    .unwrap();
    // 2) Renamed tracked file (+1 -0)
    git(&repo, &["mv", "protected.sh", "renamed.sh"]);
    std::fs::write(repo.join("renamed.sh"), "#!/bin/sh\necho ok\nexit 0\n").unwrap();
    // 3) Deleted tracked file (+0 -1)
    std::fs::remove_file(repo.join("guard_dir/check.txt")).unwrap();
    // 4) Untracked file (+3 -0)
    std::fs::write(repo.join("new_notes.txt"), "alpha\nbeta\ngamma\n").unwrap();

    let sock = std::env::temp_dir().join(format!(
        "workstation-diff-modes-{}.sock",
        std::process::id()
    ));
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

    // Summary mode with selectedPath = tracked.rs:
    // - patch must be empty
    // - tracked.rs has full oldContent and newContent
    // - non-selected files omit oldContent and newContent
    // - numstat & untracked line counts are exact
    let summary_resp = rpc
        .request(
            "repo.diff",
            json!({ "cwd": cwd_s, "mode": "summary", "selectedPath": "tracked.rs" }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(
        summary_resp["patch"].as_str().unwrap(),
        "",
        "summary mode must omit unified patch"
    );
    let files = summary_resp["files"].as_array().unwrap();
    let tracked = files.iter().find(|f| f["path"] == "tracked.rs").unwrap();
    assert!(tracked["oldContent"].as_str().unwrap().contains("v1"));
    assert!(tracked["newContent"].as_str().unwrap().contains("extra"));
    assert_eq!(tracked["additions"], 2);
    assert_eq!(tracked["deletions"], 1);

    let renamed = files.iter().find(|f| f["path"] == "renamed.sh").unwrap();
    assert_eq!(renamed["status"], "renamed");
    assert_eq!(renamed["oldContent"], "");
    assert_eq!(renamed["newContent"], "");
    assert_eq!(renamed["additions"], 1);
    assert_eq!(renamed["deletions"], 0);

    let deleted = files
        .iter()
        .find(|f| f["path"] == "guard_dir/check.txt")
        .unwrap();
    assert_eq!(deleted["status"], "deleted");
    assert_eq!(deleted["oldContent"], "");
    assert_eq!(deleted["newContent"], "");
    assert_eq!(deleted["additions"], 0);
    assert_eq!(deleted["deletions"], 1);

    let untracked = files.iter().find(|f| f["path"] == "new_notes.txt").unwrap();
    assert_eq!(untracked["status"], "added");
    assert_eq!(untracked["oldContent"], "");
    assert_eq!(untracked["newContent"], "");
    assert_eq!(untracked["additions"], 3);
    assert_eq!(untracked["deletions"], 0);

    // Patch mode: omits all file contents, returns full unified patch including untracked.
    let patch_resp = rpc
        .request(
            "repo.diff",
            json!({ "cwd": cwd_s, "mode": "patch" }),
            10_000,
        )
        .await
        .unwrap();
    let patch_str = patch_resp["patch"].as_str().unwrap();
    assert!(patch_str.contains("diff --git a/tracked.rs b/tracked.rs"));
    assert!(patch_str.contains("diff --git a/new_notes.txt b/new_notes.txt"));
    for f in patch_resp["files"].as_array().unwrap() {
        assert_eq!(f["oldContent"], "", "patch mode must omit oldContent");
        assert_eq!(f["newContent"], "", "patch mode must omit newContent");
    }

    // repo.diffFile fetches single file contents on demand.
    let single = rpc
        .request(
            "repo.diffFile",
            json!({ "cwd": cwd_s, "path": "new_notes.txt" }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(single["path"], "new_notes.txt");
    assert_eq!(single["status"], "added");
    assert_eq!(single["oldContent"], "");
    assert_eq!(single["newContent"], "alpha\nbeta\ngamma\n");
    assert_eq!(single["additions"], 3);
    assert_eq!(single["deletions"], 0);

    // repo.diffFile enforces validate_repo_rel_path and sensitive directory rejection.
    let trav_err = rpc
        .request(
            "repo.diffFile",
            json!({ "cwd": cwd_s, "path": "../outside.txt" }),
            10_000,
        )
        .await
        .expect_err("path traversal must be rejected");
    assert_eq!(trav_err.code, "POLICY_DENIED");

    let git_err = rpc
        .request(
            "repo.diffFile",
            json!({ "cwd": cwd_s, "path": ".git/config" }),
            10_000,
        )
        .await
        .expect_err(".git path must be rejected");
    assert_eq!(git_err.code, "POLICY_DENIED");

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}
