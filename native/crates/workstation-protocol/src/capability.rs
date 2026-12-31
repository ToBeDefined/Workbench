use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Describes a registered RPC capability module exposed by `workstation-server`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityDescriptor {
    /// Stable capability module identifier (e.g. `"system"`, `"task"`, `"workflow"`, `"mobile"`, `"gitops"`).
    pub id: String,
    /// Human-readable display name for this capability module.
    #[serde(default)]
    pub name: String,
    /// Short summary of what this capability module provides.
    #[serde(default)]
    pub description: String,
    /// RPC methods registered under this capability module.
    #[serde(default)]
    pub methods: Vec<String>,
    /// Auth scopes required by methods within this capability module.
    #[serde(default)]
    pub required_scopes: Vec<String>,
}

/// Describes an agent execution driver registered in `AgentDriverRegistry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DriverDescriptor {
    /// Canonical driver identifier (e.g. `"omp-rpc"`, `"acp"`).
    pub id: String,
    /// Human-readable label shown in client UIs.
    #[serde(default)]
    pub label: String,
    /// Alternate driver kind identifiers accepted by this driver (e.g. `["acp-v1"]`).
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Whether this driver is currently available/ready to spawn on the server.
    #[serde(default)]
    pub available: bool,
    /// Resolved executable path when available (only populated on trusted local UDS sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    /// Feature/capability tags supported by this driver (e.g. `"streaming"`, `"steer"`, `"workflow"`).
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Whether callers can supply a custom command override (e.g. `acp:<cmd>`).
    #[serde(default)]
    pub supports_custom_command: bool,
}

/// Dynamic capability and driver manifest returned by `system.capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityManifest {
    /// Manifest schema version (currently `1`).
    pub schema_version: u32,
    /// Backend engine identifier (e.g. `"rust-workstation-server"`).
    pub engine: String,
    /// Server crate version (e.g. `"1.0.0"`).
    pub server_version: String,
    /// RPC wire protocol version (currently `1`).
    pub protocol_version: u32,
    /// Registered RPC capability modules and their supported methods.
    #[serde(default)]
    pub capabilities: Vec<CapabilityDescriptor>,
    /// Registered agent drivers and their availability/capabilities.
    #[serde(default)]
    pub drivers: Vec<DriverDescriptor>,
}

impl CapabilityManifest {
    /// Returns true if a capability module with the given `id` is present.
    pub fn has_capability(&self, id: &str) -> bool {
        self.capabilities.iter().any(|c| c.id == id)
    }

    /// Returns true if any registered capability module exposes the given RPC `method`.
    pub fn supports_method(&self, method: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.methods.iter().any(|m| m == method))
    }

    /// Looks up a driver descriptor by canonical `id` or alias.
    pub fn driver(&self, id_or_alias: &str) -> Option<&DriverDescriptor> {
        self.drivers
            .iter()
            .find(|d| d.id == id_or_alias || d.aliases.iter().any(|a| a == id_or_alias))
    }

    /// Returns all drivers currently marked available.
    pub fn available_drivers(&self) -> Vec<&DriverDescriptor> {
        self.drivers.iter().filter(|d| d.available).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> CapabilityManifest {
        CapabilityManifest {
            schema_version: 1,
            engine: "rust-workstation-server".into(),
            server_version: "1.0.0".into(),
            protocol_version: 1,
            capabilities: vec![
                CapabilityDescriptor {
                    id: "system".into(),
                    name: "System".into(),
                    description: "Core system RPCs".into(),
                    methods: vec!["system.health".into(), "system.capabilities".into()],
                    required_scopes: vec!["local:read".into()],
                },
                CapabilityDescriptor {
                    id: "workflow".into(),
                    name: "Workflow".into(),
                    description: "Workflow DAG orchestration".into(),
                    methods: vec!["workflow.applySpec".into()],
                    required_scopes: vec!["task:submit".into()],
                },
            ],
            drivers: vec![
                DriverDescriptor {
                    id: "omp-rpc".into(),
                    label: "omp RPC".into(),
                    aliases: vec![],
                    available: true,
                    binary_path: Some("/usr/local/bin/omp".into()),
                    capabilities: vec!["streaming".into(), "steer".into()],
                    supports_custom_command: true,
                },
                DriverDescriptor {
                    id: "acp".into(),
                    label: "ACP Agent".into(),
                    aliases: vec!["acp-v1".into()],
                    available: false,
                    binary_path: None,
                    capabilities: vec!["stdio".into()],
                    supports_custom_command: true,
                },
            ],
        }
    }

    #[test]
    fn capability_manifest_roundtrip_and_queries() {
        let m = sample_manifest();
        let json = serde_json::to_value(&m).expect("serialize");
        assert_eq!(json["schemaVersion"], 1);
        assert_eq!(json["protocolVersion"], 1);
        assert_eq!(json["drivers"][0]["binaryPath"], "/usr/local/bin/omp");
        assert!(json["drivers"][1].get("binaryPath").is_none());

        let decoded: CapabilityManifest = serde_json::from_value(json).expect("deserialize");
        assert_eq!(decoded, m);
        assert!(decoded.has_capability("system"));
        assert!(decoded.has_capability("workflow"));
        assert!(!decoded.has_capability("gitops"));
        assert!(decoded.supports_method("system.capabilities"));
        assert!(!decoded.supports_method("gitops.unknown"));
        assert_eq!(decoded.driver("acp-v1").map(|d| d.id.as_str()), Some("acp"));
        assert_eq!(decoded.available_drivers().len(), 1);
    }
}
