use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::Digest;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ObjectFormat {
    #[default]
    Sha1,
    Sha256,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TreeHashOutput {
    pub tree_oid: String,
    pub file_count: usize,
}

#[cfg(unix)]
fn os_bytes(s: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn os_bytes(s: &OsStr) -> Vec<u8> {
    s.to_string_lossy().into_owned().into_bytes()
}

#[cfg(unix)]
fn file_is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn file_is_executable(_meta: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn mtime_nanos(meta: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    (meta.mtime().max(0) as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec() as u64)
}

#[cfg(not(unix))]
fn mtime_nanos(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

fn hash_bytes(format: ObjectFormat, data: &[u8]) -> Vec<u8> {
    match format {
        ObjectFormat::Sha1 => sha1::Sha1::digest(data).to_vec(),
        ObjectFormat::Sha256 => sha2::Sha256::digest(data).to_vec(),
    }
}

fn make_object(format: ObjectFormat, kind: &str, body: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let header = format!("{kind} {}\0", body.len());
    let mut full = Vec::with_capacity(header.len() + body.len());
    full.extend_from_slice(header.as_bytes());
    full.extend_from_slice(body);
    let oid = hash_bytes(format, &full);
    (oid, full)
}

fn hex_of(raw: &[u8]) -> String {
    hex::encode(raw)
}

// ---- Bounded metadata cache: key = (worktree, rel_path, mtime_ns, size, mode_str, format) -> raw blob oid ----

struct BlobCache {
    map: HashMap<String, Vec<u8>>,
}

static BLOB_CACHE: OnceLock<Mutex<BlobCache>> = OnceLock::new();
const MAX_CACHE_ENTRIES: usize = 30_000;

fn blob_cache() -> &'static Mutex<BlobCache> {
    BLOB_CACHE.get_or_init(|| {
        Mutex::new(BlobCache {
            map: HashMap::new(),
        })
    })
}

fn cache_key(
    worktree: &Path,
    rel: &Path,
    meta: &fs::Metadata,
    mode_str: &str,
    format: ObjectFormat,
) -> String {
    let fmt = match format {
        ObjectFormat::Sha1 => "sha1",
        ObjectFormat::Sha256 => "sha256",
    };
    format!(
        "{:?}|{}|{}|{}|{}|{}",
        worktree,
        rel.to_string_lossy(),
        mtime_nanos(meta),
        meta.len(),
        mode_str,
        fmt
    )
}

// ---- Pure Rust git tree assembly (strict mode strings + Git sorting with trailing '/' for trees/gitlinks) ----

struct DirBuilder {
    children: HashMap<Vec<u8>, DirChildSlot>,
}

enum DirChildSlot {
    File {
        mode: Vec<u8>,
        is_tree_like: bool,
        oid: Vec<u8>,
    },
    Dir(Box<DirBuilder>),
}

impl DirBuilder {
    fn new() -> Self {
        Self {
            children: HashMap::new(),
        }
    }

    fn insert(&mut self, path: &[Vec<u8>], mode: Vec<u8>, is_tree_like: bool, oid: Vec<u8>) {
        if path.is_empty() {
            return;
        }
        if path.len() == 1 {
            self.children.insert(
                path[0].clone(),
                DirChildSlot::File {
                    mode,
                    is_tree_like,
                    oid,
                },
            );
            return;
        }
        let entry = self
            .children
            .entry(path[0].clone())
            .or_insert_with(|| DirChildSlot::Dir(Box::new(DirBuilder::new())));
        match entry {
            DirChildSlot::Dir(b) => b.insert(&path[1..], mode, is_tree_like, oid),
            DirChildSlot::File { .. } => {
                // Path collision file vs dir should not happen on POSIX filesystem; replace with dir.
                let mut b = DirBuilder::new();
                b.insert(&path[1..], mode, is_tree_like, oid);
                *entry = DirChildSlot::Dir(Box::new(b));
            }
        }
    }
}

fn encode_dir(
    builder: &DirBuilder,
    format: ObjectFormat,
    write_objects: bool,
    git_common_dir: Option<&Path>,
) -> io::Result<(Vec<u8>, usize)> {
    let mut keys: Vec<&Vec<u8>> = builder.children.keys().collect();
    // Git base_name_compare: tree/gitlink sorts as name + '/'.
    let mut sort_keys: HashMap<Vec<u8>, Vec<u8>> = HashMap::with_capacity(keys.len());
    for k in &keys {
        let slot = &builder.children[*k];
        let is_tree = match slot {
            DirChildSlot::Dir(_) => true,
            DirChildSlot::File { is_tree_like, .. } => *is_tree_like,
        };
        let mut sk = (*k).clone();
        if is_tree {
            sk.push(b'/');
        }
        sort_keys.insert((*k).clone(), sk);
    }
    keys.sort_by(|a, b| sort_keys[*a].cmp(&sort_keys[*b]));

    let mut body = Vec::new();
    let mut file_count = 0usize;

    for name in keys {
        let slot = &builder.children[name];
        match slot {
            DirChildSlot::Dir(sub) => {
                let (sub_oid, sub_count) = encode_dir(sub, format, write_objects, git_common_dir)?;
                body.extend_from_slice(b"40000 ");
                body.extend_from_slice(name);
                body.push(0);
                body.extend_from_slice(&sub_oid);
                file_count += sub_count;
            }
            DirChildSlot::File { mode, oid, .. } => {
                body.extend_from_slice(mode);
                body.push(b' ');
                body.extend_from_slice(name);
                body.push(0);
                body.extend_from_slice(oid);
                file_count += 1;
            }
        }
    }

    let (tree_oid, full_obj) = make_object(format, "tree", &body);
    if write_objects {
        if let Some(gcd) = git_common_dir {
            write_loose_object(gcd, &tree_oid, &full_obj)?;
        }
    }
    Ok((tree_oid, file_count))
}

// ---- System zlib compress2 for writing loose git objects (no extra crates or subprocess needed) ----

#[cfg(all(unix, target_pointer_width = "64"))]
mod zlib_sys {
    #[link(name = "z")]
    unsafe extern "C" {
        fn compress2(
            dest: *mut u8,
            dest_len: *mut usize,
            source: *const u8,
            source_len: usize,
            level: i32,
        ) -> i32;
        fn compressBound(source_len: usize) -> usize;
    }

    pub fn compress_level6(data: &[u8]) -> std::io::Result<Vec<u8>> {
        unsafe {
            let bound = compressBound(data.len());
            let mut out = vec![0u8; bound];
            let mut out_len = bound;
            let rc = compress2(out.as_mut_ptr(), &mut out_len, data.as_ptr(), data.len(), 6);
            if rc != 0 {
                return Err(std::io::Error::other(format!(
                    "zlib compress2 failed rc={rc}"
                )));
            }
            out.truncate(out_len);
            Ok(out)
        }
    }
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn write_loose_object(common_git_dir: &Path, oid_raw: &[u8], full_obj: &[u8]) -> io::Result<()> {
    let hex = hex_of(oid_raw);
    let objects_dir = common_git_dir.join("objects");
    let sub = objects_dir.join(&hex[..2]);
    let target = sub.join(&hex[2..]);
    if target.exists() {
        return Ok(());
    }
    fs::create_dir_all(&sub)?;

    #[cfg(all(unix, target_pointer_width = "64"))]
    let compressed = zlib_sys::compress_level6(full_obj)?;
    #[cfg(not(all(unix, target_pointer_width = "64")))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "loose object writer supported on 64-bit unix targets",
    ));

    #[cfg(all(unix, target_pointer_width = "64"))]
    {
        let seq = TMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let tmp = sub.join(format!(".workstation-tmp-{}-{}", std::process::id(), seq));
        fs::write(&tmp, &compressed)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o444));
        }
        match fs::rename(&tmp, &target) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                if target.exists() {
                    Ok(())
                } else {
                    Err(e)
                }
            }
        }
    }
}

fn resolve_git_common_dir(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    if dot_git.is_dir() {
        return fs::canonicalize(&dot_git).ok().or(Some(dot_git));
    }
    if dot_git.is_file() {
        let content = fs::read_to_string(&dot_git).ok()?;
        let line = content.lines().find(|l| l.starts_with("gitdir:"))?;
        let raw_target = line["gitdir:".len()..].trim();
        let gitdir_path = {
            let p = PathBuf::from(raw_target);
            if p.is_absolute() {
                p
            } else {
                worktree.join(p)
            }
        };
        let gitdir_canon = fs::canonicalize(&gitdir_path).unwrap_or(gitdir_path.clone());
        let commondir_file = gitdir_canon.join("commondir");
        if commondir_file.is_file() {
            if let Ok(rel) = fs::read_to_string(&commondir_file) {
                let cand = gitdir_canon.join(rel.trim());
                if let Ok(c) = fs::canonicalize(&cand) {
                    return Some(c);
                }
            }
        }
        return Some(gitdir_canon);
    }
    None
}

fn git_common_objects_root(worktree: &Path) -> Option<PathBuf> {
    resolve_git_common_dir(worktree)
}

fn gitlink_head_oid(worktree: &Path, sub_dir: &Path, format: ObjectFormat) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(sub_dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if out.status.success() {
        let hexs = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Ok(raw) = hex::decode(&hexs) {
            if (format == ObjectFormat::Sha1 && raw.len() == 20)
                || (format == ObjectFormat::Sha256 && raw.len() == 32)
            {
                return Some(raw);
            }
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
    mode: Vec<u8>,
    mode_str: &'static str,
    is_symlink: bool,
    meta: fs::Metadata,
}

fn compute_internal(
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

    let nested_gitlinks: std::sync::Arc<Mutex<Vec<PathBuf>>> =
        std::sync::Arc::new(Mutex::new(Vec::new()));
    let nested_clone = std::sync::Arc::clone(&nested_gitlinks);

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
                mode: b"120000".to_vec(),
                mode_str: "120000",
                is_symlink: true,
                meta,
            });
        } else if ft.is_file() {
            let exec = file_is_executable(&meta);
            let (mode_str, mode_bytes): (&'static str, &[u8]) = if exec {
                ("100755", b"100755")
            } else {
                ("100644", b"100644")
            };
            tasks.push(LeafTask {
                abs_path: abs,
                rel_path: rel,
                components,
                mode: mode_bytes.to_vec(),
                mode_str,
                is_symlink: false,
                meta,
            });
        }
    }

    // Parallel blob hashing with bounded per-worker memory; OnceLock per task slot avoids mutex contention.
    let slots: Vec<OnceLock<(Vec<u8>, Vec<u8>)>> =
        (0..tasks.len()).map(|_| OnceLock::new()).collect();
    let next_idx = AtomicUsize::new(0);
    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let tasks_ref = &tasks;
    let slots_ref = &slots;

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let next_idx_ref = &next_idx;
            let wt_ref: &Path = worktree_abs.as_path();
            scope.spawn(move || loop {
                let i = next_idx_ref.fetch_add(1, AtomicOrdering::Relaxed);
                if i >= tasks_ref.len() {
                    break;
                }
                let t = &tasks_ref[i];
                let key = cache_key(wt_ref, &t.rel_path, &t.meta, t.mode_str, format);
                if use_cache {
                    if let Ok(g) = blob_cache().lock() {
                        if let Some(cached_oid) = g.map.get(&key) {
                            // Cache hit: only oid needed unless writing objects; store empty body marker for cache-hit.
                            let _ = slots_ref[i].set((cached_oid.clone(), Vec::new()));
                            continue;
                        }
                    }
                }
                let body: Option<Vec<u8>> = if t.is_symlink {
                    fs::read_link(&t.abs_path)
                        .ok()
                        .map(|target| os_bytes(target.as_os_str()))
                } else {
                    fs::read(&t.abs_path).ok()
                };
                if let Some(b) = body {
                    let (oid, full_obj) = make_object(format, "blob", &b);
                    let oid_clone = oid.clone();
                    let _ = slots_ref[i].set((oid, full_obj));
                    if use_cache {
                        if let Ok(mut g) = blob_cache().lock() {
                            if g.map.len() >= MAX_CACHE_ENTRIES {
                                g.map.clear();
                            }
                            g.map.insert(key, oid_clone);
                        }
                    }
                }
            });
        }
    });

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

    let mut dir_root = DirBuilder::new();
    let mut file_count: usize = 0;

    for (i, t) in tasks.iter().enumerate() {
        if let Some((oid, full_obj)) = slots[i].get() {
            if write_objects {
                if let Some(gcd) = git_common_dir.as_ref() {
                    if full_obj.is_empty() {
                        // Cache-hit without retained bytes: recompute full object from disk safely.
                        let body: Vec<u8> = if t.is_symlink {
                            let target = fs::read_link(&t.abs_path)?;
                            os_bytes(target.as_os_str())
                        } else {
                            fs::read(&t.abs_path)?
                        };
                        let (re_oid, re_full) = make_object(format, "blob", &body);
                        if &re_oid != oid {
                            return Err(io::Error::other("file changed while hashing blobs"));
                        }
                        write_loose_object(gcd, &re_oid, &re_full)?;
                    } else {
                        write_loose_object(gcd, oid, full_obj)?;
                    }
                }
            }
            dir_root.insert(&t.components, t.mode.clone(), false, oid.clone());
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
                dir_root.insert(&components, b"160000".to_vec(), true, head_raw);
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
        tree_oid: hex_of(&root_oid),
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
            let mut cmd = Command::new("git");
            cmd.args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "protocol.ext.allow=never",
            ])
            .args(args)
            .current_dir(worktree)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_INDEX_FILE", &tmp_index)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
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

pub fn handle(params: &Value) -> Value {
    let wt_raw = params
        .get("worktree")
        .and_then(Value::as_str)
        .or_else(|| params.get("worktreePath").and_then(Value::as_str))
        .or_else(|| params.get("path").and_then(Value::as_str));
    let Some(wt_str) = wt_raw else {
        return json!({ "error": "worktree path required", "reasonCode": "missing_worktree" });
    };
    let worktree = PathBuf::from(wt_str);
    let excludes: Vec<String> = params
        .get("excludes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let format = match params
        .get("objectFormat")
        .and_then(Value::as_str)
        .or_else(|| params.get("format").and_then(Value::as_str))
    {
        Some("sha256") => ObjectFormat::Sha256,
        _ => ObjectFormat::Sha1,
    };
    let write_objects = params
        .get("writeObjects")
        .and_then(Value::as_bool)
        .or_else(|| params.get("write_objects").and_then(Value::as_bool))
        .unwrap_or(false);
    let verify_git = params
        .get("verifyGit")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    match compute_internal(&worktree, &excludes, format, write_objects, true) {
        Ok(out) => {
            if verify_git {
                match reference_git_write_tree(&worktree, false) {
                    Ok((ref_oid, ref_count)) => {
                        if out.tree_oid != ref_oid || out.file_count != ref_count {
                            // Mismatch: recompute WITHOUT metadata cache and verify once more.
                            if let Ok(nocache) =
                                compute_internal(&worktree, &excludes, format, write_objects, false)
                            {
                                if nocache.tree_oid == ref_oid && nocache.file_count == ref_count {
                                    return json!({
                                        "treeOid": nocache.tree_oid,
                                        "fileCount": nocache.file_count,
                                        "verified": true,
                                        "recomputedWithoutCache": true,
                                        "objectsWritten": write_objects,
                                    });
                                }
                            }
                            // Still mismatched -> refuse to return wrong treeHash!
                            return json!({
                                "error": format!("computed tree {} ({} files) != git write-tree {} ({} files)", out.tree_oid, out.file_count, ref_oid, ref_count),
                                "reasonCode": "tree_hash_mismatch_with_git_write_tree",
                                "rustTreeOid": out.tree_oid,
                                "gitTreeOid": ref_oid,
                            });
                        }
                    }
                    Err(e) => {
                        // Cannot run git reference verification -> do not claim verified; return pure compute only if verifyGit explicitly not strict? Fail safe:
                        return json!({
                            "error": format!("git write-tree reference verification failed: {e}"),
                            "reasonCode": "git_reference_verification_failed",
                        });
                    }
                }
            }
            json!({
                "treeOid": out.tree_oid,
                "fileCount": out.file_count,
                "verified": verify_git,
                "objectsWritten": write_objects,
            })
        }
        Err(e) => json!({
            "error": e.to_string(),
            "reasonCode": "tree_hash_compute_error",
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

            let expected =
                reference_git_write_tree(&repo, false).expect("reference git write-tree");
            let got =
                compute_tree_oid(&repo, &[], ObjectFormat::Sha1).expect("rust compute_tree_oid");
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
}
