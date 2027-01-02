//! 内置 AgentDriver 实现。新增驱动应独立成模块并 `registry.register(...)`，
//! 不要再往中央 `spawn_driver` 匹配分支里加臂。

use super::AgentDriver;
use crate::drivers::{self, SpawnDriverSpec};
use crate::supervisor::Supervisor;
use crate::types::*;
use std::path::Path;

pub(super) struct OmpRpcDriver;

impl AgentDriver for OmpRpcDriver {
    fn canonical_kind(&self) -> &'static str {
        "omp-rpc"
    }

    fn display_label(&self) -> &'static str {
        "omp RPC (主力)"
    }

    fn capabilities(&self) -> &'static [&'static str] {
        &["streaming", "steer", "interrupt", "workflow", "session"]
    }

    fn supports_custom_command(&self) -> bool {
        true
    }

    fn describe(&self, default_omp_bin: Option<&str>) -> workstation_protocol::DriverDescriptor {
        let omp = drivers::resolve_omp_bin(default_omp_bin);
        workstation_protocol::DriverDescriptor {
            id: self.canonical_kind().to_string(),
            label: self.display_label().to_string(),
            aliases: self.aliases().iter().map(|s| (*s).to_string()).collect(),
            available: omp.is_ok(),
            binary_path: omp.ok(),
            capabilities: self
                .capabilities()
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            supports_custom_command: self.supports_custom_command(),
        }
    }

    fn matches_kind(&self, requested_kind: &str) -> bool {
        requested_kind == "omp-rpc"
    }

    fn resolve_command(
        &self,
        supervisor: &Supervisor,
        task: &TaskRecord,
        allow_custom: bool,
    ) -> Option<String> {
        if allow_custom {
            let override_cmd = supervisor
                .driver_env_extra
                .lock()
                .unwrap()
                .get(&self.custom_command_env_key(&task.id))
                .cloned();
            if override_cmd.is_some() {
                return override_cmd;
            }
        }
        supervisor.default_omp_bin.clone()
    }

    /// 直接调用 OMP 生成入口，避免再走中央 `spawn_driver` 分支。
    fn spawn<'a>(&'a self, spec: &'a SpawnDriverSpec, home: &'a Path) -> super::DriverFuture<'a> {
        Box::pin(async move { drivers::spawn_omp(spec, home).await })
    }
}

pub(super) struct AcpDriver;

impl AgentDriver for AcpDriver {
    fn canonical_kind(&self) -> &'static str {
        "acp"
    }

    fn display_label(&self) -> &'static str {
        "通用 ACP stdio Agent"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["acp-v1"]
    }

    fn capabilities(&self) -> &'static [&'static str] {
        &["stdio", "custom_command", "workflow", "session"]
    }

    fn supports_custom_command(&self) -> bool {
        true
    }

    fn matches_kind(&self, requested_kind: &str) -> bool {
        requested_kind.starts_with("acp")
    }

    fn custom_command_env_key(&self, task_id: &str) -> String {
        format!("__task_acp:{}", task_id)
    }

    fn resolve_command(
        &self,
        supervisor: &Supervisor,
        task: &TaskRecord,
        allow_custom: bool,
    ) -> Option<String> {
        if allow_custom {
            let task_acp = supervisor
                .driver_env_extra
                .lock()
                .unwrap()
                .get(&self.custom_command_env_key(&task.id))
                .cloned();
            let suffix = task
                .driver_kind
                .strip_prefix("acp:")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s != "acp" && s != "acp-v1");
            task_acp
                .or(suffix)
                .or_else(|| Some("claude-code-acp".into()))
        } else {
            Some("claude-code-acp".into())
        }
    }

    /// 直接调用 ACP 生成入口，避免再走中央 `spawn_driver` 分支。
    fn spawn<'a>(&'a self, spec: &'a SpawnDriverSpec, _home: &'a Path) -> super::DriverFuture<'a> {
        Box::pin(async move { drivers::spawn_acp(spec).await })
    }
}
