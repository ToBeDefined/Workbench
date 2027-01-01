//! Thin server workflow validation adapter over `workstation_domain::validate`.
//! Injects filesystem-canonicalized CWD resolution while keeping domain validation pure.

use crate::workflow::WorkflowSpec;
use workstation_domain::validate::{PreflightContext, PreflightIssue, preflight_validate_nodes};

pub use workstation_domain::{valid_node_id, valid_node_kind};
pub use workstation_protocol::{ValidationIssue, WorkflowStats, WorkflowValidation};

#[derive(Debug, Clone)]
pub struct ValidateContext {
    /// "template" (reusable blueprint) or "instance" (concrete runnable graph).
    pub mode: String,
    pub base_cwd: Option<String>,
    pub verify_commands: Vec<String>,
    pub detected_commands: Vec<String>,
    pub has_parent_mobile: bool,
}

impl Default for ValidateContext {
    fn default() -> Self {
        Self {
            mode: "instance".into(),
            base_cwd: None,
            verify_commands: Vec::new(),
            detected_commands: Vec::new(),
            has_parent_mobile: false,
        }
    }
}

fn map_issue(i: PreflightIssue) -> ValidationIssue {
    ValidationIssue {
        code: i.code,
        node_id: i.node_id,
        message: i.message,
    }
}

pub fn node_exec_cwd(node_cwd: Option<&str>, base_cwd: &str) -> String {
    let raw = node_cwd.map(str::trim).filter(|s| !s.is_empty());
    let p = match raw {
        Some(c) => {
            let pb = std::path::PathBuf::from(c);
            if pb.is_absolute() {
                pb
            } else {
                std::path::PathBuf::from(base_cwd).join(pb)
            }
        }
        None => std::path::PathBuf::from(base_cwd),
    };
    std::fs::canonicalize(&p)
        .unwrap_or(p)
        .to_string_lossy()
        .into_owned()
}

pub fn validate_workflow_spec(spec: &WorkflowSpec, ctx: &ValidateContext) -> WorkflowValidation {
    let base_cwd = ctx.base_cwd.as_deref().unwrap_or(".");
    let preflight_ctx = PreflightContext {
        max_parallel: spec.max_parallel.unwrap_or(3),
        base_cwd,
        parent_verify: &ctx.verify_commands,
        detected_cmds: &ctx.detected_commands,
        has_parent_mobile: ctx.has_parent_mobile,
        mode: &ctx.mode,
    };
    let report = preflight_validate_nodes(&spec.nodes, &preflight_ctx, node_exec_cwd);
    WorkflowValidation {
        ok: report.ok,
        errors: report.errors.into_iter().map(map_issue).collect(),
        warnings: report.warnings.into_iter().map(map_issue).collect(),
        hints: report.hints.into_iter().map(map_issue).collect(),
        stats: WorkflowStats {
            node_count: report.stats.node_count,
            edge_count: report.stats.edge_count,
            layer_count: report.stats.layer_count,
            critical_path_length: report.stats.critical_path_length,
            components: report.stats.components,
            max_parallel: report.stats.max_parallel,
            estimated_timeout_sec: report.stats.estimated_timeout_sec,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{interpolate_text, validate_dag};
    use serde_json::json;

    fn spec(v: serde_json::Value) -> WorkflowSpec {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn gate_kind_and_node_constraints_validate() {
        let s = spec(json!({ "nodes": [
            { "id": "a", "title": "A", "kind": "agent", "goal": "do {{goal}}" },
            { "id": "g", "title": "审批", "kind": "gate", "goal": "确认上线", "dependsOn": ["a"] },
            { "id": "c", "title": "验收", "kind": "command", "command": "true", "dependsOn": ["g"], "autoRetry": 2, "onFailure": "skip" }
        ]}));
        assert!(validate_dag(&s).is_ok());
        let bad_id = spec(
            json!({ "nodes": [{ "id": "has space", "title": "A", "kind": "command", "command": "true" }] }),
        );
        assert!(validate_dag(&bad_id).is_err());
        let bad_retry = spec(
            json!({ "nodes": [{ "id": "a", "title": "A", "kind": "command", "command": "true", "autoRetry": 9 }] }),
        );
        assert!(validate_dag(&bad_retry).is_err());
        let bad_of = spec(
            json!({ "nodes": [{ "id": "a", "title": "A", "kind": "command", "command": "true", "onFailure": "explode" }] }),
        );
        assert!(validate_dag(&bad_of).is_err());
    }

    #[test]
    fn command_missing_command_is_error_in_instance_and_hint_in_template() {
        let s = spec(json!({ "nodes": [{ "id": "c", "title": "复验", "kind": "command" }] }));
        let mut ctx = ValidateContext::default();
        let v_inst = validate_workflow_spec(&s, &ctx);
        assert!(!v_inst.ok);
        assert!(
            v_inst
                .errors
                .iter()
                .any(|e| e.code == "command_missing_command")
        );

        ctx.mode = "template".into();
        let v_tpl = validate_workflow_spec(&s, &ctx);
        assert!(
            v_tpl.ok,
            "template without fixed command is allowed via inheritance hint: {:?}",
            v_tpl.errors
        );
        assert!(
            v_tpl
                .hints
                .iter()
                .any(|h| h.code == "command_inherits_verify")
        );

        ctx.mode = "instance".into();
        ctx.detected_commands = vec!["cargo test".into()];
        let v_det = validate_workflow_spec(&s, &ctx);
        assert!(v_det.ok, "cwd auto-detected command satisfies command node");
    }

    #[test]
    fn warnings_cover_verify_anchor_components_and_cwd_contention() {
        let s = spec(json!({
            "maxParallel": 4,
            "nodes": [
                { "id": "a1", "title": "A1", "kind": "agent", "goal": "x" },
                { "id": "a2", "title": "A2", "kind": "agent", "goal": "y" }
            ]
        }));
        let ctx = ValidateContext {
            mode: "instance".into(),
            base_cwd: Some("/tmp".into()),
            ..Default::default()
        };
        let v = validate_workflow_spec(&s, &ctx);
        assert!(v.ok);
        assert!(v.warnings.iter().any(|w| w.code == "no_independent_verify"));
        assert!(v.warnings.iter().any(|w| w.code == "disconnected_graph"));
        assert!(
            v.warnings
                .iter()
                .any(|w| w.code == "parallel_cwd_contention")
        );
        assert_eq!(v.stats.components, 2);
        assert_eq!(v.stats.critical_path_length, 1);

        let s2 = spec(json!({
            "nodes": [
                { "id": "a", "title": "A", "kind": "command", "command": "true", "timeoutSec": 100 },
                { "id": "b", "title": "B", "kind": "command", "command": "true", "timeoutSec": 200, "dependsOn": ["a"] },
                { "id": "c", "title": "C", "kind": "command", "command": "true", "timeoutSec": 300, "dependsOn": ["b"] }
            ]
        }));
        let v2 = validate_workflow_spec(&s2, &ctx);
        assert_eq!(v2.stats.critical_path_length, 3);
        assert_eq!(v2.stats.estimated_timeout_sec, 600);
        assert_eq!(v2.stats.layer_count, 3);
    }

    #[test]
    fn interpolate_text_replaces_supported_placeholders() {
        let out = interpolate_text(
            "目标={{goal}}；cwd={{task.cwd}}；节点={{node.title}}({{node.id}})",
            "交付登录",
            "/repo",
            "impl",
            "实现登录",
        );
        assert_eq!(out, "目标=交付登录；cwd=/repo；节点=实现登录(impl)");
    }

    #[test]
    fn adapter_enforces_all_six_unified_validation_rules_and_timeouts() {
        let ctx = ValidateContext {
            mode: "instance".into(),
            base_cwd: Some("/tmp".into()),
            ..Default::default()
        };

        // 1. invalid_title (>300 chars)
        let long_title = "标".repeat(301);
        let s_title = spec(json!({
            "nodes": [{ "id": "a", "title": long_title, "kind": "command", "command": "true" }]
        }));
        let v_title = validate_workflow_spec(&s_title, &ctx);
        assert!(!v_title.ok);
        assert!(v_title.errors.iter().any(|e| e.code == "invalid_title"));

        // 2. duplicate_dependency hint
        let s_dup = spec(json!({
            "nodes": [
                { "id": "a", "title": "A", "kind": "command", "command": "true" },
                { "id": "b", "title": "B", "kind": "command", "command": "true", "dependsOn": ["a", "a"] }
            ]
        }));
        let v_dup = validate_workflow_spec(&s_dup, &ctx);
        assert!(v_dup.ok);
        assert_eq!(v_dup.stats.edge_count, 1);
        assert!(
            v_dup
                .hints
                .iter()
                .any(|h| h.code == "duplicate_dependency" && h.node_id.as_deref() == Some("b"))
        );

        // 3. single-reported self_dependency (no dangling_dependency)
        let s_self = spec(json!({
            "nodes": [{ "id": "a", "title": "A", "kind": "command", "command": "true", "dependsOn": ["a"] }]
        }));
        let v_self = validate_workflow_spec(&s_self, &ctx);
        assert!(!v_self.ok);
        assert_eq!(
            v_self
                .errors
                .iter()
                .filter(|e| e.code == "self_dependency")
                .count(),
            1
        );
        assert!(
            !v_self
                .errors
                .iter()
                .any(|e| e.code == "dangling_dependency")
        );
        assert!(!v_self.errors.iter().any(|e| e.code == "cycle_dependency"));

        // 4. mobile_default_platform depends on has_parent_mobile
        let s_mob = spec(json!({
            "nodes": [{ "id": "m", "title": "M", "kind": "mobile" }]
        }));
        let v_mob_no_parent = validate_workflow_spec(&s_mob, &ctx);
        assert!(v_mob_no_parent.ok);
        assert!(
            v_mob_no_parent
                .hints
                .iter()
                .any(|h| h.code == "mobile_default_platform")
        );
        assert!(
            !v_mob_no_parent
                .hints
                .iter()
                .any(|h| h.code == "mobile_no_steps")
        );

        let ctx_mobile = ValidateContext {
            has_parent_mobile: true,
            ..ctx.clone()
        };
        let v_mob_parent = validate_workflow_spec(&s_mob, &ctx_mobile);
        assert!(v_mob_parent.ok);
        assert!(
            !v_mob_parent
                .hints
                .iter()
                .any(|h| h.code == "mobile_default_platform")
        );

        // 5. a.id == b.id contention guard on duplicate node IDs
        let s_dup_id = spec(json!({
            "nodes": [
                { "id": "same", "title": "A", "kind": "command", "command": "true" },
                { "id": "same", "title": "B", "kind": "command", "command": "true" }
            ]
        }));
        let v_dup_id = validate_workflow_spec(&s_dup_id, &ctx);
        assert!(!v_dup_id.ok);
        assert!(
            v_dup_id
                .errors
                .iter()
                .any(|e| e.code == "duplicate_node_id")
        );
        assert!(
            !v_dup_id
                .warnings
                .iter()
                .any(|w| w.code == "parallel_cwd_contention")
        );

        // 6. unified 2700s default timeout for non-agent and agent nodes
        let s_timeout = spec(json!({
            "nodes": [
                { "id": "c", "title": "C", "kind": "command", "command": "true" },
                { "id": "a", "title": "A", "kind": "agent", "goal": "work", "dependsOn": ["c"] }
            ]
        }));
        let v_timeout = validate_workflow_spec(&s_timeout, &ctx);
        assert!(v_timeout.ok);
        assert_eq!(
            v_timeout.stats.estimated_timeout_sec,
            workstation_domain::DEFAULT_NODE_TIMEOUT_SEC * 2
        );
    }
}
