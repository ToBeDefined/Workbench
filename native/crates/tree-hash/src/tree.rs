use crate::hasher::{ObjectFormat, RawOid, hash_object_bytes};
use crate::loose_object::write_loose_object_parts;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::io;
use std::path::Path;

// ---- Pure Rust git tree assembly (strict mode strings + Git base_name_compare sorting) ----

/// Git `base_name_compare`: compares entry names as if tree/gitlink entries had a trailing `'/'`,
/// directly over byte slices without allocating sort keys.
pub(crate) fn git_base_name_cmp(a: &[u8], a_is_tree: bool, b: &[u8], b_is_tree: bool) -> Ordering {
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

pub(crate) struct DirBuilder {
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
    pub(crate) fn new() -> Self {
        Self {
            children: HashMap::new(),
        }
    }

    pub(crate) fn insert(&mut self, path: &[Vec<u8>], mode: &'static [u8], oid: RawOid) {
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

pub(crate) fn encode_dir(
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
