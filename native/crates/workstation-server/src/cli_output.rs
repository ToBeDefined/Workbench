use crate::types::RpcError;
use serde_json::{Map, Value, json};
use std::fmt::Write as _;
use std::path::Path;

pub const EXIT_USAGE: i32 = 2;
pub const EXIT_RPC: i32 = 3;
pub const EXIT_CONNECT: i32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    pub code: String,
    pub message: String,
    pub hint: String,
    pub reason_code: Option<String>,
    pub exit_code: i32,
}

impl CliError {
    pub fn bridge_unavailable(socket: &Path, err: &RpcError) -> Self {
        let code = if err.code.is_empty() {
            "BRIDGE_UNAVAILABLE".to_string()
        } else {
            err.code.clone()
        };
        let detail = err.message.trim();
        let message = if detail.contains(&socket.display().to_string()) {
            format!("Unable to connect to workstation-server ({}).", detail)
        } else {
            format!(
                "Unable to connect to workstation-server at {} ({}).",
                socket.display(),
                detail
            )
        };
        Self {
            code,
            message,
            hint: "Start the local daemon with `make install-local` or `bash scripts/run-demo.sh`, or pass `--socket <path>` to target a different socket.".to_string(),
            reason_code: err.reason_code.clone(),
            exit_code: EXIT_CONNECT,
        }
    }

    pub fn validation(
        code: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: hint.into(),
            reason_code: None,
            exit_code: EXIT_USAGE,
        }
    }

    pub fn rpc(err: &RpcError) -> Self {
        let code = if err.code.is_empty() {
            "RPC_ERROR".to_string()
        } else {
            err.code.clone()
        };
        let hint = match code.as_str() {
            "NOT_FOUND" => {
                "Verify the ID exists (for example with `workstation list` or `workstation gate`)."
            }
            "FORBIDDEN" | "UNAUTHORIZED" => {
                "Check daemon permissions and ensure you are connecting to the local workstation-server socket."
            }
            "INVALID_INPUT" | "INVALID_PARAMS" => {
                "Check command arguments with `workstation <subcommand> --help`."
            }
            "TIMEOUT" => {
                "The daemon did not respond in time. Check `workstation doctor` and server logs."
            }
            "BRIDGE_EXIT" | "BRIDGE_UNAVAILABLE" => {
                "The connection to workstation-server closed. Restart with `make install-local` or `bash scripts/run-demo.sh`."
            }
            _ => {
                "Run `workstation doctor` to inspect daemon health or re-run with `--json` for full diagnostics."
            }
        };
        Self {
            code,
            message: err.message.clone(),
            hint: hint.to_string(),
            reason_code: err.reason_code.clone(),
            exit_code: EXIT_RPC,
        }
    }

    pub fn to_json_value(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("ok".to_string(), Value::Bool(false));
        obj.insert("code".to_string(), Value::String(self.code.clone()));
        obj.insert("message".to_string(), Value::String(self.message.clone()));
        obj.insert("hint".to_string(), Value::String(self.hint.clone()));
        if let Some(reason) = &self.reason_code {
            obj.insert("reasonCode".to_string(), Value::String(reason.clone()));
        }
        Value::Object(obj)
    }
}

pub fn format_error(err: &CliError, json_mode: bool) -> String {
    if json_mode {
        serde_json::to_string(&err.to_json_value()).unwrap_or_else(|_| {
            json!({
                "ok": false,
                "code": err.code,
                "message": err.message,
                "hint": err.hint,
            })
            .to_string()
        })
    } else {
        let mut out = format!("Error [{}]: {}", err.code, err.message);
        if let Some(reason) = &err.reason_code
            && !reason.is_empty()
        {
            let _ = write!(out, " (reason: {})", reason);
        }
        if !err.hint.is_empty() {
            let _ = write!(out, "\nHint: {}", err.hint);
        }
        out
    }
}

pub fn format_success(method: &str, value: &Value, json_mode: bool) -> String {
    if json_mode {
        return serde_json::to_string(value).unwrap_or_default();
    }

    match method {
        "doctor" => format_doctor(value),
        "workstation.overview" => format_overview(value),
        "task.list" => format_task_list(value),
        "workstation.mission" => format_mission(value),
        "workstation.launch" => format_launch(value),
        "task.pause" => format_task_action("Paused", value),
        "task.resume" => format_task_action("Resumed", value),
        "task.retry" => format_task_action("Retrying", value),
        "task.cancel" => format_task_action("Cancelled", value),
        "turn.interrupt" => format_task_action("Interrupted", value),
        "task.archive" => format_archive(value),
        "task.delete" => format_delete(value),
        "verify.run" => format_verify(value),
        "prompt.submit" => format_steer(value),
        "gate.list" => format_gate_list(value),
        "gate.resolve" => format_gate_resolve(value),
        "repo.diff" => format_repo_diff(value),
        "repo.stage" => format_repo_path_action("Staged", value),
        "repo.unstage" => format_repo_path_action("Unstaged", value),
        "repo.discard" => format_repo_path_action("Discarded", value),
        "repo.commit" => format_repo_commit(value),
        "repo.push" => format_repo_push(value),
        "github.createDraftPr" => format_draft_pr(value),
        "pool.list" => format_pool_list(value),
        "pool.import" => format_pool_import(value),
        "device.list" => format_device_list(value),
        m if m.starts_with("workflow.") => format_workflow(m, value),
        _ => serde_json::to_string_pretty(value).unwrap_or_default(),
    }
}

fn str_field<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str)
            && !s.is_empty()
        {
            return Some(s);
        }
    }
    None
}

fn format_doctor(v: &Value) -> String {
    let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(true);
    let mut lines = vec![format!(
        "Doctor: {}",
        if ok { "OK" } else { "ISSUES DETECTED" }
    )];
    if let Some(checks) = v.get("checks").and_then(Value::as_array) {
        for c in checks {
            let name = str_field(c, &["name", "id", "check"]).unwrap_or("check");
            let status = if let Some(s) = str_field(c, &["status"]) {
                s.to_string()
            } else if let Some(b) = c.get("ok").and_then(Value::as_bool) {
                if b { "ok" } else { "fail" }.to_string()
            } else {
                "unknown".to_string()
            };
            let detail = str_field(c, &["detail", "message", "path", "version"]);
            match detail {
                Some(d) => lines.push(format!("  - [{}] {}: {}", status, name, d)),
                None => lines.push(format!("  - [{}] {}", status, name)),
            }
        }
    }
    lines.join("\n")
}

fn format_overview(v: &Value) -> String {
    let missions = v
        .get("missions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let gates = v
        .get("openGates")
        .or_else(|| v.get("gates"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let mut lines = vec![format!(
        "Overview: {} task(s), {} open gate(s)",
        missions.len(),
        gates
    )];
    for m in missions {
        let task = m.get("task").unwrap_or(m);
        let id = str_field(task, &["id", "taskId"]).unwrap_or("-");
        let status = str_field(task, &["status"]).unwrap_or("unknown");
        let title = str_field(task, &["title", "goal"]).unwrap_or("");
        if title.is_empty() {
            lines.push(format!("  {}  [{}]", id, status));
        } else {
            lines.push(format!("  {}  [{}]  {}", id, status, truncate(title, 72)));
        }
    }
    lines.join("\n")
}

fn format_task_list(v: &Value) -> String {
    let tasks = v
        .get("tasks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if tasks.is_empty() {
        return "No tasks found.".to_string();
    }
    let mut lines = vec![format!("Tasks ({}):", tasks.len())];
    for t in tasks {
        let id = str_field(t, &["id", "taskId"]).unwrap_or("-");
        let status = str_field(t, &["status"]).unwrap_or("unknown");
        let title = str_field(t, &["title", "goal"]).unwrap_or("");
        if title.is_empty() {
            lines.push(format!("  {}  [{}]", id, status));
        } else {
            lines.push(format!("  {}  [{}]  {}", id, status, truncate(title, 72)));
        }
    }
    lines.join("\n")
}

fn format_mission(v: &Value) -> String {
    let task = v.get("task").unwrap_or(v);
    let id = str_field(task, &["id", "taskId"]).unwrap_or("-");
    let status = str_field(task, &["status"]).unwrap_or("unknown");
    let mode = str_field(task, &["mode"]).unwrap_or("-");
    let title = str_field(task, &["title", "goal"]).unwrap_or("-");
    let cwd = str_field(task, &["effectiveCwd", "cwd"]).unwrap_or("-");
    let gates = v
        .get("gates")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    format!(
        "Task: {}\nStatus: {} (mode: {})\nTitle: {}\nWorkspace: {}\nGates: {}",
        id, status, mode, title, cwd, gates
    )
}

fn format_launch(v: &Value) -> String {
    let id = str_field(v, &["taskId", "id"])
        .or_else(|| v.get("task").and_then(|t| str_field(t, &["id"])))
        .unwrap_or("-");
    let mode = str_field(v, &["mode"])
        .or_else(|| v.get("task").and_then(|t| str_field(t, &["mode"])))
        .unwrap_or("autonomy");
    let status = str_field(v, &["status"])
        .or_else(|| v.get("task").and_then(|t| str_field(t, &["status"])))
        .unwrap_or("created");
    format!("Launched task {} (mode: {}, status: {})", id, mode, status)
}

fn format_task_action(verb: &str, v: &Value) -> String {
    let id = str_field(v, &["taskId", "id"])
        .or_else(|| v.get("task").and_then(|t| str_field(t, &["id"])))
        .unwrap_or("-");
    let status = str_field(v, &["status"])
        .or_else(|| v.get("task").and_then(|t| str_field(t, &["status"])))
        .unwrap_or("ok");
    format!("{} task {} (status: {})", verb, id, status)
}

fn format_archive(v: &Value) -> String {
    let id = str_field(v, &["taskId", "id"])
        .or_else(|| v.get("task").and_then(|t| str_field(t, &["id"])))
        .unwrap_or("-");
    let archived = v.get("archived").and_then(Value::as_bool).unwrap_or(true);
    let status = str_field(v, &["status"]).unwrap_or(if archived { "archived" } else { "active" });
    if archived {
        format!("Archived task {} (status: {})", id, status)
    } else {
        format!("Restored task {} (status: {})", id, status)
    }
}

fn format_delete(v: &Value) -> String {
    let id = str_field(v, &["taskId", "id"]).unwrap_or("-");
    format!("Deleted task {}", id)
}

fn format_verify(v: &Value) -> String {
    let status = str_field(v, &["status"]).unwrap_or("unknown");
    let summary = str_field(v, &["summary"]).unwrap_or("");
    let mut out = if summary.is_empty() {
        format!("Verification: {}", status)
    } else {
        format!("Verification [{}]: {}", status, summary)
    };
    if let Some(violations) = v.get("protectedViolations").and_then(Value::as_array)
        && !violations.is_empty()
    {
        let _ = write!(out, "\nProtected path violations: {}", violations.len());
    }
    out
}

fn format_steer(v: &Value) -> String {
    let id = str_field(v, &["taskId", "id"]).unwrap_or("-");
    let status = str_field(v, &["status", "delivery"]).unwrap_or("submitted");
    format!("Submitted prompt to task {} ({})", id, status)
}

fn format_gate_list(v: &Value) -> String {
    let gates = v
        .get("gates")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if gates.is_empty() {
        return "No approval gates found.".to_string();
    }
    let mut lines = vec![format!("Gates ({}):", gates.len())];
    for g in gates {
        let id = str_field(g, &["id"]).unwrap_or("-");
        let status = str_field(g, &["status"]).unwrap_or("unknown");
        let task_id = str_field(g, &["taskId"]).unwrap_or("-");
        let title = str_field(g, &["title", "kind", "reason"]).unwrap_or("");
        lines.push(format!(
            "  {}  [{}]  task={}  {}",
            id,
            status,
            task_id,
            truncate(title, 60)
        ));
    }
    lines.join("\n")
}

fn format_gate_resolve(v: &Value) -> String {
    let id = str_field(v, &["gateId", "id"])
        .or_else(|| v.get("gate").and_then(|g| str_field(g, &["id"])))
        .unwrap_or("-");
    let choice = str_field(v, &["choice"])
        .or_else(|| {
            v.get("gate")
                .and_then(|g| str_field(g, &["resolvedChoice"]))
        })
        .unwrap_or("resolved");
    format!("Resolved gate {} (choice: {})", id, choice)
}

fn format_repo_diff(v: &Value) -> String {
    let files = v
        .get("files")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let patch = str_field(v, &["patch", "diff"]).unwrap_or("");
    if files.is_empty() && patch.trim().is_empty() {
        return "Working tree clean.".to_string();
    }
    let mut lines = Vec::new();
    if !files.is_empty() {
        lines.push(format!("Changed files ({}):", files.len()));
        for f in files {
            let path = str_field(f, &["path", "file"]).unwrap_or("-");
            let status = str_field(f, &["status", "kind"]).unwrap_or("M");
            lines.push(format!("  {}  {}", status, path));
        }
    }
    if !patch.trim().is_empty() {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(patch.trim_end().to_string());
    }
    lines.join("\n")
}

fn format_repo_path_action(verb: &str, v: &Value) -> String {
    if let Some(path) = str_field(v, &["path"]) {
        format!("{} {}", verb, path)
    } else {
        format!("{} changes.", verb)
    }
}

fn format_repo_commit(v: &Value) -> String {
    let sha = str_field(v, &["shortSha", "commitSha"]).unwrap_or("-");
    let branch = str_field(v, &["branch"]).unwrap_or("-");
    let files = v.get("committedFiles").and_then(Value::as_u64).unwrap_or(0);
    let msg = str_field(v, &["message"]).unwrap_or("");
    format!(
        "Committed {} on {} ({} file(s)): {}",
        sha,
        branch,
        files,
        truncate(msg, 72)
    )
}

fn format_repo_push(v: &Value) -> String {
    let remote = str_field(v, &["remote"]).unwrap_or("origin");
    let branch = str_field(v, &["branch"]).unwrap_or("-");
    let upstream = str_field(v, &["upstream"]).unwrap_or("");
    if upstream.is_empty() {
        format!("Pushed {} to {}", branch, remote)
    } else {
        format!("Pushed {} to {} (upstream: {})", branch, remote, upstream)
    }
}

fn format_draft_pr(v: &Value) -> String {
    let url = str_field(v, &["url"]).unwrap_or("-");
    let title = str_field(v, &["title"]).unwrap_or("");
    let num = v.get("number").and_then(Value::as_i64);
    match num {
        Some(n) if !title.is_empty() => format!("Created draft PR #{}: {} ({})", n, title, url),
        Some(n) => format!("Created draft PR #{}: {}", n, url),
        None if !title.is_empty() => format!("Created draft PR: {} ({})", title, url),
        None => format!("Created draft PR: {}", url),
    }
}

fn format_pool_list(v: &Value) -> String {
    let slots = v
        .get("slots")
        .or_else(|| v.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if slots.is_empty() {
        return "No workspace pool slots configured.".to_string();
    }
    let mut lines = vec![format!("Workspace pool ({}):", slots.len())];
    for s in slots {
        let path = str_field(s, &["path", "dir"]).unwrap_or("-");
        let status = str_field(s, &["status", "state"]).unwrap_or("idle");
        lines.push(format!("  {}  [{}]", path, status));
    }
    lines.join("\n")
}

fn format_pool_import(v: &Value) -> String {
    let count = v
        .get("imported")
        .and_then(Value::as_array)
        .map(Vec::len)
        .or_else(|| v.get("count").and_then(Value::as_u64).map(|n| n as usize))
        .unwrap_or(0);
    format!("Imported {} workspace pool slot(s).", count)
}

fn format_device_list(v: &Value) -> String {
    let devices = v
        .get("devices")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if devices.is_empty() {
        return "No devices found.".to_string();
    }
    let mut lines = vec![format!("Devices ({}):", devices.len())];
    for d in devices {
        let id = str_field(d, &["id", "udid"]).unwrap_or("-");
        let name = str_field(d, &["name"]).unwrap_or("device");
        let state = str_field(d, &["state", "status"]).unwrap_or("unknown");
        lines.push(format!("  {}  {}  [{}]", id, name, state));
    }
    lines.join("\n")
}

fn format_workflow(method: &str, v: &Value) -> String {
    match method {
        "workflow.listTemplates" => {
            let tpls = v
                .get("templates")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if tpls.is_empty() {
                return "No workflow templates found.".to_string();
            }
            let mut lines = vec![format!("Workflow templates ({}):", tpls.len())];
            for t in tpls {
                let id = str_field(t, &["id"]).unwrap_or("-");
                let name = str_field(t, &["name", "title"]).unwrap_or("-");
                lines.push(format!("  {}  {}", id, name));
            }
            lines.join("\n")
        }
        "workflow.getGraph" => {
            let ver = v.get("graphVersion").and_then(Value::as_i64).unwrap_or(0);
            let nodes = v
                .get("nodes")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut lines = vec![format!(
                "Workflow graph v{} ({} node(s)):",
                ver,
                nodes.len()
            )];
            for n in nodes {
                let id = str_field(n, &["id"]).unwrap_or("-");
                let status = str_field(n, &["status"]).unwrap_or("pending");
                let title = str_field(n, &["title"]).unwrap_or("");
                lines.push(format!("  {}  [{}]  {}", id, status, title));
            }
            lines.join("\n")
        }
        "workflow.validate" => {
            let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(true);
            let errors = v
                .get("errors")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            let warnings = v
                .get("warnings")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            format!(
                "Workflow validation: {} ({} error(s), {} warning(s))",
                if ok { "OK" } else { "FAILED" },
                errors,
                warnings
            )
        }
        _ => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let single_line = s.replace(['\n', '\r'], " ");
    let mut chars = single_line.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", collected)
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_unavailable_formats_human_and_json_with_hints() {
        let sock = Path::new("/tmp/missing-ws.sock");
        let rpc_err = RpcError::new(
            "BRIDGE_UNAVAILABLE",
            "connect /tmp/missing-ws.sock failed: No such file or directory",
        );
        let err = CliError::bridge_unavailable(sock, &rpc_err);
        assert_eq!(err.exit_code, EXIT_CONNECT);

        let human = format_error(&err, false);
        assert!(human.contains("BRIDGE_UNAVAILABLE"));
        assert!(human.contains("/tmp/missing-ws.sock"));
        assert!(human.contains("make install-local"));
        assert!(human.contains("bash scripts/run-demo.sh"));
        assert!(human.contains("--socket <path>"));

        let json_str = format_error(&err, true);
        let parsed: Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["code"], "BRIDGE_UNAVAILABLE");
        assert!(
            parsed["message"]
                .as_str()
                .unwrap()
                .contains("/tmp/missing-ws.sock")
        );
        assert!(
            parsed["hint"]
                .as_str()
                .unwrap()
                .contains("make install-local")
        );
    }

    #[test]
    fn format_success_handles_human_and_json_modes() {
        let payload = json!({
            "ok": true,
            "branch": "feat/cli",
            "shortSha": "abc1234",
            "committedFiles": 2,
            "message": "Add CLI commands"
        });
        let human = format_success("repo.commit", &payload, false);
        assert!(human.contains("abc1234"));
        assert!(human.contains("feat/cli"));
        assert!(human.contains("2 file(s)"));

        let json_out = format_success("repo.commit", &payload, true);
        let parsed: Value = serde_json::from_str(&json_out).unwrap();
        assert_eq!(parsed["shortSha"], "abc1234");
    }

    #[test]
    fn format_error_includes_reason_code_when_present() {
        let rpc_err = RpcError::new("INVALID_INPUT", "taskId required").with_reason("missing_id");
        let err = CliError::rpc(&rpc_err);
        assert_eq!(err.exit_code, EXIT_RPC);

        let human = format_error(&err, false);
        assert!(human.contains("INVALID_INPUT"));
        assert!(human.contains("missing_id"));

        let parsed: Value = serde_json::from_str(&format_error(&err, true)).unwrap();
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["code"], "INVALID_INPUT");
        assert_eq!(parsed["reasonCode"], "missing_id");
        assert!(parsed["hint"].is_string());
    }

    #[test]
    fn cli_error_validation_and_rpc_hints_cover_known_codes() {
        let val_err = CliError::validation("MISSING_ARG", "task id required", "Pass --task <id>");
        assert_eq!(val_err.exit_code, EXIT_USAGE);
        assert!(format_error(&val_err, false).contains("Pass --task <id>"));

        let sock = Path::new("/tmp/ws.sock");
        let empty_code_err = RpcError::new("", "connection refused");
        let bridge_err = CliError::bridge_unavailable(sock, &empty_code_err);
        assert_eq!(bridge_err.code, "BRIDGE_UNAVAILABLE");
        assert!(bridge_err.message.contains("/tmp/ws.sock"));

        for (code, expected_hint) in [
            ("NOT_FOUND", "workstation list"),
            ("FORBIDDEN", "permissions"),
            ("INVALID_PARAMS", "--help"),
            ("TIMEOUT", "did not respond"),
            ("BRIDGE_EXIT", "connection to workstation-server closed"),
            ("", "workstation doctor"),
        ] {
            let err = CliError::rpc(&RpcError::new(code, "boom"));
            assert_eq!(err.exit_code, EXIT_RPC);
            assert!(
                err.hint.contains(expected_hint),
                "code={code} hint={}",
                err.hint
            );
        }
    }

    #[test]
    fn format_success_covers_core_and_lifecycle_methods() {
        let doctor = format_success(
            "doctor",
            &json!({
                "ok": false,
                "checks": [
                    {"name": "db", "status": "ok", "detail": "ready"},
                    {"id": "git", "ok": false},
                    {"check": "other"}
                ]
            }),
            false,
        );
        assert!(doctor.contains("ISSUES DETECTED"));
        assert!(doctor.contains("[ok] db: ready"));
        assert!(doctor.contains("[fail] git"));
        assert!(doctor.contains("[unknown] other"));

        let overview = format_success(
            "workstation.overview",
            &json!({
                "missions": [
                    {"task": {"id": "t1", "status": "running", "title": "Fix bug"}},
                    {"id": "t2", "status": "idle"}
                ],
                "openGates": [{"id": "g1"}]
            }),
            false,
        );
        assert!(overview.contains("2 task(s), 1 open gate(s)"));
        assert!(overview.contains("Fix bug"));

        assert_eq!(
            format_success("task.list", &json!({"tasks": []}), false),
            "No tasks found."
        );
        let task_list = format_success(
            "task.list",
            &json!({"tasks": [{"id": "t1", "status": "done", "goal": "Ship it"}, {"id": "t2", "status": "idle"}]}),
            false,
        );
        assert!(task_list.contains("Tasks (2):"));

        let mission = format_success(
            "workstation.mission",
            &json!({"task": {"id": "t1", "status": "running", "mode": "workflow", "title": "Build", "effectiveCwd": "/tmp"}, "gates": [{"id": "g1"}]}),
            false,
        );
        assert!(mission.contains("Task: t1"));
        assert!(mission.contains("Gates: 1"));

        let launch = format_success(
            "workstation.launch",
            &json!({"taskId": "t9", "mode": "autonomy", "status": "running"}),
            false,
        );
        assert!(launch.contains("Launched task t9"));

        for (method, verb) in [
            ("task.pause", "Paused"),
            ("task.resume", "Resumed"),
            ("task.retry", "Retrying"),
            ("task.cancel", "Cancelled"),
            ("turn.interrupt", "Interrupted"),
        ] {
            let out = format_success(method, &json!({"taskId": "t1", "status": "ok"}), false);
            assert!(out.starts_with(verb), "method={method} out={out}");
        }

        assert!(
            format_success(
                "task.archive",
                &json!({"taskId": "t1", "archived": true}),
                false
            )
            .contains("Archived task t1")
        );
        assert!(
            format_success(
                "task.archive",
                &json!({"taskId": "t1", "archived": false}),
                false
            )
            .contains("Restored task t1")
        );
        assert_eq!(
            format_success("task.delete", &json!({"taskId": "t1"}), false),
            "Deleted task t1"
        );

        let verify_ok = format_success("verify.run", &json!({"status": "passed"}), false);
        assert_eq!(verify_ok, "Verification: passed");
        let verify_fail = format_success(
            "verify.run",
            &json!({"status": "failed", "summary": "lint", "protectedViolations": ["a"]}),
            false,
        );
        assert!(verify_fail.contains("Protected path violations: 1"));

        assert!(
            format_success(
                "prompt.submit",
                &json!({"taskId": "t1", "delivery": "queued"}),
                false
            )
            .contains("queued")
        );
    }

    #[test]
    fn format_success_covers_gates_repo_pool_device_and_workflow() {
        assert_eq!(
            format_success("gate.list", &json!({"gates": []}), false),
            "No approval gates found."
        );
        let gates = format_success(
            "gate.list",
            &json!({"gates": [{"id": "g1", "status": "open", "taskId": "t1", "title": "Approve"}]}),
            false,
        );
        assert!(gates.contains("Gates (1):"));
        assert!(
            format_success(
                "gate.resolve",
                &json!({"gate": {"id": "g1", "resolvedChoice": "approve"}}),
                false
            )
            .contains("Resolved gate g1 (choice: approve)")
        );

        assert_eq!(
            format_success("repo.diff", &json!({"files": [], "patch": ""}), false),
            "Working tree clean."
        );
        let diff = format_success(
            "repo.diff",
            &json!({"files": [{"path": "a.rs", "status": "M"}], "patch": "@@ -1 +1 @@"}),
            false,
        );
        assert!(diff.contains("Changed files (1):"));
        assert!(diff.contains("@@ -1 +1 @@"));

        assert_eq!(
            format_success("repo.stage", &json!({"path": "a.rs"}), false),
            "Staged a.rs"
        );
        assert_eq!(
            format_success("repo.unstage", &json!({}), false),
            "Unstaged changes."
        );
        assert_eq!(
            format_success("repo.discard", &json!({"path": "b.rs"}), false),
            "Discarded b.rs"
        );

        assert_eq!(
            format_success(
                "repo.push",
                &json!({"remote": "origin", "branch": "main"}),
                false
            ),
            "Pushed main to origin"
        );
        assert!(
            format_success(
                "repo.push",
                &json!({"remote": "origin", "branch": "feat", "upstream": "origin/feat"}),
                false
            )
            .contains("upstream: origin/feat")
        );

        assert!(
            format_success(
                "github.createDraftPr",
                &json!({"number": 42, "title": "Feat", "url": "https://example/42"}),
                false
            )
            .contains("#42: Feat")
        );
        assert!(
            format_success(
                "github.createDraftPr",
                &json!({"number": 43, "url": "https://example/43"}),
                false
            )
            .contains("#43: https://example/43")
        );
        assert!(
            format_success(
                "github.createDraftPr",
                &json!({"title": "Draft", "url": "https://example/new"}),
                false
            )
            .contains("Draft (https://example/new)")
        );
        assert!(
            format_success(
                "github.createDraftPr",
                &json!({"url": "https://example/new"}),
                false
            )
            .contains("Created draft PR: https://example/new")
        );

        assert_eq!(
            format_success("pool.list", &json!({"slots": []}), false),
            "No workspace pool slots configured."
        );
        assert!(
            format_success(
                "pool.list",
                &json!({"slots": [{"path": "/ws/1", "status": "idle"}]}),
                false
            )
            .contains("Workspace pool (1):")
        );
        assert_eq!(
            format_success("pool.import", &json!({"count": 3}), false),
            "Imported 3 workspace pool slot(s)."
        );

        assert_eq!(
            format_success("device.list", &json!({"devices": []}), false),
            "No devices found."
        );
        assert!(
            format_success(
                "device.list",
                &json!({"devices": [{"id": "d1", "name": "iPhone", "state": "booted"}]}),
                false
            )
            .contains("Devices (1):")
        );

        assert_eq!(
            format_success("workflow.listTemplates", &json!({"templates": []}), false),
            "No workflow templates found."
        );
        assert!(
            format_success(
                "workflow.listTemplates",
                &json!({"templates": [{"id": "tpl-1", "name": "iOS"}]}),
                false
            )
            .contains("Workflow templates (1):")
        );
        assert!(
            format_success(
                "workflow.getGraph",
                &json!({"graphVersion": 2, "nodes": [{"id": "n1", "status": "done", "title": "Build"}]}),
                false
            )
            .contains("Workflow graph v2 (1 node(s)):")
        );
        assert!(
            format_success(
                "workflow.validate",
                &json!({"ok": false, "errors": ["bad"], "warnings": []}),
                false
            )
            .contains("FAILED (1 error(s), 0 warning(s))")
        );
        assert!(
            format_success("workflow.other", &json!({"ok": true}), false).contains("\"ok\": true")
        );
        assert!(format_success("unknown.method", &json!({"x": 1}), false).contains("\"x\": 1"));
        assert_eq!(truncate("line1\nline2", 5), "line1...");
    }
}
