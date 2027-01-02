use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedEditor {
    pub id: &'static str,
    pub name: &'static str,
    pub app_name: &'static str,
    pub cli_bin: Option<&'static str>,
}

struct EditorSpec {
    id: &'static str,
    name: &'static str,
    app_name: &'static str,
    app_bundle: &'static str,
    system_app_path: Option<&'static str>,
    cli_bin: Option<&'static str>,
}

const EDITORS: &[EditorSpec] = &[
    EditorSpec {
        id: "cursor",
        name: "Cursor",
        app_name: "Cursor",
        app_bundle: "Cursor.app",
        system_app_path: None,
        cli_bin: Some("cursor"),
    },
    EditorSpec {
        id: "vscode",
        name: "VS Code",
        app_name: "Visual Studio Code",
        app_bundle: "Visual Studio Code.app",
        system_app_path: None,
        cli_bin: Some("code"),
    },
    EditorSpec {
        id: "zed",
        name: "Zed",
        app_name: "Zed",
        app_bundle: "Zed.app",
        system_app_path: None,
        cli_bin: Some("zed"),
    },
    EditorSpec {
        id: "xcode",
        name: "Xcode",
        app_name: "Xcode",
        app_bundle: "Xcode.app",
        system_app_path: None,
        cli_bin: Some("xed"),
    },
    EditorSpec {
        id: "terminal",
        name: "Terminal",
        app_name: "Terminal",
        app_bundle: "Terminal.app",
        system_app_path: Some("/System/Applications/Utilities/Terminal.app"),
        cli_bin: None,
    },
];

fn spec_to_detected(spec: &EditorSpec) -> DetectedEditor {
    DetectedEditor {
        id: spec.id,
        name: spec.name,
        app_name: spec.app_name,
        cli_bin: spec.cli_bin,
    }
}

pub fn find_editor_spec(id_or_name: &str) -> Option<DetectedEditor> {
    let needle = id_or_name.trim().to_ascii_lowercase();
    EDITORS
        .iter()
        .find(|e| {
            e.id == needle
                || e.name.to_ascii_lowercase() == needle
                || e.app_name.to_ascii_lowercase() == needle
                || e.cli_bin.is_some_and(|b| b == needle)
        })
        .map(spec_to_detected)
}

fn cli_exists_in_path(bin: &str, path_var: Option<&std::ffi::OsStr>) -> bool {
    let Some(paths) = path_var else {
        return false;
    };
    for dir in std::env::split_paths(paths) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

fn app_bundle_exists(spec: &EditorSpec, home_dir: Option<&Path>) -> bool {
    if Path::new("/Applications").join(spec.app_bundle).exists() {
        return true;
    }
    if let Some(sys_path) = spec.system_app_path
        && Path::new(sys_path).exists()
    {
        return true;
    }
    if let Some(home) = home_dir
        && home.join("Applications").join(spec.app_bundle).exists()
    {
        return true;
    }
    false
}

/// Detects installed editors on demand (Cursor, VS Code, Zed, Xcode, Terminal).
/// Supports `WORKSTATION_DETECTED_EDITORS` (comma-separated IDs) for deterministic testing.
pub fn detect_installed_editors() -> Vec<DetectedEditor> {
    if let Ok(override_raw) = std::env::var("WORKSTATION_DETECTED_EDITORS") {
        let mut out = Vec::new();
        for tok in override_raw.split(',') {
            let trimmed = tok.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(ed) = find_editor_spec(trimmed)
                && !out
                    .iter()
                    .any(|existing: &DetectedEditor| existing.id == ed.id)
            {
                out.push(ed);
            }
        }
        return out;
    }

    let home_dir = std::env::var_os("HOME").map(PathBuf::from);
    let path_var = std::env::var_os("PATH");
    EDITORS
        .iter()
        .filter(|spec| {
            app_bundle_exists(spec, home_dir.as_deref())
                || spec
                    .cli_bin
                    .is_some_and(|bin| cli_exists_in_path(bin, path_var.as_deref()))
        })
        .map(spec_to_detected)
        .collect()
}

pub fn build_open_in_editor_command(
    editor: &DetectedEditor,
    target: &Path,
) -> (String, Vec<String>) {
    let target_str = target.to_string_lossy().into_owned();
    if let Ok(override_cmd) = std::env::var("WORKSTATION_OPEN_CMD")
        && !override_cmd.trim().is_empty()
    {
        return (
            override_cmd.trim().to_string(),
            vec!["editor".to_string(), editor.id.to_string(), target_str],
        );
    }

    if cfg!(target_os = "macos") {
        (
            "open".to_string(),
            vec!["-a".to_string(), editor.app_name.to_string(), target_str],
        )
    } else if let Some(bin) = editor.cli_bin
        && cli_exists_in_path(bin, std::env::var_os("PATH").as_deref())
    {
        (bin.to_string(), vec![target_str])
    } else {
        ("xdg-open".to_string(), vec![target_str])
    }
}

pub fn build_reveal_in_finder_command(target: &Path) -> (String, Vec<String>) {
    let target_str = target.to_string_lossy().into_owned();
    if let Ok(override_cmd) = std::env::var("WORKSTATION_OPEN_CMD")
        && !override_cmd.trim().is_empty()
    {
        return (
            override_cmd.trim().to_string(),
            vec!["finder".to_string(), target_str],
        );
    }

    if cfg!(target_os = "macos") {
        ("open".to_string(), vec!["-R".to_string(), target_str])
    } else {
        let dir = if target.is_file() {
            target.parent().unwrap_or(target)
        } else {
            target
        };
        (
            "xdg-open".to_string(),
            vec![dir.to_string_lossy().into_owned()],
        )
    }
}

fn validate_target_path(path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("target path is empty".to_string());
    }
    let p = PathBuf::from(trimmed);
    if !p.exists() {
        return Err(format!("path does not exist: {}", trimmed));
    }
    Ok(p)
}

pub fn open_in_editor(editor_id: &str, path: &str) -> Result<DetectedEditor, String> {
    let target = validate_target_path(path)?;
    let editor = find_editor_spec(editor_id)
        .ok_or_else(|| format!("unsupported editor '{}'", editor_id.trim()))?;
    let (program, args) = build_open_in_editor_command(&editor, &target);
    let status = Command::new(&program)
        .args(&args)
        .status()
        .map_err(|e| format!("failed to launch {} ({}): {}", editor.name, program, e))?;
    if !status.success() {
        return Err(format!(
            "{} exited with status {}",
            editor.name,
            status.code().unwrap_or(-1)
        ));
    }
    Ok(editor)
}

pub fn reveal_in_finder(path: &str) -> Result<PathBuf, String> {
    let target = validate_target_path(path)?;
    let (program, args) = build_reveal_in_finder_command(&target);
    let status = Command::new(&program)
        .args(&args)
        .status()
        .map_err(|e| format!("failed to reveal path ({}): {}", program, e))?;
    if !status.success() {
        return Err(format!(
            "{} exited with status {}",
            program,
            status.code().unwrap_or(-1)
        ));
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_editor_spec_matches_ids_names_and_cli_aliases() {
        assert_eq!(find_editor_spec("cursor").unwrap().name, "Cursor");
        assert_eq!(find_editor_spec("code").unwrap().id, "vscode");
        assert_eq!(find_editor_spec("VS Code").unwrap().id, "vscode");
        assert_eq!(find_editor_spec("zed").unwrap().name, "Zed");
        assert_eq!(find_editor_spec("xed").unwrap().id, "xcode");
        assert_eq!(find_editor_spec("terminal").unwrap().app_name, "Terminal");
        assert!(find_editor_spec("unknown-ide").is_none());
    }

    #[test]
    fn build_commands_respect_platform_and_args() {
        let cursor = find_editor_spec("cursor").unwrap();
        let (prog, args) = build_open_in_editor_command(&cursor, Path::new("/tmp/repo"));
        assert!(!prog.is_empty());
        assert!(args.iter().any(|a| a == "/tmp/repo"));

        let (f_prog, f_args) = build_reveal_in_finder_command(Path::new("/tmp/repo"));
        assert!(!f_prog.is_empty());
        assert!(f_args.iter().any(|a| a == "/tmp/repo"));
    }

    #[test]
    fn validate_target_path_rejects_empty_and_missing() {
        assert!(validate_target_path("   ").is_err());
        assert!(validate_target_path("/nonexistent/workstation/path/xyz").is_err());
        let td = tempfile::tempdir().unwrap();
        assert!(validate_target_path(td.path().to_str().unwrap()).is_ok());
    }
}
