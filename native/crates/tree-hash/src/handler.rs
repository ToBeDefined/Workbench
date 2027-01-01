use crate::hasher::ObjectFormat;
use crate::walk::{compute_internal, reference_git_write_tree};
use serde_json::{Value, json};
use std::path::PathBuf;

pub fn handle(params: &Value) -> Value {
    let wt_raw = params
        .get("worktree")
        .and_then(Value::as_str)
        .or_else(|| params.get("worktreePath").and_then(Value::as_str))
        .or_else(|| params.get("path").and_then(Value::as_str));
    let Some(wt_str) = wt_raw else {
        return json!({ "error": "worktree path required", "reasonCode": "missing_worktree" });
    };
    let worktree = PathBuf::from(wt_str);
    let excludes: Vec<String> = params
        .get("excludes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let format = match params
        .get("objectFormat")
        .and_then(Value::as_str)
        .or_else(|| params.get("format").and_then(Value::as_str))
    {
        Some("sha256") => ObjectFormat::Sha256,
        _ => ObjectFormat::Sha1,
    };
    let write_objects = params
        .get("writeObjects")
        .and_then(Value::as_bool)
        .or_else(|| params.get("write_objects").and_then(Value::as_bool))
        .unwrap_or(false);
    let verify_git = params
        .get("verifyGit")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    match compute_internal(&worktree, &excludes, format, write_objects, true) {
        Ok(out) => {
            if verify_git {
                match reference_git_write_tree(&worktree, false) {
                    Ok((ref_oid, ref_count)) => {
                        if out.tree_oid != ref_oid || out.file_count != ref_count {
                            // Mismatch: recompute WITHOUT metadata cache and verify once more.
                            if let Ok(nocache) =
                                compute_internal(&worktree, &excludes, format, write_objects, false)
                                && nocache.tree_oid == ref_oid
                                && nocache.file_count == ref_count
                            {
                                return json!({
                                    "treeOid": nocache.tree_oid,
                                    "fileCount": nocache.file_count,
                                    "verified": true,
                                    "recomputedWithoutCache": true,
                                    "objectsWritten": write_objects,
                                });
                            }
                            // Still mismatched -> refuse to return wrong treeHash!
                            return json!({
                                "error": format!("computed tree {} ({} files) != git write-tree {} ({} files)", out.tree_oid, out.file_count, ref_oid, ref_count),
                                "reasonCode": "tree_hash_mismatch_with_git_write_tree",
                                "rustTreeOid": out.tree_oid,
                                "gitTreeOid": ref_oid,
                            });
                        }
                    }
                    Err(e) => {
                        // Cannot run git reference verification -> do not claim verified; return pure compute only if verifyGit explicitly not strict? Fail safe:
                        return json!({
                            "error": format!("git write-tree reference verification failed: {e}"),
                            "reasonCode": "git_reference_verification_failed",
                        });
                    }
                }
            }
            json!({
                "treeOid": out.tree_oid,
                "fileCount": out.file_count,
                "verified": verify_git,
                "objectsWritten": write_objects,
            })
        }
        Err(e) => json!({
            "error": e.to_string(),
            "reasonCode": "tree_hash_compute_error",
        }),
    }
}
