use serde_json::Value;
use workstation_protocol::PromptAttachment;

pub const MAX_COMPOSER_ATTACHMENTS: usize = 8;
pub const MAX_COMPOSER_IMAGE_BYTES: usize = 4 * 1024 * 1024;
pub const ALLOWED_IMAGE_MIMES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerTarget {
    Steer,
    NewTask,
    Omni,
}

impl ComposerTarget {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Steer => "steer",
            Self::NewTask => "launch",
            Self::Omni => "omni",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerAttachmentKind {
    File,
    Diff,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerAttachment {
    pub id: String,
    pub kind: ComposerAttachmentKind,
    pub label: String,
    pub detail: String,
    pub byte_size: Option<usize>,
    pub preview_uri: Option<String>,
    pub payload: PromptAttachment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionCandidateKind {
    File,
    Diff,
    DiffAll,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionCandidate {
    pub kind: MentionCandidateKind,
    pub path: String,
    pub label: String,
    pub subtitle: String,
}

pub fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn is_supported_image_mime(mime: &str) -> bool {
    let norm = mime.trim().to_ascii_lowercase();
    ALLOWED_IMAGE_MIMES.contains(&norm.as_str())
}

pub fn detect_image_mime(path_or_name: &str, bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    let lower = path_or_name.trim().to_ascii_lowercase();
    if lower.ends_with(".png") {
        Some("image/png")
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        Some("image/jpeg")
    } else if lower.ends_with(".webp") {
        Some("image/webp")
    } else if lower.ends_with(".gif") {
        Some("image/gif")
    } else {
        None
    }
}

/// Detects an active `@query` mention at the end of a composer text buffer.
pub fn detect_at_mention(text: &str) -> Option<String> {
    let last_at = text.rfind('@')?;
    if last_at > 0 {
        let prev = text[..last_at].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let query = &text[last_at + 1..];
    if query.chars().any(char::is_whitespace) {
        return None;
    }
    Some(query.to_string())
}

/// Replaces the trailing `@query` token with `@{selected} ` (or appends it if not present).
pub fn apply_at_mention_selection(text: &str, selected: &str) -> String {
    if let Some(last_at) = text.rfind('@') {
        let valid_prefix = if last_at == 0 {
            true
        } else {
            text[..last_at]
                .chars()
                .next_back()
                .map(char::is_whitespace)
                .unwrap_or(false)
        };
        if valid_prefix && !text[last_at + 1..].chars().any(char::is_whitespace) {
            return format!("{}@{} ", &text[..last_at], selected);
        }
    }
    if text.trim().is_empty() {
        format!("@{} ", selected)
    } else if text.ends_with(char::is_whitespace) {
        format!("{}@{} ", text, selected)
    } else {
        format!("{} @{} ", text, selected)
    }
}

/// Filters repository file paths and active git diff entries for the inline `@` picker.
pub fn filter_mention_candidates(
    files: &[String],
    diffs: &[String],
    query: &str,
) -> Vec<MentionCandidate> {
    let q = query.trim().to_ascii_lowercase();
    let mut out = Vec::new();

    if !diffs.is_empty() && (q.is_empty() || "diff".contains(&q) || "git".contains(&q)) {
        out.push(MentionCandidate {
            kind: MentionCandidateKind::DiffAll,
            path: String::new(),
            label: "当前全部 Diff".to_string(),
            subtitle: format!("{} 个变更文件", diffs.len()),
        });
    }

    for d in diffs {
        if q.is_empty() || d.to_ascii_lowercase().contains(&q) || "diff".contains(&q) {
            out.push(MentionCandidate {
                kind: MentionCandidateKind::Diff,
                path: d.clone(),
                label: format!("diff: {d}"),
                subtitle: "Git Diff".to_string(),
            });
        }
    }

    for f in files {
        if q.is_empty() || f.to_ascii_lowercase().contains(&q) {
            out.push(MentionCandidate {
                kind: MentionCandidateKind::File,
                path: f.clone(),
                label: f.clone(),
                subtitle: "仓库文件".to_string(),
            });
        }
    }

    out.truncate(12);
    out
}

pub fn make_file_attachment(id: String, path: &str) -> ComposerAttachment {
    let trimmed = path.trim().to_string();
    let short_name = trimmed
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&trimmed)
        .to_string();
    ComposerAttachment {
        id,
        kind: ComposerAttachmentKind::File,
        label: short_name.clone(),
        detail: trimmed.clone(),
        byte_size: None,
        preview_uri: None,
        payload: PromptAttachment::File {
            path: trimmed,
            name: Some(short_name),
            uri: None,
            mime_type: None,
            content: None,
        },
    }
}

pub fn make_diff_attachment(id: String, path: Option<&str>) -> ComposerAttachment {
    let clean_path = path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let label = match &clean_path {
        Some(p) => format!("diff: {}", p.rsplit('/').next().unwrap_or(p)),
        None => "当前全部 Diff".to_string(),
    };
    let detail = clean_path
        .clone()
        .unwrap_or_else(|| "working tree diff".to_string());
    ComposerAttachment {
        id,
        kind: ComposerAttachmentKind::Diff,
        label: label.clone(),
        detail,
        byte_size: None,
        preview_uri: None,
        payload: PromptAttachment::Diff {
            path: clean_path,
            label: Some(label),
            patch: None,
        },
    }
}

pub fn make_image_attachment(
    id: String,
    name: &str,
    mime_type: &str,
    base64_data: String,
    byte_size: usize,
) -> Result<ComposerAttachment, String> {
    let norm_mime = mime_type.trim().to_ascii_lowercase();
    if !is_supported_image_mime(&norm_mime) {
        return Err(format!(
            "不支持的图片格式 '{mime_type}'（仅支持 PNG/JPEG/WebP/GIF）"
        ));
    }
    if byte_size == 0 {
        return Err("图片内容为空".to_string());
    }
    if byte_size > MAX_COMPOSER_IMAGE_BYTES {
        return Err(format!(
            "图片体积 {} 超过单张上限 {}",
            format_byte_size(byte_size),
            format_byte_size(MAX_COMPOSER_IMAGE_BYTES)
        ));
    }
    let clean_name = if name.trim().is_empty() {
        "screenshot.png".to_string()
    } else {
        name.trim().to_string()
    };
    let preview_uri = format!("data:{norm_mime};base64,{base64_data}");
    Ok(ComposerAttachment {
        id,
        kind: ComposerAttachmentKind::Image,
        label: clean_name.clone(),
        detail: format_byte_size(byte_size),
        byte_size: Some(byte_size),
        preview_uri: Some(preview_uri),
        payload: PromptAttachment::Image {
            data: base64_data,
            mime_type: norm_mime,
            name: Some(clean_name),
            byte_size: Some(byte_size),
        },
    })
}

pub fn attachments_to_rpc_json(items: &[ComposerAttachment]) -> Vec<Value> {
    items
        .iter()
        .filter_map(|item| serde_json::to_value(&item.payload).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_applies_at_mention() {
        assert_eq!(detect_at_mention("fix @task_ws"), Some("task_ws".into()));
        assert_eq!(detect_at_mention("@"), Some(String::new()));
        assert_eq!(detect_at_mention("email@example.com"), None);
        assert_eq!(detect_at_mention("fix @done "), None);

        assert_eq!(
            apply_at_mention_selection("check @src/m", "src/main.rs"),
            "check @src/main.rs "
        );
    }

    #[test]
    fn filters_files_and_diffs() {
        let files = vec!["src/main.rs".into(), "src/pay.rs".into()];
        let diffs = vec!["src/pay.rs".into()];
        let all = filter_mention_candidates(&files, &diffs, "");
        assert_eq!(all[0].kind, MentionCandidateKind::DiffAll);
        assert_eq!(all[1].kind, MentionCandidateKind::Diff);
        assert_eq!(all[1].path, "src/pay.rs");

        let only_main = filter_mention_candidates(&files, &diffs, "main");
        assert_eq!(only_main.len(), 1);
        assert_eq!(only_main[0].path, "src/main.rs");
    }

    #[test]
    fn validates_image_mime_and_size() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
        assert_eq!(detect_image_mime("clip", &png), Some("image/png"));
        assert!(
            make_image_attachment(
                "a1".into(),
                "shot.png",
                "image/png",
                "iVBORw0KGgo=".into(),
                128,
            )
            .is_ok()
        );
        assert!(
            make_image_attachment(
                "a2".into(),
                "doc.pdf",
                "application/pdf",
                "JVBERi0=".into(),
                128,
            )
            .is_err()
        );
        assert!(
            make_image_attachment(
                "a3".into(),
                "huge.png",
                "image/png",
                "AAAA".into(),
                MAX_COMPOSER_IMAGE_BYTES + 1,
            )
            .is_err()
        );
    }
}
