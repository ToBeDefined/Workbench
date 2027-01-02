//! 工作区路径读写边界：限制在根目录内，并拒绝敏感凭证目录。

use super::has_sensitive_dir_component;
use std::path::PathBuf;

pub fn read_workspace_file(root_cwd: &str, req_path: &str) -> Result<String, String> {
    let base =
        std::fs::canonicalize(root_cwd).map_err(|e| format!("invalid workspace cwd: {}", e))?;
    let canon = std::fs::canonicalize(req_path)
        .map_err(|e| format!("cannot resolve path '{}': {}", req_path, e))?;
    if !canon.starts_with(&base) {
        return Err(format!(
            "read outside workspace root denied: {}",
            canon.display()
        ));
    }
    if has_sensitive_dir_component(&canon) {
        return Err("reading sensitive credential directories is forbidden".into());
    }
    let meta = std::fs::metadata(&canon).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > 8 * 1024 * 1024 {
        return Err("file exceeds 8MB read limit".into());
    }
    std::fs::read_to_string(&canon).map_err(|e| e.to_string())
}

pub fn resolve_write_path_in_workspace(root_cwd: &str, req_path: &str) -> Result<PathBuf, String> {
    let base =
        std::fs::canonicalize(root_cwd).map_err(|e| format!("invalid workspace cwd: {}", e))?;
    let raw = PathBuf::from(req_path);
    let target = if raw.is_absolute() {
        raw
    } else {
        base.join(&raw)
    };
    let resolved = if target.symlink_metadata().is_ok() {
        std::fs::canonicalize(&target).map_err(|e| format!("cannot resolve target: {}", e))?
    } else {
        let fname = target
            .file_name()
            .ok_or_else(|| "invalid target file name".to_string())?;
        let parent = target.parent().unwrap_or(&base);
        let pcanon = std::fs::canonicalize(parent)
            .map_err(|e| format!("cannot resolve parent dir: {}", e))?;
        pcanon.join(fname)
    };
    if !resolved.starts_with(&base) {
        return Err(format!(
            "write outside workspace root denied: {}",
            resolved.display()
        ));
    }
    if has_sensitive_dir_component(&resolved) {
        return Err("writing to sensitive credential directories is forbidden".into());
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_outside_workspace_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ws");
        std::fs::create_dir_all(&root).unwrap();
        let outside = dir.path().join("secret.txt");
        std::fs::write(&outside, "x").unwrap();
        let err =
            read_workspace_file(root.to_str().unwrap(), outside.to_str().unwrap()).unwrap_err();
        assert!(err.contains("outside workspace root"));
    }
}
