use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpServerDraft {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub enabled: bool,
    pub workspace_root: String,
    pub command: String,
    pub args_line: String,
    pub env_lines: String,
    pub url: String,
    pub headers_lines: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedMcpUpsert {
    pub id: Option<String>,
    pub name: String,
    pub transport: String,
    pub enabled: bool,
    pub workspace_root: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
}

pub fn parse_args_line(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn parse_kv_lines(raw: &str, sep: char) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once(sep) else {
            return Err(format!(
                "第 {} 行格式错误，请使用 `KEY{}VALUE` 格式",
                idx + 1,
                sep
            ));
        };
        let key = k.trim();
        if key.is_empty() {
            return Err(format!("第 {} 行缺少键名", idx + 1));
        }
        map.insert(key.to_string(), v.trim().to_string());
    }
    Ok(map)
}

pub fn format_kv_lines(map: &BTreeMap<String, String>, sep: &str) -> String {
    map.iter()
        .map(|(k, v)| format!("{}{}{}", k, sep, v))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn validate_mcp_server_draft(draft: &McpServerDraft) -> Result<ValidatedMcpUpsert, String> {
    let name = draft.name.trim().to_string();
    if name.is_empty() {
        return Err("请输入 MCP 服务器名称".to_string());
    }
    let transport = draft.transport.trim().to_ascii_lowercase();
    let transport = if transport.is_empty() {
        "stdio".to_string()
    } else {
        transport
    };
    if !matches!(transport.as_str(), "stdio" | "http" | "sse") {
        return Err(format!("不支持的传输协议: {transport}"));
    }
    let workspace_root = {
        let ws = draft.workspace_root.trim();
        if ws.is_empty() {
            None
        } else {
            Some(ws.to_string())
        }
    };
    let id = {
        let raw_id = draft.id.trim();
        if raw_id.is_empty() {
            None
        } else {
            Some(raw_id.to_string())
        }
    };

    if transport == "stdio" {
        let command = draft.command.trim().to_string();
        if command.is_empty() {
            return Err("stdio 模式必须填写启动命令 (command)".to_string());
        }
        let args = parse_args_line(&draft.args_line);
        let env = parse_kv_lines(&draft.env_lines, '=')?;
        Ok(ValidatedMcpUpsert {
            id,
            name,
            transport,
            enabled: draft.enabled,
            workspace_root,
            command: Some(command),
            args,
            env,
            url: None,
            headers: BTreeMap::new(),
        })
    } else {
        let url = draft.url.trim().to_string();
        if url.is_empty() {
            return Err(format!("{transport} 模式必须填写服务 URL"));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err("MCP 服务 URL 必须以 http:// 或 https:// 开头".to_string());
        }
        let headers = parse_kv_lines(&draft.headers_lines, ':')?;
        Ok(ValidatedMcpUpsert {
            id,
            name,
            transport,
            enabled: draft.enabled,
            workspace_root,
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            url: Some(url),
            headers,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommandMeta {
    pub name: String,
    pub command: String,
    pub description: String,
    pub source: String,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
}

pub fn is_slash_command_input(input: &str) -> bool {
    let trimmed = input.trim_start();
    trimmed.starts_with('/') && !trimmed.contains('\n')
}

pub fn slash_command_query(input: &str) -> Option<&str> {
    if !is_slash_command_input(input) {
        return None;
    }
    let trimmed = input.trim_start();
    let without_slash = trimmed.strip_prefix('/')?;
    let token = without_slash.split_whitespace().next().unwrap_or("");
    Some(token)
}

pub fn filter_slash_commands<'a>(
    commands: &'a [SlashCommandMeta],
    input: &str,
) -> Vec<&'a SlashCommandMeta> {
    let Some(query) = slash_command_query(input) else {
        return Vec::new();
    };
    let q = query.to_ascii_lowercase();
    commands
        .iter()
        .filter(|c| {
            q.is_empty()
                || c.name.to_ascii_lowercase().contains(&q)
                || c.command.to_ascii_lowercase().contains(&q)
                || c.description.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

pub fn resolve_slash_command_text(cmd: &SlashCommandMeta) -> String {
    if cmd.source == "workspace" {
        if let Some(tpl) = cmd
            .template
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return tpl.to_string();
        }
    }
    cmd.command.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_mcp_server_draft_validates_stdio_and_http() {
        let bad_stdio = McpServerDraft {
            name: "fs".into(),
            transport: "stdio".into(),
            enabled: true,
            ..Default::default()
        };
        assert!(validate_mcp_server_draft(&bad_stdio).is_err());

        let good_stdio = McpServerDraft {
            name: "fs".into(),
            transport: "stdio".into(),
            enabled: true,
            command: "npx".into(),
            args_line: "-y @modelcontextprotocol/server-filesystem".into(),
            env_lines: "TOKEN=abc\n# comment\nMODE=ro".into(),
            ..Default::default()
        };
        let v = validate_mcp_server_draft(&good_stdio).unwrap();
        assert_eq!(v.command.as_deref(), Some("npx"));
        assert_eq!(
            v.args,
            vec!["-y", "@modelcontextprotocol/server-filesystem"]
        );
        assert_eq!(v.env.get("TOKEN").map(String::as_str), Some("abc"));
        assert_eq!(v.env.get("MODE").map(String::as_str), Some("ro"));

        let bad_http = McpServerDraft {
            name: "docs".into(),
            transport: "http".into(),
            enabled: true,
            url: "ftp://example.com".into(),
            ..Default::default()
        };
        assert!(validate_mcp_server_draft(&bad_http).is_err());

        let good_http = McpServerDraft {
            name: "docs".into(),
            transport: "sse".into(),
            enabled: true,
            url: "https://mcp.example.com/sse".into(),
            headers_lines: "Authorization: Bearer tok".into(),
            ..Default::default()
        };
        let vh = validate_mcp_server_draft(&good_http).unwrap();
        assert_eq!(vh.transport, "sse");
        assert_eq!(
            vh.headers.get("Authorization").map(String::as_str),
            Some("Bearer tok")
        );
    }

    #[test]
    fn filter_and_resolve_slash_commands() {
        let cmds = vec![
            SlashCommandMeta {
                name: "review-pr".into(),
                command: "/review-pr".into(),
                description: "Review pull request".into(),
                source: "workspace".into(),
                relative_path: Some(".claude/commands/review-pr.md".into()),
                template: Some("Inspect all changed files carefully.".into()),
            },
            SlashCommandMeta {
                name: "compact".into(),
                command: "/compact".into(),
                description: "Compact session context".into(),
                source: "builtin".into(),
                relative_path: None,
                template: None,
            },
        ];

        assert!(!is_slash_command_input("hello world"));
        assert!(is_slash_command_input("/"));
        assert!(is_slash_command_input("/rev"));
        assert_eq!(filter_slash_commands(&cmds, "/").len(), 2);
        let filtered = filter_slash_commands(&cmds, "/rev");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].command, "/review-pr");
        assert_eq!(
            resolve_slash_command_text(filtered[0]),
            "Inspect all changed files carefully."
        );
        assert_eq!(resolve_slash_command_text(&cmds[1]), "/compact");
    }
}
