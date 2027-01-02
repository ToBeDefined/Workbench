use serde::{Deserialize, Serialize};
use sha1::Digest as _;
use sha2::Digest as _;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
#[cfg(not(unix))]
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ObjectFormat {
    #[default]
    Sha1,
    Sha256,
}

/// Compact inline raw Git OID (20 bytes for SHA-1, 32 bytes for SHA-256) with zero heap allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RawOid {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

impl RawOid {
    pub(crate) fn as_slice(&self) -> &[u8] {
        match self {
            RawOid::Sha1(b) => b,
            RawOid::Sha256(b) => b,
        }
    }

    pub(crate) fn from_slice(format: ObjectFormat, bytes: &[u8]) -> Option<Self> {
        match format {
            ObjectFormat::Sha1 => bytes.try_into().ok().map(RawOid::Sha1),
            ObjectFormat::Sha256 => bytes.try_into().ok().map(RawOid::Sha256),
        }
    }
}

pub(crate) enum ObjectHasher {
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
}

impl ObjectHasher {
    pub(crate) fn new(format: ObjectFormat) -> Self {
        match format {
            ObjectFormat::Sha1 => Self::Sha1(sha1::Sha1::new()),
            ObjectFormat::Sha256 => Self::Sha256(sha2::Sha256::new()),
        }
    }

    pub(crate) fn update(&mut self, data: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(data),
            Self::Sha256(h) => h.update(data),
        }
    }

    pub(crate) fn finalize(self) -> RawOid {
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

pub(crate) const STREAM_BUF_SIZE: usize = 64 * 1024;

#[cfg(unix)]
pub(crate) fn os_bytes(s: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

#[cfg(not(unix))]
pub(crate) fn os_bytes(s: &OsStr) -> Vec<u8> {
    s.to_string_lossy().into_owned().into_bytes()
}

#[cfg(unix)]
pub(crate) fn file_is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.mode() & 0o111 != 0
}

#[cfg(not(unix))]
pub(crate) fn file_is_executable(_meta: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
pub(crate) fn mtime_nanos(meta: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    (meta.mtime().max(0) as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec() as u64)
}

#[cfg(not(unix))]
pub(crate) fn mtime_nanos(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

pub(crate) fn format_git_header<'a>(kind: &str, len: u64, buf: &'a mut [u8; 64]) -> &'a [u8] {
    let mut cursor = io::Cursor::new(&mut buf[..]);
    let _ = write!(cursor, "{kind} {len}\0");
    let pos = cursor.position() as usize;
    &buf[..pos]
}

pub(crate) fn hash_object_bytes(format: ObjectFormat, kind: &str, body: &[u8]) -> RawOid {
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
pub(crate) fn stream_hash_file(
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

pub(crate) fn hex_of(raw: &[u8]) -> String {
    hex::encode(raw)
}
