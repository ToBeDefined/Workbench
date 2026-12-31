// Re-export pure design tokens and theme state from `workstation-ui-kit`.
// Host-environment theme persistence/loading lives here in the desktop adapter
// so `workstation-ui-kit` remains free of filesystem and environment I/O.
pub use workstation_ui_kit::tokens::*;

use std::path::{Path, PathBuf};

fn storage_file() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WORKSTATION_THEME_FILE")
        && !p.is_empty()
    {
        return Some(PathBuf::from(p));
    }
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join(".workstation/desktop-theme"))
}

fn persist_theme_id_to_path(path: &Path, id: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, id)
}

fn load_theme_id_from_path(path: &Path) -> Option<String> {
    let saved = std::fs::read_to_string(path).ok()?;
    let trimmed = saved.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn persist_theme_id(id: &str) -> std::io::Result<()> {
    if let Some(path) = storage_file() {
        persist_theme_id_to_path(&path, id)?;
    }
    Ok(())
}

pub fn init_from_storage() {
    if let Some(path) = storage_file()
        && let Some(saved_id) = load_theme_id_from_path(&path)
    {
        let _ = workstation_ui_kit::tokens::select_by_id(&saved_id);
    }
}

pub fn set_active_by_id(id: &str) -> bool {
    if !workstation_ui_kit::tokens::set_active_by_id(id) {
        return false;
    }
    let _ = persist_theme_id(id);
    true
}

#[cfg(test)]
mod host_theme_storage_tests {
    use super::*;

    #[test]
    fn persist_and_load_theme_id_round_trips() {
        let dir =
            std::env::temp_dir().join(format!("workstation-theme-test-{}", std::process::id()));
        let path = dir.join("nested").join("desktop-theme");
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(load_theme_id_from_path(&path), None);
        persist_theme_id_to_path(&path, "porcelain").expect("write theme id");
        assert_eq!(load_theme_id_from_path(&path).as_deref(), Some("porcelain"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_theme_id_trims_whitespace_and_ignores_blank_files() {
        let dir =
            std::env::temp_dir().join(format!("workstation-theme-ws-test-{}", std::process::id()));
        let path = dir.join("desktop-theme");
        let _ = std::fs::remove_dir_all(&dir);

        persist_theme_id_to_path(&path, "  frost\n").expect("write padded theme id");
        assert_eq!(load_theme_id_from_path(&path).as_deref(), Some("frost"));

        persist_theme_id_to_path(&path, "   \n\t ").expect("write blank theme id");
        assert_eq!(load_theme_id_from_path(&path), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
