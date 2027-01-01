use crate::hasher::{
    ObjectFormat, ObjectHasher, RawOid, STREAM_BUF_SIZE, format_git_header, hex_of,
};
#[cfg(all(unix, target_pointer_width = "64"))]
use crate::zlib_ffi::StreamDeflater;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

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

pub(crate) fn write_loose_object_parts(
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
            let mut deflater = StreamDeflater::new_level6(file, 16 * 1024)?;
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
pub(crate) fn write_loose_blob_file_streaming(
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
            let mut deflater = StreamDeflater::new_level6(dst, STREAM_BUF_SIZE)?;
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

pub(crate) fn resolve_git_common_dir(worktree: &Path) -> Option<PathBuf> {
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

pub(crate) fn git_common_objects_root(worktree: &Path) -> Option<PathBuf> {
    resolve_git_common_dir(worktree)
}
