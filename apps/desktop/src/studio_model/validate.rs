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

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_CWD_CACHE_ENTRIES: usize = 256;

fn cwd_canon_cache() -> &'static Mutex<HashMap<PathBuf, String>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn node_exec_cwd_local(node_cwd: Option<&str>, base_cwd: &str) -> String {
    let raw = node_cwd.map(str::trim).filter(|s| !s.is_empty());
    let p = match raw {
        Some(c) => {
            let pb = PathBuf::from(c);
            if pb.is_absolute() {
                pb
            } else {
                PathBuf::from(base_cwd).join(pb)
            }
        }
        None => PathBuf::from(base_cwd),
    };
    if let Ok(cache) = cwd_canon_cache().lock()
        && let Some(hit) = cache.get(&p)
    {
        return hit.clone();
    }
    let resolved = std::fs::canonicalize(&p)
        .unwrap_or_else(|_| p.clone())
        .to_string_lossy()
        .into_owned();
    if let Ok(mut cache) = cwd_canon_cache().lock() {
        if cache.len() >= MAX_CWD_CACHE_ENTRIES && !cache.contains_key(&p) {
            cache.clear();
        }
        cache.insert(p, resolved.clone());
    }
    resolved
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
