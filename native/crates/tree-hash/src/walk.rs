use crate::cache::{BlobCacheKeyRef, blob_cache};
use crate::hasher::{
    ObjectFormat, RawOid, STREAM_BUF_SIZE, file_is_executable, hash_object_bytes, hex_of, os_bytes,
    stream_hash_file,
};
use crate::loose_object::{
    git_common_objects_root, write_loose_blob_file_streaming, write_loose_object_parts,
};
use crate::tree::{DirBuilder, encode_dir};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};
use workstation_git_cmd::HardenedGitCommand;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TreeHashOutput {
    pub tree_oid: String,
    pub file_count: usize,
}

fn gitlink_head_oid(worktree: &Path, sub_dir: &Path, format: ObjectFormat) -> Option<RawOid> {
    let out = HardenedGitCommand::read_only(sub_dir)
        .args(["rev-parse", "--verify", "HEAD"])
        .build_std()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if out.status.success() {
        let hexs = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Ok(raw) = hex::decode(&hexs)
            && let Some(oid) = RawOid::from_slice(format, &raw)
        {
            return Some(oid);
        }
    }
    // Unborn nested gitlink fallback: empty tree oid never equals commit; return None so caller skips/fails safe.
    let _ = worktree;
    None
}

struct LeafTask {
    abs_path: PathBuf,
    rel_path: PathBuf,
    components: Vec<Vec<u8>>,
    mode: &'static [u8],
    mode_str: &'static str,
    is_symlink: bool,
    meta: fs::Metadata,
}

pub(crate) fn compute_internal(
    worktree: &Path,
    excludes: &[String],
    format: ObjectFormat,
    write_objects: bool,
    use_cache: bool,
) -> io::Result<TreeHashOutput> {
    let worktree_abs = if worktree.is_absolute() {
        worktree.to_path_buf()
    } else {
        std::env::current_dir()?.join(worktree)
    };
    if !worktree_abs.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("worktree directory not found: {}", worktree_abs.display()),
        ));
    }

    let git_common_dir = if write_objects {
        git_common_objects_root(&worktree_abs)
    } else {
        None
    };
    if write_objects && git_common_dir.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "writeObjects requested but repository git common dir could not be resolved",
        ));
    }

    let nested_gitlinks: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
    let nested_clone = Arc::clone(&nested_gitlinks);

    let mut walk_builder = ignore::WalkBuilder::new(&worktree_abs);
    walk_builder
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .follow_links(false)
        .require_git(false)
        .max_depth(Some(128));

    if !excludes.is_empty() {
        let mut ob = ignore::overrides::OverrideBuilder::new(&worktree_abs);
        for ex in excludes {
            let trimmed = ex.trim();
            if trimmed.is_empty() {
                continue;
            }
            let pat = if trimmed.starts_with('!') {
                trimmed.to_string()
            } else {
                format!("!{trimmed}")
            };
            let _ = ob.add(&pat);
        }
        if let Ok(ov) = ob.build() {
            walk_builder.overrides(ov);
        }
    }

    walk_builder.filter_entry(move |entry| {
        if entry.depth() == 0 {
            return true;
        }
        // `.git` (directory, pointer file, or symlink) NEVER participates in hashing.
        if entry.file_name() == ".git" {
            return false;
        }
        let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
        if is_dir {
            let p = entry.path();
            // Nested git repository (submodule-like) or linked worktree inside repo: treat as gitlink boundary.
            if p.join(".git").exists() {
                if let Ok(mut guard) = nested_clone.lock() {
                    guard.push(p.to_path_buf());
                }
                return false;
            }
        }
        true
    });

    let mut tasks: Vec<LeafTask> = Vec::new();
    for entry_res in walk_builder.build() {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        let ft = match entry.file_type() {
            Some(ft) => ft,
            None => continue,
        };
        if ft.is_dir() {
            continue;
        }
        if entry.file_name() == ".git" {
            continue;
        }
        let abs = entry.path().to_path_buf();
        let rel = match abs.strip_prefix(&worktree_abs) {
            Ok(r) => r.to_path_buf(),
            Err(_) => continue,
        };
        let meta = match fs::symlink_metadata(&abs) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let components: Vec<Vec<u8>> = rel.components().map(|c| os_bytes(c.as_os_str())).collect();
        if components.iter().any(|c| c == b".git") {
            continue;
        }
        if ft.is_symlink() {
            tasks.push(LeafTask {
                abs_path: abs,
                rel_path: rel,
                components,
                mode: b"120000",
                mode_str: "120000",
                is_symlink: true,
                meta,
            });
        } else if ft.is_file() {
            let exec = file_is_executable(&meta);
            let (mode_str, mode_bytes): (&'static str, &'static [u8]) = if exec {
                ("100755", b"100755")
            } else {
                ("100644", b"100644")
            };
            tasks.push(LeafTask {
                abs_path: abs,
                rel_path: rel,
                components,
                mode: mode_bytes,
                mode_str,
                is_symlink: false,
                meta,
            });
        }
    }

    // Parallel streaming blob hashing with bounded per-worker buffers; slots store only raw OID bytes.
    let slots: Vec<OnceLock<RawOid>> = (0..tasks.len()).map(|_| OnceLock::new()).collect();
    let next_idx = AtomicUsize::new(0);
    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let tasks_ref = &tasks;
    let slots_ref = &slots;
    let gcd_ref = git_common_dir.as_deref();
    let first_err: OnceLock<io::Error> = OnceLock::new();
    let first_err_ref = &first_err;

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let next_idx_ref = &next_idx;
            let wt_ref: &Path = worktree_abs.as_path();
            scope.spawn(move || {
                let mut stream_buf = vec![0u8; STREAM_BUF_SIZE];
                loop {
                    if first_err_ref.get().is_some() {
                        break;
                    }
                    let i = next_idx_ref.fetch_add(1, AtomicOrdering::Relaxed);
                    if i >= tasks_ref.len() {
                        break;
                    }
                    let t = &tasks_ref[i];
                    let key_ref =
                        BlobCacheKeyRef::new(wt_ref, &t.rel_path, &t.meta, t.mode_str, format);

                    let cached_oid = if use_cache {
                        blob_cache().get(&key_ref)
                    } else {
                        None
                    };
                    let oid = if let Some(hit) = cached_oid {
                        hit
                    } else if t.is_symlink {
                        let Ok(target) = fs::read_link(&t.abs_path) else {
                            continue;
                        };
                        let target_bytes = os_bytes(target.as_os_str());
                        let oid = hash_object_bytes(format, "blob", &target_bytes);
                        if use_cache {
                            blob_cache().insert(key_ref, oid);
                        }
                        if let Some(gcd) = gcd_ref
                            && let Err(e) =
                                write_loose_object_parts(gcd, oid.as_slice(), "blob", &target_bytes)
                        {
                            let _ = first_err_ref.set(e);
                            break;
                        }
                        let _ = slots_ref[i].set(oid);
                        continue;
                    } else {
                        match stream_hash_file(&t.abs_path, t.meta.len(), format, &mut stream_buf) {
                            Ok((oid, meta_matched)) => {
                                if use_cache && meta_matched {
                                    blob_cache().insert(key_ref, oid);
                                }
                                oid
                            }
                            Err(_) => continue,
                        }
                    };

                    if let Some(gcd) = gcd_ref {
                        let write_res = if t.is_symlink {
                            match fs::read_link(&t.abs_path) {
                                Ok(target) => {
                                    let target_bytes = os_bytes(target.as_os_str());
                                    let re_oid = hash_object_bytes(format, "blob", &target_bytes);
                                    if re_oid != oid {
                                        Err(io::Error::other("file changed while hashing blobs"))
                                    } else {
                                        write_loose_object_parts(
                                            gcd,
                                            re_oid.as_slice(),
                                            "blob",
                                            &target_bytes,
                                        )
                                    }
                                }
                                Err(e) => Err(e),
                            }
                        } else {
                            write_loose_blob_file_streaming(
                                gcd,
                                &t.abs_path,
                                oid,
                                format,
                                &mut stream_buf,
                            )
                        };
                        if let Err(e) = write_res {
                            let _ = first_err_ref.set(e);
                            break;
                        }
                    }

                    let _ = slots_ref[i].set(oid);
                }
            });
        }
    });

    if let Some(err) = first_err.into_inner() {
        return Err(err);
    }

    let mut dir_root = DirBuilder::new();
    let mut file_count: usize = 0;

    for (i, t) in tasks.iter().enumerate() {
        if let Some(&oid) = slots[i].get() {
            dir_root.insert(&t.components, t.mode, oid);
            file_count += 1;
        }
    }

    // Gitlinks (nested repos) are emitted as 160000 mode entries and never descended into.
    if let Ok(links) = nested_gitlinks.lock() {
        for link_path in links.iter() {
            let rel = match link_path.strip_prefix(&worktree_abs) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let components: Vec<Vec<u8>> =
                rel.components().map(|c| os_bytes(c.as_os_str())).collect();
            if components.iter().any(|c| c == b".git") {
                continue;
            }
            if let Some(head_raw) = gitlink_head_oid(&worktree_abs, link_path, format) {
                dir_root.insert(&components, b"160000", head_raw);
                file_count += 1;
            }
        }
    }

    let (root_oid, counted_files) =
        encode_dir(&dir_root, format, write_objects, git_common_dir.as_deref())?;
    if counted_files != file_count {
        return Err(io::Error::other(
            "internal file count mismatch while assembling tree",
        ));
    }

    Ok(TreeHashOutput {
        tree_oid: hex_of(root_oid.as_slice()),
        file_count: counted_files,
    })
}

pub fn compute_tree_oid(
    worktree: &Path,
    excludes: &[String],
    repo_object_format: ObjectFormat,
) -> io::Result<TreeHashOutput> {
    compute_internal(worktree, excludes, repo_object_format, false, true)
}

pub fn compute_tree_oid_uncached(
    worktree: &Path,
    excludes: &[String],
    repo_object_format: ObjectFormat,
) -> io::Result<TreeHashOutput> {
    compute_internal(worktree, excludes, repo_object_format, false, false)
}

/// Runs reference `git write-tree` with an isolated temporary GIT_INDEX_FILE (never touches real .git/index).
pub fn reference_git_write_tree(
    worktree: &Path,
    write_tree_to_repo: bool,
) -> io::Result<(String, usize)> {
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_nanos();
    let tmp_dir = std::env::temp_dir().join(format!(
        "workstation-tree-ref-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&tmp_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_dir, fs::Permissions::from_mode(0o700))?;
    }
    let tmp_index = tmp_dir.join("index");
    let result = (|| -> io::Result<(String, usize)> {
        let run_git = |args: &[&str]| -> io::Result<std::process::Output> {
            let mut cmd = HardenedGitCommand::read_only(worktree)
                .args(args)
                .env("GIT_INDEX_FILE", &tmp_index)
                .build_std();
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            cmd.output()
        };

        let head_out = run_git(&["read-tree", "HEAD"])?;
        if !head_out.status.success() {
            let empty_out = run_git(&["read-tree", "--empty"])?;
            if !empty_out.status.success() {
                return Err(io::Error::other("git read-tree --empty failed"));
            }
        }
        let add_out = run_git(&["add", "-A", "--", "."])?;
        if !add_out.status.success() {
            return Err(io::Error::other(format!(
                "git add -A failed: {}",
                String::from_utf8_lossy(&add_out.stderr)
            )));
        }
        let write_out = run_git(&["write-tree"])?;
        if !write_out.status.success() {
            return Err(io::Error::other("git write-tree failed"));
        }
        let tree_oid = String::from_utf8_lossy(&write_out.stdout)
            .trim()
            .to_string();

        let ls_out = run_git(&["ls-files", "--cached", "-z"])?;
        let file_count = ls_out
            .stdout
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .count();
        let _ = write_tree_to_repo;
        Ok((tree_oid, file_count))
    })();

    // Clean exact temp index dir we created.
    if tmp_dir
        .file_name()
        .map(|s| s.to_string_lossy().starts_with("workstation-tree-ref-"))
        .unwrap_or(false)
    {
        let _ = fs::remove_dir_all(&tmp_dir);
    }
    result
}
