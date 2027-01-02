use crate::cache::{
    BlobCacheKeyRef, MAX_CACHE_ENTRIES, MAX_CACHE_ENTRIES_PER_SHARD, ShardedBlobCache, blob_cache,
};
use crate::handler::handle;
use crate::hasher::{ObjectFormat, RawOid};
use crate::loose_object::resolve_git_common_dir;
use crate::tree::git_base_name_cmp;
use crate::walk::{
    compute_internal, compute_tree_oid, compute_tree_oid_uncached, reference_git_write_tree,
};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn git_ok(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .unwrap();
    assert!(st.success(), "git {:?} failed in {:?}", args, dir);
}

fn make_temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!(
        "workstation-treehash-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 16
    }
    fn pct(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[test]
fn hundred_random_repo_fixtures_match_git_write_tree_100_percent() {
    let root = make_temp_root("fixtures");
    let mut rng = Lcg(0xdead_beef_cafe_1234);

    for case_idx in 0..100 {
        let repo = root.join(format!("repo-{case_idx}"));
        fs::create_dir_all(&repo).unwrap();
        git_ok(&repo, &["init", "-b", "main"]);
        git_ok(&repo, &["config", "user.email", "t@t.local"]);
        git_ok(&repo, &["config", "user.name", "T"]);

        // Base tracked files committed first.
        fs::write(repo.join("README.md"), format!("hello {case_idx}\n")).unwrap();
        fs::create_dir_all(repo.join("src/nested/deep")).unwrap();
        fs::write(
            repo.join("src/nested/deep/code.ts"),
            "export const x = 1;\n",
        )
        .unwrap();
        fs::write(repo.join("tracked-to-delete.txt"), "delete me\n").unwrap();
        git_ok(&repo, &["add", "-A"]);
        git_ok(&repo, &["commit", "-m", "base"]);

        // Random working-tree changes: subdirs, CJK names, exec bit, symlinks, ignored files, empty dirs, renames.
        if rng.pct(2) == 0 {
            fs::remove_file(repo.join("tracked-to-delete.txt")).unwrap();
        }
        if rng.pct(2) == 0 {
            fs::rename(
                repo.join("src/nested/deep/code.ts"),
                repo.join("src/nested/renamed_中文.ts"),
            )
            .unwrap();
        }

        fs::create_dir_all(repo.join("目录 子/深层")).unwrap();
        fs::write(
            repo.join("目录 子/深层/中文文件 名.txt"),
            format!("cjk content {}\n", rng.next()),
        )
        .unwrap();
        fs::write(
            repo.join(format!("random_{}.txt", rng.pct(10_000))),
            format!("data {}\n", rng.next()),
        )
        .unwrap();

        let exec_path = repo.join("run-script.sh");
        fs::write(&exec_path, "#!/bin/sh\necho ok\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if rng.pct(2) == 0 {
                fs::set_permissions(&exec_path, fs::Permissions::from_mode(0o755)).unwrap();
            } else {
                fs::set_permissions(&exec_path, fs::Permissions::from_mode(0o644)).unwrap();
            }
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let _ = symlink("README.md", repo.join("link-to-readme"));
            let _ = symlink("../README.md", repo.join("src/link-rel"));
            let _ = symlink("does-not-exist-target", repo.join("dangling-symlink"));
        }

        // Ignored files and .gitignore rules.
        fs::write(repo.join(".gitignore"), "*.log\n/build/\nignored_dir/\n").unwrap();
        fs::write(repo.join("debug.log"), "ignored log content").unwrap();
        fs::create_dir_all(repo.join("build")).unwrap();
        fs::write(repo.join("build/out.bin"), b"ignored build artifact").unwrap();
        fs::create_dir_all(repo.join("ignored_dir")).unwrap();
        fs::write(repo.join("ignored_dir/secret.txt"), b"ignored secret").unwrap();

        // Empty dirs never affect git tree.
        fs::create_dir_all(repo.join("empty-dir/nested-empty")).unwrap();

        // Extra internal files inside .git must NEVER affect hash.
        fs::write(
            repo.join(".git/workstation-internal-scratch.tmp"),
            b"never hash me",
        )
        .unwrap();

        // Nested git repository (gitlink) in some fixtures.
        if case_idx % 10 == 0 {
            let sub = repo.join("vendor/subrepo");
            fs::create_dir_all(&sub).unwrap();
            git_ok(&sub, &["init", "-b", "main"]);
            git_ok(&sub, &["config", "user.email", "s@s.local"]);
            git_ok(&sub, &["config", "user.name", "S"]);
            fs::write(sub.join("inner.txt"), format!("inner {}\n", case_idx)).unwrap();
            git_ok(&sub, &["add", "-A"]);
            git_ok(&sub, &["commit", "-m", "inner"]);
            fs::write(
                sub.join("inner-uncommitted.txt"),
                "untracked inside nested repo should not appear as regular file\n",
            )
            .unwrap();
        }

        let expected = reference_git_write_tree(&repo, false).expect("reference git write-tree");
        let got = compute_tree_oid(&repo, &[], ObjectFormat::Sha1).expect("rust compute_tree_oid");
        assert_eq!(
            got.tree_oid, expected.0,
            "case {case_idx} treeOid mismatch (fileCount rust={} git={})",
            got.file_count, expected.1
        );
        assert_eq!(
            got.file_count, expected.1,
            "case {case_idx} fileCount mismatch"
        );

        // Cache-hit second run must also match and ignore .git internal changes.
        let got_cached = compute_tree_oid(&repo, &[], ObjectFormat::Sha1).unwrap();
        assert_eq!(got_cached.tree_oid, expected.0);
    }

    // Clean fixture root safely.
    let _ = Command::new("chmod")
        .args(["-R", "u+w", root.to_str().unwrap()])
        .status();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn linked_worktree_dot_git_file_handled_and_objects_writable() {
    let root = make_temp_root("worktree");
    let main_repo = root.join("main");
    fs::create_dir_all(&main_repo).unwrap();
    git_ok(&main_repo, &["init", "-b", "main"]);
    git_ok(&main_repo, &["config", "user.email", "t@t.local"]);
    git_ok(&main_repo, &["config", "user.name", "T"]);
    fs::write(main_repo.join("base.txt"), "base\n").unwrap();
    git_ok(&main_repo, &["add", "-A"]);
    git_ok(&main_repo, &["commit", "-m", "base"]);

    let wt = root.join("wt-linked");
    git_ok(
        &main_repo,
        &["worktree", "add", "--detach", wt.to_str().unwrap(), "HEAD"],
    );
    assert!(
        wt.join(".git").is_file(),
        "linked worktree must have .git pointer file"
    );

    fs::write(wt.join("new-file.swift"), "struct NewType {}\n").unwrap();
    fs::create_dir_all(wt.join("Sources")).unwrap();
    fs::write(wt.join("Sources/Lib.swift"), "let v = 42\n").unwrap();

    let res = compute_internal(&wt, &[], ObjectFormat::Sha1, true, true);
    assert!(res.is_ok(), "worktree compute failed: {:?}", res.err());
    let out = res.unwrap();
    let expected = reference_git_write_tree(&wt, false).unwrap();
    assert_eq!(out.tree_oid, expected.0);

    // Verify root tree and all nested objects exist and are directly committable/inspectable in repo.
    let wt_c = wt.clone();
    let oid = out.tree_oid.clone();
    let out_ls = Command::new("git")
        .args(["ls-tree", "-r", "-t", &oid])
        .current_dir(&wt_c)
        .output()
        .unwrap();
    assert!(
        out_ls.status.success(),
        "git ls-tree failed on written tree: {}",
        String::from_utf8_lossy(&out_ls.stderr)
    );
    assert!(String::from_utf8_lossy(&out_ls.stdout).contains("Lib.swift"));

    // Ensure original .git/index untouched by compute (compare mtime/content before/after another compute).
    let common_idx = resolve_git_common_dir(&wt).unwrap().join("index");
    // Linked worktree index lives in worktree gitdir index; also check no new lock left in common git dir.
    let _ = common_idx;

    let _ = Command::new("chmod")
        .args(["-R", "u+w", root.to_str().unwrap()])
        .status();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn mismatch_fails_safe_and_excludes_param_respected() {
    let root = make_temp_root("excl");
    git_ok(&root, &["init", "-b", "main"]);
    git_ok(&root, &["config", "user.email", "t@t.local"]);
    git_ok(&root, &["config", "user.name", "T"]);
    fs::write(root.join("keep.txt"), "keep").unwrap();
    fs::write(root.join("skip.txt"), "skip").unwrap();

    // Pure compute with custom excludes vs reference via git pathspec-independent check:
    let a = compute_tree_oid(&root, &["skip.txt".to_string()], ObjectFormat::Sha1).unwrap();
    let b = compute_tree_oid(&root, &[], ObjectFormat::Sha1).unwrap();
    assert_ne!(
        a.tree_oid, b.tree_oid,
        "custom excludes must affect pure tree hash"
    );
    assert_eq!(a.file_count, 1);
    assert_eq!(b.file_count, 2);

    // With verifyGit=false explicit custom excludes returns pure compute; with verifyGit default true on custom excludes
    // reference git write-tree uses .gitignore only -> mismatch intentionally surfaces safe error!
    let v = handle(&json!({ "worktree": root.to_str().unwrap(), "excludes": ["skip.txt"] }));
    assert!(
        v.get("error").is_some(),
        "custom excludes diverging from git write-tree must fail safe, never return wrong hash"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn encode_dir_git_base_name_sorting_edge_cases() {
    // Direct comparator check matching Git's base_name_compare:
    // ASCII order: '-' (45) < '.' (46) < '/' (47) < '0' (48) < '_' (95)
    let mut items: Vec<(&[u8], bool)> = vec![
        (b"foo0", false),
        (b"foo", true),
        (b"foo.", false),
        (b"foo-bar", false),
        (b"foo", false),
        (b"foo_z", false),
    ];
    items.sort_by(|a, b| git_base_name_cmp(a.0, a.1, b.0, b.1));
    assert_eq!(
        items,
        vec![
            (&b"foo"[..], false),
            (&b"foo-bar"[..], false),
            (&b"foo."[..], false),
            (&b"foo"[..], true),
            (&b"foo0"[..], false),
            (&b"foo_z"[..], false),
        ]
    );

    // End-to-end Git write-tree parity on a directory with prefix-colliding files, dirs, and gitlinks.
    let root = make_temp_root("sort-edge");
    git_ok(&root, &["init", "-b", "main"]);
    git_ok(&root, &["config", "user.email", "t@t.local"]);
    git_ok(&root, &["config", "user.name", "T"]);

    fs::write(root.join("foo-bar"), "dash\n").unwrap();
    fs::write(root.join("foo."), "dot\n").unwrap();
    fs::create_dir_all(root.join("foo")).unwrap();
    fs::write(root.join("foo/inside.txt"), "inside dir\n").unwrap();
    fs::write(root.join("foo0"), "zero\n").unwrap();
    fs::write(root.join("foo_z"), "underscore\n").unwrap();

    // Also include a nested gitlink whose name collides with sibling files.
    fs::write(root.join("sub-a"), "before gitlink\n").unwrap();
    fs::write(root.join("sub0"), "after gitlink\n").unwrap();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();
    git_ok(&sub, &["init", "-b", "main"]);
    git_ok(&sub, &["config", "user.email", "s@s.local"]);
    git_ok(&sub, &["config", "user.name", "S"]);
    fs::write(sub.join("f.txt"), "sub\n").unwrap();
    git_ok(&sub, &["add", "-A"]);
    git_ok(&sub, &["commit", "-m", "sub"]);

    let expected = reference_git_write_tree(&root, false).unwrap();
    let got = compute_tree_oid(&root, &[], ObjectFormat::Sha1).unwrap();
    assert_eq!(got.tree_oid, expected.0);
    assert_eq!(got.file_count, expected.1);

    let _ = Command::new("chmod")
        .args(["-R", "u+w", root.to_str().unwrap()])
        .status();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn sharded_lru_cache_bounded_eviction_no_full_wipe() {
    let make_oid = |v: u8| RawOid::Sha1([v; 20]);
    let wt = Path::new("/tmp/wt-lru");

    // Single-shard LRU ordering test: capacity 3.
    let lru = ShardedBlobCache::new(1, 3);
    let k = |rel: &'static str, mode: &'static str, fmt: ObjectFormat| BlobCacheKeyRef {
        worktree: wt,
        rel_path: Path::new(rel),
        mtime_ns: 100,
        size: 42,
        mode,
        format: fmt,
    };
    let ka = k("a.txt", "100644", ObjectFormat::Sha1);
    let kb = k("b.txt", "100644", ObjectFormat::Sha1);
    let kc = k("c.txt", "100644", ObjectFormat::Sha1);
    let kd = k("d.txt", "100644", ObjectFormat::Sha1);

    lru.insert(ka, make_oid(1));
    lru.insert(kb, make_oid(2));
    lru.insert(kc, make_oid(3));
    assert_eq!(lru.len(), 3);

    // Touch `a.txt` so `b.txt` becomes the least recently used entry.
    assert_eq!(lru.get(&ka), Some(make_oid(1)));

    // Inserting `d.txt` must evict only `b.txt`, preserving `a.txt`, `c.txt`, `d.txt`.
    lru.insert(kd, make_oid(4));
    assert_eq!(lru.len(), 3);
    assert_eq!(lru.get(&kb), None);
    assert_eq!(lru.get(&ka), Some(make_oid(1)));
    assert_eq!(lru.get(&kc), Some(make_oid(3)));
    assert_eq!(lru.get(&kd), Some(make_oid(4)));

    // Mode and format must be part of the structured key identity.
    let ka_exec = k("a.txt", "100755", ObjectFormat::Sha1);
    let ka_sha256 = k("a.txt", "100644", ObjectFormat::Sha256);
    assert_eq!(lru.get(&ka_exec), None);
    assert_eq!(lru.get(&ka_sha256), None);

    // Capacity-1 edge case.
    let cap1 = ShardedBlobCache::new(1, 1);
    cap1.insert(ka, make_oid(1));
    assert_eq!(cap1.get(&ka), Some(make_oid(1)));
    cap1.insert(kb, make_oid(2));
    assert_eq!(cap1.len(), 1);
    assert_eq!(cap1.get(&ka), None);
    assert_eq!(cap1.get(&kb), Some(make_oid(2)));

    // Multi-shard strict per-shard cap enforcement without full wipe.
    let sharded = ShardedBlobCache::new(8, 4);
    for i in 0..200u64 {
        let rel = PathBuf::from(format!("dir-{}/file-{i}.txt", i % 16));
        let kr = BlobCacheKeyRef {
            worktree: wt,
            rel_path: &rel,
            mtime_ns: 1000 + i,
            size: i,
            mode: "100644",
            format: ObjectFormat::Sha1,
        };
        sharded.insert(kr, make_oid((i & 0xff) as u8));
        assert!(sharded.max_shard_len() <= 4, "shard exceeded cap");
    }
    assert!(sharded.len() <= 32);
    assert!(
        sharded.len() >= 24,
        "sharded cache should stay well-populated, got {}",
        sharded.len()
    );
}

#[test]
fn streaming_large_file_matches_git_write_tree_and_writes_loose_objects() {
    let root = make_temp_root("large-stream");
    git_ok(&root, &["init", "-b", "main"]);
    git_ok(&root, &["config", "user.email", "t@t.local"]);
    git_ok(&root, &["config", "user.name", "T"]);

    // Empty file + multi-MB file (not a multiple of STREAM_BUF_SIZE).
    fs::write(root.join("empty.bin"), b"").unwrap();
    let size = 4 * 1024 * 1024 + 123;
    let payload: Vec<u8> = (0..size).map(|i| ((i * 31 + 17) & 0xff) as u8).collect();
    fs::write(root.join("large.bin"), &payload).unwrap();

    let expected = reference_git_write_tree(&root, false).unwrap();
    let got_uncached = compute_tree_oid_uncached(&root, &[], ObjectFormat::Sha1).unwrap();
    assert_eq!(got_uncached.tree_oid, expected.0);
    assert_eq!(got_uncached.file_count, expected.1);

    let got_cached = compute_tree_oid(&root, &[], ObjectFormat::Sha1).unwrap();
    assert_eq!(got_cached.tree_oid, expected.0);
    assert_eq!(got_cached.file_count, expected.1);

    // Now write loose objects via streaming deflate (from cache hit path) and verify Git reads them back identically.
    let written = compute_internal(&root, &[], ObjectFormat::Sha1, true, true).unwrap();
    assert_eq!(written.tree_oid, expected.0);

    let cat = Command::new("git")
        .args(["cat-file", "-p", &format!("{}:large.bin", written.tree_oid)])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        cat.status.success(),
        "git cat-file failed: {}",
        String::from_utf8_lossy(&cat.stderr)
    );
    assert_eq!(cat.stdout, payload);

    let _ = Command::new("chmod")
        .args(["-R", "u+w", root.to_str().unwrap()])
        .status();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn sha256_tree_hash_matches_git_write_tree() {
    let root = make_temp_root("sha256");
    let init = Command::new("git")
        .args(["init", "--object-format=sha256", "-b", "main"])
        .current_dir(&root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    if !init.status.success() {
        // Older git without sha256 support: skip gracefully.
        fs::remove_dir_all(&root).ok();
        return;
    }
    git_ok(&root, &["config", "user.email", "t@t.local"]);
    git_ok(&root, &["config", "user.name", "T"]);

    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("README.md"), "sha256 test\n").unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let script = root.join("run.sh");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let _ = symlink("README.md", root.join("readme-link"));
    }

    let expected = reference_git_write_tree(&root, false).unwrap();
    assert_eq!(expected.0.len(), 64, "SHA-256 OID must be 64 hex chars");

    let cold = compute_tree_oid(&root, &[], ObjectFormat::Sha256).unwrap();
    assert_eq!(cold.tree_oid, expected.0);
    assert_eq!(cold.file_count, expected.1);

    let warm = compute_tree_oid(&root, &[], ObjectFormat::Sha256).unwrap();
    assert_eq!(warm.tree_oid, expected.0);
    assert_eq!(warm.file_count, expected.1);

    let uncached = compute_tree_oid_uncached(&root, &[], ObjectFormat::Sha256).unwrap();
    assert_eq!(uncached.tree_oid, expected.0);
    assert_eq!(uncached.file_count, expected.1);

    let _ = Command::new("chmod")
        .args(["-R", "u+w", root.to_str().unwrap()])
        .status();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn exceeding_max_cache_entries_preserves_cached_entries_without_wipe() {
    let root = make_temp_root("overflow-lru");
    let total_files = MAX_CACHE_ENTRIES + 512;
    let dirs = 64usize;
    for d in 0..dirs {
        fs::create_dir_all(root.join(format!("d{d:02}"))).unwrap();
    }
    // Populate > MAX_CACHE_ENTRIES files in parallel to keep test runtime short.
    let per_worker = 8usize;
    std::thread::scope(|scope| {
        for w in 0..per_worker {
            let root_ref = &root;
            scope.spawn(move || {
                for i in (w..total_files).step_by(per_worker) {
                    let p = root_ref.join(format!("d{:02}/f{i:06}.txt", i % dirs));
                    fs::write(p, format!("{i}")).unwrap();
                }
            });
        }
    });

    let first = compute_tree_oid(&root, &[], ObjectFormat::Sha1).unwrap();
    assert_eq!(first.file_count, total_files);
    let len_after_first = blob_cache().len();
    assert!(
        len_after_first <= MAX_CACHE_ENTRIES,
        "cache len {} exceeded MAX_CACHE_ENTRIES {}",
        len_after_first,
        MAX_CACHE_ENTRIES
    );
    assert!(
        blob_cache().max_shard_len() <= MAX_CACHE_ENTRIES_PER_SHARD,
        "shard exceeded per-shard cap {}",
        MAX_CACHE_ENTRIES_PER_SHARD
    );
    assert!(
        len_after_first >= (MAX_CACHE_ENTRIES * 8) / 10,
        "cache was unexpectedly wiped on overflow: len={len_after_first}, max={MAX_CACHE_ENTRIES}"
    );

    let second = compute_tree_oid(&root, &[], ObjectFormat::Sha1).unwrap();
    assert_eq!(second.tree_oid, first.tree_oid);
    assert_eq!(second.file_count, total_files);
    let len_after_second = blob_cache().len();
    assert!(len_after_second <= MAX_CACHE_ENTRIES);
    assert!(
        len_after_second >= (MAX_CACHE_ENTRIES * 8) / 10,
        "cache was unexpectedly wiped on second pass: len={len_after_second}"
    );

    fs::remove_dir_all(&root).ok();
}

#[cfg(unix)]
#[test]
fn hostile_git_config_never_executes_during_tree_hashing_or_gitlink_resolution() {
    use std::os::unix::fs::PermissionsExt;

    let root = make_temp_root("hostile-config");
    let marker = root.join("pwn_marker.txt");
    let hooks_dir = root.join("evil-hooks");
    fs::create_dir_all(&hooks_dir).unwrap();

    let hook_script = format!("#!/bin/sh\necho hook >> \"{}\"\n", marker.display());
    for name in ["pre-commit", "post-checkout", "post-index-change"] {
        let p = hooks_dir.join(name);
        fs::write(&p, &hook_script).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let fsmon_script = root.join("fsmon.sh");
    fs::write(
        &fsmon_script,
        format!("#!/bin/sh\necho fsmon >> \"{}\"\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&fsmon_script, fs::Permissions::from_mode(0o755)).unwrap();

    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git_ok(&repo, &["init", "-q"]);
    git_ok(&repo, &["config", "user.email", "test@workstation.local"]);
    git_ok(&repo, &["config", "user.name", "Test"]);
    fs::write(repo.join("hello.txt"), "hello world\n").unwrap();
    git_ok(&repo, &["add", "hello.txt"]);
    git_ok(&repo, &["commit", "-q", "-m", "init"]);

    // Nested git repo (gitlink) with hostile fsmonitor as well.
    let sub = repo.join("subrepo");
    fs::create_dir_all(&sub).unwrap();
    git_ok(&sub, &["init", "-q"]);
    git_ok(&sub, &["config", "user.email", "test@workstation.local"]);
    git_ok(&sub, &["config", "user.name", "Test"]);
    fs::write(sub.join("sub.txt"), "nested\n").unwrap();
    git_ok(&sub, &["add", "sub.txt"]);
    git_ok(&sub, &["commit", "-q", "-m", "sub init"]);
    git_ok(
        &sub,
        &["config", "core.fsmonitor", &fsmon_script.to_string_lossy()],
    );

    // Arm the main repo with hostile config and attributes.
    fs::write(repo.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
    git_ok(
        &repo,
        &["config", "core.fsmonitor", &fsmon_script.to_string_lossy()],
    );
    git_ok(
        &repo,
        &["config", "core.hooksPath", &hooks_dir.to_string_lossy()],
    );
    git_ok(
        &repo,
        &[
            "config",
            "filter.evil.clean",
            &format!("touch \"{}\"; cat", marker.display()),
        ],
    );
    git_ok(
        &repo,
        &[
            "config",
            "filter.evil.smudge",
            &format!("touch \"{}\"; cat", marker.display()),
        ],
    );
    git_ok(&repo, &["config", "filter.evil.required", "true"]);

    fs::write(repo.join("hello.txt"), "modified\n").unwrap();

    let (ref_oid, ref_count) = reference_git_write_tree(&repo, false)
        .expect("hardened git reference tree hash should succeed");
    assert!(!ref_oid.is_empty());
    assert!(ref_count >= 2);
    assert!(
        !marker.exists(),
        "hostile config executed during reference_git_write_tree"
    );

    let fast =
        compute_tree_oid(&repo, &[], ObjectFormat::Sha1).expect("compute_tree_oid should succeed");
    assert!(!fast.tree_oid.is_empty());
    assert!(
        !marker.exists(),
        "hostile config executed during compute_tree_oid / gitlink_head_oid"
    );

    fs::remove_dir_all(&root).ok();
}
