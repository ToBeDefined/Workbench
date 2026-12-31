#[cfg(unix)]
mod unix_tests {
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use workstation_server::ServerConfig;
    use workstation_server::gitops::{
        self, GitTrustOptions, create_checkpoint_snapshot, create_worktree, remove_worktree,
        repo_branch_info, repo_commit, repo_commit_with_options, repo_diff, repo_discard,
        repo_push, repo_stage, repo_unstage, restore_checkpoint_snapshot,
    };
    use workstation_server::rpc_pipe::RpcPipe;
    use workstation_server::server::start_server;
    use workstation_server::types::{RepoCommitRequest, RepoPushRequest};
    use workstation_server::verify::tree_hash_of;

    fn raw_git(cwd: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write_exec_script(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    struct HostileRepoFixture {
        _tmp: tempfile::TempDir,
        repo: PathBuf,
        bare_remote: PathBuf,
        home: PathBuf,
        marker: PathBuf,
        hook_marker: PathBuf,
    }

    fn create_hostile_repo_fixture() -> HostileRepoFixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let repo = root.join("repo");
        let bare_remote = root.join("remote.git");
        let home = root.join("home");
        let marker = root.join("hostile_marker.txt");
        let hook_marker = root.join("hook_marker.txt");
        let hooks_dir = root.join("evil-hooks");

        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&bare_remote).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&hooks_dir).unwrap();

        // Initialize bare remote and working repository before arming hostile config.
        raw_git(&bare_remote, &["init", "--bare", "-q"]);
        raw_git(&repo, &["init", "-q", "-b", "feat/hardened"]);
        raw_git(&repo, &["config", "user.email", "test@workstation.local"]);
        raw_git(&repo, &["config", "user.name", "Workstation Test"]);
        raw_git(
            &repo,
            &["remote", "add", "origin", &bare_remote.to_string_lossy()],
        );
        std::fs::write(repo.join("tracked.txt"), "v1\n").unwrap();
        std::fs::write(repo.join("extra.txt"), "extra v1\n").unwrap();
        raw_git(&repo, &["add", "."]);
        raw_git(&repo, &["commit", "-q", "-m", "initial"]);

        // Create executable marker scripts for fsmonitor, hooks, external diff, textconv, filters, ssh.
        let fsmon_script = root.join("evil_fsmonitor.sh");
        write_exec_script(
            &fsmon_script,
            &format!("#!/bin/sh\necho fsmonitor >> \"{}\"\n", marker.display()),
        );
        let diff_script = root.join("evil_diff.sh");
        write_exec_script(
            &diff_script,
            &format!("#!/bin/sh\necho diff >> \"{}\"\n", marker.display()),
        );
        let ssh_script = root.join("evil_ssh.sh");
        write_exec_script(
            &ssh_script,
            &format!("#!/bin/sh\necho ssh >> \"{}\"\nexit 1\n", marker.display()),
        );

        let hook_body = format!(
            "#!/bin/sh\necho hook >> \"{}\"\necho hook >> \"{}\"\n",
            marker.display(),
            hook_marker.display()
        );
        for hook in [
            "pre-commit",
            "prepare-commit-msg",
            "commit-msg",
            "post-commit",
            "post-checkout",
            "pre-push",
        ] {
            write_exec_script(&hooks_dir.join(hook), &hook_body);
        }

        // Arm .gitattributes and .git/config with hostile directives.
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=evil diff=evil\n").unwrap();
        raw_git(
            &repo,
            &["config", "core.fsmonitor", &fsmon_script.to_string_lossy()],
        );
        raw_git(
            &repo,
            &["config", "core.hooksPath", &hooks_dir.to_string_lossy()],
        );
        raw_git(
            &repo,
            &["config", "core.sshCommand", &ssh_script.to_string_lossy()],
        );
        raw_git(
            &repo,
            &["config", "diff.external", &diff_script.to_string_lossy()],
        );
        raw_git(
            &repo,
            &[
                "config",
                "diff.evil.textconv",
                &format!("touch \"{}\"; cat", marker.display()),
            ],
        );
        raw_git(
            &repo,
            &[
                "config",
                "diff.evil.command",
                &diff_script.to_string_lossy(),
            ],
        );
        raw_git(
            &repo,
            &[
                "config",
                "filter.evil.clean",
                &format!("touch \"{}\"; cat", marker.display()),
            ],
        );
        raw_git(
            &repo,
            &[
                "config",
                "filter.evil.smudge",
                &format!("touch \"{}\"; cat", marker.display()),
            ],
        );
        raw_git(
            &repo,
            &[
                "config",
                "filter.evil.process",
                &format!("touch \"{}\"; cat", marker.display()),
            ],
        );
        raw_git(&repo, &["config", "filter.evil.required", "true"]);
        raw_git(&repo, &["config", "protocol.ext.allow", "always"]);

        HostileRepoFixture {
            _tmp: tmp,
            repo,
            bare_remote,
            home,
            marker,
            hook_marker,
        }
    }

    #[tokio::test]
    async fn hostile_git_config_never_executes_across_gitops_worktree_checkpoint_and_tree_hash() {
        let fx = create_hostile_repo_fixture();
        std::fs::write(fx.repo.join("tracked.txt"), "v2\n").unwrap();
        std::fs::write(fx.repo.join("untracked.txt"), "hello\n").unwrap();

        // 1. repo_diff
        let (files, patch, _summary) = repo_diff(&fx.repo).await.expect("repo_diff should succeed");
        assert!(files.iter().any(|f| f.path == "tracked.txt"));
        assert!(patch.contains("tracked.txt"));
        assert!(
            !fx.marker.exists(),
            "hostile config executed during repo_diff"
        );

        // 2. repo_branch_info
        let info = repo_branch_info(&fx.repo, None)
            .await
            .expect("repo_branch_info should succeed");
        assert!(info.is_git_repo);
        assert_eq!(info.branch.as_deref(), Some("feat/hardened"));
        assert!(
            !fx.marker.exists(),
            "hostile config executed during repo_branch_info"
        );

        // 3. repo_stage / repo_unstage / repo_discard
        repo_stage(&fx.repo, "tracked.txt")
            .await
            .expect("repo_stage should succeed");
        assert!(
            !fx.marker.exists(),
            "hostile config executed during repo_stage"
        );
        repo_unstage(&fx.repo, "tracked.txt")
            .await
            .expect("repo_unstage should succeed");
        assert!(
            !fx.marker.exists(),
            "hostile config executed during repo_unstage"
        );
        repo_discard(&fx.repo, "untracked.txt", &[])
            .await
            .expect("repo_discard should succeed");
        assert!(
            !fx.marker.exists(),
            "hostile config executed during repo_discard"
        );

        // 4. repo_commit (default: hooks disabled)
        let commit_resp = repo_commit(
            &fx.repo,
            &RepoCommitRequest {
                task_id: None,
                cwd: None,
                repo_path: None,
                message: "hardened commit".into(),
                branch: None,
                paths: vec!["tracked.txt".into()],
                stage_all: Some(false),
            },
        )
        .await
        .expect("repo_commit should succeed");
        assert!(commit_resp.ok);
        assert!(
            !fx.marker.exists(),
            "hostile config or hook executed during default repo_commit"
        );

        // 5. repo_push to local bare remote (default: hooks disabled, normal push works)
        let push_resp = repo_push(
            &fx.repo,
            &RepoPushRequest {
                task_id: None,
                cwd: None,
                repo_path: None,
                remote: Some("origin".into()),
                branch: Some("feat/hardened".into()),
                force: None,
                force_with_lease: None,
            },
        )
        .await
        .expect("repo_push to bare remote should succeed");
        assert!(push_resp.ok);
        assert!(
            !fx.marker.exists(),
            "hostile config or pre-push hook executed during default repo_push"
        );

        // 6. repo_push to ext:: remote must be blocked by protocol.ext.allow=never
        let ext_url = format!("ext::sh -c 'touch {}'", fx.marker.display());
        raw_git(&fx.repo, &["remote", "add", "evil_ext", &ext_url]);
        let ext_err = repo_push(
            &fx.repo,
            &RepoPushRequest {
                task_id: None,
                cwd: None,
                repo_path: None,
                remote: Some("evil_ext".into()),
                branch: Some("feat/hardened".into()),
                force: None,
                force_with_lease: None,
            },
        )
        .await
        .expect_err("ext:: remote push must fail");
        assert_eq!(ext_err.code, "GIT_PUSH_ERROR");
        assert!(
            !fx.marker.exists(),
            "protocol.ext command executed during repo_push"
        );

        // 7. repo_push to ssh:// remote must not run repo-local core.sshCommand
        raw_git(
            &fx.repo,
            &[
                "remote",
                "add",
                "evil_ssh",
                "ssh://127.0.0.1:1/nonexistent/repo.git",
            ],
        );
        let _ = repo_push(
            &fx.repo,
            &RepoPushRequest {
                task_id: None,
                cwd: None,
                repo_path: None,
                remote: Some("evil_ssh".into()),
                branch: Some("feat/hardened".into()),
                force: None,
                force_with_lease: None,
            },
        )
        .await
        .expect_err("unreachable ssh remote should fail");
        assert!(
            !fx.marker.exists(),
            "repo-local core.sshCommand executed during default repo_push"
        );

        // 8. create_worktree and remove_worktree
        let wt_dir = fx.home.join("worktrees").join("wt-hardened");
        create_worktree(&fx.repo, &wt_dir)
            .await
            .expect("create_worktree should succeed");
        assert!(
            !fx.marker.exists(),
            "hostile config or post-checkout hook executed during create_worktree"
        );
        remove_worktree(&fx.repo, &wt_dir).await;
        assert!(
            !fx.marker.exists(),
            "hostile config executed during remove_worktree"
        );

        // 9. checkpoints (snapshot + restore)
        let (tree_oid, _ref_name) =
            create_checkpoint_snapshot(&fx.repo, &fx.home, "task_sec", "run_1")
                .await
                .expect("snapshot should succeed")
                .expect("git repo should snapshot");
        assert!(
            !fx.marker.exists(),
            "hostile config executed during create_checkpoint_snapshot"
        );
        std::fs::write(fx.repo.join("tracked.txt"), "dirty\n").unwrap();
        restore_checkpoint_snapshot(&fx.repo, &fx.home, "task_sec", &tree_oid)
            .await
            .expect("restore should succeed");
        assert_eq!(
            std::fs::read_to_string(fx.repo.join("tracked.txt")).unwrap(),
            "v2\n"
        );
        assert!(
            !fx.marker.exists(),
            "hostile config executed during restore_checkpoint_snapshot"
        );

        // 10. tree hashing (fast + git reference)
        let (oid, _) = tree_hash_of(&fx.repo).await;
        assert!(!oid.is_empty());
        assert!(
            !fx.marker.exists(),
            "hostile config executed during tree_hash_of"
        );
        let (ref_oid, _) = workstation_tree_hash::reference_git_write_tree(&fx.repo, false)
            .expect("git reference tree hash should succeed");
        assert!(!ref_oid.is_empty());
        assert!(
            !fx.marker.exists(),
            "hostile config executed during reference_git_write_tree"
        );

        // Verify bare remote actually received the commit from step 5.
        let (c, out, _) =
            gitops::run_git(&fx.bare_remote, &["rev-parse", "feat/hardened"], 5_000).await;
        assert_eq!(c, 0);
        assert_eq!(out.trim(), commit_resp.commit_sha);
    }

    #[tokio::test]
    async fn local_opt_in_allows_repo_hooks_on_commit_via_options_and_rpc_settings() {
        let fx = create_hostile_repo_fixture();
        std::fs::write(fx.repo.join("extra.txt"), "extra v2\n").unwrap();

        // Direct API opt-in: hooks allowed, fsmonitor still disabled.
        let resp = repo_commit_with_options(
            &fx.repo,
            &RepoCommitRequest {
                task_id: None,
                cwd: None,
                repo_path: None,
                message: "commit with opted-in hooks".into(),
                branch: None,
                paths: vec!["extra.txt".into()],
                stage_all: Some(false),
            },
            GitTrustOptions {
                allow_hooks: true,
                allow_custom_ssh_command: false,
            },
        )
        .await
        .expect("opted-in commit should succeed");
        assert!(resp.ok);
        assert!(
            fx.hook_marker.exists(),
            "expected pre-commit hook to run when allow_hooks=true"
        );
        let marker_contents = std::fs::read_to_string(&fx.marker).unwrap_or_default();
        assert!(
            !marker_contents.contains("fsmonitor"),
            "core.fsmonitor must remain disabled even when hooks are opted in: {marker_contents}"
        );

        // RPC flow: default denies hooks; local UDS settings.set git.allowHooks=true enables them.
        let _ = std::fs::remove_file(&fx.marker);
        let _ = std::fs::remove_file(&fx.hook_marker);
        let sock = std::env::temp_dir().join(format!(
            "workstation-git-hardening-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&sock);
        let handle = start_server(ServerConfig {
            home: fx.home.clone(),
            socket_path: sock.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
        let rpc = RpcPipe::connect(&sock).await.unwrap();
        let cwd_s = fx.repo.to_string_lossy().to_string();

        std::fs::write(fx.repo.join("extra.txt"), "extra v3\n").unwrap();
        let r1 = rpc
            .request(
                "repo.commit",
                json!({
                    "cwd": cwd_s,
                    "message": "rpc commit default",
                    "paths": ["extra.txt"],
                    "stageAll": false
                }),
                15_000,
            )
            .await
            .expect("default rpc repo.commit should succeed");
        assert_eq!(r1["ok"], true);
        assert!(
            !fx.hook_marker.exists(),
            "hooks must not run by default over RPC"
        );

        rpc.request(
            "settings.set",
            json!({ "key": "git.allowHooks", "value": "true" }),
            10_000,
        )
        .await
        .expect("local UDS settings.set git.allowHooks should succeed");

        std::fs::write(fx.repo.join("extra.txt"), "extra v4\n").unwrap();
        let r2 = rpc
            .request(
                "repo.commit",
                json!({
                    "cwd": cwd_s,
                    "message": "rpc commit opted in",
                    "paths": ["extra.txt"],
                    "stageAll": false
                }),
                15_000,
            )
            .await
            .expect("opted-in rpc repo.commit should succeed");
        assert_eq!(r2["ok"], true);
        assert!(
            fx.hook_marker.exists(),
            "hooks should run after local UDS opt-in via settings.set"
        );

        handle.shutdown().await;
        let _ = std::fs::remove_file(&sock);
    }
}
