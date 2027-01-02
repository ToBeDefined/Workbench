//! SystemOps 侧 maintenance/meta 直连 repos 的小助手（避免撑爆 system_port 行预算）。

use crate::store::Store;
use serde_json::{Value, json};
use std::path::Path;
use workstation_protocol::{DoctorCheckItem, DoctorResponse};

/// 读取 DB 统计；失败时回退空对象以保持 health 可用。
pub(super) async fn db_stats_value(store: &Store) -> Value {
    store
        .repos
        .maintenance
        .db_stats()
        .await
        .map(|s| s.to_value())
        .unwrap_or_else(|_| json!({}))
}

fn doctor_check(name: &str, ok: bool, path: Option<String>) -> DoctorCheckItem {
    DoctorCheckItem {
        name: name.into(),
        ok,
        path,
    }
}

/// 构造 typed doctor 响应；路径字段仅在 include_paths 时填充。
pub(crate) fn doctor_payload(
    omp_path: Option<String>,
    git_ok: bool,
    socket_path: &Path,
    include_paths: bool,
) -> DoctorResponse {
    let omp_ok = omp_path.is_some();
    DoctorResponse {
        ok: omp_ok && git_ok,
        checks: vec![
            doctor_check("sqlite_wal", true, None),
            doctor_check("git", git_ok, None),
            doctor_check(
                "omp_binary",
                omp_ok,
                include_paths.then(|| omp_path.unwrap_or_default()),
            ),
            doctor_check(
                "socket",
                true,
                include_paths.then(|| socket_path.display().to_string()),
            ),
        ],
    }
}
