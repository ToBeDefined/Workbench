use crate::types::{RpcError, RpcResult, new_id, now_ms};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

pub const MCP_REGISTRY_META_KEY: &str = "mcp.servers.v1";
pub const TASK_MCP_META_PREFIX: &str = "task.mcp.";
pub const REDACTED_SECRET: &str = "••••••••";
pub const MAX_PREVIEW_BYTES_PER_FILE: usize = 16 * 1024;
pub const MAX_TOTAL_PREVIEW_BYTES: usize = 128 * 1024;
pub const MAX_COMMAND_TEMPLATE_BYTES: usize = 16 * 1024;
const MAX_INSTRUCTION_SCAN_DEPTH: usize = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerRecord {
    pub id: String,
    pub name: String,
    pub transport: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerView {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub has_secrets: bool,
    pub secret_count: usize,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerSummary {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    pub target: String,
    pub secret_count: usize,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub transport: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstructionFileEntry {
    pub relative_path: String,
    pub kind: String,
    pub size_bytes: u64,
    pub truncated: bool,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommandEntry {
    pub name: String,
    pub command: String,
    pub description: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

impl McpServerRecord {
    pub fn redacted_view(&self) -> McpServerView {
        let env: BTreeMap<String, String> = self
            .env
            .keys()
            .map(|k| (k.clone(), REDACTED_SECRET.to_string()))
            .collect();
        let headers: BTreeMap<String, String> = self
            .headers
            .keys()
            .map(|k| (k.clone(), REDACTED_SECRET.to_string()))
            .collect();
        let secret_count = env.len() + headers.len();
        McpServerView {
            id: self.id.clone(),
            name: self.name.clone(),
            transport: self.transport.clone(),
            enabled: self.enabled,
            workspace_root: self.workspace_root.clone(),
            command: self.command.clone(),
            args: self.args.clone(),
            env,
            url: self.url.clone(),
            headers,
            has_secrets: secret_count > 0,
            secret_count,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }

    pub fn summary(&self, source: &str) -> McpServerSummary {
        let target = if self.transport == "stdio" {
            let cmd = self.command.as_deref().unwrap_or_default();
            if self.args.is_empty() {
                cmd.to_string()
            } else {
                format!("{} {}", cmd, self.args.join(" "))
            }
        } else {
            self.url.clone().unwrap_or_default()
        };
        McpServerSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            transport: self.transport.clone(),
            enabled: self.enabled,
            workspace_root: self.workspace_root.clone(),
            target,
            secret_count: self.env.len() + self.headers.len(),
            source: source.to_string(),
        }
    }

    pub fn matches_workspace(&self, effective_cwd: &str) -> bool {
        let Some(ws) = self
            .workspace_root
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return true;
        };
        let cwd_trim = effective_cwd.trim();
        if cwd_trim.is_empty() {
            return false;
        }
        let ws_canon = std::fs::canonicalize(ws).unwrap_or_else(|_| PathBuf::from(ws));
        let cwd_canon = std::fs::canonicalize(cwd_trim).unwrap_or_else(|_| PathBuf::from(cwd_trim));
        cwd_canon == ws_canon || cwd_canon.starts_with(&ws_canon)
    }

    /// Convert to Agent Client Protocol v1 `mcpServers` wire entry.
    pub fn to_acp_v1_wire(&self) -> Value {
        match self.transport.as_str() {
            "stdio" => {
                let env: Vec<Value> = self
                    .env
                    .iter()
                    .map(|(k, v)| json!({ "name": k, "value": v }))
                    .collect();
                json!({
                    "name": self.name,
                    "command": self.command.as_deref().unwrap_or_default(),
                    "args": self.args,
                    "env": env,
                })
            }
            "http" | "sse" => {
                let headers: Vec<Value> = self
                    .headers
                    .iter()
                    .map(|(k, v)| json!({ "name": k, "value": v }))
                    .collect();
                json!({
                    "type": self.transport,
                    "name": self.name,
                    "url": self.url.as_deref().unwrap_or_default(),
                    "headers": headers,
                })
            }
            other => json!({
                "type": other,
                "name": self.name,
            }),
        }
    }
}

pub fn normalize_transport(raw: &str) -> RpcResult<String> {
    let t = raw.trim().to_ascii_lowercase();
    match t.as_str() {
        "stdio" | "http" | "sse" => Ok(t),
        _ => Err(RpcError::invalid(format!(
            "unsupported MCP transport '{}' (expected stdio, http, or sse)",
            raw
        ))),
    }
}

fn validate_http_url(raw: &str) -> RpcResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(RpcError::invalid(
            "url is required for http/sse MCP servers",
        ));
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(RpcError::invalid(
            "MCP server url must not contain whitespace or control characters",
        ));
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or_else(|| RpcError::invalid("MCP server url must use http:// or https://"))?;
    let host_port = rest.split('/').next().unwrap_or("");
    let host = host_port
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(host_port);
    let host_only = if host.starts_with('[') {
        host.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        host.split(':').next().unwrap_or("")
    };
    if host_only.is_empty() {
        return Err(RpcError::invalid("MCP server url must include a host"));
    }
    Ok(trimmed.to_string())
}

fn merge_secrets(
    incoming: &BTreeMap<String, String>,
    existing: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in incoming {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        if v == REDACTED_SECRET {
            if let Some(prev) = existing.and_then(|m| m.get(key)) {
                out.insert(key.to_string(), prev.clone());
            }
        } else {
            out.insert(key.to_string(), v.clone());
        }
    }
    out
}

pub fn validate_and_build_record(
    input: McpServerUpsertInput,
    existing: Option<&McpServerRecord>,
) -> RpcResult<McpServerRecord> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(RpcError::invalid("MCP server name must not be empty"));
    }
    let transport = normalize_transport(&input.transport)?;
    let workspace_root = input
        .workspace_root
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let (command, args, env, url, headers) = if transport == "stdio" {
        let cmd = input
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid("command is required for stdio MCP servers"))?
            .to_string();
        let args: Vec<String> = input
            .args
            .into_iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        let env = merge_secrets(&input.env, existing.map(|e| &e.env));
        (Some(cmd), args, env, None, BTreeMap::new())
    } else {
        let url = validate_http_url(input.url.as_deref().unwrap_or(""))?;
        let headers = merge_secrets(&input.headers, existing.map(|e| &e.headers));
        (None, Vec::new(), BTreeMap::new(), Some(url), headers)
    };

    let now = now_ms();
    let id = existing
        .map(|e| e.id.clone())
        .or_else(|| {
            input
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| new_id("mcp"));
    let created_at = existing.map(|e| e.created_at).unwrap_or(now);

    Ok(McpServerRecord {
        id,
        name,
        transport,
        enabled: input.enabled,
        workspace_root,
        command,
        args,
        env,
        url,
        headers,
        created_at,
        updated_at: now,
    })
}

/// Returns true if an ACP v1 `mcpServers` JSON entry represents a stdio command server.
pub fn is_stdio_acp_entry(entry: &Value) -> bool {
    let explicit_type = entry
        .get("type")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    if let Some(t) = explicit_type.as_deref() {
        if t == "stdio" {
            return true;
        }
        if matches!(t, "http" | "sse") {
            return entry
                .get("command")
                .and_then(Value::as_str)
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
        }
    }
    // In ACP v1, an entry without `type` (or with `command`) is a stdio server.
    true
}

/// Summarize an ACP v1 `mcpServers` entry without leaking secrets.
pub fn summarize_acp_entry(entry: &Value, index: usize, source: &str) -> McpServerSummary {
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("session-mcp-{}", index + 1));
    let transport = if is_stdio_acp_entry(entry) {
        "stdio".to_string()
    } else {
        entry
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("http")
            .to_ascii_lowercase()
    };
    let target = if transport == "stdio" {
        let cmd = entry.get("command").and_then(Value::as_str).unwrap_or("");
        let args: Vec<&str> = entry
            .get("args")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if args.is_empty() {
            cmd.to_string()
        } else {
            format!("{} {}", cmd, args.join(" "))
        }
    } else {
        entry
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let env_count = entry
        .get("env")
        .and_then(Value::as_array)
        .map(Vec::len)
        .or_else(|| entry.get("env").and_then(Value::as_object).map(Map::len))
        .unwrap_or(0);
    let header_count = entry
        .get("headers")
        .and_then(Value::as_array)
        .map(Vec::len)
        .or_else(|| {
            entry
                .get("headers")
                .and_then(Value::as_object)
                .map(Map::len)
        })
        .unwrap_or(0);
    McpServerSummary {
        id: format!("task_mcp_{}", index),
        name,
        transport,
        enabled: true,
        workspace_root: None,
        target,
        secret_count: env_count + header_count,
        source: source.to_string(),
    }
}

/// Merge enabled registry servers matching `effective_cwd` with task-level ACP `mcpServers`.
pub fn resolve_acp_mcp_servers(
    registry: &[McpServerRecord],
    task_overrides: &[Value],
    effective_cwd: &str,
    allow_stdio_overrides: bool,
) -> Vec<Value> {
    let mut by_name: BTreeMap<String, Value> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();

    for rec in registry {
        if !rec.enabled || !rec.matches_workspace(effective_cwd) {
            continue;
        }
        if !by_name.contains_key(&rec.name) {
            order.push(rec.name.clone());
        }
        by_name.insert(rec.name.clone(), rec.to_acp_v1_wire());
    }

    for (idx, entry) in task_overrides.iter().enumerate() {
        if !allow_stdio_overrides && is_stdio_acp_entry(entry) {
            continue;
        }
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("__override_{}", idx));
        if !by_name.contains_key(&name) {
            order.push(name.clone());
        }
        by_name.insert(name, entry.clone());
    }

    order
        .into_iter()
        .filter_map(|k| by_name.remove(&k))
        .collect()
}

fn is_sensitive_component(name: &str) -> bool {
    matches!(
        name,
        ".git" | ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker"
    )
}

fn is_skipped_scan_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".ssh"
            | ".gnupg"
            | ".aws"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | ".next"
            | ".nuxt"
            | ".venv"
            | "venv"
            | "__pycache__"
    )
}

fn path_has_sensitive_component(rel: &Path) -> bool {
    rel.components().any(|c| match c {
        Component::Normal(os) => is_sensitive_component(&os.to_string_lossy()),
        Component::ParentDir => true,
        _ => false,
    })
}

fn read_confined_file(
    base_canon: &Path,
    candidate: &Path,
    max_bytes: usize,
) -> Option<(String, u64, String, bool)> {
    // Reject symlinks explicitly or if canonical path escapes base_canon.
    let sym_meta = std::fs::symlink_metadata(candidate).ok()?;
    if sym_meta.file_type().is_symlink() {
        let canon = std::fs::canonicalize(candidate).ok()?;
        if !canon.starts_with(base_canon) {
            return None;
        }
        return None;
    }
    let canon = std::fs::canonicalize(candidate).ok()?;
    if !canon.starts_with(base_canon) {
        return None;
    }
    let rel = canon.strip_prefix(base_canon).ok()?;
    if path_has_sensitive_component(rel) {
        return None;
    }
    let meta = std::fs::metadata(&canon).ok()?;
    if !meta.is_file() {
        return None;
    }
    let size_bytes = meta.len();
    let raw = std::fs::read(&canon).ok()?;
    let truncated = raw.len() > max_bytes;
    let slice = if truncated { &raw[..max_bytes] } else { &raw };
    let text = String::from_utf8_lossy(slice).into_owned();
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    Some((rel_str, size_bytes, text, truncated))
}

fn redact_omp_mcp_json_preview(raw: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<Value>(raw) else {
        return raw.to_string();
    };
    fn scrub(v: &mut Value) {
        match v {
            Value::Object(map) => {
                for (k, child) in map.iter_mut() {
                    if matches!(k.as_str(), "env" | "headers") {
                        match child {
                            Value::Object(secret_map) => {
                                for sv in secret_map.values_mut() {
                                    *sv = Value::String(REDACTED_SECRET.to_string());
                                }
                            }
                            Value::Array(arr) => {
                                for item in arr.iter_mut() {
                                    if let Some(obj) = item.as_object_mut()
                                        && obj.contains_key("value")
                                    {
                                        obj.insert(
                                            "value".into(),
                                            Value::String(REDACTED_SECRET.to_string()),
                                        );
                                    }
                                }
                            }
                            _ => {}
                        }
                    } else {
                        scrub(child);
                    }
                }
            }
            Value::Array(arr) => {
                for item in arr.iter_mut() {
                    scrub(item);
                }
            }
            _ => {}
        }
    }
    scrub(&mut val);
    serde_json::to_string_pretty(&val).unwrap_or_else(|_| raw.to_string())
}

fn collect_instruction_md_files(
    base_canon: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<(PathBuf, &'static str)>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            if fname == "AGENTS.md" {
                out.push((p, "agents_md"));
            } else if fname == "CLAUDE.md" {
                out.push((p, "claude_md"));
            }
        } else if meta.is_dir() && depth < MAX_INSTRUCTION_SCAN_DEPTH {
            if is_skipped_scan_dir(fname) || fname.starts_with('.') {
                continue;
            }
            if let Ok(canon) = std::fs::canonicalize(&p)
                && canon.starts_with(base_canon)
            {
                collect_instruction_md_files(base_canon, &canon, depth + 1, out);
            }
        }
    }
}

/// Discover repository instruction files confined strictly to `effective_cwd`.
pub fn discover_instructions(effective_cwd: &str) -> Vec<InstructionFileEntry> {
    let Ok(base_canon) = std::fs::canonicalize(effective_cwd) else {
        return Vec::new();
    };
    if !base_canon.is_dir() {
        return Vec::new();
    }

    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    collect_instruction_md_files(&base_canon, &base_canon, 0, &mut candidates);

    // .claude/commands/*.md
    let cmd_dir = base_canon.join(".claude").join("commands");
    if let Ok(meta) = std::fs::symlink_metadata(&cmd_dir)
        && !meta.file_type().is_symlink()
        && meta.is_dir()
        && let Ok(entries) = std::fs::read_dir(&cmd_dir)
    {
        let mut cmd_paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        cmd_paths.sort();
        for p in cmd_paths {
            if p.extension().and_then(|e| e.to_str()) == Some("md") {
                candidates.push((p, "command"));
            }
        }
    }

    // .omp/mcp.json
    let omp_mcp = base_canon.join(".omp").join("mcp.json");
    if omp_mcp.symlink_metadata().is_ok() {
        candidates.push((omp_mcp, "omp_mcp"));
    }

    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut total_preview_bytes = 0usize;

    for (path, kind) in candidates {
        let remaining = MAX_TOTAL_PREVIEW_BYTES.saturating_sub(total_preview_bytes);
        let budget = remaining.min(MAX_PREVIEW_BYTES_PER_FILE);
        let Some((rel_path, size_bytes, raw_preview, mut truncated)) =
            read_confined_file(&base_canon, &path, budget.max(1))
        else {
            continue;
        };
        if !seen.insert(rel_path.clone()) {
            continue;
        }
        let preview = if remaining == 0 {
            truncated = true;
            String::new()
        } else if kind == "omp_mcp" && !truncated {
            let redacted = redact_omp_mcp_json_preview(&raw_preview);
            if redacted.len() > budget {
                truncated = true;
                let mut end = budget;
                while end > 0 && !redacted.is_char_boundary(end) {
                    end -= 1;
                }
                redacted[..end].to_string()
            } else {
                redacted
            }
        } else {
            raw_preview
        };
        total_preview_bytes = total_preview_bytes.saturating_add(preview.len());
        results.push(InstructionFileEntry {
            relative_path: rel_path,
            kind: kind.to_string(),
            size_bytes,
            truncated,
            preview,
        });
    }

    results
}

fn extract_command_description(content: &str, fallback_name: &str) -> String {
    let trimmed = content.trim();
    if let Some(rest) = trimmed.strip_prefix("---")
        && let Some(end) = rest.find("\n---")
    {
        let fm = &rest[..end];
        for line in fm.lines() {
            if let Some(desc) = line.trim().strip_prefix("description:") {
                let d = desc.trim().trim_matches('"').trim_matches('\'').trim();
                if !d.is_empty() {
                    return d.to_string();
                }
            }
        }
        let body = rest[end + 4..].trim();
        for line in body.lines() {
            let l = line.trim().trim_start_matches('#').trim();
            if !l.is_empty() {
                return l.chars().take(120).collect();
            }
        }
    }
    for line in trimmed.lines() {
        let l = line.trim().trim_start_matches('#').trim();
        if !l.is_empty() {
            return l.chars().take(120).collect();
        }
    }
    format!("Workspace command /{}", fallback_name)
}

pub fn builtin_slash_commands(_driver_kind: &str) -> Vec<SlashCommandEntry> {
    let items = [
        ("help", "显示可用命令与会话帮助"),
        ("compact", "压缩当前会话上下文以释放 token 预算"),
        ("clear", "清空当前会话上下文重新开始"),
        ("status", "查看当前会话状态、模型与上下文用量"),
        ("model", "查看或切换当前会话使用的模型"),
        ("review", "对当前工作区改动执行代码审查"),
        ("plan", "先制定分步实现计划再修改代码"),
        ("diff", "总结当前仓库的未提交改动"),
        ("cost", "查看当前会话的 token 与费用统计"),
    ];
    items
        .into_iter()
        .map(|(name, desc)| SlashCommandEntry {
            name: name.to_string(),
            command: format!("/{}", name),
            description: desc.to_string(),
            source: "builtin".to_string(),
            relative_path: None,
            template: None,
        })
        .collect()
}

/// Discover built-in and workspace `.claude/commands/*.md` slash commands confined to `effective_cwd`.
pub fn discover_commands(effective_cwd: &str, driver_kind: &str) -> Vec<SlashCommandEntry> {
    let mut commands = Vec::new();
    let mut seen_names = HashSet::new();

    // Workspace commands take precedence when names overlap.
    if let Ok(base_canon) = std::fs::canonicalize(effective_cwd) {
        let cmd_dir = base_canon.join(".claude").join("commands");
        if let Ok(meta) = std::fs::symlink_metadata(&cmd_dir)
            && !meta.file_type().is_symlink()
            && meta.is_dir()
            && let Ok(entries) = std::fs::read_dir(&cmd_dir)
        {
            let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            paths.sort();
            for p in paths {
                if p.extension().and_then(|e| e.to_str()) != Some("md") {
                    continue;
                }
                let Some(stem) = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let Some((rel_path, _size, content, _truncated)) =
                    read_confined_file(&base_canon, &p, MAX_COMMAND_TEMPLATE_BYTES)
                else {
                    continue;
                };
                let name = stem.to_string();
                if !seen_names.insert(name.clone()) {
                    continue;
                }
                let description = extract_command_description(&content, &name);
                commands.push(SlashCommandEntry {
                    command: format!("/{}", name),
                    name,
                    description,
                    source: "workspace".to_string(),
                    relative_path: Some(rel_path),
                    template: Some(content),
                });
            }
        }
    }

    for builtin in builtin_slash_commands(driver_kind) {
        if seen_names.insert(builtin.name.clone()) {
            commands.push(builtin);
        }
    }

    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_record_redacts_secrets_and_preserves_on_placeholder_edit() {
        let mut env = BTreeMap::new();
        env.insert("API_KEY".into(), "super-secret-value".into());
        let rec = validate_and_build_record(
            McpServerUpsertInput {
                id: None,
                name: "local-tool".into(),
                transport: "stdio".into(),
                enabled: true,
                workspace_root: None,
                command: Some("/usr/local/bin/mcp-tool".into()),
                args: vec!["--serve".into()],
                env,
                url: None,
                headers: BTreeMap::new(),
            },
            None,
        )
        .unwrap();

        let view = rec.redacted_view();
        assert_eq!(
            view.env.get("API_KEY").map(String::as_str),
            Some(REDACTED_SECRET)
        );
        assert!(view.has_secrets);
        assert_eq!(view.secret_count, 1);

        // Editing with REDACTED_SECRET preserves the stored secret
        let mut edit_env = BTreeMap::new();
        edit_env.insert("API_KEY".into(), REDACTED_SECRET.into());
        edit_env.insert("EXTRA".into(), "plain".into());
        let updated = validate_and_build_record(
            McpServerUpsertInput {
                id: Some(rec.id.clone()),
                name: "local-tool".into(),
                transport: "stdio".into(),
                enabled: false,
                workspace_root: None,
                command: Some("/usr/local/bin/mcp-tool".into()),
                args: vec!["--serve".into()],
                env: edit_env,
                url: None,
                headers: BTreeMap::new(),
            },
            Some(&rec),
        )
        .unwrap();
        assert_eq!(
            updated.env.get("API_KEY").map(String::as_str),
            Some("super-secret-value")
        );
        assert_eq!(updated.env.get("EXTRA").map(String::as_str), Some("plain"));
        assert!(!updated.enabled);
    }

    #[test]
    fn to_acp_v1_wire_formats_stdio_http_and_sse() {
        let mut env = BTreeMap::new();
        env.insert("TOKEN".into(), "abc".into());
        let stdio = validate_and_build_record(
            McpServerUpsertInput {
                id: Some("m1".into()),
                name: "fs".into(),
                transport: "stdio".into(),
                enabled: true,
                workspace_root: None,
                command: Some("npx".into()),
                args: vec!["-y".into(), "mcp-fs".into()],
                env,
                url: None,
                headers: BTreeMap::new(),
            },
            None,
        )
        .unwrap();
        let w = stdio.to_acp_v1_wire();
        assert_eq!(w["name"], "fs");
        assert_eq!(w["command"], "npx");
        assert_eq!(w["args"], json!(["-y", "mcp-fs"]));
        assert_eq!(w["env"], json!([{ "name": "TOKEN", "value": "abc" }]));

        let mut headers = BTreeMap::new();
        headers.insert("Authorization".into(), "Bearer xyz".into());
        let http = validate_and_build_record(
            McpServerUpsertInput {
                id: Some("m2".into()),
                name: "remote".into(),
                transport: "http".into(),
                enabled: true,
                workspace_root: None,
                command: None,
                args: vec![],
                env: BTreeMap::new(),
                url: Some("https://mcp.example.com/v1".into()),
                headers,
            },
            None,
        )
        .unwrap();
        let wh = http.to_acp_v1_wire();
        assert_eq!(wh["type"], "http");
        assert_eq!(wh["url"], "https://mcp.example.com/v1");
        assert_eq!(
            wh["headers"],
            json!([{ "name": "Authorization", "value": "Bearer xyz" }])
        );
    }

    #[test]
    fn discover_instructions_and_commands_confine_to_workspace_and_redact_omp_mcp() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("SECRET.md"), "do not leak").unwrap();

        std::fs::write(dir.path().join("AGENTS.md"), "# Agents Guide\nUse cargo.").unwrap();
        std::fs::write(dir.path().join("CLAUDE.md"), "# Claude Guide").unwrap();
        std::fs::create_dir_all(dir.path().join(".claude/commands")).unwrap();
        std::fs::write(
            dir.path().join(".claude/commands/review-pr.md"),
            "---\ndescription: Review pull request carefully\n---\nCheck tests and diffs.",
        )
        .unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                outside.path().join("SECRET.md"),
                dir.path().join(".claude/commands/escape.md"),
            )
            .unwrap();
        }
        std::fs::create_dir_all(dir.path().join(".omp")).unwrap();
        std::fs::write(
            dir.path().join(".omp/mcp.json"),
            r#"{"mcpServers":{"s1":{"command":"foo","env":{"SECRET":"top-secret"}}}}"#,
        )
        .unwrap();

        let files = discover_instructions(dir.path().to_str().unwrap());
        let rels: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
        assert!(rels.contains(&"AGENTS.md"));
        assert!(rels.contains(&"CLAUDE.md"));
        assert!(rels.contains(&".claude/commands/review-pr.md"));
        assert!(rels.contains(&".omp/mcp.json"));
        assert!(!rels.contains(&".claude/commands/escape.md"));

        let omp = files
            .iter()
            .find(|f| f.relative_path == ".omp/mcp.json")
            .unwrap();
        assert!(!omp.preview.contains("top-secret"));
        assert!(omp.preview.contains(REDACTED_SECRET));

        let cmds = discover_commands(dir.path().to_str().unwrap(), "omp-rpc");
        let review = cmds.iter().find(|c| c.name == "review-pr").unwrap();
        assert_eq!(review.command, "/review-pr");
        assert_eq!(review.source, "workspace");
        assert_eq!(review.description, "Review pull request carefully");
        assert!(cmds.iter().all(|c| c.name != "escape"));
        assert!(
            cmds.iter()
                .any(|c| c.command == "/compact" && c.source == "builtin")
        );
    }
}
