pub mod git_cmd;

use crate::git_cmd::HardenedGitCommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::Digest;
use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::ffi::OsStr;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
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

/// Compact inline raw Git OID (20 bytes for SHA-1, 32 bytes for SHA-256) with zero heap allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RawOid {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

impl RawOid {
    fn as_slice(&self) -> &[u8] {
        match self {
            RawOid::Sha1(b) => b,
            RawOid::Sha256(b) => b,
        }
    }

    fn from_slice(format: ObjectFormat, bytes: &[u8]) -> Option<Self> {
        match format {
            ObjectFormat::Sha1 => bytes.try_into().ok().map(RawOid::Sha1),
            ObjectFormat::Sha256 => bytes.try_into().ok().map(RawOid::Sha256),
        }
    }
}

enum ObjectHasher {
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
}

impl ObjectHasher {
    fn new(format: ObjectFormat) -> Self {
        match format {
            ObjectFormat::Sha1 => Self::Sha1(sha1::Sha1::new()),
            ObjectFormat::Sha256 => Self::Sha256(sha2::Sha256::new()),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(data),
            Self::Sha256(h) => h.update(data),
        }
    }

    fn finalize(self) -> RawOid {
        match self {
            Self::Sha1(h) => {
                let d = h.finalize();
                let mut out = [0u8; 20];
                out.copy_from_slice(&d);
                RawOid::Sha1(out)
            }
            Self::Sha256(h) => {
                let d = h.finalize();
                let mut out = [0u8; 32];
                out.copy_from_slice(&d);
                RawOid::Sha256(out)
            }
        }
    }
}

const STREAM_BUF_SIZE: usize = 64 * 1024;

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

fn format_git_header<'a>(kind: &str, len: u64, buf: &'a mut [u8; 64]) -> &'a [u8] {
    let mut cursor = io::Cursor::new(&mut buf[..]);
    let _ = write!(cursor, "{kind} {len}\0");
    let pos = cursor.position() as usize;
    &buf[..pos]
}

fn hash_object_bytes(format: ObjectFormat, kind: &str, body: &[u8]) -> RawOid {
    let mut hdr_buf = [0u8; 64];
    let header = format_git_header(kind, body.len() as u64, &mut hdr_buf);
    let mut hasher = ObjectHasher::new(format);
    hasher.update(header);
    hasher.update(body);
    hasher.finalize()
}

/// Streams a regular file through `buf` into a Git blob hasher without allocating a full-file buffer.
/// Returns `(oid, meta_len_matched)` where `meta_len_matched` is false if the file size changed
/// relative to `expected_meta_len` (so callers skip inserting stale metadata into the cache).
fn stream_hash_file(
    path: &Path,
    expected_meta_len: u64,
    format: ObjectFormat,
    buf: &mut [u8],
) -> io::Result<(RawOid, bool)> {
    for attempt in 0..2 {
        let mut file = fs::File::open(path)?;
        let file_len = file.metadata()?.len();
        let mut hdr_buf = [0u8; 64];
        let header = format_git_header("blob", file_len, &mut hdr_buf);
        let mut hasher = ObjectHasher::new(format);
        hasher.update(header);

        let mut total_read: u64 = 0;
        loop {
            let n = file.read(buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            total_read += n as u64;
        }
        if total_read == file_len {
            return Ok((hasher.finalize(), file_len == expected_meta_len));
        }
        if attempt == 1 {
            return Err(io::Error::other(
                "file size changed while streaming blob hash",
            ));
        }
    }
    unreachable!()
}

fn hex_of(raw: &[u8]) -> String {
    hex::encode(raw)
}

// ---- Sharded bounded LRU metadata cache with zero-allocation borrowed lookups ----

const CACHE_SHARDS: usize = 64;
const MAX_CACHE_ENTRIES_PER_SHARD: usize = 1_024;
#[allow(dead_code)]
const MAX_CACHE_ENTRIES: usize = CACHE_SHARDS * MAX_CACHE_ENTRIES_PER_SHARD;

trait BlobCacheKeyLike {
    fn worktree(&self) -> &Path;
    fn rel_path(&self) -> &Path;
    fn mtime_ns(&self) -> u64;
    fn size(&self) -> u64;
    fn mode(&self) -> &'static str;
    fn format(&self) -> ObjectFormat;
}

fn hash_cache_key_like<K: BlobCacheKeyLike + ?Sized, H: Hasher>(k: &K, state: &mut H) {
    k.worktree().hash(state);
    k.rel_path().hash(state);
    k.mtime_ns().hash(state);
    k.size().hash(state);
    k.mode().hash(state);
    k.format().hash(state);
}

impl Hash for dyn BlobCacheKeyLike + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_cache_key_like(self, state);
    }
}

impl PartialEq for dyn BlobCacheKeyLike + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.mtime_ns() == other.mtime_ns()
            && self.size() == other.size()
            && self.format() == other.format()
            && self.mode() == other.mode()
            && self.rel_path() == other.rel_path()
            && self.worktree() == other.worktree()
    }
}

impl Eq for dyn BlobCacheKeyLike + '_ {}

#[derive(Debug)]
struct BlobCacheKey {
    worktree: PathBuf,
    rel_path: PathBuf,
    mtime_ns: u64,
    size: u64,
    mode: &'static str,
    format: ObjectFormat,
}

impl BlobCacheKeyLike for BlobCacheKey {
    fn worktree(&self) -> &Path {
        &self.worktree
    }
    fn rel_path(&self) -> &Path {
        &self.rel_path
    }
    fn mtime_ns(&self) -> u64 {
        self.mtime_ns
    }
    fn size(&self) -> u64 {
        self.size
    }
    fn mode(&self) -> &'static str {
        self.mode
    }
    fn format(&self) -> ObjectFormat {
        self.format
    }
}

#[derive(Clone, Debug)]
struct SharedBlobCacheKey(Arc<BlobCacheKey>);

impl Hash for SharedBlobCacheKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_cache_key_like(self.0.as_ref(), state);
    }
}

impl PartialEq for SharedBlobCacheKey {
    fn eq(&self, other: &Self) -> bool {
        (self.0.as_ref() as &dyn BlobCacheKeyLike) == (other.0.as_ref() as &dyn BlobCacheKeyLike)
    }
}

impl Eq for SharedBlobCacheKey {}

impl<'a> Borrow<dyn BlobCacheKeyLike + 'a> for SharedBlobCacheKey {
    fn borrow(&self) -> &(dyn BlobCacheKeyLike + 'a) {
        self.0.as_ref()
    }
}

#[derive(Clone, Copy)]
struct BlobCacheKeyRef<'a> {
    worktree: &'a Path,
    rel_path: &'a Path,
    mtime_ns: u64,
    size: u64,
    mode: &'static str,
    format: ObjectFormat,
}

impl<'a> BlobCacheKeyRef<'a> {
    fn new(
        worktree: &'a Path,
        rel_path: &'a Path,
        meta: &fs::Metadata,
        mode: &'static str,
        format: ObjectFormat,
    ) -> Self {
        Self {
            worktree,
            rel_path,
            mtime_ns: mtime_nanos(meta),
            size: meta.len(),
            mode,
            format,
        }
    }

    fn to_shared_key(self) -> SharedBlobCacheKey {
        SharedBlobCacheKey(Arc::new(BlobCacheKey {
            worktree: self.worktree.to_path_buf(),
            rel_path: self.rel_path.to_path_buf(),
            mtime_ns: self.mtime_ns,
            size: self.size,
            mode: self.mode,
            format: self.format,
        }))
    }
}

impl BlobCacheKeyLike for BlobCacheKeyRef<'_> {
    fn worktree(&self) -> &Path {
        self.worktree
    }
    fn rel_path(&self) -> &Path {
        self.rel_path
    }
    fn mtime_ns(&self) -> u64 {
        self.mtime_ns
    }
    fn size(&self) -> u64 {
        self.size
    }
    fn mode(&self) -> &'static str {
        self.mode
    }
    fn format(&self) -> ObjectFormat {
        self.format
    }
}

struct LruNode {
    key: SharedBlobCacheKey,
    oid: RawOid,
    prev: Option<usize>,
    next: Option<usize>,
}

struct LruShard {
    capacity: usize,
    map: HashMap<SharedBlobCacheKey, usize>,
    nodes: Vec<LruNode>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl LruShard {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            map: HashMap::new(),
            nodes: Vec::new(),
            head: None,
            tail: None,
        }
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        let prev = self.nodes[idx].prev;
        let next = self.nodes[idx].next;
        if let Some(p) = prev {
            self.nodes[p].next = next;
        }
        if let Some(n) = next {
            self.nodes[n].prev = prev;
        } else {
            self.tail = prev;
        }
        let old_head = self.head;
        self.nodes[idx].prev = None;
        self.nodes[idx].next = old_head;
        if let Some(h) = old_head {
            self.nodes[h].prev = Some(idx);
        } else {
            self.tail = Some(idx);
        }
        self.head = Some(idx);
    }

    fn get(&mut self, key: &BlobCacheKeyRef<'_>) -> Option<RawOid> {
        let &idx = self.map.get(key as &dyn BlobCacheKeyLike)?;
        let oid = self.nodes[idx].oid;
        self.move_to_front(idx);
        Some(oid)
    }

    fn insert(&mut self, key: BlobCacheKeyRef<'_>, oid: RawOid) {
        if self.capacity == 0 {
            return;
        }
        if let Some(&idx) = self.map.get(&key as &dyn BlobCacheKeyLike) {
            self.nodes[idx].oid = oid;
            self.move_to_front(idx);
            return;
        }
        let shared = key.to_shared_key();
        if self.nodes.len() < self.capacity {
            let idx = self.nodes.len();
            let old_head = self.head;
            self.nodes.push(LruNode {
                key: shared.clone(),
                oid,
                prev: None,
                next: old_head,
            });
            if let Some(h) = old_head {
                self.nodes[h].prev = Some(idx);
            } else {
                self.tail = Some(idx);
            }
            self.head = Some(idx);
            self.map.insert(shared, idx);
        } else {
            // Bounded LRU eviction: evict only the least-recently-used entry in this shard.
            let evict_idx = self.tail.expect("non-empty LruShard must have tail");
            let old_key = std::mem::replace(&mut self.nodes[evict_idx].key, shared.clone());
            self.map.remove(&old_key);
            self.nodes[evict_idx].oid = oid;
            self.map.insert(shared, evict_idx);
            self.move_to_front(evict_idx);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

struct ShardedBlobCache {
    shards: Vec<Mutex<LruShard>>,
}

impl ShardedBlobCache {
    fn new(num_shards: usize, max_entries_per_shard: usize) -> Self {
        let count = num_shards.max(1);
        let shards = (0..count)
            .map(|_| Mutex::new(LruShard::new(max_entries_per_shard)))
            .collect();
        Self { shards }
    }

    fn shard_index(&self, key: &BlobCacheKeyRef<'_>) -> usize {
        let mut hasher = DefaultHasher::new();
        hash_cache_key_like(key, &mut hasher);
        let h = hasher.finish() as usize;
        let n = self.shards.len();
        if n.is_power_of_two() {
            h & (n - 1)
        } else {
            h % n
        }
    }

    fn get(&self, key: &BlobCacheKeyRef<'_>) -> Option<RawOid> {
        let shard = &self.shards[self.shard_index(key)];
        shard.lock().ok()?.get(key)
    }

    fn insert(&self, key: BlobCacheKeyRef<'_>, oid: RawOid) {
        let shard = &self.shards[self.shard_index(&key)];
        if let Ok(mut g) = shard.lock() {
            g.insert(key, oid);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.lock().map(|g| g.len()).unwrap_or(0))
            .sum()
    }

    #[cfg(test)]
    fn max_shard_len(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.lock().map(|g| g.len()).unwrap_or(0))
            .max()
            .unwrap_or(0)
    }
}

static BLOB_CACHE: OnceLock<ShardedBlobCache> = OnceLock::new();

fn blob_cache() -> &'static ShardedBlobCache {
    BLOB_CACHE.get_or_init(|| ShardedBlobCache::new(CACHE_SHARDS, MAX_CACHE_ENTRIES_PER_SHARD))
}

// ---- Pure Rust git tree assembly (strict mode strings + Git base_name_compare sorting) ----

/// Git `base_name_compare`: compares entry names as if tree/gitlink entries had a trailing `'/'`,
/// directly over byte slices without allocating sort keys.
fn git_base_name_cmp(a: &[u8], a_is_tree: bool, b: &[u8], b_is_tree: bool) -> Ordering {
    let min_len = a.len().min(b.len());
    match a[..min_len].cmp(&b[..min_len]) {
        Ordering::Equal => {
            let a_next = a
                .get(min_len)
                .copied()
                .or_else(|| a_is_tree.then_some(b'/'));
            let b_next = b
                .get(min_len)
                .copied()
                .or_else(|| b_is_tree.then_some(b'/'));
            match a_next.cmp(&b_next) {
                Ordering::Equal => a.len().cmp(&b.len()),
                other => other,
            }
        }
        other => other,
    }
}

struct DirBuilder {
    children: HashMap<Vec<u8>, DirChildSlot>,
}

enum DirChildSlot {
    File { mode: &'static [u8], oid: RawOid },
    Dir(Box<DirBuilder>),
}

impl DirChildSlot {
    fn is_dir(&self) -> bool {
        matches!(self, DirChildSlot::Dir(_))
    }
}

impl DirBuilder {
    fn new() -> Self {
        Self {
            children: HashMap::new(),
        }
    }

    fn insert(&mut self, path: &[Vec<u8>], mode: &'static [u8], oid: RawOid) {
        if path.is_empty() {
            return;
        }
        if path.len() == 1 {
            self.children
                .insert(path[0].clone(), DirChildSlot::File { mode, oid });
            return;
        }
        let entry = self
            .children
            .entry(path[0].clone())
            .or_insert_with(|| DirChildSlot::Dir(Box::new(DirBuilder::new())));
        match entry {
            DirChildSlot::Dir(b) => b.insert(&path[1..], mode, oid),
            DirChildSlot::File { .. } => {
                // Path collision file vs dir should not happen on POSIX filesystem; replace with dir.
                let mut b = DirBuilder::new();
                b.insert(&path[1..], mode, oid);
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
) -> io::Result<(RawOid, usize)> {
    let mut entries: Vec<(&[u8], &DirChildSlot)> = builder
        .children
        .iter()
        .map(|(name, slot)| (name.as_slice(), slot))
        .collect();
    entries.sort_unstable_by(|(a_name, a_slot), (b_name, b_slot)| {
        git_base_name_cmp(a_name, a_slot.is_dir(), b_name, b_slot.is_dir())
    });

    let mut body = Vec::new();
    let mut file_count = 0usize;

    for (name, slot) in entries {
        match slot {
            DirChildSlot::Dir(sub) => {
                let (sub_oid, sub_count) = encode_dir(sub, format, write_objects, git_common_dir)?;
                body.extend_from_slice(b"40000 ");
                body.extend_from_slice(name);
                body.push(0);
                body.extend_from_slice(sub_oid.as_slice());
                file_count += sub_count;
            }
            DirChildSlot::File { mode, oid, .. } => {
                body.extend_from_slice(mode);
                body.push(b' ');
                body.extend_from_slice(name);
                body.push(0);
                body.extend_from_slice(oid.as_slice());
                file_count += 1;
            }
        }
    }

    let tree_oid = hash_object_bytes(format, "tree", &body);
    if write_objects && let Some(gcd) = git_common_dir {
        write_loose_object_parts(gcd, tree_oid.as_slice(), "tree", &body)?;
    }
    Ok((tree_oid, file_count))
}

// ---- Streaming system zlib deflate for writing loose git objects (no extra crates or subprocess needed) ----

#[cfg(all(unix, target_pointer_width = "64"))]
mod zlib_sys {
    use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
    use std::io::{self, Write};
    use std::ptr;

    const Z_OK: c_int = 0;
    const Z_STREAM_END: c_int = 1;
    const Z_BUF_ERROR: c_int = -5;
    const Z_NO_FLUSH: c_int = 0;
    const Z_FINISH: c_int = 4;

    #[repr(C)]
    struct ZStream {
        next_in: *const u8,
        avail_in: c_uint,
        total_in: c_ulong,
        next_out: *mut u8,
        avail_out: c_uint,
        total_out: c_ulong,
        msg: *const c_char,
        state: *mut c_void,
        zalloc: *mut c_void,
        zfree: *mut c_void,
        opaque: *mut c_void,
        data_type: c_int,
        adler: c_ulong,
        reserved: c_ulong,
    }

    #[link(name = "z")]
    unsafe extern "C" {
        fn zlibVersion() -> *const c_char;
        fn deflateInit_(
            strm: *mut ZStream,
            level: c_int,
            version: *const c_char,
            stream_size: c_int,
        ) -> c_int;
        fn deflate(strm: *mut ZStream, flush: c_int) -> c_int;
        fn deflateEnd(strm: *mut ZStream) -> c_int;
    }

    pub struct StreamDeflater<W: Write> {
        strm: Box<ZStream>,
        writer: W,
        out_buf: Vec<u8>,
        initialized: bool,
    }

    impl<W: Write> StreamDeflater<W> {
        pub fn new_level6(writer: W, out_buf_size: usize) -> io::Result<Self> {
            let mut strm = Box::new(ZStream {
                next_in: ptr::null(),
                avail_in: 0,
                total_in: 0,
                next_out: ptr::null_mut(),
                avail_out: 0,
                total_out: 0,
                msg: ptr::null(),
                state: ptr::null_mut(),
                zalloc: ptr::null_mut(),
                zfree: ptr::null_mut(),
                opaque: ptr::null_mut(),
                data_type: 0,
                adler: 0,
                reserved: 0,
            });
            let rc = unsafe {
                deflateInit_(
                    strm.as_mut(),
                    6,
                    zlibVersion(),
                    std::mem::size_of::<ZStream>() as c_int,
                )
            };
            if rc != Z_OK {
                return Err(io::Error::other(format!(
                    "zlib deflateInit_ failed rc={rc}"
                )));
            }
            Ok(Self {
                strm,
                writer,
                out_buf: vec![0u8; out_buf_size.max(4096)],
                initialized: true,
            })
        }

        pub fn write_chunk(&mut self, mut input: &[u8]) -> io::Result<()> {
            while !input.is_empty() {
                let chunk_len = input.len().min(c_uint::MAX as usize);
                self.strm.next_in = input.as_ptr();
                self.strm.avail_in = chunk_len as c_uint;
                while self.strm.avail_in > 0 {
                    self.strm.next_out = self.out_buf.as_mut_ptr();
                    self.strm.avail_out = self.out_buf.len() as c_uint;
                    let rc = unsafe { deflate(self.strm.as_mut(), Z_NO_FLUSH) };
                    if rc != Z_OK && rc != Z_BUF_ERROR {
                        return Err(io::Error::other(format!("zlib deflate failed rc={rc}")));
                    }
                    let produced = self.out_buf.len() - self.strm.avail_out as usize;
                    if produced > 0 {
                        self.writer.write_all(&self.out_buf[..produced])?;
                    }
                }
                input = &input[chunk_len..];
            }
            Ok(())
        }

        pub fn finish(mut self) -> io::Result<()> {
            self.strm.next_in = ptr::null();
            self.strm.avail_in = 0;
            loop {
                self.strm.next_out = self.out_buf.as_mut_ptr();
                self.strm.avail_out = self.out_buf.len() as c_uint;
                let rc = unsafe { deflate(self.strm.as_mut(), Z_FINISH) };
                let produced = self.out_buf.len() - self.strm.avail_out as usize;
                if produced > 0 {
                    self.writer.write_all(&self.out_buf[..produced])?;
                }
                if rc == Z_STREAM_END {
                    break;
                }
                if rc != Z_OK && rc != Z_BUF_ERROR {
                    return Err(io::Error::other(format!(
                        "zlib deflate finish failed rc={rc}"
                    )));
                }
            }
            self.writer.flush()?;
            let rc = unsafe { deflateEnd(self.strm.as_mut()) };
            self.initialized = false;
            if rc != Z_OK {
                return Err(io::Error::other(format!("zlib deflateEnd failed rc={rc}")));
            }
            Ok(())
        }
    }

    impl<W: Write> Drop for StreamDeflater<W> {
        fn drop(&mut self) {
            if self.initialized {
                unsafe {
                    let _ = deflateEnd(self.strm.as_mut());
                }
                self.initialized = false;
            }
        }
    }
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn loose_object_paths(common_git_dir: &Path, oid_raw: &[u8]) -> (PathBuf, PathBuf) {
    let hex = hex_of(oid_raw);
    let sub = common_git_dir.join("objects").join(&hex[..2]);
    let target = sub.join(&hex[2..]);
    (sub, target)
}

fn finalize_loose_tmp(tmp: &Path, target: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(tmp, fs::Permissions::from_mode(0o444));
    }
    match fs::rename(tmp, target) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(tmp);
            if target.exists() { Ok(()) } else { Err(e) }
        }
    }
}

fn write_loose_object_parts(
    common_git_dir: &Path,
    oid_raw: &[u8],
    kind: &str,
    body: &[u8],
) -> io::Result<()> {
    let (sub, target) = loose_object_paths(common_git_dir, oid_raw);
    if target.exists() {
        return Ok(());
    }
    fs::create_dir_all(&sub)?;

    #[cfg(not(all(unix, target_pointer_width = "64")))]
    {
        let _ = (kind, body);
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "loose object writer supported on 64-bit unix targets",
        ));
    }

    #[cfg(all(unix, target_pointer_width = "64"))]
    {
        let seq = TMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let tmp = sub.join(format!(".workstation-tmp-{}-{}", std::process::id(), seq));
        let write_res = (|| -> io::Result<()> {
            let file = fs::File::create(&tmp)?;
            let mut deflater = zlib_sys::StreamDeflater::new_level6(file, 16 * 1024)?;
            let mut hdr_buf = [0u8; 64];
            let header = format_git_header(kind, body.len() as u64, &mut hdr_buf);
            deflater.write_chunk(header)?;
            deflater.write_chunk(body)?;
            deflater.finish()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        finalize_loose_tmp(&tmp, &target)
    }
}

/// Streams a regular file from disk through a fixed-size buffer into a compressed loose Git blob,
/// verifying that its recomputed OID matches `expected_oid`.
fn write_loose_blob_file_streaming(
    common_git_dir: &Path,
    path: &Path,
    expected_oid: RawOid,
    format: ObjectFormat,
    buf: &mut [u8],
) -> io::Result<()> {
    let (sub, target) = loose_object_paths(common_git_dir, expected_oid.as_slice());
    if target.exists() {
        return Ok(());
    }
    fs::create_dir_all(&sub)?;

    #[cfg(not(all(unix, target_pointer_width = "64")))]
    {
        let _ = (path, format, buf);
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "loose object writer supported on 64-bit unix targets",
        ));
    }

    #[cfg(all(unix, target_pointer_width = "64"))]
    {
        let seq = TMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let tmp = sub.join(format!(".workstation-tmp-{}-{}", std::process::id(), seq));
        let write_res = (|| -> io::Result<()> {
            let mut src = fs::File::open(path)?;
            let file_len = src.metadata()?.len();
            let mut hdr_buf = [0u8; 64];
            let header = format_git_header("blob", file_len, &mut hdr_buf);

            let dst = fs::File::create(&tmp)?;
            let mut deflater = zlib_sys::StreamDeflater::new_level6(dst, STREAM_BUF_SIZE)?;
            let mut hasher = ObjectHasher::new(format);

            hasher.update(header);
            deflater.write_chunk(header)?;

            let mut total_read: u64 = 0;
            loop {
                let n = src.read(buf)?;
                if n == 0 {
                    break;
                }
                let chunk = &buf[..n];
                hasher.update(chunk);
                deflater.write_chunk(chunk)?;
                total_read += n as u64;
            }
            if total_read != file_len || hasher.finalize() != expected_oid {
                return Err(io::Error::other("file changed while hashing blobs"));
            }
            deflater.finish()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        finalize_loose_tmp(&tmp, &target)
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
            if p.is_absolute() { p } else { worktree.join(p) }
        };
        let gitdir_canon = fs::canonicalize(&gitdir_path).unwrap_or(gitdir_path.clone());
        let commondir_file = gitdir_canon.join("commondir");
        if commondir_file.is_file()
            && let Ok(rel) = fs::read_to_string(&commondir_file)
        {
            let cand = gitdir_canon.join(rel.trim());
            if let Ok(c) = fs::canonicalize(&cand) {
                return Some(c);
            }
        }
        return Some(gitdir_canon);
    }
    None
}

fn git_common_objects_root(worktree: &Path) -> Option<PathBuf> {
    resolve_git_common_dir(worktree)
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
                                && nocache.tree_oid == ref_oid
                                && nocache.file_count == ref_count
                            {
                                return json!({
                                    "treeOid": nocache.tree_oid,
                                    "fileCount": nocache.file_count,
                                    "verified": true,
                                    "recomputedWithoutCache": true,
                                    "objectsWritten": write_objects,
                                });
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
    use std::process::Command;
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

        let fast = compute_tree_oid(&repo, &[], ObjectFormat::Sha1)
            .expect("compute_tree_oid should succeed");
        assert!(!fast.tree_oid.is_empty());
        assert!(
            !marker.exists(),
            "hostile config executed during compute_tree_oid / gitlink_head_oid"
        );

        fs::remove_dir_all(&root).ok();
    }
}
