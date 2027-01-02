//! 本地路径安全辅助（原 server workspace/drivers 中的纯函数下沉）。

use std::path::Path;
use workstation_application::driver_policy::has_sensitive_dir_component;

/// 判断规范化路径是否落在 server home 内。
pub fn is_inside_server_home(canon_path: &Path, server_home: &Path) -> bool {
    let canon_home =
        std::fs::canonicalize(server_home).unwrap_or_else(|_| server_home.to_path_buf());
    canon_path.starts_with(&canon_home)
}

/// 在 workspace 根内安全读取文本文件（含敏感目录与大小限制）。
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
