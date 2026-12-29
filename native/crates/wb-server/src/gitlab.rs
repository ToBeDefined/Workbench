use crate::types::*;
use serde_json::{json, Value};

#[derive(Clone)]
pub struct GitlabClient {
    pub base_url: String,
    pub token: Option<String>,
    client: reqwest::Client,
}

impl GitlabClient {
    pub fn from_env() -> Self {
        let base = std::env::var("WB_GITLAB_URL").unwrap_or_else(|_| "https://gitlab.com".into()).trim_end_matches('/').to_string();
        let token = std::env::var("WB_GITLAB_TOKEN").ok().filter(|s| !s.is_empty());
        Self { base_url: base, token, client: reqwest::Client::new() }
    }

    fn authed(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        let rb = self.client.request(method, url).timeout(std::time::Duration::from_secs(30));
        match &self.token {
            Some(t) => rb.header("PRIVATE-TOKEN", t),
            None => rb,
        }
    }

    pub async fn list_mrs(&self, project_id: &str, state: Option<&str>) -> RpcResult<Value> {
        let st = state.unwrap_or("opened");
        let url = format!("{}/api/v4/projects/{}/merge_requests?state={}&per_page=50&order_by=updated_at&sort=desc", self.base_url, enc(project_id), enc(st));
        let resp = self.authed(reqwest::Method::GET, &url).send().await.map_err(|e| RpcError::new("UPSTREAM_ERROR", format!("gitlab request failed: {}", e)))?;
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            return Err(RpcError::new("GITLAB_API_ERROR", format!("GitLab HTTP {}: {}", code, truncate_chars(&body, 400))));
        }
        let arr: Value = resp.json().await.map_err(internal_err)?;
        let items: Vec<Value> = arr.as_array().cloned().unwrap_or_default().into_iter().map(|m| json!({
            "iid": m.get("iid"), "id": m.get("id"), "projectId": m.get("project_id"), "title": m.get("title"),
            "state": m.get("state"), "sourceBranch": m.get("source_branch"), "targetBranch": m.get("target_branch"),
            "headSha": m.get("sha"), "webUrl": m.get("web_url"), "author": m.get("author").and_then(|a| a.get("username")),
            "draft": m.get("draft"),
        })).collect();
        Ok(json!({ "mrs": items }))
    }

    pub async fn get_mr_diff_files(&self, project_id: &str, iid: i64) -> RpcResult<Vec<DiffFileEntry>> {
        let url = format!("{}/api/v4/projects/{}/merge_requests/{}/diffs?per_page=100", self.base_url, enc(project_id), iid);
        let resp = self.authed(reqwest::Method::GET, &url).send().await.map_err(|e| RpcError::new("UPSTREAM_ERROR", format!("gitlab diff failed: {}", e)))?;
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            return Err(RpcError::new("GITLAB_API_ERROR", format!("GitLab HTTP {}", code)));
        }
        let arr: Value = resp.json().await.map_err(internal_err)?;
        let mut out = Vec::new();
        if let Some(list) = arr.as_array() {
            for item in list.iter().take(200) {
                let patch = item.get("diff").and_then(Value::as_str).unwrap_or("");
                let (old_c, new_c, adds, dels) = expand_patch(patch);
                let new_file = item.get("new_file").and_then(Value::as_bool).unwrap_or(false);
                let del_file = item.get("deleted_file").and_then(Value::as_bool).unwrap_or(false);
                out.push(DiffFileEntry {
                    path: item.get("new_path").and_then(Value::as_str).unwrap_or("").to_string(),
                    old_path: item.get("old_path").and_then(Value::as_str).map(|s| s.to_string()),
                    status: if new_file { "added" } else if del_file { "deleted" } else { "modified" }.into(),
                    old_content: if new_file { String::new() } else { old_c },
                    new_content: if del_file { String::new() } else { new_c },
                    additions: adds, deletions: dels,
                });
            }
        }
        Ok(out)
    }

    pub async fn create_draft_mr(&self, project_id: &str, source_branch: &str, target_branch: &str, title: &str, description: &str) -> RpcResult<Value> {
        let url = format!("{}/api/v4/projects/{}/merge_requests", self.base_url, enc(project_id));
        let t = if title.starts_with("Draft:") || title.starts_with("draft:") { title.to_string() } else { format!("Draft: {}", title) };
        let body = json!({
            "source_branch": source_branch, "target_branch": target_branch, "title": t,
            "description": description, "remove_source_branch": false, "squash": false
        });
        let resp = self.authed(reqwest::Method::POST, &url).json(&body).send().await.map_err(|e| RpcError::new("UPSTREAM_ERROR", format!("gitlab create MR failed: {}", e)))?;
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            let txt = resp.text().await.unwrap_or_default();
            return Err(RpcError::new("GITLAB_API_ERROR", format!("create Draft MR HTTP {}: {}", code, truncate_chars(&txt, 400))));
        }
        let v: Value = resp.json().await.map_err(internal_err)?;
        Ok(json!({
            "iid": v.get("iid"), "webUrl": v.get("web_url"), "state": v.get("state"), "draft": v.get("draft"), "sha": v.get("sha"),
            "policyNote": "已创建 Draft MR（不自动合并，合并必须由人工在 GitLab 完成）"
        }))
    }
}

pub fn expand_patch(patch: &str) -> (String, String, i64, i64) {
    let mut old_lines: Vec<String> = Vec::new();
    let mut new_lines: Vec<String> = Vec::new();
    let mut adds = 0i64;
    let mut dels = 0i64;
    for line in patch.lines() {
        if line.starts_with("@@") || line.starts_with("diff --git") || line.starts_with("index ") || line.starts_with("--- ") || line.starts_with("+++ ") {
            continue;
        }
        if line.starts_with('\\') { continue; }
        let bytes = line.as_bytes();
        if bytes.first() == Some(&b'+') {
            new_lines.push(line[1..].to_string());
            adds += 1;
        } else if bytes.first() == Some(&b'-') {
            old_lines.push(line[1..].to_string());
            dels += 1;
        } else {
            let content = if bytes.first() == Some(&b' ') { &line[1..] } else { line };
            old_lines.push(content.to_string());
            new_lines.push(content.to_string());
        }
    }
    let mut o = old_lines.join("\n");
    let mut n = new_lines.join("\n");
    if !o.is_empty() { o.push('\n'); }
    if !n.is_empty() { n.push('\n'); }
    (o, n, adds, dels)
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_' || *b == b'.' || *b == b'~' { out.push(*b as char); }
        else { out.push_str(&format!("%{:02X}", b)); }
    }
    out
}

fn internal_err<E: std::fmt::Display>(e: E) -> RpcError { RpcError::internal(e) }
