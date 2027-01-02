//! MCP 注册表 / 任务覆盖的 meta 读写门面（JSON 序列化仍留在 server 侧）。

use super::Store;
use crate::types::*;
use serde_json::Value;

impl Store {
    pub async fn list_mcp_servers_raw(&self) -> Vec<crate::mcp::McpServerRecord> {
        let Some(raw) = self.meta_get(crate::mcp::MCP_REGISTRY_META_KEY).await else {
            return Vec::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub async fn save_mcp_servers_raw(
        &self,
        servers: &[crate::mcp::McpServerRecord],
    ) -> RpcResult<()> {
        let raw = serde_json::to_string(servers).map_err(internal_err)?;
        self.meta_set(crate::mcp::MCP_REGISTRY_META_KEY, &raw).await
    }

    pub async fn set_task_mcp_servers(&self, task_id: &str, servers: &[Value]) -> RpcResult<()> {
        let key = format!("{}{}", crate::mcp::TASK_MCP_META_PREFIX, task_id);
        let raw = serde_json::to_string(servers).map_err(internal_err)?;
        self.meta_set(&key, &raw).await
    }

    pub async fn get_task_mcp_servers(&self, task_id: &str) -> Vec<Value> {
        let key = format!("{}{}", crate::mcp::TASK_MCP_META_PREFIX, task_id);
        let Some(raw) = self.meta_get(&key).await else {
            return Vec::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }
}
