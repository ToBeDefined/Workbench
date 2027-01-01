//! Thin desktop preflight validation adapter over `workstation_domain::validate`.

use super::StudioNodeSpec;
use crate::types::{ValidationIssue, WorkflowStats, WorkflowValidation};
use workstation_domain::validate::{PreflightContext, PreflightIssue, preflight_validate_nodes};

fn map_issue(i: PreflightIssue) -> ValidationIssue {
    ValidationIssue {
        code: i.code,
        node_id: i.node_id,
        message: i.message,
    }
}

fn node_exec_cwd_local(node_cwd: Option<&str>, base_cwd: &str) -> String {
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

/// Local instant preflight mirroring server rules (same codes & severities).
#[allow(clippy::too_many_arguments)]
pub fn local_validate(
    nodes: &[StudioNodeSpec],
    max_parallel: usize,
    base_cwd: &str,
    parent_verify: &[String],
    detected_cmds: &[String],
    parent_has_mobile: bool,
    mode: &str,
) -> WorkflowValidation {
    let domain_nodes: Vec<_> = nodes.iter().map(StudioNodeSpec::to_domain).collect();
    let ctx = PreflightContext {
        max_parallel,
        base_cwd,
        parent_verify,
        detected_cmds,
        has_parent_mobile: parent_has_mobile,
        mode,
    };
    let report = preflight_validate_nodes(&domain_nodes, &ctx, node_exec_cwd_local);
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
