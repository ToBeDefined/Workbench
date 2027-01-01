use crate::hasher::{ObjectFormat, RawOid, mtime_nanos};
use std::borrow::Borrow;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// ---- Sharded bounded LRU metadata cache with zero-allocation borrowed lookups ----

const CACHE_SHARDS: usize = 64;
pub(crate) const MAX_CACHE_ENTRIES_PER_SHARD: usize = 1_024;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const MAX_CACHE_ENTRIES: usize = CACHE_SHARDS * MAX_CACHE_ENTRIES_PER_SHARD;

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
pub(crate) struct BlobCacheKeyRef<'a> {
    pub(crate) worktree: &'a Path,
    pub(crate) rel_path: &'a Path,
    pub(crate) mtime_ns: u64,
    pub(crate) size: u64,
    pub(crate) mode: &'static str,
    pub(crate) format: ObjectFormat,
}

impl<'a> BlobCacheKeyRef<'a> {
    pub(crate) fn new(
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

pub(crate) struct ShardedBlobCache {
    shards: Vec<Mutex<LruShard>>,
}

impl ShardedBlobCache {
    pub(crate) fn new(num_shards: usize, max_entries_per_shard: usize) -> Self {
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

    pub(crate) fn get(&self, key: &BlobCacheKeyRef<'_>) -> Option<RawOid> {
        let shard = &self.shards[self.shard_index(key)];
        shard.lock().ok()?.get(key)
    }

    pub(crate) fn insert(&self, key: BlobCacheKeyRef<'_>, oid: RawOid) {
        let shard = &self.shards[self.shard_index(&key)];
        if let Ok(mut g) = shard.lock() {
            g.insert(key, oid);
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.lock().map(|g| g.len()).unwrap_or(0))
            .sum()
    }

    #[cfg(test)]
    pub(crate) fn max_shard_len(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.lock().map(|g| g.len()).unwrap_or(0))
            .max()
            .unwrap_or(0)
    }
}

static BLOB_CACHE: OnceLock<ShardedBlobCache> = OnceLock::new();

pub(crate) fn blob_cache() -> &'static ShardedBlobCache {
    BLOB_CACHE.get_or_init(|| ShardedBlobCache::new(CACHE_SHARDS, MAX_CACHE_ENTRIES_PER_SHARD))
}
