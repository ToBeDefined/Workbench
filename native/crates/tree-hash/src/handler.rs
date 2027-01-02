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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn handle_covers_missing_path_compute_error_sha256_and_git_verify_failure() {
        let missing = handle(&json!({}));
        assert_eq!(missing["reasonCode"], json!("missing_worktree"));

        let nonexistent = std::env::temp_dir().join(format!(
            "workstation-tree-hash-missing-{}",
            std::process::id()
        ));
        let err_out = handle(&json!({
            "path": nonexistent.to_string_lossy(),
            "verifyGit": false,
        }));
        assert_eq!(err_out["reasonCode"], json!("tree_hash_compute_error"));

        let tmp_dir = std::env::temp_dir().join(format!(
            "workstation-tree-hash-handler-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        std::fs::write(tmp_dir.join("hello.txt"), b"hello\n").expect("write file");
        std::fs::write(tmp_dir.join("skip.tmp"), b"skip\n").expect("write excluded file");

        let sha256_out = handle(&json!({
            "worktreePath": tmp_dir.to_string_lossy(),
            "excludes": ["skip.tmp"],
            "objectFormat": "sha256",
            "writeObjects": false,
            "verifyGit": false,
        }));
        assert_eq!(sha256_out["verified"], json!(false));
        assert_eq!(sha256_out["fileCount"], json!(1));
        assert_eq!(
            sha256_out["treeOid"].as_str().map(|s| s.len()),
            Some(64),
            "expected 64-hex sha256 treeOid"
        );

        let verify_fail = handle(&json!({
            "worktree": tmp_dir.to_string_lossy(),
            "verifyGit": true,
        }));
        assert_eq!(
            verify_fail["reasonCode"],
            json!("git_reference_verification_failed")
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
