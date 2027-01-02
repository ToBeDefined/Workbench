//! MCP 注册表 / 任务覆盖：经 MetaRepository 读写并完成 JSON 编解码（不再经 Store 薄门面）。

use super::{MCP_REGISTRY_META_KEY, McpServerRecord, TASK_MCP_META_PREFIX};
use crate::types::{RpcError, RpcResult, internal_err};
use serde_json::Value;
use workstation_application::MetaRepository;

/// 读取全局 MCP 注册表；缺失或解析失败时返回空列表。
pub async fn list_mcp_servers_raw(meta: &dyn MetaRepository) -> Vec<McpServerRecord> {
    let Some(raw) = meta.meta_get(MCP_REGISTRY_META_KEY).await.ok().flatten() else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// 持久化全局 MCP 注册表。
pub async fn save_mcp_servers_raw(
    meta: &dyn MetaRepository,
    servers: &[McpServerRecord],
) -> RpcResult<()> {
    let raw = serde_json::to_string(servers).map_err(internal_err)?;
    meta.meta_set(MCP_REGISTRY_META_KEY, &raw)
        .await
        .map_err(RpcError::from)
}

/// 写入任务级 MCP 覆盖（session 自定义服务器列表）。
pub async fn set_task_mcp_servers(
    meta: &dyn MetaRepository,
    task_id: &str,
    servers: &[Value],
) -> RpcResult<()> {
    let key = format!("{}{}", TASK_MCP_META_PREFIX, task_id);
    let raw = serde_json::to_string(servers).map_err(internal_err)?;
    meta.meta_set(&key, &raw).await.map_err(RpcError::from)
}

/// 读取任务级 MCP 覆盖；缺失或解析失败时返回空列表。
pub async fn get_task_mcp_servers(meta: &dyn MetaRepository, task_id: &str) -> Vec<Value> {
    let key = format!("{}{}", TASK_MCP_META_PREFIX, task_id);
    let Some(raw) = meta.meta_get(&key).await.ok().flatten() else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}
