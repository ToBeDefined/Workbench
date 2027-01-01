use crate::types::{PromptAttachment, RpcError, RpcResult, truncate_chars};
use base64::Engine;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};

pub const MAX_ATTACHMENTS_PER_PROMPT: usize = 8;
pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024; // 4 MiB decoded per image
pub const MAX_TOTAL_PAYLOAD_BYTES: usize = 12 * 1024 * 1024; // 12 MiB total across attachments
pub const MAX_FILE_CONTEXT_BYTES: usize = 64 * 1024; // 64 KiB per file/diff context block
pub const ALLOWED_IMAGE_MIME_TYPES: &[&str] =
    &["image/png", "image/jpeg", "image/webp", "image/gif"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedAttachment {
    File {
        path: String,
        name: String,
        uri: String,
        mime_type: String,
        content: String,
        truncated: bool,
    },
    Diff {
        path: Option<String>,
        label: String,
        uri: String,
        patch: String,
        truncated: bool,
    },
    Image {
        name: String,
        mime_type: String,
        data: String,
        byte_size: usize,
    },
}

pub fn is_allowed_image_mime(mime: &str) -> bool {
    let normalized = mime.trim().to_ascii_lowercase();
    ALLOWED_IMAGE_MIME_TYPES.contains(&normalized.as_str())
}

fn guess_text_mime(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".rs") {
        "text/x-rust"
    } else if lower.ends_with(".ts") || lower.ends_with(".tsx") {
        "text/typescript"
    } else if lower.ends_with(".js") || lower.ends_with(".jsx") {
        "text/javascript"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".md") {
        "text/markdown"
    } else if lower.ends_with(".toml") {
        "application/toml"
    } else if lower.ends_with(".yaml") || lower.ends_with(".yml") {
        "application/yaml"
    } else if lower.ends_with(".py") {
        "text/x-python"
    } else if lower.ends_with(".sh") {
        "text/x-shellscript"
    } else {
        "text/plain"
    }
}

fn is_forbidden_server_home_path(canon_path: &Path, server_home: &Path) -> bool {
    if !crate::workspace::is_inside_server_home(canon_path, server_home) {
        return false;
    }
    let canon_home =
        std::fs::canonicalize(server_home).unwrap_or_else(|_| server_home.to_path_buf());
    let in_worktrees = canon_path.starts_with(canon_home.join("worktrees"));
    let in_pool = canon_path.starts_with(canon_home.join("pool"));
    !(in_worktrees || in_pool)
}

fn validate_relative_workspace_path(
    cwd: &Path,
    server_home: &Path,
    raw_path: &str,
    must_exist: bool,
) -> RpcResult<(PathBuf, PathBuf)> {
    let root = std::fs::canonicalize(cwd)
        .map_err(|e| RpcError::not_found(format!("workspace root does not exist: {}", e)))?;
    if is_forbidden_server_home_path(&root, server_home) {
        return Err(RpcError::forbidden(
            "reading server home directory is forbidden",
        ));
    }
    if crate::drivers::has_sensitive_dir_component(&root) {
        return Err(RpcError::forbidden(
            "reading sensitive or .git directories is forbidden",
        ));
    }

    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(RpcError::invalid("attachment file path must not be empty"));
    }
    let rel_path = Path::new(trimmed);
    if rel_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(RpcError::forbidden(format!(
            "attachment path '{}' escapes workspace root",
            trimmed
        )));
    }
    let joined = if rel_path.is_absolute() {
        rel_path.to_path_buf()
    } else {
        root.join(rel_path)
    };
    if crate::drivers::has_sensitive_dir_component(&joined) {
        return Err(RpcError::forbidden(
            "reading sensitive or .git directories is forbidden",
        ));
    }
    if rel_path.is_absolute() && !joined.exists() && !joined.starts_with(&root) {
        return Err(RpcError::forbidden(format!(
            "attachment path '{}' escapes workspace root",
            trimmed
        )));
    }
    if must_exist || joined.exists() {
        let canon = std::fs::canonicalize(&joined).map_err(|e| {
            RpcError::forbidden(format!(
                "cannot resolve attachment path '{}': {}",
                trimmed, e
            ))
        })?;
        if !canon.starts_with(&root) {
            return Err(RpcError::forbidden(format!(
                "attachment path '{}' resolves outside workspace root",
                trimmed
            )));
        }
        if is_forbidden_server_home_path(&canon, server_home) {
            return Err(RpcError::forbidden(
                "reading server home directory is forbidden",
            ));
        }
        if crate::drivers::has_sensitive_dir_component(&canon) {
            return Err(RpcError::forbidden(
                "reading sensitive or .git directories is forbidden",
            ));
        }
        Ok((root, canon))
    } else {
        if crate::drivers::has_sensitive_dir_component(&joined) {
            return Err(RpcError::forbidden(
                "reading sensitive or .git directories is forbidden",
            ));
        }
        Ok((root, joined))
    }
}

fn decode_and_validate_image(data: &str, mime_type: &str) -> RpcResult<(String, String, usize)> {
    let mime = mime_type.trim().to_ascii_lowercase();
    if !is_allowed_image_mime(&mime) {
        return Err(RpcError::invalid(format!(
            "unsupported image MIME type '{}'; allowed: {}",
            mime_type,
            ALLOWED_IMAGE_MIME_TYPES.join(", ")
        )));
    }
    let cleaned: String = data.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return Err(RpcError::invalid("image attachment data must not be empty"));
    }
    // Reject obviously oversized base64 before allocating full decode buffer.
    let max_b64_len = MAX_IMAGE_BYTES.div_ceil(3) * 4 + 8;
    if cleaned.len() > max_b64_len {
        return Err(RpcError::invalid(format!(
            "image attachment exceeds {} byte limit",
            MAX_IMAGE_BYTES
        )));
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&cleaned)
        .map_err(|e| RpcError::invalid(format!("invalid base64 image data: {}", e)))?;
    if decoded.is_empty() {
        return Err(RpcError::invalid("image attachment decoded to 0 bytes"));
    }
    if decoded.len() > MAX_IMAGE_BYTES {
        return Err(RpcError::invalid(format!(
            "image attachment ({} bytes) exceeds {} byte limit",
            decoded.len(),
            MAX_IMAGE_BYTES
        )));
    }
    Ok((cleaned, mime, decoded.len()))
}

/// Validates attachment count, MIME types, sizes, and workspace path safety synchronously
/// (without reading file contents or running git diff).
pub fn validate_attachments(
    cwd: &Path,
    server_home: &Path,
    attachments: &[PromptAttachment],
) -> RpcResult<()> {
    if attachments.is_empty() {
        return Ok(());
    }
    if attachments.len() > MAX_ATTACHMENTS_PER_PROMPT {
        return Err(RpcError::invalid(format!(
            "too many attachments ({}); maximum is {}",
            attachments.len(),
            MAX_ATTACHMENTS_PER_PROMPT
        )));
    }

    let mut total_bytes: usize = 0;
    for att in attachments {
        match att {
            PromptAttachment::File {
                path, uri, content, ..
            } => {
                // If an embedded text block was supplied (e.g. via ACP embeddedContext),
                // validate path safety if it refers to a workspace path; otherwise validate
                // that the referenced file exists inside the workspace root.
                if let Some(inline) = content {
                    if let Some(u) = uri.as_deref()
                        && let Some(stripped) = u.strip_prefix("file://")
                    {
                        let candidate = Path::new(stripped);
                        if candidate.is_absolute() {
                            let root = std::fs::canonicalize(cwd).map_err(|e| {
                                RpcError::not_found(format!("workspace root does not exist: {}", e))
                            })?;
                            if let Ok(canon) = std::fs::canonicalize(candidate) {
                                if !canon.starts_with(&root)
                                    || is_forbidden_server_home_path(&canon, server_home)
                                    || crate::drivers::has_sensitive_dir_component(&canon)
                                {
                                    return Err(RpcError::forbidden(format!(
                                        "embedded resource URI '{}' is outside workspace or sensitive",
                                        u
                                    )));
                                }
                            } else if crate::drivers::has_sensitive_dir_component(candidate)
                                || !candidate.starts_with(&root)
                            {
                                return Err(RpcError::forbidden(format!(
                                    "embedded resource URI '{}' is outside workspace or sensitive",
                                    u
                                )));
                            }
                        }
                    } else if !path.trim().is_empty() {
                        validate_relative_workspace_path(cwd, server_home, path, false)?;
                    }
                    total_bytes =
                        total_bytes.saturating_add(inline.len().min(MAX_FILE_CONTEXT_BYTES));
                } else {
                    validate_relative_workspace_path(cwd, server_home, path, true)?;
                }
            }
            PromptAttachment::Diff { path, patch, .. } => {
                if let Some(p) = path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    validate_relative_workspace_path(cwd, server_home, p, false)?;
                }
                if let Some(inline_patch) = patch {
                    total_bytes =
                        total_bytes.saturating_add(inline_patch.len().min(MAX_FILE_CONTEXT_BYTES));
                }
            }
            PromptAttachment::Image {
                data, mime_type, ..
            } => {
                let (_, _, decoded_len) = decode_and_validate_image(data, mime_type)?;
                total_bytes = total_bytes.saturating_add(decoded_len);
            }
        }
        if total_bytes > MAX_TOTAL_PAYLOAD_BYTES {
            return Err(RpcError::invalid(format!(
                "total attachment payload exceeds {} byte limit",
                MAX_TOTAL_PAYLOAD_BYTES
            )));
        }
    }
    Ok(())
}

/// Rewrites absolute workspace paths and `file://` URIs that point inside `task_cwd`
/// so they resolve inside `eff_cwd` when a task runs in an isolated worktree or pool slot.
pub fn rebase_attachments_for_worktree(
    task_cwd: &Path,
    eff_cwd: &Path,
    attachments: &mut [PromptAttachment],
) {
    if attachments.is_empty() || task_cwd == eff_cwd {
        return;
    }
    let canon_task = std::fs::canonicalize(task_cwd).unwrap_or_else(|_| task_cwd.to_path_buf());
    let canon_eff = std::fs::canonicalize(eff_cwd).unwrap_or_else(|_| eff_cwd.to_path_buf());
    if canon_task == canon_eff {
        return;
    }

    let strip_task_prefix = |p: &Path| -> Option<PathBuf> {
        if let Ok(rel) = p.strip_prefix(&canon_task) {
            return Some(rel.to_path_buf());
        }
        if let Ok(rel) = p.strip_prefix(task_cwd) {
            return Some(rel.to_path_buf());
        }
        if let Ok(cp) = std::fs::canonicalize(p)
            && let Ok(rel) = cp.strip_prefix(&canon_task)
        {
            return Some(rel.to_path_buf());
        }
        None
    };

    for att in attachments.iter_mut() {
        if let PromptAttachment::File { path, uri, .. } = att {
            let p = Path::new(path.trim());
            if p.is_absolute()
                && let Some(rel) = strip_task_prefix(p)
            {
                *path = rel.to_string_lossy().into_owned();
            }
            if let Some(u) = uri.as_deref()
                && let Some(stripped) = u.strip_prefix("file://")
            {
                let up = Path::new(stripped);
                if up.is_absolute()
                    && let Some(rel) = strip_task_prefix(up)
                {
                    *uri = Some(format!("file://{}", canon_eff.join(rel).to_string_lossy()));
                }
            }
        }
    }
}

/// Validates and resolves all attachments (reading workspace files and fetching active git diffs).
pub async fn resolve_attachments(
    cwd: &Path,
    server_home: &Path,
    attachments: &[PromptAttachment],
) -> RpcResult<Vec<ResolvedAttachment>> {
    validate_attachments(cwd, server_home, attachments)?;
    if attachments.is_empty() {
        return Ok(Vec::new());
    }

    let mut cached_diff: Option<(Vec<crate::types::DiffFileEntry>, String)> = None;
    let mut resolved = Vec::with_capacity(attachments.len());
    let mut total_bytes: usize = 0;

    for att in attachments {
        match att {
            PromptAttachment::File {
                path,
                name,
                uri,
                mime_type,
                content,
            } => {
                let (raw_content, resolved_uri, display_path) = if let Some(inline) = content {
                    let disp = if path.trim().is_empty() {
                        name.clone()
                            .or_else(|| uri.clone())
                            .unwrap_or_else(|| "embedded-resource".to_string())
                    } else {
                        path.trim().to_string()
                    };
                    let u = uri
                        .clone()
                        .unwrap_or_else(|| format!("file://{}", cwd.join(&disp).to_string_lossy()));
                    (inline.clone(), u, disp)
                } else {
                    let (root, canon) =
                        validate_relative_workspace_path(cwd, server_home, path, true)?;
                    let root_s = root.to_string_lossy().into_owned();
                    let canon_s = canon.to_string_lossy().into_owned();
                    let text = tokio::task::spawn_blocking(move || {
                        crate::drivers::read_workspace_file(&root_s, &canon_s)
                    })
                    .await
                    .map_err(RpcError::internal)?
                    .map_err(RpcError::forbidden)?;
                    let u = uri
                        .clone()
                        .unwrap_or_else(|| format!("file://{}", canon.to_string_lossy()));
                    (text, u, path.trim().to_string())
                };

                let truncated = raw_content.len() > MAX_FILE_CONTEXT_BYTES;
                let bounded = if truncated {
                    truncate_chars(&raw_content, MAX_FILE_CONTEXT_BYTES)
                } else {
                    raw_content
                };
                total_bytes = total_bytes.saturating_add(bounded.len());
                if total_bytes > MAX_TOTAL_PAYLOAD_BYTES {
                    return Err(RpcError::invalid(format!(
                        "total attachment payload exceeds {} byte limit",
                        MAX_TOTAL_PAYLOAD_BYTES
                    )));
                }
                let disp_name = name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        Path::new(&display_path)
                            .file_name()
                            .map(|f| f.to_string_lossy().into_owned())
                            .unwrap_or_else(|| display_path.clone())
                    });
                let mime = mime_type
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| guess_text_mime(&display_path).to_string());
                resolved.push(ResolvedAttachment::File {
                    path: display_path,
                    name: disp_name,
                    uri: resolved_uri,
                    mime_type: mime,
                    content: bounded,
                    truncated,
                });
            }
            PromptAttachment::Diff { path, label, patch } => {
                let target_path = path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let raw_patch = if let Some(inline_patch) = patch {
                    inline_patch.clone()
                } else {
                    if cached_diff.is_none() {
                        let (files, full_patch, _) = crate::gitops::repo_diff(cwd).await?;
                        cached_diff = Some((files, full_patch));
                    }
                    let (files, full_patch) = cached_diff.as_ref().unwrap();
                    if let Some(ref filter_path) = target_path {
                        extract_file_diff(files, full_patch, filter_path)
                    } else {
                        full_patch.clone()
                    }
                };
                let truncated = raw_patch.len() > MAX_FILE_CONTEXT_BYTES;
                let bounded = if truncated {
                    truncate_chars(&raw_patch, MAX_FILE_CONTEXT_BYTES)
                } else {
                    raw_patch
                };
                total_bytes = total_bytes.saturating_add(bounded.len());
                if total_bytes > MAX_TOTAL_PAYLOAD_BYTES {
                    return Err(RpcError::invalid(format!(
                        "total attachment payload exceeds {} byte limit",
                        MAX_TOTAL_PAYLOAD_BYTES
                    )));
                }
                let disp_label = label
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| match &target_path {
                        Some(p) => format!("diff: {}", p),
                        None => "git diff (working tree)".to_string(),
                    });
                let diff_uri = match &target_path {
                    Some(p) => format!("diff://{}", p),
                    None => "diff://working-tree".to_string(),
                };
                resolved.push(ResolvedAttachment::Diff {
                    path: target_path,
                    label: disp_label,
                    uri: diff_uri,
                    patch: bounded,
                    truncated,
                });
            }
            PromptAttachment::Image {
                data,
                mime_type,
                name,
                ..
            } => {
                let (cleaned, mime, byte_size) = decode_and_validate_image(data, mime_type)?;
                total_bytes = total_bytes.saturating_add(byte_size);
                if total_bytes > MAX_TOTAL_PAYLOAD_BYTES {
                    return Err(RpcError::invalid(format!(
                        "total attachment payload exceeds {} byte limit",
                        MAX_TOTAL_PAYLOAD_BYTES
                    )));
                }
                let disp_name = name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "image".to_string());
                resolved.push(ResolvedAttachment::Image {
                    name: disp_name,
                    mime_type: mime,
                    data: cleaned,
                    byte_size,
                });
            }
        }
    }

    Ok(resolved)
}

fn extract_file_diff(
    files: &[crate::types::DiffFileEntry],
    full_patch: &str,
    target_path: &str,
) -> String {
    let mut out = String::new();
    let mut in_target = false;
    for line in full_patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let matches = rest.contains(&format!(" b/{}", target_path))
                || rest.contains(&format!(" a/{}", target_path));
            in_target = matches;
        }
        if in_target {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !out.is_empty() {
        return out;
    }
    if let Some(entry) = files.iter().find(|f| f.path == target_path) {
        return format!(
            "--- a/{path}\n+++ b/{path}\n@@ file summary: +{add} -{del} @@\n{new_content}",
            path = entry.path,
            add = entry.additions,
            del = entry.deletions,
            new_content = entry.new_content
        );
    }
    String::new()
}

/// Returns compact, base64-free attachment metadata for timeline event logs.
pub fn summarize_attachments_for_event(attachments: &[PromptAttachment]) -> Vec<Value> {
    attachments
        .iter()
        .map(|att| match att {
            PromptAttachment::File {
                path,
                name,
                mime_type,
                content,
                ..
            } => json!({
                "type": "file",
                "path": path,
                "name": name.clone().unwrap_or_else(|| path.clone()),
                "mimeType": mime_type,
                "preview": content.as_deref().map(|c| truncate_chars(c, 160)),
            }),
            PromptAttachment::Diff { path, label, patch } => json!({
                "type": "diff",
                "path": path,
                "label": label.clone().unwrap_or_else(|| {
                    path.as_deref().map(|p| format!("diff: {}", p)).unwrap_or_else(|| "git diff".to_string())
                }),
                "preview": patch.as_deref().map(|p| truncate_chars(p, 160)),
            }),
            PromptAttachment::Image {
                data,
                mime_type,
                name,
                byte_size,
            } => {
                let approx_bytes = byte_size.unwrap_or_else(|| (data.len() * 3) / 4);
                json!({
                    "type": "image",
                    "name": name.clone().unwrap_or_else(|| "image".to_string()),
                    "mimeType": mime_type,
                    "byteSize": approx_bytes,
                })
            }
        })
        .collect()
}

/// Formats validated file and diff attachments into bounded text context blocks for `omp-rpc`.
pub fn format_context_attachments_for_text(
    base_text: &str,
    attachments: &[ResolvedAttachment],
) -> String {
    let mut blocks = Vec::new();
    for att in attachments {
        match att {
            ResolvedAttachment::File {
                path,
                content,
                truncated,
                ..
            } => {
                let trunc_note = if *truncated { " (truncated)" } else { "" };
                blocks.push(format!(
                    "<attached_file path=\"{path}\"{trunc_note}>\n{content}\n</attached_file>"
                ));
            }
            ResolvedAttachment::Diff {
                label,
                patch,
                truncated,
                ..
            } => {
                let trunc_note = if *truncated { " (truncated)" } else { "" };
                let body = if patch.trim().is_empty() {
                    "(no active diff)".to_string()
                } else {
                    patch.clone()
                };
                blocks.push(format!(
                    "<attached_diff label=\"{label}\"{trunc_note}>\n{body}\n</attached_diff>"
                ));
            }
            ResolvedAttachment::Image { .. } => {}
        }
    }
    if blocks.is_empty() {
        base_text.to_string()
    } else if base_text.trim().is_empty() {
        blocks.join("\n\n")
    } else {
        format!("{}\n\n{}", base_text, blocks.join("\n\n"))
    }
}
