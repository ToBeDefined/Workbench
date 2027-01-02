use super::MobileVerifySpec;
use super::ports::{MobileContext, run_tool_with};
use super::tools::{MobileToolBinsExt, android_home_with, shell_quote, svec};
use serde_json::Value;
use std::path::{Path, PathBuf};
use workstation_application::ports::MobileToolBins;

pub(super) async fn read_ios_bundle_id(app: &Path, ctx: &MobileContext) -> Option<String> {
    let info = app.join("Info.plist");
    if !tokio::fs::metadata(&info)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        return None;
    }
    let canon_app = std::fs::canonicalize(app).ok()?;
    let canon_info = std::fs::canonicalize(&info).ok()?;
    if !canon_info.starts_with(&canon_app)
        || workstation_application::driver_policy::has_sensitive_dir_component(&canon_info)
    {
        return None;
    }
    let info_str = canon_info.to_str()?;
    let (code, out, _, timed_out) = run_tool_with(
        ctx.runner.as_ref(),
        "/usr/bin/plutil",
        &svec(&["-extract", "CFBundleIdentifier", "raw", "-o", "-", info_str]),
        10_000,
    )
    .await;
    if code != 0 || timed_out {
        return None;
    }
    let s = out.trim().to_string();
    if !s.is_empty() { Some(s) } else { None }
}

pub(super) fn parse_xcodebuild_schemes_json(out: &str, proj_stem: &str) -> Option<String> {
    let v = serde_json::from_str::<Value>(out).ok()?;
    let sc = v
        .get("workspace")
        .and_then(|w| w.get("schemes"))
        .or_else(|| v.get("project").and_then(|p| p.get("schemes")))
        .and_then(Value::as_array)?;
    let names: Vec<&str> = sc.iter().filter_map(Value::as_str).collect();
    names
        .iter()
        .find(|n| **n == proj_stem)
        .or_else(|| names.first())
        .map(|s| s.to_string())
}

pub(super) fn parse_aapt2_badging(out: &str) -> (String, Option<String>) {
    let mut pkg = String::new();
    let mut act = None;
    for l in out.lines() {
        if l.starts_with("package: name='") {
            if let Some(s) = l.split('\'').nth(1) {
                pkg = s.to_string();
            }
        } else if l.starts_with("launchable-activity: name='")
            && let Some(s) = l.split('\'').nth(1)
        {
            act = Some(s.to_string());
        }
    }
    (pkg, act)
}

fn find_files_ext(dir: &Path, ext: &str, max_depth: usize, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > max_depth {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            if name == "Pods" || name == "node_modules" || name == "DerivedData" {
                continue;
            }
            find_files_ext(&p, ext, max_depth, depth + 1, out);
        } else if name.ends_with(ext) {
            out.push(p);
        }
    }
}

fn find_dirs_named_suffix(
    dir: &Path,
    suffix: &str,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > max_depth {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if name.ends_with(suffix) {
            out.push(p.clone());
            continue;
        }
        find_dirs_named_suffix(&p, suffix, depth + 1, max_depth, out);
    }
}

pub(crate) fn resolve_confined_ios_container_path(
    cwd: &Path,
    raw: &str,
    field: &str,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("mobile spec {} path is empty", field));
    }
    let canon_root = std::fs::canonicalize(cwd).map_err(|e| {
        format!(
            "workspace root '{}' cannot be canonicalized: {}",
            cwd.display(),
            e
        )
    })?;
    let raw_path = Path::new(trimmed);
    let candidate = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        if raw_path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        }) {
            return Err(format!(
                "mobile spec {} path '{}' escapes workspace root '{}' (workspace_root_forbidden)",
                field,
                trimmed,
                canon_root.display()
            ));
        }
        canon_root.join(raw_path)
    };
    let canon_candidate = std::fs::canonicalize(&candidate).map_err(|_| {
        format!(
            "mobile spec {} path '{}' does not exist or escapes workspace root '{}' (workspace_root_forbidden)",
            field,
            trimmed,
            canon_root.display()
        )
    })?;
    if !canon_candidate.starts_with(&canon_root)
        || workstation_application::driver_policy::has_sensitive_dir_component(&canon_candidate)
    {
        return Err(format!(
            "mobile spec {} path '{}' escapes workspace root '{}' (workspace_root_forbidden)",
            field,
            trimmed,
            canon_root.display()
        ));
    }
    Ok(canon_candidate)
}

pub(crate) fn resolve_confined_mobile_artifact_path(
    cwd: &Path,
    art_dir: &Path,
    raw: &str,
    field: &str,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("mobile spec {} path is empty", field));
    }
    let canon_cwd = std::fs::canonicalize(cwd).map_err(|e| {
        format!(
            "workspace root '{}' cannot be canonicalized: {}",
            cwd.display(),
            e
        )
    })?;
    let canon_art_dir = std::fs::canonicalize(art_dir).ok();
    let raw_path = Path::new(trimmed);
    let candidate = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        if raw_path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        }) {
            return Err(format!(
                "mobile spec {} path '{}' escapes workspace root '{}' (workspace_root_forbidden)",
                field,
                trimmed,
                canon_cwd.display()
            ));
        }
        canon_cwd.join(raw_path)
    };
    let canon_candidate = std::fs::canonicalize(&candidate).map_err(|_| {
        format!(
            "mobile spec {} path '{}' does not exist or escapes workspace root '{}' (workspace_root_forbidden)",
            field,
            trimmed,
            canon_cwd.display()
        )
    })?;
    let in_cwd = canon_candidate.starts_with(&canon_cwd);
    let in_art_dir = canon_art_dir
        .as_ref()
        .is_some_and(|art| canon_candidate.starts_with(art));
    if (!in_cwd && !in_art_dir)
        || workstation_application::driver_policy::has_sensitive_dir_component(raw_path)
        || workstation_application::driver_policy::has_sensitive_dir_component(&canon_candidate)
    {
        return Err(format!(
            "mobile spec {} path '{}' escapes workspace root '{}' (workspace_root_forbidden)",
            field,
            trimmed,
            canon_cwd.display()
        ));
    }
    Ok(canon_candidate)
}

pub(super) async fn build_ios_app(
    cwd: &Path,
    udid: &str,
    spec: &MobileVerifySpec,
    art_dir: &Path,
    tools: &MobileToolBins,
    ctx: &MobileContext,
) -> Result<(String, String), String> {
    let cwd_owned = cwd.to_path_buf();
    let (mut ws, mut proj) = tokio::task::spawn_blocking(move || {
        let mut ws = Vec::new();
        find_dirs_named_suffix(&cwd_owned, ".xcworkspace", 0, 3, &mut ws);
        ws.retain(|p| !p.to_string_lossy().contains("Pods/Pods.xcworkspace"));
        let mut proj = Vec::new();
        find_dirs_named_suffix(&cwd_owned, ".xcodeproj", 0, 3, &mut proj);
        (ws, proj)
    })
    .await
    .map_err(|e| format!("failed to scan iOS project directories: {}", e))?;

    let container_flag = if let Some(w) = spec.workspace.as_deref().filter(|s| !s.is_empty()) {
        let p = resolve_confined_ios_container_path(cwd, w, "workspace")?;
        Some(("-workspace", p))
    } else if !ws.is_empty() {
        ws.sort();
        Some(("-workspace", ws[0].clone()))
    } else if let Some(pr) = spec.project.as_deref().filter(|s| !s.is_empty()) {
        let p = resolve_confined_ios_container_path(cwd, pr, "project")?;
        Some(("-project", p))
    } else if !proj.is_empty() {
        proj.sort();
        Some(("-project", proj[0].clone()))
    } else {
        None
    };
    let Some((cflag, cpath)) = container_flag else {
        return Err(format!(
            "在 {} 下未找到 .xcworkspace 或 .xcodeproj（可配置 build_command 或 appPath）",
            cwd.display()
        ));
    };

    let xcrun = tools.xcrun_bin_with(ctx.env.as_ref());
    let mut scheme = spec.scheme.clone().unwrap_or_default();
    if scheme.is_empty() {
        let cstr = cpath.to_string_lossy().into_owned();
        let args = vec![cflag.to_string(), cstr, "-list".into(), "-json".into()];
        let (c, out, _, _) = run_tool_with(ctx.runner.as_ref(), &xcrun, &args, 60_000).await;
        let proj_stem = cpath
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if c == 0
            && let Some(found) = parse_xcodebuild_schemes_json(&out, &proj_stem)
        {
            scheme = found;
        }
        if scheme.is_empty() {
            scheme = proj_stem;
        }
    }

    let dd = art_dir.join("derived-data");
    let dd_s = dd.to_string_lossy().into_owned();
    let cstr = cpath.to_string_lossy().into_owned();
    let args = vec![
        cflag.to_string(),
        cstr,
        "-scheme".into(),
        scheme,
        "-sdk".into(),
        "iphonesimulator".into(),
        "-destination".into(),
        format!("platform=iOS Simulator,id={}", udid),
        "-derivedDataPath".into(),
        dd_s.clone(),
        "CODE_SIGNING_ALLOWED=NO".into(),
        "build".into(),
    ];
    let (code, stdout, stderr, to) =
        run_tool_with(ctx.runner.as_ref(), &xcrun, &args, 15 * 60_000).await;
    let combined = format!("{}\n{}", stderr, stdout);
    let log_path = art_dir.join("xcodebuild.log");
    let _ = tokio::fs::write(&log_path, combined.as_bytes()).await;
    if code != 0 || to {
        let d = workstation_log_digest::digest_text(
            &combined,
            workstation_log_digest::DigestLimits::default(),
        );
        return Err(format!(
            "xcodebuild exit={} timeout={}，日志: {}\n摘要: {}",
            code,
            to,
            log_path.display(),
            d.summary
        ));
    }

    let products_dir = dd.join("Build/Products");
    let mut apps = tokio::task::spawn_blocking(move || {
        let mut apps = Vec::new();
        find_dirs_named_suffix(&products_dir, ".app", 0, 3, &mut apps);
        apps.retain(|p| {
            !p.file_name()
                .map(|n| n.to_string_lossy().contains("UITests-Runner"))
                .unwrap_or(false)
        });
        apps
    })
    .await
    .map_err(|e| format!("failed to scan iOS build products: {}", e))?;
    if apps.is_empty() {
        return Err(format!("构建成功但未在 {} 找到 .app 产物", dd.display()));
    }
    apps.sort();
    let ap = apps[0].clone();
    let bid = read_ios_bundle_id(&ap, ctx).await.unwrap_or_default();
    Ok((ap.to_string_lossy().into_owned(), bid))
}

fn find_apk_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 7 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name == "androidTest" {
            continue;
        }
        if name == "outputs" {
            let apkdir = p.join("apk");
            let mut direct = Vec::new();
            find_files_ext(&apkdir, ".apk", 4, 0, &mut direct);
            out.extend(direct);
        } else {
            find_apk_files(&p, depth + 1, out);
        }
    }
}

pub(super) async fn build_android_apk(
    cwd: &Path,
    ctx: &MobileContext,
) -> Result<(String, String, Option<String>), String> {
    let gradlew_candidate = cwd.join("gradlew");
    let gradlew = if tokio::fs::metadata(&gradlew_candidate)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
    {
        gradlew_candidate
    } else {
        PathBuf::from("gradle")
    };
    let cmd = format!(
        "{} :app:assembleDebug",
        shell_quote(&gradlew.to_string_lossy())
    );
    let t = ctx
        .runner
        .run_shell_with_policy(&cmd, cwd, 15 * 60_000, "A2")
        .await;
    if t.exit_code != 0 || t.timed_out {
        let d = workstation_log_digest::digest_text(
            &(t.stderr.clone() + "\n" + &t.stdout),
            workstation_log_digest::DigestLimits::default(),
        );
        return Err(format!(
            "gradlew assembleDebug 失败 (exit={}, timeout={}): {}",
            t.exit_code, t.timed_out, d.summary
        ));
    }
    let cwd_owned = cwd.to_path_buf();
    let ah = android_home_with(ctx.env.as_ref());
    let (apk_opt, aapt2) = tokio::task::spawn_blocking(move || {
        let mut apks = Vec::new();
        find_apk_files(&cwd_owned, 0, &mut apks);
        apks.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        let apk_opt = apks.last().cloned();
        let mut aapt2 = None;
        if apk_opt.is_some()
            && let Some(ah) = ah
        {
            let bt = ah.join("build-tools");
            if let Ok(rd) = std::fs::read_dir(&bt) {
                let mut vers: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                vers.sort();
                for v in vers.iter().rev() {
                    let c = v.join("aapt2");
                    if c.is_file() {
                        aapt2 = Some(c);
                        break;
                    }
                }
            }
        }
        (apk_opt, aapt2)
    })
    .await
    .map_err(|e| format!("failed to scan Android build outputs: {}", e))?;

    let Some(apk) = apk_opt else {
        return Err("Gradle 构建完成但未找到 .apk 文件".into());
    };

    let mut pkg = String::new();
    let mut act = None;
    if let Some(bin) = aapt2 {
        let (c, out, _, _) = run_tool_with(
            ctx.runner.as_ref(),
            &bin.to_string_lossy(),
            &svec(&["dump", "badging", &apk.to_string_lossy()]),
            20_000,
        )
        .await;
        if c == 0 {
            let (parsed_pkg, parsed_act) = parse_aapt2_badging(&out);
            pkg = parsed_pkg;
            act = parsed_act;
        }
    }
    Ok((apk.to_string_lossy().into_owned(), pkg, act))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confined_ios_container_allows_inside_and_blocks_escapes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        let outside = tmp.path().join("outside");
        let inside_ws = root.join("ios/App.xcworkspace");
        let outside_ws = outside.join("Evil.xcworkspace");
        std::fs::create_dir_all(&inside_ws).unwrap();
        std::fs::create_dir_all(&outside_ws).unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_ws, root.join("ios/Escape.xcworkspace")).unwrap();

        // Valid relative path inside workspace root
        let resolved =
            resolve_confined_ios_container_path(&root, "ios/App.xcworkspace", "workspace").unwrap();
        assert_eq!(resolved, std::fs::canonicalize(&inside_ws).unwrap());

        // Valid absolute path inside workspace root
        let resolved_abs =
            resolve_confined_ios_container_path(&root, inside_ws.to_str().unwrap(), "workspace")
                .unwrap();
        assert_eq!(resolved_abs, std::fs::canonicalize(&inside_ws).unwrap());

        // Parent traversal escape rejected
        assert!(
            resolve_confined_ios_container_path(&root, "../outside/Evil.xcworkspace", "workspace")
                .is_err()
        );

        // Absolute path outside workspace root rejected
        assert!(
            resolve_confined_ios_container_path(&root, outside_ws.to_str().unwrap(), "project")
                .is_err()
        );

        // Symlink pointing outside workspace root rejected
        #[cfg(unix)]
        assert!(
            resolve_confined_ios_container_path(&root, "ios/Escape.xcworkspace", "workspace")
                .is_err()
        );
    }

    #[test]
    fn confined_mobile_artifact_allows_cwd_and_art_dir_and_blocks_escapes() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("workspace");
        let art_dir = tmp.path().join("artifacts/task-1");
        let outside = tmp.path().join("outside");

        let inside_app = cwd.join("build/Demo.app");
        let inside_apk = cwd.join("app/build/outputs/apk/debug/app-debug.apk");
        let art_app = art_dir.join("derived-data/Build/Products/Debug-iphonesimulator/Demo.app");
        let outside_apk = outside.join("evil.apk");
        let git_apk = cwd.join(".git/evil.apk");
        let ssh_app = cwd.join("build/.ssh/Secret.app");

        std::fs::create_dir_all(&inside_app).unwrap();
        std::fs::create_dir_all(inside_apk.parent().unwrap()).unwrap();
        std::fs::write(&inside_apk, b"apk").unwrap();
        std::fs::create_dir_all(&art_app).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(&outside_apk, b"evil").unwrap();
        std::fs::create_dir_all(git_apk.parent().unwrap()).unwrap();
        std::fs::write(&git_apk, b"git").unwrap();
        std::fs::create_dir_all(&ssh_app).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside_apk, cwd.join("build/escape.apk")).unwrap();
            std::os::unix::fs::symlink(&git_apk, cwd.join("build/git-link.apk")).unwrap();
        }

        // Valid relative paths inside cwd
        let resolved_app =
            resolve_confined_mobile_artifact_path(&cwd, &art_dir, "build/Demo.app", "appPath")
                .unwrap();
        assert_eq!(resolved_app, std::fs::canonicalize(&inside_app).unwrap());

        let resolved_apk = resolve_confined_mobile_artifact_path(
            &cwd,
            &art_dir,
            "app/build/outputs/apk/debug/app-debug.apk",
            "apkPath",
        )
        .unwrap();
        assert_eq!(resolved_apk, std::fs::canonicalize(&inside_apk).unwrap());

        // Valid server-built artifact inside art_dir
        let resolved_art = resolve_confined_mobile_artifact_path(
            &cwd,
            &art_dir,
            art_app.to_str().unwrap(),
            "appPath",
        )
        .unwrap();
        assert_eq!(resolved_art, std::fs::canonicalize(&art_app).unwrap());

        // Parent traversal rejected
        let err =
            resolve_confined_mobile_artifact_path(&cwd, &art_dir, "../outside/evil.apk", "apkPath")
                .unwrap_err();
        assert!(err.contains("workspace_root_forbidden"));

        // Absolute path outside cwd and art_dir rejected
        let err = resolve_confined_mobile_artifact_path(
            &cwd,
            &art_dir,
            outside_apk.to_str().unwrap(),
            "apkPath",
        )
        .unwrap_err();
        assert!(err.contains("workspace_root_forbidden"));

        // Sensitive directory components rejected
        for bad in [".git/evil.apk", "build/.ssh/Secret.app"] {
            let err =
                resolve_confined_mobile_artifact_path(&cwd, &art_dir, bad, "apkPath").unwrap_err();
            assert!(err.contains("workspace_root_forbidden"), "path={}", bad);
        }

        // Symlink escapes and symlinks into sensitive dirs rejected
        #[cfg(unix)]
        for link in ["build/escape.apk", "build/git-link.apk"] {
            let err =
                resolve_confined_mobile_artifact_path(&cwd, &art_dir, link, "apkPath").unwrap_err();
            assert!(err.contains("workspace_root_forbidden"), "link={}", link);
        }
    }
}
